//! P8: leaf-bootstrapped fork operator (`modeplay.rs` superseded).
//!
//! `modefork <games> <threads> <seed0> <out_dir> [options]`
//!
//! For every game the production switch plays the main game (paused at decision windows, never replayed from t=0).
//! Up to `--max-per-game` high-leverage decisions of our side (side = game % 2) are sampled:
//!   * `normal_start`: Mode::Normal, t >= 5000 ms, decisions spaced >= 12 apart: Normal (top move) vs StartStack
//!     (top move) and, when `pc::plan_now` finds one, the Pc first move;
//!   * `stack_step`: Mode::Stack, sp >= 2, stack pieces spaced >= 3 apart: Stack vs Fire vs Abort.
//! At every fork the cloned `MatchState` is immediately redrawn with the same synchronized CRN seed (all options share
//! the hidden piece stream and garbage holes) BEFORE the forced candidate move. Every candidate is rolled out K times
//! for `--horizon-ms` with both bots' search budgets capped at `--rollout-nodes`. A rollout that ends in a death gives
//! the exact WDL one-hot; a rollout still alive at `t + horizon_ms` is leaf-evaluated with `VNet::eval_state` on the
//! terminal `View` + `Switch::encode_tools` (`--vnet`; without it the leaf falls back to draw `(0, 1, 0)`).
//!
//! Targets: continuous soft WDL `cand_wdl[i] = mean_k y^(k)(s, a_i)` and Boltzmann policy
//! `softmax(S / tau)` with `S = pW - lambda * pL` over the forked candidates only; every other candidate is masked
//! with `-1.0` in both policy and cand_wdl. Records are written as `.azd` FORMAT_VERSION=2 shards of `--shard-games`
//! games with `FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL` (the main game's exact timeline labels are attached too).
//! `--agree` evaluates every sampled position in two independent chance passes and prints Pearson r, Spearman rho,
//! top-1 agreement (overall and margin >= 0.05), leaf-eval fraction and core-seconds/position per kind.
use bench::switch::{make_switch, Cand, Mode, ModeAt, ModeChooser, Switch};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use v3core::azdata::{
    self, Record, FLAG_CENSORED_20S, FLAG_CENSORED_30S, FLAG_HAS_CAND_WDL, FLAG_LABEL_VALID,
    FLAG_OPP_SIDE, N_AUX, POLICY_MASK,
};
use v3core::ccsearch::CcStyleBot;
use v3core::encode::{encode_cand, encode_state, CandInfo, CandMode, Tools, CAND, STATE};
use v3core::game::{
    match_run, match_start, Bag, Bot, MatchConfig, MatchResult, MatchState, Rng, View,
};
use v3core::movegen::Move;
use v3core::vnet::{wdl_probs, Scratch, VNet};

const DEFAULT_ME: &str = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20";
const DEFAULT_OPP: &str = "pool:switch";
/// Base of the chance-seed derivation (independent of the option and of the pass; `V3_MF_CHANCE` overrides).
const CHANCE_BASE: u64 = 0x4d46_4b31_0000_0001;

type Pre = ([Box<dyn Bot>; 2], MatchState);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    NormalStart,
    StackStep,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::NormalStart => "normal_start",
            Kind::StackStep => "stack_step",
        }
    }
    fn tag(self) -> u64 {
        match self {
            Kind::NormalStart => 0x4e4f_524d,
            Kind::StackStep => 0x5354_4143,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kinds {
    Both,
    Normal,
    Stack,
}
impl Kinds {
    fn parse(s: &str) -> Result<Kinds, String> {
        match s {
            "both" => Ok(Kinds::Both),
            "normal" => Ok(Kinds::Normal),
            "stack" => Ok(Kinds::Stack),
            _ => Err(format!("--kinds: expected both|normal|stack, got {s:?}")),
        }
    }
}

#[derive(Clone, Debug)]
struct Args {
    games: usize,
    threads: usize,
    seed0: u64,
    out_dir: PathBuf,
    me: String,
    opp: String,
    vnet: Option<PathBuf>,
    k: u32,
    horizon_ms: u32,
    rollout_nodes: usize,
    max_per_game: usize,
    kinds: Kinds,
    lambda: f32,
    tau: f32,
    agree: bool,
    shard_games: usize,
    allow_bare_env: bool,
}

fn parse_args() -> Result<Args, String> {
    let av: Vec<String> = std::env::args().collect();
    if av.len() < 5 {
        return Err("usage: modefork <games> <threads> <seed0> <out_dir> [options]".into());
    }
    let games: usize = av[1].parse().map_err(|_| format!("bad games {:?}", av[1]))?;
    let threads: usize = av[2].parse().map_err(|_| format!("bad threads {:?}", av[2]))?;
    let seed0: u64 = av[3].parse().map_err(|_| format!("bad seed0 {:?}", av[3]))?;
    let e = |k: &str, d: &str| {
        v3core::cfg::var(k)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| d.to_string())
    };
    let mut a = Args {
        games,
        threads,
        seed0,
        out_dir: PathBuf::from(&av[4]),
        me: e("ME", DEFAULT_ME),
        opp: DEFAULT_OPP.to_string(),
        vnet: None,
        k: 4,
        horizon_ms: 15_000,
        rollout_nodes: 6000,
        max_per_game: 4,
        kinds: Kinds::Both,
        lambda: 3.0,
        tau: 0.15,
        agree: false,
        shard_games: 50,
        allow_bare_env: false,
    };
    let num = |v: &str, key: &str| -> Result<u64, String> {
        v.parse::<u64>().map_err(|_| format!("{key}: bad number {v:?}"))
    };
    let mut i = 5usize;
    while i < av.len() {
        let key = av[i].as_str();
        match key {
            "--agree" => {
                a.agree = true;
                i += 1;
                continue;
            }
            "--allow-bare-env" => {
                a.allow_bare_env = true;
                i += 1;
                continue;
            }
            _ => {}
        }
        if i + 1 >= av.len() {
            return Err(format!("missing value for {key}"));
        }
        let v = &av[i + 1];
        match key {
            "--me" => a.me = v.clone(),
            "--opp" => a.opp = v.clone(),
            "--vnet" => a.vnet = Some(PathBuf::from(v)),
            "--k" => a.k = num(v, key)? as u32,
            "--horizon-ms" => a.horizon_ms = num(v, key)? as u32,
            "--rollout-nodes" => a.rollout_nodes = num(v, key)? as usize,
            "--max-per-game" => a.max_per_game = num(v, key)? as usize,
            "--kinds" => a.kinds = Kinds::parse(v)?,
            "--lambda" => a.lambda = v.parse().map_err(|_| format!("--lambda: bad value {v:?}"))?,
            "--tau" => a.tau = v.parse().map_err(|_| format!("--tau: bad value {v:?}"))?,
            "--shard-games" => a.shard_games = num(v, key)? as usize,
            _ => return Err(format!("unknown option {key}")),
        }
        i += 2;
    }
    if a.threads == 0 {
        return Err("threads must be >= 1".into());
    }
    if a.k == 0 {
        return Err("--k must be >= 1".into());
    }
    if a.rollout_nodes == 0 {
        return Err("--rollout-nodes must be >= 1".into());
    }
    if a.shard_games == 0 {
        return Err("--shard-games must be >= 1".into());
    }
    if !(a.tau > 0.0) {
        return Err("--tau must be > 0".into());
    }
    if !a.lambda.is_finite() {
        return Err("--lambda must be finite".into());
    }
    Ok(a)
}

/// Production environment guard. `runs/long1/env.sh` exports these simulator settings; without them a run would
/// silently collect data under different rules (bare environment), so refuse unless `--allow-bare-env`.
fn check_env(a: &Args) -> Result<(), String> {
    if a.allow_bare_env {
        return Ok(());
    }
    const NEED: [&str; 5] = ["V3_REUSE", "V3_PLAN", "V3_PRED", "V3_TIMECAP", "V3_MAXH"];
    let missing: Vec<&str> = NEED
        .iter()
        .copied()
        .filter(|k| v3core::cfg::var(k).map(|x| x.trim().is_empty()).unwrap_or(true))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "production environment not loaded (missing {}); run 'source runs/long1/env.sh' first or pass --allow-bare-env",
            missing.join(", ")
        ));
    }
    Ok(())
}

fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Chance seed for future `f` of a position (independent of the forked option).
fn chance_seed(pass_base: u64, game_seed: u64, dec: u32, f: u32) -> u64 {
    let pos = game_seed
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (dec as u64).wrapping_shl(32)
        ^ (f as u64).wrapping_mul(0xD1B5_4A32_D192_ED03)
        ^ 0x6d6f_6465_666f_726b;
    mix64(pass_base ^ mix64(pos))
}

fn pass_base(base: u64, pass: u32) -> u64 {
    base.wrapping_add(pass as u64 * 0x9E37_79B9_7F4A_7C15)
}

/// Immediate synchronized CRN redraw on a cloned `MatchState`: the exact bag redraw of `game.rs:343-349` with
/// `chance_seed` in place of the delayed `reseed`. `MatchState::reseed` is cleared so `match_run` does not redraw
/// again.
fn redraw_now(st: &mut MatchState, chance_seed: u64) {
    let lead = if st.ps[0].seen.len() >= st.ps[1].seen.len() { 0 } else { 1 };
    st.ps[lead]
        .bag
        .redraw(chance_seed ^ 0x51AF_F1E0, chance_seed ^ 0x9E37_79B9);
    let (pl, pf) = (st.ps[lead].seen.len(), st.ps[1 - lead].seen.len());
    let pre: Vec<v3core::piece::Piece> = st.ps[lead].seen[pf..pl].iter().rev().copied().collect();
    let b = Bag::follower_of(&st.ps[lead].bag, pre);
    st.ps[1 - lead].bag = b;
    st.rng = Rng::new(chance_seed ^ 0x5EED_6A5B);
    st.reseed = None;
}

fn clone_bots(bots: &[Box<dyn Bot>; 2]) -> [Box<dyn Bot>; 2] {
    [bots[0].box_clone(), bots[1].box_clone()]
}

fn sw_of(b: &mut Box<dyn Bot>) -> &mut Switch {
    b.as_any_mut()
        .and_then(|a| a.downcast_mut::<Switch>())
        .expect("switch")
}

/// Cap the rollout search node budgets (Switch normal/stack/renner, CcStyleBot, PcBot's inner bot).
fn cap_bot_nodes(bot: &mut Box<dyn Bot>, cap: usize) {
    if let Some(sw) = bot.as_any_mut().and_then(|a| a.downcast_mut::<Switch>()) {
        if let Some(cc) = sw
            .normal
            .as_any_mut()
            .and_then(|a| a.downcast_mut::<CcStyleBot>())
        {
            cc.nodes = cc.nodes.min(cap);
        }
        sw.stack.nodes = sw.stack.nodes.min(cap);
        sw.renner.nodes = sw.renner.nodes.min(cap);
        return;
    }
    if let Some(cc) = bot
        .as_any_mut()
        .and_then(|a| a.downcast_mut::<CcStyleBot>())
    {
        cc.nodes = cc.nodes.min(cap);
        return;
    }
    if let Some(pc) = bot
        .as_any_mut()
        .and_then(|a| a.downcast_mut::<bench::pool::PcBot>())
    {
        cap_bot_nodes(&mut pc.inner, cap);
    }
}

#[derive(Default)]
struct ForceHit {
    calls: AtomicU64,
    exact: AtomicU64,
    fallback: AtomicU64,
    miss: AtomicU64,
}

