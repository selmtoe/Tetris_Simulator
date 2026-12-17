//! Self-play / opponent-mix Phase-1 data actor (AZ-PREP-TASKS P7, azd v2).
//!
//! Usage: actor <games> <threads> <seed0> <out_dir> [options]
//!
//! Side 0 plays the production `Switch` configured by `--me` (default env `ME` or the production `own30#theta=...;ren=20`)
//! with the rule policy only (`VNetChooser` is never used here).  Side 1 is drawn per game from the deterministic
//! opponent mix SelfPlay 40 %, ProdOpp 20 % (`pool:prod`), Attack 25 % (`pool:atk`), OpenRen 15 % (`pool:openren`);
//! there are no PC opponents.  SelfPlay side 1 is the same production `Switch` and its positions are also recorded
//! state-only (`n_cands = 0`, `FLAG_OPP_SIDE`) every `--opp-stride` decisions.
//!
//! Every mode transition of side 0 (Normal -> Stack StartStack, Stack -> Ren Fire, Stack -> Normal Abort, Ren end) is
//! recorded; the ordinary decisions are recorded with a per-game random phase at `--normal-stride` / `--stack-stride`
//! / `--ren-stride`.  Each record stores the state encoded with the real `Switch::encode_tools` before the decision,
//! the full candidate list from `Switch::record_candidates` (all modes) and the masked policy target: only plain
//! `CandMode::Normal && WaitKind::None` candidates share the search-value softmax, waits / non-Normal candidates are
//! `POLICY_MASK` (`-1.0`).  Games are played shard by shard, each shard is written atomically to
//! `<out_dir>/shard_<idx:04>.azd` in deterministic `game_id` order and existing complete shards are skipped unless
//! `--overwrite` is given.
use bench::switch::{make_switch, Mode, ModeAt, ModeChooser, Switch};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use v3core::azdata::{self, Record, CHOSEN_NONE, FLAG_BEFORE_FORCE, FLAG_CENSORED_20S, FLAG_CENSORED_30S,
    FLAG_FORCED, FLAG_LABEL_VALID, FLAG_OPENING_BAN, FLAG_OPP_SIDE, FLAG_WAKE, N_AUX};
use v3core::ccsearch::CcStyleBot;
use v3core::encode::{encode_cand, encode_state, CandInfo, CandMode, Tools, WaitKind, CAND, CAND_MODES, STATE};
use v3core::game::{match_run, match_start, Action, Bot, MatchConfig, Rng, View, WakeInfo};
use v3core::movegen::{gen_moves, Move};

const DEFAULT_ME: &str = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20";
const DEFAULT_OPP_PROD: &str = "pool:prod";
const DEFAULT_OPP_ATTACK: &str = "pool:atk";
const OPP_OPENREN: &str = "pool:openren";

const MIX_SELF: u32 = 40;
const MIX_PROD: u32 = 20;
const MIX_ATTACK: u32 = 25;
const MIX_OPENREN: u32 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mix { SelfPlay, ProdOpp, Attack, OpenRen }

fn mix_index(m: Mix) -> usize {
    match m { Mix::SelfPlay => 0, Mix::ProdOpp => 1, Mix::Attack => 2, Mix::OpenRen => 3 }
}

/// Per-game setup.  `forced_n` is the offset (in decisions) of the forced decision *after* the opening-ban
/// window has expired (see `ActorChooser` / `ActorBot`); `force_wait` says that forced decision is a random wait
/// instead of a stack start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GameSetup { seed: u64, mix: Mix, ban_until: u32, forced_n: Option<u32>, force_wait: bool }

#[derive(Clone, Copy, Debug)]
struct SetupCfg {
    ban_prob: f32, ban_min_ms: u32, ban_max_ms: u32,
    force_prob: f32, force_wait_prob: f32, force_min: u32, force_max: u32,
}

fn setup_for(g: usize, seed0: u64, c: &SetupCfg) -> GameSetup {
    let seed = seed0.wrapping_add(g as u64);
    let mut rng = Rng::new(seed ^ 0xA2D0_0001_0001_A2D0);
    let total = MIX_SELF + MIX_PROD + MIX_ATTACK + MIX_OPENREN;
    let roll = rng.below(total);
    let mix = if roll < MIX_SELF { Mix::SelfPlay }
        else if roll < MIX_SELF + MIX_PROD { Mix::ProdOpp }
        else if roll < MIX_SELF + MIX_PROD + MIX_ATTACK { Mix::Attack }
        else { Mix::OpenRen };
    let ban_until = if c.ban_prob > 0.0 && rng.chance(c.ban_prob as f64) {
        let lo = c.ban_min_ms;
        let hi = c.ban_max_ms.max(lo);
        if hi > lo { lo + rng.below(hi - lo + 1) } else { hi }
    } else { 0 };
    let mut forced_n = None;
    let mut force_wait = false;
    if c.force_max >= c.force_min {
        // At most one forced decision per game.  A forced wait takes precedence if both probabilities fire.
        let wait = c.force_wait_prob > 0.0 && rng.chance(c.force_wait_prob as f64);
        let start = !wait && c.force_prob > 0.0 && rng.chance(c.force_prob as f64);
        if wait || start {
            forced_n = Some(c.force_min + rng.below(c.force_max - c.force_min + 1));
            force_wait = wait;
        }
    }
    GameSetup { seed, mix, ban_until, forced_n, force_wait }
}

#[derive(Clone, Copy, Default)]
struct ChooserLog {
    /// (decision index, decision time) of the forced decision that actually changed the rule answer.
    forced: Option<(u32, u32)>,
}

/// Rule policy + opening-REN ban + optional forced stack start.  A forced start is placed strictly after the ban
/// window: the drawn offset `forced_start_offset` is counted from the first Normal decision whose time is at or
/// after `ban_until` (so the forced decision time is strictly after the opening ban).
struct ActorChooser {
    ban_until: u32,
    forced_start_offset: Option<u32>,
    force_base_n: Option<u32>,
    log: Arc<Mutex<ChooserLog>>,
}

impl ActorChooser {
    fn new(ban_until: u32, forced_start_offset: Option<u32>, log: Arc<Mutex<ChooserLog>>) -> ActorChooser {
        ActorChooser { ban_until, forced_start_offset, force_base_n: None, log }
    }
}

impl ModeChooser for ActorChooser {
    fn choose_mode(&mut self, v: &View, at: ModeAt, n: u32, rule: Mode) -> Mode {
        let mut want = rule;
        let mut forced_here = false;
        if at == ModeAt::Start {
            if let Some(off) = self.forced_start_offset {
                if self.force_base_n.is_none() && v.now >= self.ban_until {
                    self.force_base_n = Some(n);
                }
                if let Some(b) = self.force_base_n {
                    if n == b.saturating_add(off) {
                        want = Mode::Stack;
                        forced_here = rule != Mode::Stack;
                    }
                }
            }
        }
        let banned = at == ModeAt::Start && v.now < self.ban_until && want == Mode::Stack;
        let pick = if banned { Mode::Normal } else { want };
        if !banned && forced_here && pick != rule {
            self.log.lock().unwrap().forced = Some((n, v.now));
        }
        pick
    }
    fn box_clone(&self) -> Box<dyn ModeChooser> {
        Box::new(ActorChooser {
            ban_until: self.ban_until,
            forced_start_offset: self.forced_start_offset,
            force_base_n: self.force_base_n,
            log: self.log.clone(),
        })
    }
}

