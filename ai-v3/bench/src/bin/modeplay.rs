//! Policy targets by rollouts for the mode decisions (AZ-PREP-TASKS P4-4, V1).
//! modeplay <me> <opp> <positions> <seed0> <threads> <K> <horizon_ms> <out.csv>
//! For each seed: play the production switch to a decision of ours (Normal = start/keep, Stack = stack on/fire/abort)
//! and fork every mode option K times from the same position. The same K chance seeds (unseen pieces and garbage
//! holes redrawn by MatchState::reseed) are used for every option; each future is capped at `horizon_ms` after the
//! decision. Value = mean W/D/L (win 1, draw 0, loss -1) + V3_MP_ATK_W * mean attack difference (sent lines
//! differential change after the decision; default weight 1).
//! Env: V3_MP_KIND=both|normal|stack (default both), V3_MP_CHANCE=<u64 base> (default 1),
//!      V3_MP_AGREE=1 (run each position twice with different chance bases and print the agreement),
//!      V3_MP_ATK_W=<f64> (default 1), V3_MP_MAXH? (V3_MAXH), V3_MP_STACK_AT=<decision, -1 = none> (default 0),
//!      V3_MP_NORMAL_T0/T1, V3_MP_STACK_T0/T1 (ms range of the sampled decision time),
//!      V3_MP_NORMAL_ONLY? no. Output is a long CSV (one row per position/pass/option), easy to convert.
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::switch::{make_switch, Mode, ModeAt, ModeChooser, Switch};
use v3core::game::{match_run, match_start, Bot, MatchConfig, MatchResult, MatchState, View};