/// One-shot candidate override: picks the sampled representative `(move, mode)` at exact decision `dec`, and keeps
/// production rules everywhere else (`choose_candidate` returns `None` for n != dec). `V3_VNET` is never installed on
/// the forked switch, so no net chooser overrides the rules during the rollout.
struct ForceCand {
    dec: u32,
    mv: Move,
    mode: CandMode,
    cand_idx: usize,
    hit: Arc<ForceHit>,
}
impl ModeChooser for ForceCand {
    fn choose_mode(&mut self, _v: &View, _at: ModeAt, _n: u32, rule: Mode) -> Mode {
        rule
    }
    fn wants_candidates(&self) -> bool {
        false
    }
    fn wants_candidates_at(&self, n: u32) -> bool {
        n == self.dec
    }
    fn force_candidate(&self, n: u32) -> Option<(Move, CandMode)> {
        if n == self.dec {
            self.hit.calls.fetch_add(1, Ordering::Relaxed);
            self.hit.exact.fetch_add(1, Ordering::Relaxed);
            Some((self.mv, self.mode))
        } else {
            None
        }
    }
    fn choose_candidate(
        &mut self,
        _v: &View,
        _tools: &Tools,
        n: u32,
        cands: &[Cand],
        _rule: usize,
    ) -> Option<usize> {
        if n != self.dec {
            return None;
        }
        self.hit.calls.fetch_add(1, Ordering::Relaxed);
        let plain = |c: &&Cand| c.1.plan.is_none();
        let exact = cands
            .iter()
            .position(|c| plain(&c) && c.0 == self.mv && c.1.mode == self.mode);
        if let Some(i) = exact {
            self.hit.exact.fetch_add(1, Ordering::Relaxed);
            return Some(i);
        }
        // The rollout's search budgets may be capped below the sampling budget, so the same candidate list is not
        // guaranteed: match the target move/mode first, then the recorded index, then any candidate of the mode.
        let same_move = cands.iter().position(|c| plain(&c) && c.0 == self.mv);
        let by_idx = if self.cand_idx < cands.len()
            && cands[self.cand_idx].1.mode == self.mode
            && cands[self.cand_idx].1.plan.is_none()
        {
            Some(self.cand_idx)
        } else {
            None
        };
        let same_mode = cands
            .iter()
            .position(|c| plain(&c) && c.1.mode == self.mode);
        let pick = same_move.or(by_idx).or(same_mode);
        match pick {
            Some(i) => {
                self.hit.fallback.fetch_add(1, Ordering::Relaxed);
                Some(i)
            }
            None => {
                self.hit.miss.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }
    fn box_clone(&self) -> Box<dyn ModeChooser> {
        Box::new(ForceCand {
            dec: self.dec,
            mv: self.mv,
            mode: self.mode,
            cand_idx: self.cand_idx,
            hit: self.hit.clone(),
        })
    }
}

#[derive(Clone, Debug)]
struct ForkOpt {
    name: &'static str,
    ci: usize,
    mv: Move,
    mode: CandMode,
}

struct SampleBase {
    game: usize,
    seed: u64,
    side: usize,
    kind: Kind,
    dec: u32,
    t: u32,
    cands: Vec<(Move, CandInfo)>,
    opts: Vec<ForkOpt>,
    state: Vec<f32>,
    base_attack: (u32, u32),
    has_pc: bool,
}

fn first_mode(cands: &[(Move, CandInfo)], m: CandMode) -> Option<usize> {
    cands
        .iter()
        .position(|c| c.1.mode == m && c.1.plan.is_none())
}

/// Build the exact candidate list (`sw.candidates(&v)`), tools and state at the paused pre state, and pick the
/// representative candidate index of every forked option.
fn build_sample(pre: &Pre, game: usize, seed: u64, side: usize, kind: Kind, t_dec: u32, dec: u32) -> Option<SampleBase> {
    let v = View {
        me: &pre.1.ps[side],
        opp: &pre.1.ps[1 - side],
        now: t_dec,
    };
    let mut probe = clone_bots(&pre.0);
    let sw = sw_of(&mut probe[side]);
    let cands = sw.candidates(&v);
    let mut opts: Vec<ForkOpt> = Vec::new();
    match kind {
        Kind::NormalStart => {
            let normal = first_mode(&cands, CandMode::Normal)?;
            let start = first_mode(&cands, CandMode::StartStack)?;
            opts.push(ForkOpt { name: "normal", ci: normal, mv: cands[normal].0, mode: CandMode::Normal });
            opts.push(ForkOpt { name: "start_stack", ci: start, mv: cands[start].0, mode: CandMode::StartStack });
            if let Some(pc) = first_mode(&cands, CandMode::Pc) {
                opts.push(ForkOpt { name: "pc", ci: pc, mv: cands[pc].0, mode: CandMode::Pc });
            }
        }
        Kind::StackStep => {
            let stack = first_mode(&cands, CandMode::Stack)?;
            let fire = first_mode(&cands, CandMode::Fire)?;
            let abort = first_mode(&cands, CandMode::Abort)?;
            opts.push(ForkOpt { name: "stack", ci: stack, mv: cands[stack].0, mode: CandMode::Stack });
            opts.push(ForkOpt { name: "fire", ci: fire, mv: cands[fire].0, mode: CandMode::Fire });
            opts.push(ForkOpt { name: "abort", ci: abort, mv: cands[abort].0, mode: CandMode::Abort });
        }
    }
    let tools = sw.encode_tools(&v, Default::default());
    let mut state = Vec::with_capacity(STATE);
    encode_state(v.me, v.opp, v.now, &tools, &mut state);
    debug_assert_eq!(state.len(), STATE);
    let has_pc = opts.iter().any(|o| o.mode == CandMode::Pc);
    let base_attack = (pre.1.ps[side].attack_total, pre.1.ps[1 - side].attack_total);
    Some(SampleBase {
        game,
        seed,
        side,
        kind,
        dec,
        t: t_dec,
        cands,
        opts,
        state,
        base_attack,
        has_pc,
    })
}

/// S = pW - lambda * pL for each forked candidate, in `forked` order.
fn advantage_scores(forked: &[(usize, [f32; 3])], lambda: f32) -> Vec<f32> {
    forked
        .iter()
        .map(|(_, y)| y[0] - lambda * y[2])
        .collect()
}

/// Soft WDL targets and Boltzmann policy over the forked candidates only. Every non-forked candidate gets
/// `cand_wdl = [-1, -1, -1]` and `POLICY_MASK` (-1.0).
fn target_arrays(
    n_cands: usize,
    forked: &[(usize, [f32; 3])],
    lambda: f32,
    tau: f32,
) -> (Vec<f32>, Vec<f32>) {
    let mut policy = vec![POLICY_MASK; n_cands];
    let mut cand_wdl = vec![-1.0f32; n_cands * 3];
    for &(ci, y) in forked {
        if ci >= n_cands {
            continue;
        }
        cand_wdl[3 * ci] = y[0];
        cand_wdl[3 * ci + 1] = y[1];
        cand_wdl[3 * ci + 2] = y[2];
    }
    if forked.is_empty() {
        return (policy, cand_wdl);
    }
    let scores = advantage_scores(forked, lambda);
    let scaled: Vec<f64> = scores.iter().map(|&s| s as f64 / tau as f64).collect();
    let m = scaled.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let mut e: Vec<f64> = scaled.iter().map(|&x| (x - m).exp()).collect();
    let z: f64 = e.iter().sum();
    if z > 0.0 {
        for x in e.iter_mut() {
            *x /= z;
        }
    } else {
        let n = e.len() as f64;
        for x in e.iter_mut() {
            *x = 1.0 / n;
        }
    }
    for (k, &(ci, _)) in forked.iter().enumerate() {
        if ci < n_cands {
            policy[ci] = e[k] as f32;
        }
    }
    (policy, cand_wdl)
}

/// Evaluates one rollout branch. Returns (WDL y, reached horizon alive = leaf).
fn rollout_one(
    pre: &Pre,
    sb: &SampleBase,
    opt: &ForkOpt,
    chance: u64,
    base_cfg: &MatchConfig,
    a: &Args,
    net: &Option<Arc<VNet>>,
    scratch: &mut Scratch,
    stats: &SharedStats,
) -> ([f32; 3], bool) {
    let mut bots = clone_bots(&pre.0);
    let mut st = pre.1.clone();
    st.tl = None;
    redraw_now(&mut st, chance);
    cap_bot_nodes(&mut bots[0], a.rollout_nodes);
    cap_bot_nodes(&mut bots[1], a.rollout_nodes);
    let hit = Arc::new(ForceHit::default());
    {
        let sw = sw_of(&mut bots[sb.side]);
        sw.chooser = Some(Box::new(ForceCand {
            dec: sb.dec,
            mv: opt.mv,
            mode: opt.mode,
            cand_idx: opt.ci,
            hit: hit.clone(),
        }));
        if sb.kind == Kind::NormalStart && opt.mode == CandMode::Normal && !sw.skip_at.contains(&sb.dec) {
            sw.skip_at.push(sb.dec);
        }
    }
    let rcfg = MatchConfig {
        preview: base_cfg.preview,
        time_cap_ms: base_cfg.time_cap_ms.min(sb.t.saturating_add(a.horizon_ms)),
        seed: base_cfg.seed,
        start: base_cfg.start,
        reseed: None,
    };
    let r = match_run(&mut bots, &rcfg, &mut st, None).expect("rollout match ends");
    let calls = hit.calls.load(Ordering::Relaxed);
    let exact = hit.exact.load(Ordering::Relaxed);
    let fallback = hit.fallback.load(Ordering::Relaxed);
    let miss = hit.miss.load(Ordering::Relaxed);
    if calls == 0 {
        stats.forced_miss.fetch_add(1, Ordering::Relaxed);
    } else {
        stats.forced_exact.fetch_add(exact, Ordering::Relaxed);
        stats.forced_fallback.fetch_add(fallback, Ordering::Relaxed);
        stats.forced_miss.fetch_add(miss, Ordering::Relaxed);
    }
    if r.winner == Some(sb.side) {
        return ([1.0, 0.0, 0.0], false);
    }
    if r.winner == Some(1 - sb.side) {
        return ([0.0, 0.0, 1.0], false);
    }
    // Neither player died before t + horizon_ms: leaf evaluation V(s_T) on the terminal View.
    let leaf_now = r.time_ms;
    let leaf_view = View {
        me: &st.ps[sb.side],
        opp: &st.ps[1 - sb.side],
        now: leaf_now,
    };
    if let Some(net) = net {
        let leaf_tools = sw_of(&mut bots[sb.side]).encode_tools(&leaf_view, Default::default());
        let mut leaf_state = Vec::with_capacity(STATE);
        encode_state(leaf_view.me, leaf_view.opp, leaf_now, &leaf_tools, &mut leaf_state);
        let so = net.eval_state(&leaf_state, scratch);
        (wdl_probs(&so.v_wdl), true)
    } else {
        ([0.0, 1.0, 0.0], true)
    }
}

#[derive(Clone, Debug)]
struct PosStat {
    game: usize,
    dec: u32,
    t: u32,
    side: usize,
    kind: Kind,
    has_pc: bool,
    leaf: u64,
    futures: u64,
    elapsed: f64,
    scores0: Vec<f32>,
    scores1: Vec<f32>,
}

struct GameEval {
    records: Vec<Record>,
    side: usize,
    t_ms: u32,
    base_attack: (u32, u32),
    stat: PosStat,
}

/// Evaluate every forked option of a position for the requested passes (pass 0 always builds the record; when
/// `--agree` is set pass 1 is computed for the reproducibility statistics only).
fn evaluate_sample(
    pre: &Pre,
    sb: &SampleBase,
    base_cfg: &MatchConfig,
    a: &Args,
    net: &Option<Arc<VNet>>,
    scratch: &mut Scratch,
    stats: &SharedStats,
) -> GameEval {
    let passes: u32 = if a.agree { 2 } else { 1 };
    let n_cands = sb.cands.len();
    let mut recs: Vec<Record> = Vec::new();
    let mut scores_by_pass: Vec<Vec<f32>> = Vec::new();
    let mut leaf_total = 0u64;
    let mut futures_total = 0u64;
    let t0 = std::time::Instant::now();
    for pass in 0..passes {
        let pb = pass_base(CHANCE_BASE, pass);
        let mut sum_y = vec![[0.0f64; 3]; n_cands];
        let k = a.k as u32;
        for f in 0..k {
            let cs = chance_seed(pb, sb.seed, sb.dec, f);
            for opt in &sb.opts {
                let (y, leaf) = rollout_one(pre, sb, opt, cs, base_cfg, a, net, scratch, stats);
                let s = &mut sum_y[opt.ci];
                s[0] += y[0] as f64;
                s[1] += y[1] as f64;
                s[2] += y[2] as f64;
                if leaf {
                    leaf_total += 1;
                }
                futures_total += 1;
            }
        }
        let forked: Vec<(usize, [f32; 3])> = sb
            .opts
            .iter()
            .map(|o| {
                let m = sum_y[o.ci];
                let inv = 1.0 / k as f64;
                (o.ci, [(m[0] * inv) as f32, (m[1] * inv) as f32, (m[2] * inv) as f32])
            })
            .collect();
        let scores = advantage_scores(&forked, a.lambda);
        scores_by_pass.push(scores.clone());
        if pass == 0 {
            let (policy, cand_wdl) = target_arrays(n_cands, &forked, a.lambda, a.tau);
            let mut cands_flat = Vec::with_capacity(n_cands * CAND);
            for (_, ci) in &sb.cands {
                encode_cand(ci, &mut cands_flat);
            }
            let mut chosen = sb.opts[0].ci as u32;
            let mut best = f32::NEG_INFINITY;
            for (j, o) in sb.opts.iter().enumerate() {
                if scores[j] > best {
                    best = scores[j];
                    chosen = o.ci as u32;
                }
            }
            let mut flags = FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL;
            if sb.side == 1 {
                flags |= FLAG_OPP_SIDE;
            }
            recs.push(Record {
                n_cands: n_cands as u32,
                chosen,
                flags,
                t_ms: sb.t,
                decision: sb.dec,
                game_id: sb.game as u32,
                result: 0,
                aux: [0.0; N_AUX],
                state: sb.state.clone(),
                cands: cands_flat,
                policy,
                cand_wdl,
            });
        }
    }
    let elapsed = t0.elapsed().as_secs_f64();
    let scores0 = scores_by_pass.get(0).cloned().unwrap_or_default();
    let scores1 = scores_by_pass.get(1).cloned().unwrap_or_default();
    GameEval {
        records: recs,
        side: sb.side,
        t_ms: sb.t,
        base_attack: sb.base_attack,
        stat: PosStat {
            game: sb.game,
            dec: sb.dec,
            t: sb.t,
            side: sb.side,
            kind: sb.kind,
            has_pc: sb.has_pc,
            leaf: leaf_total,
            futures: futures_total,
            elapsed,
            scores0,
            scores1,
        },
    }
}

#[derive(Default)]
struct SharedStats {
    positions: AtomicU64,
    records: AtomicU64,
    leaf: AtomicU64,
    futures: AtomicU64,
    forced_exact: AtomicU64,
    forced_fallback: AtomicU64,
    forced_miss: AtomicU64,
}

struct ShardSink {
    out_dir: PathBuf,
    shard_games: usize,
    total_games: usize,
    seed0: u64,
    pending: HashMap<usize, BTreeMap<usize, Vec<Record>>>,
    files: Vec<PathBuf>,
}
impl ShardSink {
    fn new(out_dir: &Path, shard_games: usize, total_games: usize, seed0: u64) -> ShardSink {
        ShardSink {
            out_dir: out_dir.to_path_buf(),
            shard_games: shard_games.max(1),
            total_games,
            seed0,
            pending: HashMap::new(),
            files: Vec::new(),
        }
    }
    fn add(&mut self, g: usize, recs: Vec<Record>) -> Result<(), String> {
        if self.total_games == 0 {
            return Ok(());
        }
        let shard = g / self.shard_games;
        self.pending
            .entry(shard)
            .or_default()
            .insert(g, recs);
        let first = shard * self.shard_games;
        let last = ((shard + 1) * self.shard_games).min(self.total_games);
        let need = last - first;
        let complete = self.pending.get(&shard).map_or(false, |m| m.len() >= need);
        if complete {
            let map = self.pending.remove(&shard).unwrap();
            let mut all: Vec<Record> = Vec::new();
            for (_g, v) in map {
                all.extend(v);
            }
            let path = self.out_dir.join(format!(
                "shard{:04}_s{:08x}_g{:06}-{:06}.azd",
                shard,
                self.seed0,
                first,
                last.saturating_sub(1)
            ));
            azdata::write_file(&path, &all)
                .map_err(|e| format!("write {}: {e}", path.display()))?;
            self.files.push(path);
        }
        Ok(())
    }
}

fn pending_players(st: &MatchState) -> Vec<(usize, u32)> {
    let mut out = Vec::new();
    for i in 0..2 {
        if st.ps[i].alive
            && st.planned[i].is_none()
            && st.rise_at[i].is_none()
            && st.wait[i].is_none()
        {
            out.push((i, st.ps[i].ready_at));
        }
    }
    out
}

fn opp_spec_for(opp: &str, seed: u64) -> String {
    if opp != "mix" {
        return opp.to_string();
    }
    let mut rng = Rng::new(seed ^ 0x4d46_4d49_5800_0001);
    match rng.below(100) {
        0..=39 => "pool:switch",
        40..=59 => "pool:prod",
        60..=84 => "pool:atk",
        _ => "pool:openren",
    }
    .to_string()
}

fn run_game(
    g: usize,
    a: &Args,
    net: &Option<Arc<VNet>>,
    stats: &Arc<SharedStats>,
    poslog: &Arc<Mutex<Vec<PosStat>>>,
    sink: &Arc<Mutex<ShardSink>>,
    scratch: &mut Scratch,
) -> Result<(), String> {
    let seed = a.seed0.wrapping_add(g as u64);
    let side = g % 2;
    let max_h: i32 = v3core::cfg::var("V3_MAXH")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(20);
    let (mut sw, _info) = make_switch(&a.me, 600, 99, None, max_h);
    // Production rules for the main game and for all rollouts (V3_VNET is only used for leaf evaluation).
    sw.chooser = None;
    let opp_spec = opp_spec_for(&a.opp, seed);
    let opp = bench::make_bot(&opp_spec);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 {
        [Box::new(sw), opp]
    } else {
        [opp, Box::new(sw)]
    };
    let cfg = MatchConfig {
        seed,
        start: bench::start_for(seed),
        ..Default::default()
    };
    let mut st = match_start(&mut bots, &cfg);
    st.tl = Some(Vec::new());

    let normal_limit = if a.kinds == Kinds::Stack {
        0
    } else if a.kinds == Kinds::Normal {
        a.max_per_game
    } else {
        (a.max_per_game + 1) / 2
    };
    let stack_limit = if a.kinds == Kinds::Normal {
        0
    } else if a.kinds == Kinds::Stack {
        a.max_per_game
    } else {
        a.max_per_game / 2
    };

    let mut normal_count = 0usize;
    let mut stack_count = 0usize;
    let mut total = 0usize;
    let mut last_normal: Option<u32> = None;
    let mut last_stack_sp: Option<u32> = None;
    let mut evals: Vec<GameEval> = Vec::new();
    let mut finished: Option<MatchResult> = None;

    if a.max_per_game == 0 || (normal_limit == 0 && stack_limit == 0) {
        finished = Some(match_run(&mut bots, &cfg, &mut st, None).expect("match ends"));
    } else {
        // Pause before the very first decision (time 0), then step decision by decision, reusing the same prefix.
        if let Some(r) = match_run(&mut bots, &cfg, &mut st, Some(0)) {
            finished = Some(r);
        }
        while finished.is_none() {
            let pend = pending_players(&st);
            if pend.is_empty() {
                finished = Some(match_run(&mut bots, &cfg, &mut st, None).expect("match ends"));
                break;
            }
            let t_min = pend.iter().map(|p| p.1).min().unwrap_or(0);
            let our_pending_t = if st.ps[side].alive
                && st.planned[side].is_none()
                && st.rise_at[side].is_none()
                && st.wait[side].is_none()
            {
                Some(st.ps[side].ready_at)
            } else {
                None
            };
            if let Some(t_dec) = our_pending_t {
                if t_dec == t_min && total < a.max_per_game {
                    let (mode, n_dec, sp) = {
                        let s = sw_of(&mut bots[side]);
                        (s.mode, s.n, s.sp)
                    };
                    let mut kind_opt: Option<Kind> = None;
                    if mode == Mode::Normal
                        && normal_count < normal_limit
                        && t_dec >= 5000
                        && last_normal.map_or(true, |d| n_dec >= d + 12)
                    {
                        kind_opt = Some(Kind::NormalStart);
                    } else if mode == Mode::Stack
                        && sp >= 2
                        && stack_count < stack_limit
                        && last_stack_sp.map_or(true, |s| sp >= s + 3)
                    {
                        kind_opt = Some(Kind::StackStep);
                    }
                    if let Some(kind) = kind_opt {
                        let mut pre: Pre = (clone_bots(&bots), st.clone());
                        pre.1.tl = None;
                        if let Some(sb) = build_sample(&pre, g, seed, side, kind, t_dec, n_dec) {
                            let ev = evaluate_sample(&pre, &sb, &cfg, a, net, scratch, stats);
                            match kind {
                                Kind::NormalStart => {
                                    normal_count += 1;
                                    last_normal = Some(n_dec);
                                }
                                Kind::StackStep => {
                                    stack_count += 1;
                                    last_stack_sp = Some(sp);
                                }
                            }
                            total += 1;
                            evals.push(ev);
                        }
                    }
                }
            }
            if total >= a.max_per_game || (normal_count >= normal_limit && stack_count >= stack_limit) {
                finished = Some(match_run(&mut bots, &cfg, &mut st, None).expect("match ends"));
                break;
            }
            match match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1))) {
                Some(r) => {
                    finished = Some(r);
                    break;
                }
                None => {}
            }
        }
    }
    let r = finished.expect("main game finished");
    let tl = st.tl.as_ref().cloned().unwrap_or_default();
    let mut records: Vec<Record> = Vec::new();
    for ev in evals.iter_mut() {
        let lab = azdata::labels_from_timeline_at(
            &tl,
            ev.side,
            ev.t_ms,
            r.time_ms,
            r.winner,
            Some(ev.base_attack),
        );
        for rec in ev.records.iter_mut() {
            rec.result = lab.result;
            rec.aux = lab.aux;
            rec.flags |= FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL;
            if ev.side == 1 {
                rec.flags |= FLAG_OPP_SIDE;
            }
            if lab.censored_20s {
                rec.flags |= FLAG_CENSORED_20S;
            }
            if lab.censored_30s {
                rec.flags |= FLAG_CENSORED_30S;
            }
            records.push(rec.clone());
        }
        stats.positions.fetch_add(1, Ordering::Relaxed);
        stats.leaf.fetch_add(ev.stat.leaf, Ordering::Relaxed);
        stats.futures.fetch_add(ev.stat.futures, Ordering::Relaxed);
    }
    stats.records.fetch_add(records.len() as u64, Ordering::Relaxed);
    {
        let mut log = poslog.lock().unwrap();
        for ev in &evals {
            log.push(ev.stat.clone());
        }
    }
    sink.lock().unwrap().add(g, records)?;
    Ok(())
}