/// Chosen `CandMode` from the switch mode transition around a decision.
fn chosen_mode_between(before: Mode, after: Mode) -> CandMode {
    use Mode::*;
    match (before, after) {
        (Normal | Done, Normal | Done) => CandMode::Normal,
        (Normal, Stack) => CandMode::StartStack,
        (Stack, Stack) => CandMode::Stack,
        (Stack, Ren) => CandMode::Fire,
        (Stack, Normal | Done) => CandMode::Abort,
        (Ren, Ren) => CandMode::Ren,
        (Ren, Normal | Done) => CandMode::Normal,
        // Defensive fallback (not produced by the current rule path).
        (_, Stack) => CandMode::Stack,
        (_, Ren) => CandMode::Ren,
    }
}

fn stride_hit(idx: u32, phase: u32, stride: u32) -> bool {
    stride > 0 && idx.wrapping_add(phase) % stride == 0
}

struct Pending { rec: Record, atk_before: (u32, u32) }

/// Encode the candidate list (all modes) and compute the masked policy target.
fn encode_candidates(list: &[(Move, CandInfo)]) -> (Vec<f32>, Vec<f32>) {
    let mut cands = Vec::with_capacity(list.len() * CAND);
    let mut sv = Vec::with_capacity(list.len());
    let mut mask = Vec::with_capacity(list.len());
    for (_, ci) in list {
        encode_cand(ci, &mut cands);
        sv.push(ci.search_value);
        mask.push(ci.mode == CandMode::Normal && ci.wait == WaitKind::None);
    }
    let policy = azdata::policy_target_masked(&sv, &mask);
    (cands, policy)
}

struct ActorBot {
    sw: Switch,
    k_cands: usize,
    wait_cands: bool,
    out: Arc<Mutex<Vec<Pending>>>,
    game_id: u32,
    phase_n: u32, phase_s: u32, phase_r: u32,
    normal_stride: u32, stack_stride: u32, ren_stride: u32,
    ban_until: u32,
    wait_offset: Option<u32>,
    wait_base: Option<u32>,
    rng: Rng,
    forced_waiting: bool,
    log: Arc<Mutex<ChooserLog>>,
}

impl ActorBot {
    fn state_with_tools(&self, v: &View, tools: &Tools) -> Vec<f32> {
        let mut s = Vec::with_capacity(STATE);
        encode_state(v.me, v.opp, v.now, tools, &mut s);
        s
    }

    fn push(&mut self, v: &View, dec: u32, state: Vec<f32>, list: &[(Move, CandInfo)], chosen: u32,
            flags: u32, atk_before: (u32, u32)) {
        let (cands, policy) = encode_candidates(list);
        self.out.lock().unwrap().push(Pending {
            rec: Record {
                n_cands: list.len() as u32,
                chosen,
                flags,
                t_ms: v.now,
                decision: dec,
                game_id: self.game_id,
                result: 0,
                aux: [0.0; N_AUX],
                state,
                cands,
                policy,
                cand_wdl: Vec::new(),
            },
            atk_before,
        });
    }

    /// Forced random-wake wait at this decision.  The production `Switch::choose` is *not* called here: it
    /// increments `sw.n` itself and `play_wake_candidate` would increment it a second time.  Instead the candidate
    /// list is built non-mutatingly and the wait candidate is played through `play_wake_candidate` (one increment).
    fn try_force_wait(&mut self, v: &View, dec: u32, mode_before: Mode, well_before: i32,
                      tools: &Tools, atk_before: (u32, u32)) -> Option<Action> {
        let mut moves = Vec::new();
        gen_moves(&v.me.board, v.me.current, v.me.hold, v.me.queue.first().copied(), true, &mut moves);
        let dummy = *moves.first()?;
        let (list, _) = self.sw.record_candidates(v, mode_before, well_before, &dummy, CandMode::Normal,
                                                  self.k_cands, true);
        let waits: Vec<usize> = (0..list.len()).filter(|&i| list[i].1.plan.is_some()).collect();
        if waits.is_empty() { return None; }
        let i = waits[self.rng.below(waits.len() as u32) as usize];
        let state = self.state_with_tools(v, tools);
        self.push(v, dec, state, &list, i as u32, FLAG_FORCED, atk_before);
        self.log.lock().unwrap().forced = Some((dec, v.now));
        self.forced_waiting = true;
        Some(self.sw.play_wake_candidate(v, &list[i]))
    }
}

