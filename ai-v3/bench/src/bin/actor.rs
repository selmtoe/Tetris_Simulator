//! Self-play / opponent-mix data actor (AZ-PREP-TASKS P4-2, P4-3).
//!
//! Our side is the production Switch (`make_switch(me, 600, 99, None, V3_MAXH)`); the opponent is drawn per game
//! from a deterministic mix: itself (another production Switch), the production opponent spec (env `OPP`, default
//! matching runs/long1/env.sh), an attack-heavy own spec and an opening-REN opponent (`pool:openren`, 10 %: real
//! opponents start REN early; no PC opponent in training, the opponent model assumes the opponent never PCs).
//! Each game has a deterministic seed and:
//! - at most one forced decision: ForcedModes forces "start stacking" at one random Switch decision index
//!   (`--force-min/--force-max`, inclusive); positions before the forced decision get no outcome label;
//! - an opening REN ban window (`--ban-min-ms/--ban-max-ms`, randomized per game from the seed): during the window
//!   the mode chooser forbids starting the stack/REN and positions get no outcome label.
//! Every 8th Switch decision (decision % 8 == 0) that played a Normal-mode move is written with `encode_state`,
//! candidates from `bench::cands::normal_cands`, the chosen candidate index, the search-value softmax policy target
//! and the labels from `MatchState::tl` (died within 20 s, 30 s attack difference, 60 s max REN; see azdata.rs).
//! Mode candidates are not generated yet: `add_mode_candidates` is the hook for that follow-up job.
//!
//! Usage: actor <games> <threads> <seed0> <out_dir> [--me <spec>] [--opp-prod <spec>] [--opp-attack <spec>]
//!              [--ban-min-ms N] [--ban-max-ms N] [--force-min N] [--force-max N] [--cands K] [--cand-scale X]
//! Writes one `<out_dir>/g<game>_s<seed>.azd` file per game, so results do not depend on thread scheduling.
use bench::switch::{make_switch, ForcedModes, Mode, ModeAt, ModeChooser, Switch};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use v3core::azdata::{self, Record, CHOSEN_NONE, FLAG_BEFORE_FORCE, FLAG_FORCED, FLAG_LABEL_VALID, FLAG_OPENING_BAN, FLAG_WAKE, N_AUX};
use v3core::ccsearch::CcStyleBot;
use v3core::encode::{encode_cand, encode_state, CandInfo, Tools, CAND, STATE};
use v3core::game::{match_run, match_start, Action, Bot, MatchConfig, Rng, View, WakeInfo};
use v3core::movegen::Move;

const DEFAULT_ME: &str = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20";
const DEFAULT_OPP: &str = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20;pc=0";
/// Attack-heavy own spec: more nodes, no REN-root bonus, no perfect-clear term (pure attack play).
const DEFAULT_ATTACK: &str = "own60#theta=runs/tune5/theta_snap_0850.json;ren=0;pc=0";
const MIX_SELF: u32 = 35;
const MIX_PROD: u32 = 25;
const MIX_ATTACK: u32 = 30;
const MIX_OPENREN: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mix { SelfPlay, ProdOpp, Attack, OpenRen }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GameSetup { seed: u64, mix: Mix, ban_until: u32, forced_n: Option<u32>,
    /// the forced alternative of this game is a wait (WAIT-THEORY 9: a random wait candidate at decision forced_n and
    /// random answers at its wakes) instead of a stack start
    force_wait: bool }