#[derive(Clone, Debug, Default)]
struct RunStats {
    games: usize,
    positions: u64,
    records: u64,
    leaf: u64,
    futures: u64,
    leaf_rate: f64,
    wall_s: f64,
    core_s_per_pos: f64,
    forced_exact: u64,
    forced_fallback: u64,
    forced_miss: u64,
    shard_files: Vec<PathBuf>,
}

fn run(a: &Args) -> Result<RunStats, String> {
    check_env(a)?;
    // The modefork leaf net is passed through --vnet; V3_VNET must never override the switch rules in rollouts.
    // V3_VNET_WAIT=0 makes the candidate list match inference without wait candidates.
    v3core::cfg::set("V3_VNET", Some(""));
    v3core::cfg::set("V3_VNET_WAIT", Some("0"));
    let net: Option<Arc<VNet>> = match &a.vnet {
        Some(p) => Some(Arc::new(
            VNet::load(p.to_str().ok_or_else(|| format!("bad --vnet path {:?}", p))?)
                .map_err(|e| format!("load vnet {}: {e}", p.display()))?,
        )),
        None => None,
    };
    std::fs::create_dir_all(&a.out_dir)
        .map_err(|e| format!("create out_dir {}: {e}", a.out_dir.display()))?;
    let stats = Arc::new(SharedStats::default());
    let poslog = Arc::new(Mutex::new(Vec::<PosStat>::new()));
    let sink = Arc::new(Mutex::new(ShardSink::new(
        &a.out_dir,
        a.shard_games,
        a.games,
        a.seed0,
    )));
    let next = Arc::new(AtomicUsize::new(0));
    let wall0 = std::time::Instant::now();
    let mut hs = Vec::new();
    for _ in 0..a.threads {
        let (a, net, stats, poslog, sink, next) = (
            a.clone(),
            net.clone(),
            stats.clone(),
            poslog.clone(),
            sink.clone(),
            next.clone(),
        );
        hs.push(std::thread::spawn(move || -> Result<(), String> {
            let mut scratch = Scratch::default();
            loop {
                let g = next.fetch_add(1, Ordering::SeqCst);
                if g >= a.games {
                    break;
                }
                run_game(g, &a, &net, &stats, &poslog, &sink, &mut scratch)?;
            }
            Ok(())
        }));
    }
    let mut first_err: Option<String> = None;
    for h in hs {
        match h.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
            Err(_) => {
                if first_err.is_none() {
                    first_err = Some("modefork worker panicked".into());
                }
            }
        }
    }
    if let Some(e) = first_err {
        return Err(e);
    }
    let wall_s = wall0.elapsed().as_secs_f64();
    let positions = stats.positions.load(Ordering::Relaxed);
    let records = stats.records.load(Ordering::Relaxed);
    let leaf = stats.leaf.load(Ordering::Relaxed);
    let futures = stats.futures.load(Ordering::Relaxed);
    let forced_exact = stats.forced_exact.load(Ordering::Relaxed);
    let forced_fallback = stats.forced_fallback.load(Ordering::Relaxed);
    let forced_miss = stats.forced_miss.load(Ordering::Relaxed);
    let mut log = poslog.lock().unwrap().clone();
    log.sort_by_key(|p| (p.game, p.dec, p.t, p.side));
    let total_elapsed: f64 = log.iter().map(|p| p.elapsed).sum();
    let core_s_per_pos = if positions > 0 {
        total_elapsed / positions as f64
    } else {
        0.0
    };
    let files: Vec<PathBuf> = {
        let mut s = sink.lock().unwrap();
        s.files.sort();
        s.files.clone()
    };
    let leaf_rate = if futures > 0 {
        leaf as f64 / futures as f64
    } else {
        0.0
    };
    println!(
        "modefork games={} positions={} records={} leaf_eval={}/{} ({:.1}%) wall_s={:.3} core_s_per_pos={:.4} core_s_per_pos_pass={:.4} forced_exact={} forced_fallback={} forced_miss={}",
        a.games,
        positions,
        records,
        leaf,
        futures,
        100.0 * leaf_rate,
        wall_s,
        core_s_per_pos,
        if a.agree { core_s_per_pos / 2.0 } else { core_s_per_pos },
        forced_exact,
        forced_fallback,
        forced_miss,
    );
    if a.agree {
        print_agree(&log, a);
    }
    Ok(RunStats {
        games: a.games,
        positions,
        records,
        leaf,
        futures,
        leaf_rate,
        wall_s,
        core_s_per_pos,
        forced_exact,
        forced_fallback,
        forced_miss,
        shard_files: files,
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Reproducibility statistics (--agree)
// ---------------------------------------------------------------------------------------------------------------

fn pearson(x: &[f64], y: &[f64]) -> Option<f64> {
    let n = x.len().min(y.len());
    if n < 2 {
        return None;
    }
    let mx = x[..n].iter().sum::<f64>() / n as f64;
    let my = y[..n].iter().sum::<f64>() / n as f64;
    let mut sxy = 0.0;
    let mut sxx = 0.0;
    let mut syy = 0.0;
    for i in 0..n {
        let dx = x[i] - mx;
        let dy = y[i] - my;
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    let den = (sxx * syy).sqrt();
    if !(den > 0.0) || !den.is_finite() {
        return None;
    }
    Some((sxy / den).clamp(-1.0, 1.0))
}

/// Average ranks (1-based) with ties sharing the mean of their positions.
fn ranks(v: &[f64]) -> Vec<f64> {
    let n = v.len();
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by(|&i, &j| v[i].partial_cmp(&v[j]).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = vec![0.0f64; n];
    let mut i = 0usize;
    while i < n {
        let mut j = i + 1;
        while j < n && v[idx[j]] == v[idx[i]] {
            j += 1;
        }
        let avg = ((i + 1) as f64 + j as f64) / 2.0;
        for &k in &idx[i..j] {
            out[k] = avg;
        }
        i = j;
    }
    out
}

fn spearman(x: &[f64], y: &[f64]) -> Option<f64> {
    let n = x.len().min(y.len());
    if n < 2 {
        return None;
    }
    let rx = ranks(&x[..n]);
    let ry = ranks(&y[..n]);
    pearson(&rx, &ry)
}

fn argmax(v: &[f32]) -> usize {
    let mut b = 0usize;
    for i in 1..v.len() {
        if v[i] > v[b] {
            b = i;
        }
    }
    b
}

fn margin_max_second(v: &[f32]) -> f32 {
    if v.len() < 2 {
        return 0.0;
    }
    let mut first = f32::NEG_INFINITY;
    let mut second = f32::NEG_INFINITY;
    for &x in v {
        if x > first {
            second = first;
            first = x;
        } else if x > second {
            second = x;
        }
    }
    first - second
}

struct AgreeAcc {
    n: usize,
    leaf: u64,
    futures: u64,
    elapsed: f64,
    ds0: Vec<f64>,
    ds1: Vec<f64>,
    top1_same: usize,
    top1_margin_n: usize,
    top1_margin_same: usize,
}

struct KindRow<'a> {
    stat: &'a PosStat,
    scores0: Vec<f32>,
    scores1: Vec<f32>,
}

fn print_agree(log: &[PosStat], a: &Args) {
    // Option order: normal_start [Normal, StartStack, (Pc)], stack_step [Stack, Fire, Abort].
    let normal_rows: Vec<KindRow> = log
        .iter()
        .filter(|p| p.kind == Kind::NormalStart && p.scores0.len() >= 2 && p.scores1.len() >= 2)
        .map(|p| {
            let n = if p.has_pc { 3 } else { 2 };
            KindRow { stat: p, scores0: p.scores0[..n].to_vec(), scores1: p.scores1[..n].to_vec() }
        })
        .collect();
    let stack_rows: Vec<KindRow> = log
        .iter()
        .filter(|p| p.kind == Kind::StackStep && p.scores0.len() >= 3 && p.scores1.len() >= 3)
        .map(|p| KindRow { stat: p, scores0: p.scores0[..3].to_vec(), scores1: p.scores1[..3].to_vec() })
        .collect();
    let pc_rows: Vec<KindRow> = normal_rows.iter().filter(|r| r.stat.has_pc).map(|r| KindRow {
        stat: r.stat,
        scores0: r.scores0.clone(),
        scores1: r.scores1.clone(),
    }).collect();
    print_kind_agree("normal_start", &normal_rows, &[(0, 1)], a);
    print_kind_agree("stack_step", &stack_rows, &[(0, 1), (0, 2)], a);
    print_kind_agree("pc", &pc_rows, &[(0, 2)], a);
}

/// `pairs` are the (opt_0, opt_1) indices of the advantage pairs of the kind (pc uses Pc - Normal; stack_step is the
/// flattened `[S(fire) - S(stack), S(abort) - S(stack)]`). Top-1 is over all options in the row's score vector
/// (2-way for normal_start without Pc, 3-way for stack_step and pc rows).
fn print_kind_agree(kind: &str, rows: &[KindRow], pairs: &[(usize, usize)], a: &Args) {
    let mut acc = AgreeAcc {
        n: 0,
        leaf: 0,
        futures: 0,
        elapsed: 0.0,
        ds0: Vec::new(),
        ds1: Vec::new(),
        top1_same: 0,
        top1_margin_n: 0,
        top1_margin_same: 0,
    };
    for r in rows {
        acc.n += 1;
        acc.leaf += r.stat.leaf;
        acc.futures += r.stat.futures;
        acc.elapsed += r.stat.elapsed;
        for &(pair_a, pair_b) in pairs {
            let d0 = r.scores0[pair_b] as f64 - r.scores0[pair_a] as f64;
            let d1 = r.scores1[pair_b] as f64 - r.scores1[pair_a] as f64;
            acc.ds0.push(d0);
            acc.ds1.push(d1);
        }
        let t0 = argmax(&r.scores0);
        let t1 = argmax(&r.scores1);
        if t0 == t1 {
            acc.top1_same += 1;
        }
        if margin_max_second(&r.scores0) >= 0.05 {
            acc.top1_margin_n += 1;
            if t0 == t1 {
                acc.top1_margin_same += 1;
            }
        }
    }
    let pr = pearson(&acc.ds0, &acc.ds1);
    let sr = spearman(&acc.ds0, &acc.ds1);
    let fmt = |x: Option<f64>| match x {
        Some(v) if v.is_finite() => format!("{v:.4}"),
        _ => "nan".into(),
    };
    let leaf_pct = if acc.futures > 0 {
        100.0 * acc.leaf as f64 / acc.futures as f64
    } else {
        0.0
    };
    let core = if acc.n > 0 {
        acc.elapsed / acc.n as f64
    } else {
        0.0
    };
    let top1_pct = if acc.n > 0 {
        100.0 * acc.top1_same as f64 / acc.n as f64
    } else {
        0.0
    };
    let margin_pct = if acc.top1_margin_n > 0 {
        100.0 * acc.top1_margin_same as f64 / acc.top1_margin_n as f64
    } else {
        0.0
    };
    println!(
        "AGREE kind={kind} positions={} leaf_eval_pct={:.1} core_s_per_pos={:.4} core_s_per_pos_pass={:.4} pearson_r={} spearman_rho={} top1_agree_pct={:.1} top1_margin05_n={} top1_margin05_agree_pct={:.1} (lambda={} tau={})",
        acc.n,
        leaf_pct,
        core,
        if a.agree { core / 2.0 } else { core },
        fmt(pr),
        fmt(sr),
        top1_pct,
        acc.top1_margin_n,
        margin_pct,
        a.lambda,
        a.tau,
    );
}

fn main() {
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("modefork: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(&a) {
        eprintln!("modefork: {e}");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::movegen::gen_moves;
    use v3core::piece::Piece;

    struct DummyBot;
    impl Bot for DummyBot {
        fn name(&self) -> String {
            "dummy".into()
        }
        fn choose(&mut self, _v: &View) -> Option<Move> {
            None
        }
    }

    fn global_stream(st: &MatchState, k0: usize, n: usize) -> Vec<Piece> {
        let lead = if st.ps[0].seen.len() >= st.ps[1].seen.len() { 0 } else { 1 };
        let mut seq: Vec<Piece> = st.ps[lead].seen[k0.min(st.ps[lead].seen.len())..].to_vec();
        let mut bag = st.ps[lead].bag.clone();
        while seq.len() < n {
            seq.push(bag.next());
        }
        seq.truncate(n);
        seq
    }

    fn stream_of_player(st: &MatchState, p: usize, k0: usize, n: usize) -> Vec<Piece> {
        let mut seq: Vec<Piece> = if st.ps[p].seen.len() > k0 {
            st.ps[p].seen[k0..].to_vec()
        } else {
            Vec::new()
        };
        let mut bag = st.ps[p].bag.clone();
        while seq.len() < n {
            seq.push(bag.next());
        }
        seq.truncate(n);
        seq
    }

    #[test]
    fn redraw_now_synchronizes_both_players_and_is_deterministic() {
        let mut bots: [Box<dyn Bot>; 2] = [Box::new(DummyBot), Box::new(DummyBot)];
        let cfg = MatchConfig { seed: 0x1234_5678, ..Default::default() };
        let base = match_start(&mut bots, &cfg);
        let k0 = base.ps[0].seen.len();
        // Two cloned states, redrawn with the same chance seed, then different moves (a normal placement vs a hold
        // from the empty hold that draws an extra piece): their piece streams must stay identical.
        let mut a = base.clone();
        let mut b = base.clone();
        redraw_now(&mut a, 0xDEAD_BEEF);
        redraw_now(&mut b, 0xDEAD_BEEF);
        let mut ms = Vec::new();
        gen_moves(&a.ps[0].board, a.ps[0].current, a.ps[0].hold, a.ps[0].queue.first().copied(), true, &mut ms);
        let plain = ms.iter().copied().find(|m| !m.hold).expect("a plain move");
        let hold = ms.iter().copied().find(|m| m.hold).expect("a hold move");
        v3core::game::apply_move(&mut a.ps[0], &plain, 0);
        v3core::game::apply_move(&mut b.ps[0], &hold, 0);
        assert_ne!(a.ps[0].seen.len(), b.ps[0].seen.len(), "hold-from-empty must draw a different number of pieces");
        let sa = global_stream(&a, k0, 40);
        let sb = global_stream(&b, k0, 40);
        assert_eq!(sa, sb, "different moves must not desynchronize the redrawn piece stream");
        // Both players draw from the same sequence after redraw_now (follower catches up through pre).
        let sp0 = stream_of_player(&a, 0, k0, 40);
        let sp1 = stream_of_player(&a, 1, k0, 40);
        assert_eq!(sp0, sa);
        assert_eq!(sp1, sa);
        // A state with unequal seen lengths (empty-hold desync) is synchronized by redraw_now too.
        let mut c = base.clone();
        v3core::game::apply_move(&mut c.ps[0], &hold, 0);
        assert_ne!(c.ps[0].seen.len(), c.ps[1].seen.len());
        redraw_now(&mut c, 0xDEAD_BEEF);
        let sc = global_stream(&c, k0, 40);
        assert_eq!(stream_of_player(&c, 0, k0, 40), sc);
        assert_eq!(stream_of_player(&c, 1, k0, 40), sc, "follower must receive the leader's already drawn pieces first");
        // Determinism: same seed same stream; a different chance seed changes the future.
        let mut d = base.clone();
        redraw_now(&mut d, 0xDEAD_BEEF);
        assert_eq!(global_stream(&d, k0, 40), sa);
        let mut e = base.clone();
        redraw_now(&mut e, 0xDEAD_BEEF ^ 1);
        assert_ne!(global_stream(&e, k0, 40), sa);
    }

    #[test]
    fn boltzmann_policy_and_cand_wdl_masking() {
        let n = 5usize;
        let forked = vec![
            (1usize, [0.25, 0.5, 0.25]),
            (3usize, [0.0, 0.0, 1.0]),
            (4usize, [0.25, 0.5, 0.25]),
        ];
        let lambda = 3.0f32;
        let tau = 0.15f32;
        let (policy, wdl) = target_arrays(n, &forked, lambda, tau);
        assert_eq!(policy.len(), n);
        assert_eq!(wdl.len(), n * 3);
        for i in 0..n {
            let is_forked = forked.iter().any(|(ci, _)| *ci == i);
            if !is_forked {
                assert_eq!(policy[i], -1.0, "non-forked policy must be masked");
                assert_eq!(&wdl[3 * i..3 * i + 3], &[-1.0, -1.0, -1.0], "non-forked cand_wdl must be masked");
            } else {
                let (_, y) = forked.iter().find(|(ci, _)| *ci == i).unwrap();
                assert_eq!(&wdl[3 * i..3 * i + 3], &y[..]);
                let s: f32 = wdl[3 * i..3 * i + 3].iter().sum();
                assert!((s - 1.0).abs() < 1e-6, "forked cand_wdl must sum to 1: {s}");
            }
        }
        let psum: f32 = policy.iter().filter(|&&x| x >= 0.0).sum();
        assert!((psum - 1.0).abs() < 1e-6, "forked policy must sum to 1: {psum}");
        // Exact Boltzmann values S = pW - lambda * pL, softmax(S / tau).
        let scores = advantage_scores(&forked, lambda);
        let exps: Vec<f64> = scores.iter().map(|&s| ((s / tau) as f64).exp()).collect();
        let z: f64 = exps.iter().sum();
        for (j, &(ci, _)) in forked.iter().enumerate() {
            assert!((policy[ci] as f64 - exps[j] / z).abs() < 1e-6, "Boltzmann value mismatch at candidate {ci}");
        }
        assert!(policy.iter().all(|&x| x >= -1.0));
    }

    #[test]
    fn pearson_and_spearman_math() {
        let x = [1.0, 2.0, 3.0, 4.0, 5.0];
        let y = [2.0, 4.0, 6.0, 8.0, 10.0];
        assert!((pearson(&x, &y).unwrap() - 1.0).abs() < 1e-12);
        assert!((spearman(&x, &y).unwrap() - 1.0).abs() < 1e-12);
        let z = [5.0, 4.0, 3.0, 2.0, 1.0];
        assert!((pearson(&x, &z).unwrap() + 1.0).abs() < 1e-12);
        assert!((spearman(&x, &z).unwrap() + 1.0).abs() < 1e-12);
        // x vs [1,3,2,5,4]: Pearson = Spearman = 0.8 by hand (dot 8, sums of squares 10 and 10).
        let w = [1.0, 3.0, 2.0, 5.0, 4.0];
        assert!((pearson(&x, &w).unwrap() - 0.8).abs() < 1e-12);
        assert!((spearman(&x, &w).unwrap() - 0.8).abs() < 1e-12);
        // Monotone nonlinear: Pearson 36 / sqrt(1488), Spearman exactly 1.
        let u = [1.0, 2.0, 4.0, 8.0, 16.0];
        let r = pearson(&x, &u).unwrap();
        assert!((r - 36.0 / 1488.0f64.sqrt()).abs() < 1e-12, "pearson {r}");
        assert!((spearman(&x, &u).unwrap() - 1.0).abs() < 1e-12);
        // Ties: x ranks [1, 2.5, 2.5, 4], y ranks [1, 2, 3, 4] -> rho = 4.5 / sqrt(4.5 * 5).
        let tx = [1.0, 2.0, 2.0, 3.0];
        let ty = [1.0, 2.0, 3.0, 4.0];
        let want = 4.5 / (4.5f64 * 5.0).sqrt();
        assert!((spearman(&tx, &ty).unwrap() - want).abs() < 1e-12);
        assert_eq!(ranks(&tx), vec![1.0, 2.5, 2.5, 4.0]);
        // Degenerate cases.
        assert!(pearson(&[1.0], &[2.0]).is_none());
        assert!(pearson(&[1.0, 1.0, 1.0], &[1.0, 2.0, 3.0]).is_none());
        assert!(spearman(&[1.0, 2.0], &[5.0, 5.0]).is_none());
    }

    fn save_cfg(keys: &[&str]) -> Vec<(String, Option<String>)> {
        keys.iter().map(|k| (k.to_string(), v3core::cfg::var(k).ok())).collect()
    }
    fn restore_cfg(saved: &[(String, Option<String>)]) {
        for (k, v) in saved {
            v3core::cfg::set(k, v.as_deref());
        }
    }

    fn read_azd(path: &Path) -> (u32, u32, u32, u32, u32, u32, usize) {
        let b = std::fs::read(path).unwrap();
        assert!(b.len() >= azdata::HEADER_BYTES, "short azd");
        assert_eq!(&b[0..4], azdata::MAGIC);
        let u = |off: usize| u32::from_le_bytes(b[off..off + 4].try_into().unwrap());
        let fmt = u(4);
        let enc = u(8);
        let st = u(12);
        let ca = u(16);
        let naux = u(20);
        let mut off = azdata::HEADER_BYTES;
        let mut nrec = 0usize;
        while off < b.len() {
            let n_cands = u(off) as usize;
            let flags = u(off + 8);
            off += 28;
            off += 4 * naux as usize + 4 * st as usize + 4 * n_cands * ca as usize + 4 * n_cands;
            if flags & FLAG_HAS_CAND_WDL != 0 {
                off += 12 * n_cands;
            }
            assert!(off <= b.len(), "record overruns file");
            nrec += 1;
        }
        assert_eq!(off, b.len(), "trailing bytes in azd");
        (fmt, enc, st, ca, naux, 0, nrec)
    }

    #[test]
    fn smoke_fork_with_random_vnet_writes_valid_azd_v2() {
        let keys = [
            "V3_FC_THETA", "V3_THETA", "V3_PLAN", "V3_PLANW", "V3_PRED", "V3_PRED_THR",
            "V3_PRED_THR_RE", "V3_PRED_THR_LATE", "V3_REUSE", "V3_TIMECAP", "V3_MAXH", "V3_VNET",
            "V3_VNET_WAIT", "V3_VNET_SCOPE", "V3_SURV", "V3_TRIG", "V3_FIRE", "V3_STARTS",
            "V3_PC", "V3_NFORK", "V3_ABORT", "V3_SVETO", "V3_CAND_STACK_NODES", "V3_CAND_STACK_K",
            "V3_CAND_ABORT_NODES", "V3_RETRIG", "V3_REXEC", "V3_REND",
        ];
        let saved = save_cfg(&keys);
        for k in keys {
            v3core::cfg::set(k, None);
        }
        // Inline theta: the test working directory is the crate directory, not the workspace root.
        v3core::cfg::set(
            "V3_FC_THETA",
            Some(include_str!("../../../runs/tune5/theta_snap_0850.json").trim()),
        );
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/modefork_tests")
            .join(format!("smoke_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let vnet_path = root.join("random_v3_s1.az");
        std::fs::write(&vnet_path, v3core::vnet::random_v3_bytes(1)).unwrap();
        let mk = |out: PathBuf| Args {
            games: 2,
            threads: 2,
            seed0: 1,
            out_dir: out,
            me: "own1".into(),
            opp: DEFAULT_OPP.into(),
            vnet: Some(vnet_path.clone()),
            k: 2,
            horizon_ms: 2000,
            rollout_nodes: 500,
            max_per_game: 4,
            kinds: Kinds::Both,
            lambda: 3.0,
            tau: 0.15,
            agree: true,
            shard_games: 50,
            allow_bare_env: true,
        };
        let ra = run(&mk(dir_a.clone())).expect("smoke run a");
        assert!(ra.positions > 0, "no positions sampled");
        assert!(ra.records > 0, "no records written");
        assert!(ra.leaf_rate > 0.0, "leaf evaluations did not run: {}", ra.leaf_rate);
        assert_eq!(ra.positions, ra.records, "one pass-0 record per sampled position");
        let mut fa: Vec<PathBuf> = std::fs::read_dir(&dir_a)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map_or(false, |x| x == "azd"))
            .collect();
        fa.sort();
        assert!(!fa.is_empty(), "no .azd shard written");
        for p in &fa {
            let (fmt, enc, st, ca, naux, _, nrec) = read_azd(p);
            assert_eq!(fmt, azdata::FORMAT_VERSION);
            assert_eq!(fmt, 2);
            assert_eq!(enc, v3core::encode::ENCODE_VERSION);
            assert_eq!(st as usize, STATE);
            assert_eq!(ca as usize, CAND);
            assert_eq!(naux as usize, N_AUX);
            assert!(nrec > 0, "empty shard {}", p.display());
            // Every record must carry both flags and valid masked cand_wdl/policy structure.
            let b = std::fs::read(p).unwrap();
            let mut off = azdata::HEADER_BYTES;
            while off < b.len() {
                let n_cands = u32::from_le_bytes(b[off..off + 4].try_into().unwrap()) as usize;
                let flags = u32::from_le_bytes(b[off + 8..off + 12].try_into().unwrap());
                assert!(flags & FLAG_LABEL_VALID != 0, "record missing FLAG_LABEL_VALID");
                assert!(flags & FLAG_HAS_CAND_WDL != 0, "record missing FLAG_HAS_CAND_WDL");
                off += 28 + 4 * N_AUX + 4 * STATE + 4 * n_cands * CAND;
                let pol_start = off;
                let policy: Vec<f32> = (0..n_cands)
                    .map(|i| f32::from_le_bytes(b[off + 4 * i..off + 4 * i + 4].try_into().unwrap()))
                    .collect();
                off += 4 * n_cands;
                let wdl: Vec<f32> = (0..n_cands * 3)
                    .map(|i| f32::from_le_bytes(b[off + 4 * i..off + 4 * i + 4].try_into().unwrap()))
                    .collect();
                off += 12 * n_cands;
                assert!(pol_start > 0);
                let unmasked: Vec<usize> = (0..n_cands).filter(|&i| policy[i] >= 0.0).collect();
                assert!(unmasked.len() >= 2, "need at least 2 forked candidates");
                let psum: f32 = unmasked.iter().map(|&i| policy[i]).sum();
                assert!((psum - 1.0).abs() < 1e-4, "policy sum {psum}");
                for i in 0..n_cands {
                    if policy[i] < 0.0 {
                        assert_eq!(policy[i], -1.0);
                        assert_eq!(&wdl[3 * i..3 * i + 3], &[-1.0, -1.0, -1.0]);
                        assert!(wdl[3 * i] < 0.0);
                    } else {
                        let s: f32 = wdl[3 * i..3 * i + 3].iter().sum();
                        assert!((s - 1.0).abs() < 1e-4, "cand_wdl row sum {s}");
                    }
                }
            }
        }
        // Re-running the same invocation gives bit-identical shard files.
        let rb = run(&mk(dir_b.clone())).expect("smoke run b");
        assert_eq!(ra.positions, rb.positions);
        assert_eq!(ra.records, rb.records);
        assert_eq!(ra.leaf_rate, rb.leaf_rate);
        let mut fb: Vec<PathBuf> = std::fs::read_dir(&dir_b)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map_or(false, |x| x == "azd"))
            .collect();
        fb.sort();
        let na: Vec<String> = fa.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        let nb: Vec<String> = fb.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(na, nb, "shard file names differ between runs");
        for (pa, pb) in fa.iter().zip(fb.iter()) {
            assert_eq!(std::fs::read(pa).unwrap(), std::fs::read(pb).unwrap(), "shard bytes differ between runs");
        }
        let _ = std::fs::remove_dir_all(&root);
        restore_cfg(&saved);
    }
}