impl Bot for ActorBot {
    fn name(&self) -> String { format!("actor({})", self.sw.name()) }
    fn reset(&mut self) { self.sw.reset(); self.forced_waiting = false; }
    fn seed_game(&mut self, s: u64) { self.sw.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> {
        match self.choose_action(v)? { Action::Lock { mv, .. } => Some(mv), Action::Wait(p) => Some(p.mv) }
    }
    fn choose_action(&mut self, v: &View) -> Option<Action> {
        let dec = self.sw.n;
        let mode_before = self.sw.mode;
        let well_before = self.sw.stack.w.st_well as i32;
        let sp_before = self.sw.sp;
        let atk_before = (v.me.attack_total, v.opp.attack_total);

        // Forced wait: same ban rule (its offset is counted strictly after the opening ban expires).
        if self.wait_offset.is_some() && mode_before == Mode::Normal && self.wait_base.is_none()
            && v.now >= self.ban_until {
            self.wait_base = Some(dec);
        }
        let force_wait_now = mode_before == Mode::Normal
            && self.wait_offset.zip(self.wait_base).map_or(false, |(off, b)| dec == b.saturating_add(off));
        if force_wait_now {
            let tools_before = self.sw.encode_tools(v, Default::default());
            if let Some(a) = self.try_force_wait(v, dec, mode_before, well_before, &tools_before, atk_before) {
                return Some(a);
            }
        }

        // The untouched production rule path; our ActorChooser only vetoes starts inside the opening ban and
        // applies the optional forced start.
        let m = self.sw.choose(v)?;
        let mode_after = self.sw.mode;
        let chosen_cmode = chosen_mode_between(mode_before, mode_after);
        let forced_here = self.log.lock().unwrap().forced == Some((dec, v.now));
        let take = mode_before != mode_after
            || (mode_before == Mode::Normal && stride_hit(dec, self.phase_n, self.normal_stride))
            || (mode_before == Mode::Stack && stride_hit(sp_before, self.phase_s, self.stack_stride))
            || (mode_before == Mode::Ren && stride_hit(dec, self.phase_r, self.ren_stride));
        if take {
            // tools only for recorded turns (Neon check 2: encode_tools runs a 5k-node forecast, REN rollouts and the
            // PC finder; computing it every turn was the main cost). Only mode/stacked/well1 can differ after
            // sw.choose(v); they are set back to the values before the decision, so records are unchanged.
            let mut tools_before = self.sw.encode_tools(v, Default::default());
            tools_before.mode = match mode_before { Mode::Normal | Mode::Done => 0, Mode::Stack => 1, Mode::Ren => 2 };
            tools_before.stacked = sp_before as f32;
            tools_before.well1 = if mode_before != Mode::Normal && mode_before != Mode::Done && (0..10).contains(&well_before) {
                (well_before + 1) as u8
            } else { 0 };
            let state = self.state_with_tools(v, &tools_before);
            let (list, chosen_idx) = self.sw.record_candidates(v, mode_before, well_before, &m,
                                                               chosen_cmode, self.k_cands, self.wait_cands);
            self.push(v, dec, state, &list, chosen_idx, if forced_here { FLAG_FORCED } else { 0 }, atk_before);
        }
        Some(Action::Lock { mv: m, lt: v.now + m.time_ms, base_time_ms: m.time_ms })
    }
    fn on_wake(&mut self, v: &View, w: &WakeInfo) -> Action {
        let dec = self.sw.n;
        let feat = bench::waitcand::wake_feat(v, w, &bench::waitcand::stall_rules());
        let tools = self.sw.encode_tools(v, feat);
        let cands = self.sw.wake_candidates(v, w);
        if cands.is_empty() { return Action::Wait(w.plan.clone()); }
        let i = if self.forced_waiting { self.rng.below(cands.len() as u32) as usize } else { 0 };
        let state = self.state_with_tools(v, &tools);
        let flags = FLAG_WAKE | if self.forced_waiting { FLAG_FORCED } else { 0 };
        let atk_before = (v.me.attack_total, v.opp.attack_total);
        self.push(v, dec, state, &cands, i as u32, flags, atk_before);
        let a = self.sw.play_wake_candidate(v, &cands[i]);
        if matches!(a, Action::Lock { .. }) { self.forced_waiting = false; }
        a
    }
}

/// Side 1 state-only recorder for SelfPlay (no candidates, no policy; `FLAG_OPP_SIDE`).
struct OppStateRecorder {
    sw: Switch,
    out: Arc<Mutex<Vec<Pending>>>,
    game_id: u32,
    phase: u32,
    stride: u32,
}

impl OppStateRecorder {
    fn record_decision(&mut self, v: &View, dec: u32, tools: &Tools, atk_before: (u32, u32)) {
        let mut state = Vec::with_capacity(STATE);
        encode_state(v.me, v.opp, v.now, tools, &mut state);
        self.out.lock().unwrap().push(Pending {
            rec: Record {
                n_cands: 0,
                chosen: CHOSEN_NONE,
                flags: FLAG_OPP_SIDE,
                t_ms: v.now,
                decision: dec,
                game_id: self.game_id,
                result: 0,
                aux: [0.0; N_AUX],
                state,
                cands: Vec::new(),
                policy: Vec::new(),
                cand_wdl: Vec::new(),
            },
            atk_before,
        });
    }
}

impl Bot for OppStateRecorder {
    fn name(&self) -> String { self.sw.name() }
    fn reset(&mut self) { self.sw.reset(); }
    fn seed_game(&mut self, s: u64) { self.sw.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> { self.sw.choose(v) }
    fn choose_action(&mut self, v: &View) -> Option<Action> {
        let dec = self.sw.n;
        let take = self.stride > 0 && stride_hit(dec, self.phase, self.stride);
        let pre = if take {
            Some((self.sw.encode_tools(v, Default::default()), (v.me.attack_total, v.opp.attack_total)))
        } else { None };
        let action = self.sw.choose_action(v);
        if let Some((tools, atk_before)) = pre {
            self.record_decision(v, dec, &tools, atk_before);
        }
        action
    }
    fn on_wake(&mut self, v: &View, w: &WakeInfo) -> Action { self.sw.on_wake(v, w) }
}

#[derive(Clone, Debug)]
struct Args {
    games: usize, threads: usize, seed0: u64, out_dir: PathBuf,
    me: String, opp_prod: String, opp_attack: String,
    shard_games: usize,
    normal_stride: u32, stack_stride: u32, ren_stride: u32, opp_stride: u32,
    cands: usize,
    ban_prob: f32, ban_min_ms: u32, ban_max_ms: u32,
    force_prob: f32, force_wait_prob: f32, force_min: u32, force_max: u32,
    wait_cands: bool, allow_bare_env: bool, overwrite: bool,
}

impl Args {
    fn setup_cfg(&self) -> SetupCfg {
        SetupCfg {
            ban_prob: self.ban_prob, ban_min_ms: self.ban_min_ms, ban_max_ms: self.ban_max_ms,
            force_prob: self.force_prob, force_wait_prob: self.force_wait_prob,
            force_min: self.force_min, force_max: self.force_max,
        }
    }
}

fn opp_spec_for(a: &Args, mix: Mix) -> String {
    match mix {
        Mix::SelfPlay => a.me.clone(),
        Mix::ProdOpp => a.opp_prod.clone(),
        Mix::Attack => a.opp_attack.clone(),
        Mix::OpenRen => OPP_OPENREN.to_string(),
    }
}

fn parse_f32(key: &str, v: &str) -> Result<f32, String> {
    let x: f32 = v.parse().map_err(|_| format!("bad {key} {v:?}"))?;
    if !x.is_finite() || x < 0.0 || x > 1.0 { return Err(format!("{key} must be in [0, 1] (got {v})")); }
    Ok(x)
}

fn parse_args_from(av: &[String]) -> Result<Args, String> {
    if av.len() < 5 { return Err("usage: actor <games> <threads> <seed0> <out_dir> [options]".into()); }
    let e = |k: &str, d: &str| v3core::cfg::var(k).ok().unwrap_or_else(|| d.to_string());
    let mut a = Args {
        games: av[1].parse().map_err(|_| "games")?,
        threads: av[2].parse().map_err(|_| "threads")?,
        seed0: av[3].parse().map_err(|_| "seed0")?,
        out_dir: PathBuf::from(&av[4]),
        me: e("ME", DEFAULT_ME),
        opp_prod: DEFAULT_OPP_PROD.to_string(),
        opp_attack: DEFAULT_OPP_ATTACK.to_string(),
        shard_games: 100,
        normal_stride: 4, stack_stride: 2, ren_stride: 3, opp_stride: 4,
        cands: 8,
        ban_prob: 0.30, ban_min_ms: 0, ban_max_ms: 20_000,
        force_prob: 0.0, force_wait_prob: 0.0, force_min: 6, force_max: 60,
        wait_cands: false, allow_bare_env: false, overwrite: false,
    };
    let mut i = 5usize;
    while i < av.len() {
        let key = av[i].as_str();
        match key {
            "--wait-cands" => { a.wait_cands = true; i += 1; }
            "--allow-bare-env" => { a.allow_bare_env = true; i += 1; }
            "--overwrite" => { a.overwrite = true; i += 1; }
            "--me" | "--opp-prod" | "--opp-attack" | "--shard-games" | "--normal-stride"
            | "--stack-stride" | "--ren-stride" | "--opp-stride" | "--cands"
            | "--ban-prob" | "--ban-min-ms" | "--ban-max-ms" | "--force-prob"
            | "--force-wait-prob" | "--force-min" | "--force-max" => {
                let Some(v) = av.get(i + 1) else { return Err(format!("missing value for {key}")); };
                let num_u32 = |v: &str| v.parse::<u32>().map_err(|_| format!("bad {key} {v:?}"));
                match key {
                    "--me" => a.me = v.clone(),
                    "--opp-prod" => a.opp_prod = v.clone(),
                    "--opp-attack" => a.opp_attack = v.clone(),
                    "--shard-games" => a.shard_games = v.parse::<usize>().map_err(|_| format!("bad {key} {v:?}"))?,
                    "--normal-stride" => a.normal_stride = num_u32(v)?,
                    "--stack-stride" => a.stack_stride = num_u32(v)?,
                    "--ren-stride" => a.ren_stride = num_u32(v)?,
                    "--opp-stride" => a.opp_stride = num_u32(v)?,
                    "--cands" => a.cands = v.parse::<usize>().map_err(|_| format!("bad {key} {v:?}"))?,
                    "--ban-prob" => a.ban_prob = parse_f32(key, v)?,
                    "--ban-min-ms" => a.ban_min_ms = num_u32(v)?,
                    "--ban-max-ms" => a.ban_max_ms = num_u32(v)?,
                    "--force-prob" => a.force_prob = parse_f32(key, v)?,
                    "--force-wait-prob" => a.force_wait_prob = parse_f32(key, v)?,
                    "--force-min" => a.force_min = num_u32(v)?,
                    "--force-max" => a.force_max = num_u32(v)?,
                    _ => unreachable!(),
                }
                i += 2;
            }
            _ => return Err(format!("unknown option {key}")),
        }
    }
    if a.threads == 0 { return Err("threads must be >= 1".into()); }
    if a.shard_games == 0 { return Err("--shard-games must be >= 1".into()); }
    if a.cands == 0 { return Err("--cands must be >= 1".into()); }
    if a.ban_max_ms < a.ban_min_ms { return Err("--ban-max-ms < --ban-min-ms".into()); }
    Ok(a)
}

fn parse_args() -> Result<Args, String> {
    let av: Vec<String> = std::env::args().collect();
    parse_args_from(&av)
}

/// Production environment guard: the missing / incorrect variable names (empty = OK).
fn missing_env_vars<F: Fn(&str) -> Option<String>>(get: &F) -> Vec<String> {
    let val = |k: &str| get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let mut out = Vec::new();
    match val("V3_PLAN").as_deref() {
        Some("1") => {}
        Some(_) => out.push("V3_PLAN (expected 1)".to_string()),
        None => out.push("V3_PLAN".to_string()),
    }
    if val("V3_RETRIG").is_none() { out.push("V3_RETRIG".to_string()); }
    if val("V3_PRED").is_none() { out.push("V3_PRED".to_string()); }
    match val("V3_SURV").as_deref() {
        Some("2") => {}
        Some(_) => out.push("V3_SURV (expected 2)".to_string()),
        None => out.push("V3_SURV".to_string()),
    }
    if val("V3_TIMECAP").is_none() { out.push("V3_TIMECAP".to_string()); }
    out
}

struct GameOutcome {
    records: Vec<Record>,
    winner: Option<usize>,
    time_ms: u32,
    mix: Mix,
}

fn play_game(g: usize, a: &Args, max_h: i32) -> GameOutcome {
    let setup = setup_for(g, a.seed0, &a.setup_cfg());
    let log = Arc::new(Mutex::new(ChooserLog::default()));
    let recs = Arc::new(Mutex::new(Vec::<Pending>::new()));

    let (mut sw0, _info) = make_switch(&a.me, 600, 99, None, max_h);
    // Retain the finished Normal search tree for `record_candidates` even when the caller runs without
    // V3_REUSE=1 (production env.sh has V3_REUSE=1).  This does not change the search itself.
    if let Some(cc) = sw0.normal.as_any_mut().and_then(|x| x.downcast_mut::<CcStyleBot>()) { cc.reuse = true; }
    let forced_start_offset = setup.forced_n.filter(|_| !setup.force_wait);
    sw0.chooser = Some(Box::new(ActorChooser::new(setup.ban_until, forced_start_offset, log.clone())));

    let mut prng = Rng::new(setup.seed ^ 0x3A17_0001);
    let phase_n = if a.normal_stride > 0 { prng.below(a.normal_stride) } else { 0 };
    let phase_s = if a.stack_stride > 0 { prng.below(a.stack_stride) } else { 0 };
    let phase_r = if a.ren_stride > 0 { prng.below(a.ren_stride) } else { 0 };
    let actor = ActorBot {
        sw: sw0,
        k_cands: a.cands,
        wait_cands: a.wait_cands,
        out: recs.clone(),
        game_id: g as u32,
        phase_n, phase_s, phase_r,
        normal_stride: a.normal_stride,
        stack_stride: a.stack_stride,
        ren_stride: a.ren_stride,
        ban_until: setup.ban_until,
        wait_offset: setup.forced_n.filter(|_| setup.force_wait),
        wait_base: None,
        rng: Rng::new(setup.seed ^ 0x3A17_0002),
        forced_waiting: false,
        log: log.clone(),
    };

    let opp: Box<dyn Bot> = match setup.mix {
        Mix::SelfPlay => {
            let (mut o, _oi) = make_switch(&a.me, 600, 99, None, max_h);
            if let Some(cc) = o.normal.as_any_mut().and_then(|x| x.downcast_mut::<CcStyleBot>()) { cc.reuse = true; }
            o.chooser = Some(Box::new(ActorChooser::new(setup.ban_until, None, Arc::new(Mutex::new(ChooserLog::default())))));
            if a.opp_stride > 0 {
                let mut orng = Rng::new(setup.seed ^ 0x0B5E_0001);
                let phase = orng.below(a.opp_stride);
                Box::new(OppStateRecorder { sw: o, out: recs.clone(), game_id: g as u32, phase, stride: a.opp_stride })
            } else {
                Box::new(o)
            }
        }
        Mix::ProdOpp | Mix::Attack | Mix::OpenRen => bench::make_bot(&opp_spec_for(a, setup.mix)),
    };

    let mut bots: [Box<dyn Bot>; 2] = [Box::new(actor), opp];
    let cfg = MatchConfig { seed: setup.seed, start: bench::start_for(setup.seed), ..Default::default() };
    let mut st = match_start(&mut bots, &cfg);
    st.tl = Some(Vec::new());
    let r = match_run(&mut bots, &cfg, &mut st, None).expect("match ends");
    let tl = st.tl.as_ref().unwrap();
    let forced = log.lock().unwrap().forced;

    let mut pending = std::mem::take(&mut *recs.lock().unwrap());
    for p in pending.iter_mut() {
        let side = if p.rec.flags & FLAG_OPP_SIDE != 0 { 1 } else { 0 };
        let lab = azdata::labels_from_timeline_at(tl, side, p.rec.t_ms, r.time_ms, r.winner, Some(p.atk_before));
        p.rec.result = lab.result;
        p.rec.aux = lab.aux;
        p.rec.flags &= !(FLAG_CENSORED_20S | FLAG_CENSORED_30S | FLAG_OPENING_BAN | FLAG_BEFORE_FORCE | FLAG_LABEL_VALID);
        if lab.censored_20s { p.rec.flags |= FLAG_CENSORED_20S; }
        if lab.censored_30s { p.rec.flags |= FLAG_CENSORED_30S; }
        let in_ban = setup.ban_until > 0 && p.rec.t_ms < setup.ban_until;
        let before_force = forced.map_or(false, |(_, ft)| p.rec.t_ms < ft) && p.rec.flags & FLAG_FORCED == 0;
        if in_ban { p.rec.flags |= FLAG_OPENING_BAN; }
        if before_force { p.rec.flags |= FLAG_BEFORE_FORCE; }
        if !in_ban && !before_force { p.rec.flags |= FLAG_LABEL_VALID; }
    }
    let records = pending.into_iter().map(|p| p.rec).collect();
    GameOutcome { records, winner: r.winner, time_ms: r.time_ms, mix: setup.mix }
}

#[derive(Default)]
struct Summary {
    games: usize,
    wins: u64, losses: u64, draws: u64,
    total_game_ms: u64,
    wall_s: f64,
    records_total: u64, records_valid: u64, records_side0: u64, records_side1: u64,
    chosen_none: u64, side0_chosen_none: u64,
    censored_20s: u64,
    /// Normal, StartStack, Stack, Fire, Abort, Ren (side-0 chosen candidate modes)
    modes: [u64; 6],
    /// self, prod, attack, openren
    mix_counts: [u64; 4],
    shards_written: usize, shards_skipped: usize, skipped_games: usize,
    bytes_written: u64,
}

fn chosen_mode_index(rec: &Record) -> Option<usize> {
    if rec.n_cands == 0 || rec.chosen == CHOSEN_NONE { return None; }
    let ci = rec.chosen as usize;
    if ci >= rec.n_cands as usize { return None; }
    let base = ci * CAND;
    for m in 0..CAND_MODES {
        if rec.cands.get(base + m).copied().unwrap_or(0.0) > 0.5 { return Some(m); }
    }
    None
}

impl Summary {
    fn add_game(&mut self, o: &GameOutcome) {
        self.games += 1;
        match o.winner {
            Some(0) => self.wins += 1,
            Some(_) => self.losses += 1,
            None => self.draws += 1,
        }
        self.total_game_ms += o.time_ms as u64;
        self.mix_counts[mix_index(o.mix)] += 1;
        for rec in &o.records {
            self.records_total += 1;
            let side1 = rec.flags & FLAG_OPP_SIDE != 0;
            if side1 {
                self.records_side1 += 1;
            } else {
                self.records_side0 += 1;
                if rec.chosen == CHOSEN_NONE { self.side0_chosen_none += 1; }
            }
            if rec.flags & FLAG_LABEL_VALID != 0 { self.records_valid += 1; }
            if rec.flags & FLAG_CENSORED_20S != 0 { self.censored_20s += 1; }
            if rec.n_cands > 0 && rec.chosen == CHOSEN_NONE { self.chosen_none += 1; }
            if !side1 {
                if let Some(m) = chosen_mode_index(rec) {
                    match m {
                        0 => self.modes[0] += 1, // Normal
                        1 => self.modes[1] += 1, // StartStack
                        2 => self.modes[2] += 1, // Stack
                        3 => self.modes[3] += 1, // Fire
                        5 => self.modes[4] += 1, // Abort
                        4 => self.modes[5] += 1, // Ren
                        6 => self.modes[0] += 1, // Pc (not chosen by the rule transition mapping; count as Normal)
                        _ => {}
                    }
                }
            }
        }
    }