fn setup_for(g: usize, seed0: u64, ban_min_ms: u32, ban_max_ms: u32, force_min: u32, force_max: u32) -> GameSetup {
    let seed = seed0.wrapping_add(g as u64);
    let mut rng = Rng::new(seed ^ 0xA2D0_0001_0001_A2D0);
    let roll = rng.below(MIX_SELF + MIX_PROD + MIX_ATTACK + MIX_OPENREN);
    let mix = if roll < MIX_SELF { Mix::SelfPlay } else if roll < MIX_SELF + MIX_PROD { Mix::ProdOpp }
        else if roll < MIX_SELF + MIX_PROD + MIX_ATTACK { Mix::Attack } else { Mix::OpenRen };
    let ban_until = if ban_max_ms > ban_min_ms {
        ban_min_ms + rng.below(ban_max_ms - ban_min_ms + 1)
    } else { ban_max_ms };
    let forced_n = if force_max >= force_min {
        Some(force_min + rng.below(force_max - force_min + 1))
    } else { None };
    let force_wait = rng.below(2) == 1;
    GameSetup { seed, mix, ban_until, forced_n, force_wait }
}

#[derive(Clone, Copy, Default)]
struct ChooserLog {
    /// (decision index, decision time) of the forced decision that actually changed the rule answer.
    forced: Option<(u32, u32)>,
}

/// Combines the existing ForcedModes mechanism with the opening REN ban window.
struct ActorChooser { forced: ForcedModes, forced_n: u32, ban_until: u32, log: Arc<Mutex<ChooserLog>> }
impl ModeChooser for ActorChooser {
    fn choose_mode(&mut self, v: &View, at: ModeAt, n: u32, rule: Mode) -> Mode {
        let want = self.forced.choose_mode(v, at, n, rule);
        let banned = at == ModeAt::Start && v.now < self.ban_until && want == Mode::Stack;
        let pick = if banned { Mode::Normal } else { want };
        if !banned && pick != rule && n == self.forced_n {
            self.log.lock().unwrap().forced = Some((n, v.now));
        }
        pick
    }
    fn box_clone(&self) -> Box<dyn ModeChooser> {
        Box::new(ActorChooser { forced: self.forced.clone(), forced_n: self.forced_n, ban_until: self.ban_until, log: self.log.clone() })
    }
}

/// Hook for the follow-up job that adds mode candidates (start stacking / fire / abort) to the candidate list.
/// V0 records Normal candidates from `bench::cands::normal_cands` only; the policy target and candidate vectors
/// are encoded after this call, so appending `(Move, CandInfo)` entries here is all that job needs to do.
fn add_mode_candidates(_v: &View, _sw: &Switch, _cands: &mut Vec<(Move, CandInfo)>) {}