type Pre = ([Box<dyn Bot>; 2], MatchState);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind { Normal, Stack }
impl Kind {
    fn name(self) -> &'static str { match self { Kind::Normal => "normal", Kind::Stack => "stack" } }
    fn tag(self) -> u64 { match self { Kind::Normal => 0x4e4f_524d, Kind::Stack => 0x5354_4143 } }
    fn at(self) -> ModeAt { match self { Kind::Normal => ModeAt::Start, Kind::Stack => ModeAt::StackStep } }
    fn options(self) -> &'static [Opt] {
        match self {
            Kind::Normal => &[Opt { name: "keep", mode: Mode::Normal }, Opt { name: "start", mode: Mode::Stack }],
            Kind::Stack => &[Opt { name: "stack", mode: Mode::Stack }, Opt { name: "fire", mode: Mode::Ren }, Opt { name: "abort", mode: Mode::Normal }],
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Opt { name: &'static str, mode: Mode }
fn mode_code(m: Mode) -> u8 { match m { Mode::Normal => 0, Mode::Stack => 1, Mode::Ren => 2, Mode::Done => 3 } }

#[derive(Clone, Copy, Debug)]
struct Position { seed: u64, side: usize, kind: Kind, dec: u32, t: u32 }

#[derive(Clone, Debug, Default)]
struct Stats { wins: u32, draws: u32, losses: u32, atk_sum: i64, hits: u32 }
impl Stats {
    fn add(&mut self, outcome: i32, atk: i64, hit: bool) {
        match outcome { 1 => self.wins += 1, -1 => self.losses += 1, _ => self.draws += 1 }
        self.atk_sum += atk;
        if hit { self.hits += 1; }
    }
    fn wdl(&self, k: u32) -> f64 { (self.wins as f64 - self.losses as f64) / k as f64 }
    fn attack_diff(&self, k: u32) -> f64 { self.atk_sum as f64 / k as f64 }
    fn score(&self, k: u32, atk_w: f64) -> f64 { self.wdl(k) + atk_w * self.attack_diff(k) }
}

fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Chance seed for future `f` of a position. Independent of the option (same seed for every option).
fn chance_seed(pass_base: u64, p: &Position, f: u32) -> u64 {
    let pos = p.seed ^ p.kind.tag() ^ (p.side as u64) << 8 ^ (p.dec as u64) << 20 ^ (p.t as u64) << 40;
    mix64(pass_base ^ mix64(pos ^ (f as u64 + 1).wrapping_mul(0xD1B5_4A32_D192_ED03)))
}
fn pass_base(base: u64, pass: u32) -> u64 { base.wrapping_add(pass as u64 * 0x9E37_79B9_7F4A_7C15) }

fn sw_of(b: &mut Box<dyn Bot>) -> &mut Switch {
    b.as_any_mut().and_then(|a| a.downcast_mut::<Switch>()).expect("switch")
}

struct ForceOne { at: ModeAt, n: u32, mode: Mode, hit: Arc<AtomicBool> }
impl ModeChooser for ForceOne {
    fn choose_mode(&mut self, _v: &View, at: ModeAt, n: u32, rule: Mode) -> Mode {
        if at == self.at && n == self.n { self.hit.store(true, Ordering::Relaxed); self.mode } else { rule }
    }
    fn box_clone(&self) -> Box<dyn ModeChooser> { Box::new(ForceOne { at: self.at, n: self.n, mode: self.mode, hit: self.hit.clone() }) }
}

fn new_bots(me: &str, opp: &str, side: usize, max_h: i32, at: Option<u32>) -> [Box<dyn Bot>; 2] {
    let (sw, _) = make_switch(me, 600, 99, at, max_h);
    let o = bench::make_bot(opp);
    if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] }
}

/// Play the sampling game to the first decision of ours of `kind` at time >= t0 (paused before it, not chosen).
fn try_sample(me: &str, opp: &str, seed: u64, side: usize, kind: Kind, t0: u32, max_h: i32, stack_at: Option<u32>) -> Option<(Pre, Position)> {
    let mut bots = new_bots(me, opp, side, max_h, if kind == Kind::Stack { stack_at } else { None });
    let cfg = MatchConfig { seed, ..Default::default() };
    let mut st = match_start(&mut bots, &cfg);
    let mut t = t0;
    for _ in 0..2000 {
        if match_run(&mut bots, &cfg, &mut st, Some(t)).is_some() { return None; }
        let ours_next = st.planned[side].is_none() && st.rise_at[side].is_none() && st.ps[side].ready_at >= t
            && st.planned[1 - side].map_or(true, |p| p.0 >= st.ps[side].ready_at);
        let (mode, n) = { let sw = sw_of(&mut bots[side]); (sw.mode, sw.n) };
        let want = match kind { Kind::Normal => mode == Mode::Normal, Kind::Stack => mode == Mode::Stack };
        if ours_next && want {
            let dec_t = st.ps[side].ready_at;
            let p = Position { seed, side, kind, dec: n, t: dec_t };
            return Some(((bots, st), p));
        }
        t = t.saturating_add(250);
    }
    None
}

/// Sample one position for this seed/side/kind; if the requested time is past the decision, fall back to t0 = 0.
fn sample_position(me: &str, opp: &str, seed: u64, side: usize, kind: Kind, t0: u32, max_h: i32, stack_at: Option<u32>) -> Option<(Pre, Position)> {
    try_sample(me, opp, seed, side, kind, t0, max_h, stack_at)
        .or_else(|| if t0 > 0 { try_sample(me, opp, seed, side, kind, 0, max_h, stack_at) } else { None })
}

fn base_sdiff(pre: &Pre, side: usize) -> i64 { pre.1.ps[side].sent as i64 - pre.1.ps[1 - side].sent as i64 }

fn run_future(pre: &Pre, p: &Position, opt: Opt, reseed: (u32, u64), cap_ms: u32) -> (MatchResult, bool) {
    let mut bots: [Box<dyn Bot>; 2] = [pre.0[0].box_clone(), pre.0[1].box_clone()];
    let hit = Arc::new(AtomicBool::new(false));
    {
        let sw = sw_of(&mut bots[p.side]);
        sw.chooser = Some(Box::new(ForceOne { at: p.kind.at(), n: p.dec, mode: opt.mode, hit: hit.clone() }));
    }
    let mut st = pre.1.clone();
    st.reseed = Some(reseed);
    let mut cfg = MatchConfig { seed: p.seed, ..Default::default() };
    cfg.time_cap_ms = cfg.time_cap_ms.min(cap_ms);
    let r = match_run(&mut bots, &cfg, &mut st, None).unwrap();
    (r, hit.load(Ordering::Relaxed))
}

fn eval_option(pre: &Pre, p: &Position, opt: Opt, k: u32, horizon_ms: u32, base_pass: u64) -> Stats {
    let base = base_sdiff(pre, p.side);
    let mut s = Stats::default();
    for f in 0..k {
        let rs = (p.t, chance_seed(base_pass, p, f));
        let (r, hit) = run_future(pre, p, opt, rs, p.t.saturating_add(horizon_ms));
        let outcome = match r.winner { Some(w) if w == p.side => 1, Some(_) => -1, None => 0 };
        let atk = (r.sent[p.side] as i64 - r.sent[1 - p.side] as i64) - base;
        s.add(outcome, atk, hit);
    }
    s
}

fn best_option(stats: &[Stats], k: u32, atk_w: f64) -> (usize, bool) {
    let scores: Vec<f64> = stats.iter().map(|s| s.score(k, atk_w)).collect();
    let mut best = 0usize;
    for i in 1..scores.len() {
        if scores[i] > scores[best] { best = i; }
    }
    let tie = scores.iter().enumerate().any(|(i, &x)| i != best && (x - scores[best]).abs() <= 1e-9 * scores[best].abs().max(1.0));
    (best, tie)
}

struct EvalCfg { k: u32, horizon: u32, atk_w: f64 }

struct PositionResult { rows: Vec<String>, best: Vec<usize>, ties: Vec<bool> }

fn eval_position(pre: &Pre, p: &Position, cfg: &EvalCfg, passes: u32, base: u64) -> PositionResult {
    let opts = p.kind.options();
    let mut rows = Vec::new();
    let mut bests = Vec::new();
    let mut ties = Vec::new();
    for pass in 0..passes {
        let pb = pass_base(base, pass);
        let stats: Vec<Stats> = opts.iter().map(|&o| eval_option(pre, p, o, cfg.k, cfg.horizon, pb)).collect();
        let (bi, tie) = best_option(&stats, cfg.k, cfg.atk_w);
        bests.push(bi);
        ties.push(tie);
        for (&o, s) in opts.iter().zip(stats.iter()) {
            rows.push(format!(
                "1,{pass},{pb},{},{},{},{},{},{},{},{},{},{},{},{},{},{:.6},{},{:.6},{:.6},{},{},{}\n",
                p.seed, p.side, p.kind.name(), p.dec, p.t, cfg.horizon, cfg.k, o.name, mode_code(o.mode),
                s.wins, s.draws, s.losses, s.wins as i32 - s.losses as i32, s.wdl(cfg.k),
                s.atk_sum, s.attack_diff(cfg.k), s.score(cfg.k, cfg.atk_w), s.hits, tie as u8, opts[bi].name
            ));
        }
    }
    PositionResult { rows, best: bests, ties }
}

fn env_u64(k: &str, d: u64) -> u64 {
    v3core::cfg::var(k).ok().and_then(|x| x.trim().parse().ok()).unwrap_or(d)
}
fn env_f64(k: &str, d: f64) -> f64 {
    v3core::cfg::var(k).ok().and_then(|x| x.trim().parse().ok()).unwrap_or(d)
}
fn env_range(k0: &str, k1: &str, d0: u32, d1: u32) -> (u32, u32) {
    let lo = v3core::cfg::var(k0).ok().and_then(|x| x.trim().parse().ok()).unwrap_or(d0);
    let hi = v3core::cfg::var(k1).ok().and_then(|x| x.trim().parse().ok()).unwrap_or(d1);
    (lo.min(hi), lo.max(hi))
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    assert!(a.len() >= 9, "usage: modeplay <me> <opp> <positions> <seed0> <threads> <K> <horizon_ms> <out.csv>");
    let (me, opp) = (a[1].clone(), a[2].clone());
    let positions: u64 = a[3].parse().unwrap();
    let seed0: u64 = a[4].parse().unwrap();
    let threads: usize = a[5].parse::<usize>().unwrap().max(1);
    let k: u32 = a[6].parse::<u32>().unwrap().max(1);
    let horizon: u32 = a[7].parse::<u32>().unwrap();
    let out_path = a[8].clone();
    let kind_sel = v3core::cfg::var("V3_MP_KIND").unwrap_or_else(|_| "both".into());
    let (only_normal, only_stack) = match kind_sel.as_str() {
        "normal" => (true, false), "stack" => (false, true), "both" => (false, false),
        x => panic!("V3_MP_KIND: expected normal|stack|both, got {x:?}"),
    };
    let base = env_u64("V3_MP_CHANCE", 1);
    let agree = v3core::cfg::var("V3_MP_AGREE").map_or(false, |x| x == "1");
    let passes = if agree { 2 } else { 1 };
    let atk_w = env_f64("V3_MP_ATK_W", 1.0);
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let stack_at: Option<u32> = v3core::cfg::var("V3_MP_STACK_AT").ok().and_then(|x| x.parse::<i64>().ok())
        .map_or(Some(0), |x| if x < 0 { None } else { Some(x as u32) });
    let (n0, n1) = env_range("V3_MP_NORMAL_T0", "V3_MP_NORMAL_T1", 5_000, 20_000);
    let (s0, s1) = env_range("V3_MP_STACK_T0", "V3_MP_STACK_T1", 1_000, 5_000);
    let out = Arc::new(Mutex::new(std::fs::File::create(&out_path).unwrap()));
    {
        let mut f = out.lock().unwrap();
        f.write_all(b"version,pass,chance,seed,side,kind,dec,time_ms,horizon_ms,rollouts,option,mode,wins,draws,losses,wdl_sum,wdl,atk_sum,attack_diff,score,hits,tied,best\n").unwrap();
    }
    let next = Arc::new(AtomicUsize::new(0));
    let eval = Arc::new(EvalCfg { k, horizon, atk_w });
    let agree_same = Arc::new(AtomicU64::new(0));
    let agree_total = Arc::new(AtomicU64::new(0));
    let kind_same = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
    let kind_total = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
    let tie_count = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, out, next, eval, agree_same, agree_total, kind_same, kind_total, tie_count) =
            (me.clone(), opp.clone(), out.clone(), next.clone(), eval.clone(), agree_same.clone(), agree_total.clone(), kind_same.clone(), kind_total.clone(), tie_count.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst) as u64;
            if i >= positions { break; }
            let kind = if only_normal { Kind::Normal } else if only_stack { Kind::Stack } else if i % 2 == 0 { Kind::Normal } else { Kind::Stack };
            let side = if only_normal || only_stack { (i % 2) as usize } else { ((i / 2) % 2) as usize };
            let h = mix64(seed0.wrapping_add(i) ^ kind.tag() ^ 0x6d6f_6465_706c_6179);
            let t0 = match kind {
                Kind::Normal => n0 + (h % (n1 as u64 - n0 as u64 + 1)) as u32,
                Kind::Stack => s0 + (h % (s1 as u64 - s0 as u64 + 1)) as u32,
            };
            let mut found = None;
            for attempt in 0..8u64 {
                let seed = seed0.wrapping_add(attempt.wrapping_mul(positions).wrapping_add(i));
                if let Some(x) = sample_position(&me, &opp, seed, side, kind, t0, max_h, stack_at) { found = Some(x); break; }
            }
            let Some((pre, p)) = found else {
                eprintln!("POSITION {i}: no {kind:?} decision found (seed0 {seed0})");
                continue;
            };
            let res = eval_position(&pre, &p, &eval, passes, base);
            {
                let mut f = out.lock().unwrap();
                for row in &res.rows { f.write_all(row.as_bytes()).unwrap(); }
            }
            if agree {
                let same = res.best[0] == res.best[1];
                let kk = if kind == Kind::Normal { 0 } else { 1 };
                agree_total.fetch_add(1, Ordering::Relaxed);
                if same { agree_same.fetch_add(1, Ordering::Relaxed); }
                kind_total[kk].fetch_add(1, Ordering::Relaxed);
                if same { kind_same[kk].fetch_add(1, Ordering::Relaxed); }
                if res.ties[0] { tie_count[0].fetch_add(1, Ordering::Relaxed); }
                if res.ties[1] { tie_count[1].fetch_add(1, Ordering::Relaxed); }
                eprintln!("POSITION {i} seed{} side{} {} dec{} t{} pass0 {} pass1 {} agree {}", p.seed, p.side, kind.name(), p.dec, p.t,
                    p.kind.options()[res.best[0]].name, p.kind.options()[res.best[1]].name, same);
            } else {
                eprintln!("POSITION {i} seed{} side{} {} dec{} t{} best {}", p.seed, p.side, kind.name(), p.dec, p.t, p.kind.options()[res.best[0]].name);
            }
        }));
    }
    for h in hs { h.join().unwrap(); }
    if agree {
        let tot = agree_total.load(Ordering::Relaxed);
        let same = agree_same.load(Ordering::Relaxed);
        println!("AGREEMENT positions={tot} same_best={same} ({:.1}%)", 100.0 * same as f64 / tot.max(1) as f64);
        for (k, name) in [(0usize, "normal"), (1usize, "stack")] {
            let t = kind_total[k].load(Ordering::Relaxed);
            let s = kind_same[k].load(Ordering::Relaxed);
            println!("AGREEMENT kind={name} positions={t} same_best={s} ({:.1}%)", 100.0 * s as f64 / t.max(1) as f64);
        }
        println!("AGREEMENT ties pass0={} pass1={} (of {} positions)",
            tie_count[0].load(Ordering::Relaxed), tie_count[1].load(Ordering::Relaxed), tot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_tables_and_chance_seeds() {
        let no = Kind::Normal.options();
        assert_eq!(no.iter().map(|o| o.name).collect::<Vec<_>>(), vec!["keep", "start"]);
        assert_eq!(no.iter().map(|o| mode_code(o.mode)).collect::<Vec<_>>(), vec![0, 1]);
        let so = Kind::Stack.options();
        assert_eq!(so.iter().map(|o| o.name).collect::<Vec<_>>(), vec!["stack", "fire", "abort"]);
        assert_eq!(so.iter().map(|o| mode_code(o.mode)).collect::<Vec<_>>(), vec![1, 2, 0]);
        let p = Position { seed: 11, side: 1, kind: Kind::Stack, dec: 7, t: 1234 };
        let q = Position { dec: 8, ..p };
        let a = chance_seed(1, &p, 0);
        assert_eq!(a, chance_seed(1, &p, 0));
        assert_ne!(a, chance_seed(1, &p, 1));
        assert_ne!(a, chance_seed(pass_base(1, 1), &p, 0));
        assert_ne!(a, chance_seed(1, &q, 0));
        assert_eq!(mix64(0), mix64(0));
    }

    #[test]
    fn best_option_ties_break_by_order() {
        let opts = Kind::Normal.options();
        let stats = vec![
            Stats { wins: 1, draws: 0, losses: 1, atk_sum: 0, hits: 2 },
            Stats { wins: 1, draws: 0, losses: 1, atk_sum: 0, hits: 2 },
        ];
        let (bi, tie) = best_option(&stats, 2, 1.0);
        assert_eq!(bi, 0);
        assert!(tie);
        let _ = opts;
    }

    #[test]
    fn fork_hits_target_and_is_deterministic() {
        let pcfg = EvalCfg { k: 2, horizon: 500, atk_w: 1.0 };
        for side in 0..2 {
            let (pre, p) = sample_position("own1", "own1", 7, side, Kind::Normal, 0, 20, Some(0)).unwrap();
            assert_eq!(p.kind, Kind::Normal);
            assert_eq!(p.side, side);
            let mut got = Vec::new();
            for &o in Kind::Normal.options() {
                let s = eval_option(&pre, &p, o, pcfg.k, pcfg.horizon, 1);
                assert_eq!(s.hits, pcfg.k, "option {} did not hit the target decision", o.name);
                assert_eq!(s.wins + s.draws + s.losses, pcfg.k);
                got.push((s.wins, s.draws, s.losses, s.atk_sum, s.hits));
            }
            let again: Vec<_> = Kind::Normal.options().iter().map(|&o| {
                let s = eval_option(&pre, &p, o, pcfg.k, pcfg.horizon, 1);
                (s.wins, s.draws, s.losses, s.atk_sum, s.hits)
            }).collect();
            assert_eq!(got, again);
        }
    }

    #[test]
    fn stack_decision_forks_reach_target() {
        let (pre, p) = sample_position("own1", "own1", 3, 0, Kind::Stack, 0, 20, Some(0)).unwrap();
        assert_eq!(p.kind, Kind::Stack);
        let stats: Vec<Stats> = Kind::Stack.options().iter().map(|&o| eval_option(&pre, &p, o, 1, 100, 1)).collect();
        assert!(stats.iter().all(|s| s.hits == 1));
        assert!(stats.iter().all(|s| s.wins + s.draws + s.losses == 1));
    }

    #[test]
    fn record_rows_have_all_columns() {
        let (pre, p) = sample_position("own1", "own1", 5, 0, Kind::Normal, 0, 20, Some(0)).unwrap();
        let cfg = EvalCfg { k: 1, horizon: 100, atk_w: 1.0 };
        let r = eval_position(&pre, &p, &cfg, 2, 1);
        assert_eq!(r.rows.len(), Kind::Normal.options().len() * 2);
        assert_eq!(r.best.len(), 2);
        for (ri, row) in r.rows.iter().enumerate() {
            let cols: Vec<&str> = row.trim_end().split(',').collect();
            assert_eq!(cols.len(), 23, "row {row}");
            assert_eq!(cols[0], "1");
            assert_eq!(cols[10], if ri % 2 == 0 { "keep" } else { "start" });
            assert_eq!(cols[22], Kind::Normal.options()[r.best[ri / 2]].name);
        }
    }
}