    fn print(&self) {
        let avg_game_s = if self.games > 0 { self.total_game_ms as f64 / 1000.0 / self.games as f64 } else { 0.0 };
        let games_per_min = if self.wall_s > 0.0 { self.games as f64 / self.wall_s * 60.0 } else { 0.0 };
        let valid_rate = if self.records_total > 0 { self.records_valid as f64 * 100.0 / self.records_total as f64 } else { 0.0 };
        let c20 = if self.records_total > 0 { self.censored_20s as f64 * 100.0 / self.records_total as f64 } else { 0.0 };
        println!("games {} W {} L {} D {} avg_game_s {:.2} wall_s {:.2} games_per_min {:.2} elapsed_s {:.2}",
                 self.games, self.wins, self.losses, self.draws, avg_game_s, self.wall_s, games_per_min, self.wall_s);
        println!("records {} valid {} side0 {} side1_state_only {} valid_rate {:.2}% censored_20s {:.2}%",
                 self.records_total, self.records_valid, self.records_side0, self.records_side1, valid_rate, c20);
        println!("CHOSEN_NONE {} side0_chosen_none {} chosen_none_candidate_records {}",
                 self.chosen_none, self.side0_chosen_none, self.chosen_none);
        println!("modes Normal {} StartStack {} Stack {} Fire {} Abort {} Ren {}",
                 self.modes[0], self.modes[1], self.modes[2], self.modes[3], self.modes[4], self.modes[5]);
        println!("mix self/prod/attack/openren {}/{}/{}/{} mix_counts self {} prod {} attack {} openren {}",
                 self.mix_counts[0], self.mix_counts[1], self.mix_counts[2], self.mix_counts[3],
                 self.mix_counts[0], self.mix_counts[1], self.mix_counts[2], self.mix_counts[3]);
        println!("shards_written {} shards_skipped {} skipped_games {} bytes_written {}",
                 self.shards_written, self.shards_skipped, self.skipped_games, self.bytes_written);
    }
}

fn run_games(a: &Args) -> Result<Summary, String> {
    std::fs::create_dir_all(&a.out_dir).map_err(|e| format!("create out_dir {:?}: {e}", a.out_dir))?;
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let n_shards = if a.games == 0 { 0 } else { (a.games + a.shard_games - 1) / a.shard_games };
    let t0 = Instant::now();
    let mut sum = Summary::default();
    for shard_id in 0..n_shards {
        let start = shard_id * a.shard_games;
        let end = (start + a.shard_games).min(a.games);
        let count = end - start;
        let path = a.out_dir.join(format!("shard_{:04}.azd", shard_id));
        if path.exists() && !a.overwrite {
            sum.shards_skipped += 1;
            sum.skipped_games += count;
            continue;
        }
        let results: Arc<Mutex<Vec<Option<GameOutcome>>>> =
            Arc::new(Mutex::new((0..count).map(|_| None).collect()));
        let next = Arc::new(std::sync::atomic::AtomicUsize::new(start));
        let n_threads = a.threads.min(count).max(1);
        let mut handles = Vec::new();
        for _ in 0..n_threads {
            let (aa, next, results) = (a.clone(), next.clone(), results.clone());
            handles.push(std::thread::spawn(move || loop {
                let g = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if g >= end { break; }
                let out = play_game(g, &aa, max_h);
                results.lock().unwrap()[g - start] = Some(out);
            }));
        }
        for h in handles {
            h.join().map_err(|_| "actor worker thread panicked".to_string())?;
        }
        let mut slots = results.lock().unwrap();
        for slot in slots.iter() {
            sum.add_game(slot.as_ref().ok_or_else(|| "missing game result".to_string())?);
        }
        let mut records = Vec::new();
        for slot in slots.iter_mut() {
            let out = slot.take().ok_or_else(|| "missing game result".to_string())?;
            records.extend(out.records);
        }
        drop(slots);
        let bytes = azdata::encode_file(&records);
        let tmp = a.out_dir.join(format!("shard_{:04}.azd.tmp", shard_id));
        std::fs::write(&tmp, &bytes).map_err(|e| format!("write {:?}: {e}", tmp))?;
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| format!("remove old {:?}: {e}", path))?;
        }
        std::fs::rename(&tmp, &path).map_err(|e| format!("rename {:?} -> {:?}: {e}", tmp, path))?;
        sum.shards_written += 1;
        sum.bytes_written += bytes.len() as u64;
    }
    sum.wall_s = t0.elapsed().as_secs_f64();
    Ok(sum)
}