struct ActorBot {
    sw: Switch,
    k_cands: usize,
    search_scale: f32,
    out: Arc<Mutex<Vec<Record>>>,
    /// forced wait at this decision index (None = this game forces a stack start, or nothing)
    wait_n: Option<u32>,
    ban_until: u32,
    rng: Rng,
    /// inside the forced wait: the wakes answer at random
    forced_waiting: bool,
    log: Arc<Mutex<ChooserLog>>,
}
impl ActorBot {
    fn tools(&self, wake: v3core::encode::WakeFeat) -> Tools {
        let mode = match self.sw.mode { Mode::Normal => 0, Mode::Stack => 1, Mode::Ren => 2, Mode::Done => 0 };
        let stacked = self.sw.info.lock().unwrap().stack_pieces as f32;
        let w = self.sw.stack.w.st_well;
        let well1 = if (0..10).contains(&w) { (w + 1) as u8 } else { 0 };
        Tools { mode, stacked, well1, wake, ..Default::default() }
    }
    fn state(&self, v: &View, wake: v3core::encode::WakeFeat) -> Vec<f32> {
        let mut s = Vec::with_capacity(STATE);
        encode_state(v.me, v.opp, v.now, &self.tools(wake), &mut s);
        s
    }
    /// Normal candidates of the decision just made (the retained search tree) with their waits.
    fn cand_list(&mut self, v: &View) -> Vec<(Move, CandInfo)> {
        let mut list: Vec<(Move, CandInfo)> = {
            let Some(cc) = self.sw.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) else { return Vec::new() };
            let Some(kp) = cc.keep.as_ref() else { return Vec::new() };
            let cp = cc.cancel.clone();
            let mut l = bench::cands::normal_cands(v, 0, &kp.0, cp.as_ref(), self.k_cands, self.search_scale);
            bench::waitcand::add_turn_waits(v, Some(&kp.0), &mut l);
            l
        };
        add_mode_candidates(v, &self.sw, &mut list);
        list
    }
    fn push(&mut self, v: &View, dec: u32, state: Vec<f32>, list: &[(Move, CandInfo)], chosen: u32, flags: u32) {
        if list.is_empty() { return; }
        let mut cands = Vec::with_capacity(list.len() * CAND);
        let mut sv = Vec::with_capacity(list.len());
        // V0: no policy target for waits (WAIT-THEORY 9); the plain candidates share it by search value
        for (_, ci) in list { encode_cand(ci, &mut cands); sv.push(if ci.plan.is_some() { f32::NEG_INFINITY } else { ci.search_value }); }
        let policy = azdata::policy_target(&sv);
        self.out.lock().unwrap().push(Record {
            n_cands: list.len() as u32, chosen, flags, t_ms: v.now, decision: dec, game_id: 0, result: 0,
            aux: [0.0; N_AUX], state, cands, policy, cand_wdl: Vec::new(),
        });
    }
}
impl Bot for ActorBot {
    fn name(&self) -> String { format!("actor({})", self.sw.name()) }
    fn reset(&mut self) { self.sw.reset(); }
    fn seed_game(&mut self, s: u64) { self.sw.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> {
        match self.choose_action(v)? { Action::Lock { mv, .. } => Some(mv), Action::Wait(p) => Some(p.mv) }
    }
    fn choose_action(&mut self, v: &View) -> Option<Action> {
        let dec = self.sw.n;
        let before = self.sw.mode;
        let force_now = self.wait_n == Some(dec) && before == Mode::Normal && v.now >= self.ban_until;
        let state = if (dec % 8 == 0 || force_now) && before == Mode::Normal { Some(self.state(v, Default::default())) } else { None };
        let m = self.sw.choose(v);
        if std::env::var("AZ_DBG").is_ok() { eprintln!("turn now {} dec {} mode {:?} -> {:?}", v.now, dec, self.sw.mode, m.map(|m| (m.pl.piece, m.time_ms))); }
        let m = m?;
        let plain = Action::Lock { mv: m, lt: v.now + m.time_ms, base_time_ms: m.time_ms };
        let Some(state) = state else { return Some(plain) };
        if self.sw.mode != Mode::Normal { return Some(plain); }
        let list = self.cand_list(v);
        if force_now {
            let waits: Vec<usize> = (0..list.len()).filter(|&i| list[i].1.plan.is_some()).collect();
            if !waits.is_empty() {
                let i = waits[self.rng.below(waits.len() as u32) as usize];
                self.log.lock().unwrap().forced = Some((dec, v.now));
                self.forced_waiting = true;
                self.push(v, dec, state, &list, i as u32, FLAG_FORCED);
                let a = self.sw.play_wake_candidate(v, &list[i]);
                if std::env::var("AZ_DBG").is_ok() { eprintln!("forced at {} -> {}", v.now, match &a { Action::Lock { lt, .. } => format!("lock at {lt}"), Action::Wait(p) => format!("wait t_b {} lt {}", p.t_b, p.lt) }); }
                return Some(a);
            }
        }
        let chosen = list.iter().position(|c| c.0 == m && c.1.plan.is_none()).map_or(CHOSEN_NONE, |i| i as u32);
        self.push(v, dec, state, &list, chosen, 0);
        Some(plain)
    }
    fn on_wake(&mut self, v: &View, w: &WakeInfo) -> Action {
        let cands = self.sw.wake_candidates(v, w);
        if std::env::var("AZ_DBG").is_ok() { eprintln!("wake now {} plan lt {} cands {} forced {}", v.now, w.plan.lt, cands.len(), self.forced_waiting); }
        if cands.is_empty() { return Action::Wait(w.plan.clone()); }
        let i = if self.forced_waiting { self.rng.below(cands.len() as u32) as usize } else { 0 };
        let feat = bench::waitcand::wake_feat(v, w, &bench::waitcand::stall_rules());
        let state = self.state(v, feat);
        let dec = self.sw.n;
        self.push(v, dec, state, &cands, i as u32, FLAG_WAKE | if self.forced_waiting { FLAG_FORCED } else { 0 });
        let a = self.sw.play_wake_candidate(v, &cands[i]);
        if std::env::var("AZ_DBG").is_ok() { eprintln!("  -> {}", match &a { Action::Lock { lt, .. } => format!("lock at {lt}"), Action::Wait(p) => format!("wait lt {}", p.lt) }); }
        if matches!(a, Action::Lock { .. }) { self.forced_waiting = false; }
        a
    }
}

struct Args {
    games: usize, threads: usize, seed0: u64, out_dir: PathBuf,
    me: String, opp_prod: String, opp_attack: String,
    ban_min_ms: u32, ban_max_ms: u32, force_min: u32, force_max: u32,
    cands: usize, cand_scale: f32,
}

fn parse_args() -> Result<Args, String> {
    let av: Vec<String> = std::env::args().collect();
    if av.len() < 5 { return Err("usage: actor <games> <threads> <seed0> <out_dir> [options]".into()); }
    let e = |k: &str, d: &str| v3core::cfg::var(k).ok().unwrap_or_else(|| d.to_string());
    let mut a = Args {
        games: av[1].parse().map_err(|_| "games")?, threads: av[2].parse().map_err(|_| "threads")?,
        seed0: av[3].parse().map_err(|_| "seed0")?, out_dir: PathBuf::from(&av[4]),
        me: e("ME", DEFAULT_ME), opp_prod: e("OPP", DEFAULT_OPP), opp_attack: e("V3_ACTOR_ATTACK", DEFAULT_ATTACK),
        ban_min_ms: 0, ban_max_ms: 30_000, force_min: 6, force_max: 60, cands: 32, cand_scale: 600.0,
    };
    let mut i = 5usize;
    while i < av.len() {
        let key = av[i].as_str();
        if i + 1 >= av.len() { return Err(format!("missing value for {key}")); }
        let v = &av[i + 1];
        let num = |v: &str| v.parse::<u64>().map_err(|_| format!("bad number {v:?}"));
        match key {
            "--me" => a.me = v.clone(), "--opp-prod" => a.opp_prod = v.clone(), "--opp-attack" => a.opp_attack = v.clone(),
            "--ban-min-ms" => a.ban_min_ms = num(v)? as u32, "--ban-max-ms" => a.ban_max_ms = num(v)? as u32,
            "--force-min" => a.force_min = num(v)? as u32, "--force-max" => a.force_max = num(v)? as u32,
            "--cands" => a.cands = num(v)? as usize, "--cand-scale" => a.cand_scale = v.parse().map_err(|_| "cand-scale")?,
            _ => return Err(format!("unknown option {key}")),
        }
        i += 2;
    }
    if a.threads == 0 { return Err("threads must be >= 1".into()); }
    if a.ban_max_ms < a.ban_min_ms { return Err("--ban-max-ms < --ban-min-ms".into()); }
    Ok(a)
}

fn main() {
    let a = Arc::new(match parse_args() { Ok(a) => a, Err(e) => { eprintln!("actor: {e}"); std::process::exit(2); } });
    std::fs::create_dir_all(&a.out_dir).expect("out_dir");
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let stats = Arc::new(Mutex::new((0u32, 0u32, 0u32, 0u64, 0u64, [0u32; 4])));
    let t0 = std::time::Instant::now();
    let mut hs = Vec::new();
    for _ in 0..a.threads {
        let (a, next, stats) = (a.clone(), next.clone(), stats.clone());
        hs.push(std::thread::spawn(move || loop {
            let g = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if g >= a.games { break; }
            let setup = setup_for(g, a.seed0, a.ban_min_ms, a.ban_max_ms, a.force_min, a.force_max);
            let log = Arc::new(Mutex::new(ChooserLog::default()));
            let (mut sw, _info) = make_switch(&a.me, 600, 99, None, max_h);
            // normal_cands needs the retained search tree (`keep`); production env.sh sets V3_REUSE=1, and the
            // recorded side keeps the tree even when actor is started without the full env.
            if let Some(cc) = sw.normal.as_any_mut().and_then(|x| x.downcast_mut::<CcStyleBot>()) { cc.reuse = true; }
            let forced = setup.forced_n.filter(|_| !setup.force_wait).map(|n| (n, ModeAt::Start, Mode::Stack)).into_iter().collect();
            sw.chooser = Some(Box::new(ActorChooser {
                forced: ForcedModes(forced), forced_n: if setup.force_wait { u32::MAX } else { setup.forced_n.unwrap_or(u32::MAX) },
                ban_until: setup.ban_until, log: log.clone(),
            }));
            let opp: Box<dyn Bot> = match setup.mix {
                Mix::SelfPlay => {
                    let (mut o, _) = make_switch(&a.me, 600, 99, None, max_h);
                    o.chooser = Some(Box::new(ActorChooser {
                        forced: ForcedModes(Vec::new()), forced_n: u32::MAX, ban_until: setup.ban_until,
                        log: Arc::new(Mutex::new(ChooserLog::default())),
                    }));
                    Box::new(o)
                }
                Mix::ProdOpp => bench::make_bot(&a.opp_prod),
                Mix::Attack => bench::make_bot(&a.opp_attack),
                Mix::OpenRen => bench::make_bot("pool:openren"),
            };
            let recs = Arc::new(Mutex::new(Vec::<Record>::new()));
            let actor = ActorBot { sw, k_cands: a.cands, search_scale: a.cand_scale, out: recs.clone(),
                                   wait_n: setup.forced_n.filter(|_| setup.force_wait), ban_until: setup.ban_until,
                                   rng: Rng::new(setup.seed ^ 0x3A17_0001), forced_waiting: false, log: log.clone() };
            let mut bots: [Box<dyn Bot>; 2] = [Box::new(actor), opp];
            let cfg = MatchConfig { seed: setup.seed, start: bench::start_for(setup.seed), ..Default::default() };
            let mut st = match_start(&mut bots, &cfg);
            st.tl = Some(Vec::new());
            let r = match_run(&mut bots, &cfg, &mut st, None).expect("match ends");
            let side = 0usize;
            let tl = st.tl.as_ref().unwrap();
            let forced = log.lock().unwrap().forced;
            let mut v = recs.lock().unwrap();
            for rec in v.iter_mut() {
                let lab = azdata::labels_from_timeline(tl, side, rec.t_ms, r.time_ms, r.winner);
                rec.result = lab.result; rec.aux = lab.aux;
                let in_ban = setup.ban_until > 0 && rec.t_ms < setup.ban_until;
                let before_force = forced.map_or(false, |(_, ft)| rec.t_ms < ft) && rec.flags & FLAG_FORCED == 0;
                if in_ban { rec.flags |= FLAG_OPENING_BAN; }
                if before_force { rec.flags |= FLAG_BEFORE_FORCE; }
                if !in_ban && !before_force { rec.flags |= FLAG_LABEL_VALID; }
            }
            let path = a.out_dir.join(format!("g{:06}_s{:08x}.azd", g, setup.seed));
            azdata::write_file(&path, &v).expect("write azd");
            let n_rec = v.len();
            let n_valid = v.iter().filter(|x| x.flags & FLAG_LABEL_VALID != 0).count();
            let n_wake = v.iter().filter(|x| x.flags & FLAG_WAKE != 0).count();
            let n_wc: usize = v.iter().map(|x| (0..x.n_cands as usize).filter(|&i| x.cands[i * CAND + CAND - 3 - v3core::encode::WAIT_KINDS] == 0.0).count()).sum();
            {
                let mut s = stats.lock().unwrap();
                match r.winner { Some(0) => s.0 += 1, Some(_) => s.1 += 1, None => s.2 += 1 }
                s.3 += n_rec as u64; s.4 += n_valid as u64;
                s.5[match setup.mix { Mix::SelfPlay => 0, Mix::ProdOpp => 1, Mix::Attack => 2, Mix::OpenRen => 3 }] += 1;
            }
            eprintln!("g{g} seed{} mix{:?} ban{} forced{}{} winner={:?} t={} recs={} valid={} wake_recs={} wait_cands={}",
                      setup.seed, setup.mix, setup.ban_until, forced.map_or("-".into(), |(n, t)| format!("{n}@{t}")), if setup.force_wait { "(wait)" } else { "" },
                      r.winner, r.time_ms, n_rec, n_valid, n_wake, n_wc);
        }));
    }
    for h in hs { h.join().unwrap(); }
    let s = stats.lock().unwrap();
    println!("games {} W {} L {} D {} records {} valid {} mix self/prod/attack/openren {}/{}/{}/{} elapsed {:.1}s",
             s.0 + s.1 + s.2, s.0, s.1, s.2, s.3, s.4, s.5[0], s.5[1], s.5[2], s.5[3], t0.elapsed().as_secs_f64());
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::game::PlayerState;

    #[test]
    fn game_setup_is_deterministic() {
        let a = setup_for(7, 100, 0, 20_000, 4, 30);
        let b = setup_for(7, 100, 0, 20_000, 4, 30);
        assert_eq!(a, b);
        assert_eq!(a.seed, 107);
        let mut seen = [false; 4];
        for g in 0..100 {
            let s = setup_for(g, 100, 0, 20_000, 4, 30);
            assert!(s.ban_until <= 20_000);
            let n = s.forced_n.unwrap();
            assert!((4..=30).contains(&n));
            seen[match s.mix { Mix::SelfPlay => 0, Mix::ProdOpp => 1, Mix::Attack => 2, Mix::OpenRen => 3 }] = true;
        }
        assert!(seen.iter().all(|&x| x));
    }

    #[test]
    fn chooser_ban_and_forced() {
        let me = PlayerState::new(1, 5);
        let op = PlayerState::new(2, 5);
        let v = View { me: &me, opp: &op, now: 1000 };
        let log = Arc::new(Mutex::new(ChooserLog::default()));
        let mut c = ActorChooser { forced: ForcedModes(vec![(5, ModeAt::Start, Mode::Stack)]), forced_n: 5, ban_until: 0, log: log.clone() };
        // forced at decision 5 changes Normal -> Stack and is logged
        assert_eq!(c.choose_mode(&v, ModeAt::Start, 5, Mode::Normal), Mode::Stack);
        assert_eq!(log.lock().unwrap().forced, Some((5, 1000)));
        // other decisions untouched
        assert_eq!(c.choose_mode(&v, ModeAt::Start, 6, Mode::Normal), Mode::Normal);
        // inside the opening ban the start is vetoed and not logged as forced
        let log2 = Arc::new(Mutex::new(ChooserLog::default()));
        let mut c2 = ActorChooser { forced: ForcedModes(vec![(5, ModeAt::Start, Mode::Stack)]), forced_n: 5, ban_until: 5000, log: log2.clone() };
        assert_eq!(c2.choose_mode(&v, ModeAt::Start, 5, Mode::Normal), Mode::Normal);
        assert_eq!(log2.lock().unwrap().forced, None);
        // ban also prevents a rule start
        assert_eq!(c2.choose_mode(&v, ModeAt::Start, 7, Mode::Stack), Mode::Normal);
    }
}