fn main() {
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => { eprintln!("actor: {e}"); std::process::exit(2); }
    };
    if !a.allow_bare_env {
        let missing = missing_env_vars(&|k| v3core::cfg::var(k).ok());
        if !missing.is_empty() {
            eprintln!("actor: production env guard failed (missing/incorrect): {}", missing.join(", "));
            std::process::exit(2);
        }
    }
    match run_games(&a) {
        Ok(s) => s.print(),
        Err(e) => { eprintln!("actor: {e}"); std::process::exit(1); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use v3core::encode::{ENCODE_VERSION, WAIT_KINDS};
    use v3core::azdata::{FORMAT_VERSION, HEADER_BYTES, MAGIC};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn test_args(out_dir: PathBuf) -> Args {
        Args {
            games: 2, threads: 1, seed0: 42, out_dir,
            me: "own1".into(), opp_prod: DEFAULT_OPP_PROD.into(), opp_attack: DEFAULT_OPP_ATTACK.into(),
            shard_games: 100,
            normal_stride: 4, stack_stride: 2, ren_stride: 3, opp_stride: 4,
            cands: 8,
            ban_prob: 0.0, ban_min_ms: 0, ban_max_ms: 20_000,
            force_prob: 0.0, force_wait_prob: 0.0, force_min: 6, force_max: 60,
            wait_cands: false, allow_bare_env: true, overwrite: false,
        }
    }

    fn with_test_env<R>(f: impl FnOnce() -> R) -> R {
        let keys = ["V3_TIMECAP", "V3_RETRIG", "V3_PLAN", "V3_PRED", "V3_SURV", "V3_TRIG", "V3_STARTS",
                    "V3_VNET", "V3_FC_THETA", "V3_CX_FC", "V3_REUSE", "V3_MAXH", "V3_ABORT", "V3_STRICT",
                    "V3_MAXH_EDGE", "V3_OSIM_MAX"];
        let saved: Vec<(String, Option<String>)> = keys.iter().map(|k| (k.to_string(), v3core::cfg::var(k).ok())).collect();
        v3core::cfg::set("V3_FC_THETA", Some(include_str!("../../../runs/tune5/theta_snap_0850.json").trim()));
        v3core::cfg::set("V3_CX_FC", Some("0"));
        v3core::cfg::set("V3_REUSE", Some("1"));
        let r = f();
        for (k, v) in saved { v3core::cfg::set(&k, v.as_deref()); }
        r
    }

    #[test]
    fn game_setup_is_deterministic_and_matches_mix() {
        let cfg = SetupCfg { ban_prob: 0.30, ban_min_ms: 0, ban_max_ms: 20_000,
                             force_prob: 0.0, force_wait_prob: 0.0, force_min: 6, force_max: 60 };
        let a = setup_for(7, 100, &cfg);
        let b = setup_for(7, 100, &cfg);
        assert_eq!(a, b);
        assert_eq!(a.seed, 107);
        let mut counts = [0usize; 4];
        let mut banned = 0usize;
        for g in 0..1000 {
            let s = setup_for(g, 100, &cfg);
            assert_eq!(s.seed, 100 + g as u64);
            assert!(s.ban_until <= 20_000);
            if s.ban_until > 0 { banned += 1; }
            assert!(s.forced_n.is_none() && !s.force_wait, "force probabilities 0 -> no forced decision");
            counts[mix_index(s.mix)] += 1;
        }
        // 40 / 20 / 25 / 15 % (deterministic RNG, generous statistical bounds)
        let expected = [400.0, 200.0, 250.0, 150.0];
        for i in 0..4 {
            let diff = (counts[i] as f64 - expected[i]).abs();
            assert!(diff <= 80.0, "mix {i}: got {} expected ~{}", counts[i], expected[i]);
            assert!(counts[i] > 0);
        }
        // ban_prob = 0.30 -> about 30 % of the games have an opening-ban window
        let frac = banned as f64 / 1000.0;
        assert!((frac - 0.30).abs() <= 0.08, "ban_prob fraction {frac}");
        // forcing enabled: deterministic, forced offset in [min, max], wait/start both possible
        let cfgf = SetupCfg { ban_prob: 0.30, ban_min_ms: 0, ban_max_ms: 20_000,
                              force_prob: 0.5, force_wait_prob: 0.5, force_min: 4, force_max: 30 };
        let x = setup_for(11, 500, &cfgf);
        assert_eq!(x, setup_for(11, 500, &cfgf));
        let mut saw_start = false; let mut saw_wait = false;
        for g in 0..400 {
            let s = setup_for(g, 500, &cfgf);
            if let Some(n) = s.forced_n {
                assert!((4..=30).contains(&n));
                if s.force_wait { saw_wait = true; } else { saw_start = true; }
            }
        }
        assert!(saw_start && saw_wait, "forcing probabilities should produce both kinds");
        // ZERO PC opponents: the four mix arms are Switch / pool:prod / pool:atk / pool:openren; never pc
        let args = test_args(std::env::temp_dir().join("v3_actor_unused_mix"));
        for mix in [Mix::SelfPlay, Mix::ProdOpp, Mix::Attack, Mix::OpenRen] {
            let spec = opp_spec_for(&args, mix);
            assert_ne!(spec, "pool:pc");
            assert_ne!(spec, "pc");
            assert!(!spec.starts_with("pool:pc"));
            if mix != Mix::SelfPlay {
                assert!(spec == "pool:prod" || spec == "pool:atk" || spec == "pool:openren", "{spec}");
            }
        }
        let goods = ["pool:prod", "pool:atk", "pool:openren"];
        assert!(goods.iter().all(|s| !s.contains("pc")));
    }

    #[test]
    fn env_guard_rejects_missing_vars() {
        let full: [(&str, &str); 5] = [
            ("V3_PLAN", "1"), ("V3_RETRIG", "1"), ("V3_PRED", "models/oracle_pred_r1.txt"),
            ("V3_SURV", "2"), ("V3_TIMECAP", "600000"),
        ];
        let lookup = |k: &str, skip: Option<&str>, val: Option<&str>| -> Option<String> {
            if Some(k) == skip { return None; }
            if let Some(v) = val { if k == v { return None; } }
            full.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert!(missing_env_vars(&|k| lookup(k, None, None)).is_empty());
        for var in ["V3_PLAN", "V3_RETRIG", "V3_PRED", "V3_SURV", "V3_TIMECAP"] {
            let missing = missing_env_vars(&|k| lookup(k, Some(var), None));
            assert_eq!(missing.len(), 1, "{var}: {missing:?}");
            assert!(missing[0].contains(var), "{missing:?}");
        }
        // all missing at once -> all reported
        let all = missing_env_vars(&|_: &str| None);
        assert_eq!(all.len(), 5);
        for var in ["V3_PLAN", "V3_RETRIG", "V3_PRED", "V3_SURV", "V3_TIMECAP"] {
            assert!(all.iter().any(|m| m.contains(var)), "{all:?}");
        }
        // wrong values for the two checked-value variables
        assert!(missing_env_vars(&|k| lookup(k, None, Some("V3_PLAN")))
            .iter().any(|m| m.contains("V3_PLAN")));
        assert!(missing_env_vars(&|k| lookup(k, None, Some("V3_SURV")))
            .iter().any(|m| m.contains("V3_SURV")));
        // allow-bare-env bypass is a CLI flag; parse it and verify
        let av: Vec<String> = ["actor", "1", "1", "1", "out", "--allow-bare-env", "--shard-games", "5",
                               "--force-prob", "0.0", "--force-wait-prob", "0.0"]
            .iter().map(|s| s.to_string()).collect();
        let a = parse_args_from(&av).unwrap();
        assert!(a.allow_bare_env);
        assert_eq!(a.shard_games, 5);
        assert_eq!(a.force_prob, 0.0);
        assert_eq!(a.force_wait_prob, 0.0);
    }

    // ---- minimal azd v2 reader for the tests ----
    fn rd_u32(b: &[u8], off: &mut usize) -> u32 {
        let x = u32::from_le_bytes(b[*off..*off + 4].try_into().unwrap());
        *off += 4; x
    }
    fn rd_i32(b: &[u8], off: &mut usize) -> i32 {
        let x = i32::from_le_bytes(b[*off..*off + 4].try_into().unwrap());
        *off += 4; x
    }
    fn rd_f32s(b: &[u8], off: &mut usize, n: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(f32::from_le_bytes(b[*off..*off + 4].try_into().unwrap()));
            *off += 4;
        }
        v
    }
    struct AzdFile { format: u32, encode: u32, state_size: u32, cand_size: u32, n_aux: u32, records: Vec<Record> }
    fn read_azd(path: &std::path::Path) -> AzdFile {
        let b = std::fs::read(path).unwrap();
        assert!(b.len() >= HEADER_BYTES);
        assert_eq!(&b[0..4], MAGIC);
        let mut off = 4usize;
        let format = rd_u32(&b, &mut off);
        let encode = rd_u32(&b, &mut off);
        let state_size = rd_u32(&b, &mut off);
        let cand_size = rd_u32(&b, &mut off);
        let n_aux = rd_u32(&b, &mut off);
        let _reserved = rd_u32(&b, &mut off);
        assert_eq!(off, HEADER_BYTES);
        let mut records = Vec::new();
        while off < b.len() {
            let n_cands = rd_u32(&b, &mut off);
            let chosen = rd_u32(&b, &mut off);
            let flags = rd_u32(&b, &mut off);
            let t_ms = rd_u32(&b, &mut off);
            let decision = rd_u32(&b, &mut off);
            let game_id = rd_u32(&b, &mut off);
            let result = rd_i32(&b, &mut off);
            let aux_v = rd_f32s(&b, &mut off, n_aux as usize);
            let state = rd_f32s(&b, &mut off, state_size as usize);
            let cands = rd_f32s(&b, &mut off, n_cands as usize * cand_size as usize);
            let policy = rd_f32s(&b, &mut off, n_cands as usize);
            let cand_wdl = if flags & azdata::FLAG_HAS_CAND_WDL != 0 {
                rd_f32s(&b, &mut off, n_cands as usize * 3)
            } else { Vec::new() };
            let mut aux = [0.0f32; N_AUX];
            for i in 0..N_AUX.min(aux_v.len()) { aux[i] = aux_v[i]; }
            records.push(Record { n_cands, chosen, flags, t_ms, decision, game_id, result, aux, state, cands, policy, cand_wdl });
        }
        AzdFile { format, encode, state_size, cand_size, n_aux, records }
    }

    fn cand_mode(rec: &Record, i: usize) -> usize {
        let base = i * CAND;
        (0..CAND_MODES).find(|&m| rec.cands[base + m] > 0.5).unwrap_or(usize::MAX)
    }
    fn cand_plain_normal(rec: &Record, i: usize) -> bool {
        let base = i * CAND;
        let wait_off = CAND - 3 - WAIT_KINDS;
        cand_mode(rec, i) == CandMode::Normal as usize && rec.cands[base + wait_off] > 0.5
    }

    fn smoke_check(dir: &std::path::Path, games: usize) {
        let f = read_azd(&dir.join("shard_0000.azd"));
        assert_eq!(f.format, FORMAT_VERSION, "FORMAT_VERSION");
        assert_eq!(f.format, 2);
        assert_eq!(f.encode, ENCODE_VERSION, "ENCODE_VERSION");
        assert_eq!(f.encode, 5);
        assert_eq!(f.state_size, STATE as u32);
        assert_eq!(f.cand_size, CAND as u32);
        assert_eq!(f.n_aux, N_AUX as u32);
        assert!(!f.records.is_empty());
        let mut opp_side = 0usize;
        let mut side0 = 0usize;
        let mut plain_sum_checked = 0usize;
        let mut seen_modes = [0usize; CAND_MODES];
        for rec in &f.records {
            assert!(rec.state.len() == STATE);
            assert!((rec.game_id as usize) < games, "game_id {} out of range", rec.game_id);
            if rec.n_cands > 0 {
                assert_ne!(rec.chosen, CHOSEN_NONE, "CHOSEN_NONE among n_cands > 0 records");
                assert!((rec.chosen as usize) < rec.n_cands as usize);
                assert_eq!(rec.cands.len(), rec.n_cands as usize * CAND);
                assert_eq!(rec.policy.len(), rec.n_cands as usize);
                let plain = (0..rec.n_cands as usize).filter(|&i| cand_plain_normal(rec, i)).count();
                for i in 0..rec.n_cands as usize {
                    let m = cand_mode(rec, i);
                    assert!(m < CAND_MODES, "candidate mode one-hot missing");
                    seen_modes[m] += 1;
                    if !cand_plain_normal(rec, i) {
                        assert_eq!(rec.policy[i], azdata::POLICY_MASK, "masked candidate mode={m} must be POLICY_MASK");
                    } else if plain >= 2 {
                        assert!(rec.policy[i] >= 0.0 && rec.policy[i] <= 1.0 + 1e-5, "plain policy {}", rec.policy[i]);
                    }
                }
                if plain >= 2 {
                    let s: f32 = (0..rec.n_cands as usize).filter(|&i| cand_plain_normal(rec, i))
                        .map(|i| rec.policy[i]).sum();
                    assert!((s - 1.0).abs() < 1e-4, "plain Normal policy sum {s}");
                    plain_sum_checked += 1;
                } else {
                    assert!(rec.policy.iter().all(|&p| p == azdata::POLICY_MASK));
                }
            } else {
                assert_eq!(rec.chosen, CHOSEN_NONE);
                assert!(rec.cands.is_empty() && rec.policy.is_empty() && rec.cand_wdl.is_empty());
            }
            if rec.flags & FLAG_OPP_SIDE != 0 {
                opp_side += 1;
                assert_eq!(rec.n_cands, 0, "opp side records are state-only");
                assert_eq!(rec.chosen, CHOSEN_NONE);
            } else {
                side0 += 1;
                assert_ne!(rec.chosen, CHOSEN_NONE, "side 0 must never have CHOSEN_NONE");
            }
        }
        assert!(opp_side > 0, "state-only FLAG_OPP_SIDE records present");
        assert!(side0 > 0, "side 0 records present");
        assert!(plain_sum_checked > 0, "at least one record with >= 2 plain Normal candidates");
        // candidate list covers the mode candidates of the switch record_candidates
        assert!(seen_modes[CandMode::StartStack as usize] > 0, "StartStack candidates recorded");
        assert!(seen_modes[CandMode::Stack as usize] > 0, "Stack candidates recorded");
        assert!(seen_modes[CandMode::Fire as usize] > 0, "Fire candidates recorded");
        assert!(seen_modes[CandMode::Ren as usize] > 0, "Ren candidates recorded");
        let gids: BTreeSet<u32> = f.records.iter().map(|r| r.game_id).collect();
        let want: BTreeSet<u32> = (0..games as u32).collect();
        assert_eq!(gids, want, "game_id set matches the shard's games");
        // side-0 chosen mode transitions (all mode recording): forced Stack start -> StartStack, then Fire/Ren
        let mut chosen_modes = [0usize; CAND_MODES];
        for rec in f.records.iter().filter(|r| r.flags & FLAG_OPP_SIDE == 0) {
            if let Some(m) = chosen_mode_index(rec) { chosen_modes[m] += 1; }
        }
        assert!(chosen_modes[CandMode::Normal as usize] > 0);
        assert!(chosen_modes[CandMode::StartStack as usize] > 0, "forced StartStack turn recorded");
        assert!(chosen_modes[CandMode::Stack as usize] > 0);
        assert!(chosen_modes[CandMode::Fire as usize] > 0);
        assert!(chosen_modes[CandMode::Ren as usize] > 0);
    }

    #[test]
    fn smoke_2_games_records_all_modes_and_both_sides() {
        let _g = TEST_LOCK.lock().unwrap();
        with_test_env(|| {
            v3core::cfg::set("V3_TIMECAP", Some("15000"));
            v3core::cfg::set("V3_RETRIG", Some("1"));
            for k in ["V3_PLAN", "V3_PRED", "V3_SURV", "V3_TRIG", "V3_STARTS", "V3_VNET", "V3_ABORT", "V3_STRICT", "V3_MAXH"] {
                v3core::cfg::set(k, None);
            }
            let dir = std::env::temp_dir().join(format!("v3_actor_smoke_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let mut args = test_args(dir.clone());
            args.games = 2;
            args.threads = 1;
            args.seed0 = 4242;
            args.shard_games = 100;
            args.force_prob = 1.0;       // forced stack start (both games; game index 1 included)
            args.force_wait_prob = 0.0;
            args.force_min = 1;
            args.force_max = 1;
            args.ban_prob = 0.0;
            args.allow_bare_env = true;
            let sum = run_games(&args).expect("run games");
            assert_eq!(sum.games, 2);
            assert_eq!(sum.shards_written, 1);
            assert_eq!(sum.shards_skipped, 0);
            assert_eq!(sum.chosen_none, 0);
            assert_eq!(sum.side0_chosen_none, 0);
            assert!(sum.records_side1 > 0);
            assert!(dir.join("shard_0000.azd").exists());
            assert!(!dir.join("shard_0000.azd.tmp").exists());
            smoke_check(&dir, 2);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn shard_resume_skips_existing_and_is_deterministic() {
        let _g = TEST_LOCK.lock().unwrap();
        with_test_env(|| {
            v3core::cfg::set("V3_TIMECAP", Some("4000"));
            v3core::cfg::set("V3_RETRIG", Some("1"));
            for k in ["V3_PLAN", "V3_PRED", "V3_SURV", "V3_TRIG", "V3_STARTS", "V3_VNET", "V3_ABORT", "V3_STRICT", "V3_MAXH"] {
                v3core::cfg::set(k, None);
            }
            let base = std::env::temp_dir().join(format!("v3_actor_shard_{}", std::process::id()));
            let d1 = base.join("a");
            let d2 = base.join("b");
            let _ = std::fs::remove_dir_all(&base);
            let mut args = test_args(d1.clone());
            args.games = 4;
            args.threads = 2;
            args.seed0 = 777;
            args.shard_games = 2;
            let s1 = run_games(&args).expect("first shard run");
            assert_eq!(s1.shards_written, 2);
            assert_eq!(s1.shards_skipped, 0);
            let p0 = d1.join("shard_0000.azd");
            let p1 = d1.join("shard_0001.azd");
            let a0 = std::fs::read(&p0).unwrap();
            let a1 = std::fs::read(&p1).unwrap();
            assert!(a0.len() > HEADER_BYTES && a1.len() > HEADER_BYTES);
            // identical seeds / args in a fresh directory -> byte-identical shards
            let mut args2 = args.clone();
            args2.out_dir = d2.clone();
            let s2 = run_games(&args2).expect("second shard run");
            assert_eq!(s2.shards_written, 2);
            assert_eq!(std::fs::read(d2.join("shard_0000.azd")).unwrap(), a0);
            assert_eq!(std::fs::read(d2.join("shard_0001.azd")).unwrap(), a1);
            // resume: shard 0 is marked with a sentinel (must be skipped), shard 1 is removed (must be rewritten)
            std::fs::write(&p0, b"EXISTING-SHARD-SENTINEL").unwrap();
            std::fs::remove_file(&p1).unwrap();
            let s3 = run_games(&args).expect("resume run");
            assert_eq!(s3.shards_skipped, 1, "existing complete shard skipped");
            assert_eq!(s3.shards_written, 1, "missing shard written");
            assert_eq!(std::fs::read(&p0).unwrap(), b"EXISTING-SHARD-SENTINEL", "skipped shard untouched");
            assert_eq!(std::fs::read(&p1).unwrap(), a1, "rewritten missing shard is deterministic");
            // --overwrite rewrites the existing shard atomically to the same deterministic bytes
            let mut args_ow = args.clone();
            args_ow.overwrite = true;
            let s4 = run_games(&args_ow).expect("overwrite run");
            assert_eq!(s4.shards_written, 2);
            assert_eq!(s4.shards_skipped, 0);
            assert_eq!(std::fs::read(&p0).unwrap(), a0);
            assert_eq!(std::fs::read(&p1).unwrap(), a1);
            assert!(!d1.join("shard_0000.azd.tmp").exists());
            assert!(!d1.join("shard_0001.azd.tmp").exists());
            let _ = std::fs::remove_dir_all(&base);
        });
    }
}
