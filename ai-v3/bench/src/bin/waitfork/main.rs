//! Phase-2B prep: `waitfork` — leaf-bootstrapped fork operator comparing plain `Lock` vs `Wait(p, delta)` at
//! high-leverage Normal positions, with a hidden-bag-leak-free 1-step `V(s')` wake policy.
//!
//! `waitfork <games> <threads> <seed0> <out_dir> [options]`
//!
//! For every game the production switch plays the main game (paused at decision windows, never replayed from t=0).
//! Up to `--max-per-game` high-leverage Normal decisions of our side (side = game % 2) are sampled at whole-game
//! stratified target times in [5_000, 150_000] ms (minimum 12 decisions apart):
//!   * opt 0: the first plain Normal candidate (a `Lock`);
//!   * up to `--max-waits` distinct waits on it / other placements (prioritizing waits on opt 0's placement,
//!     preferring diverse `WaitKind`s in the order BeforeConfirm, BeforeOppClear, Max, BeforeCap).
//! Positions with zero wait candidates are skipped without consuming a sample slot.
//!
//! At every fork the cloned `MatchState` is immediately redrawn with the same synchronized CRN seed (all options share
//! the hidden piece stream and garbage holes) BEFORE the forced action. Each option is rolled out K times for
//! `--horizon-ms` with both bots' search budgets capped at `--rollout-nodes`. The forced decision is played by
//! `WaitForkBot` via `Switch::play_wake_candidate` (works uniformly for Lock and Wait and increments `sw.n` once);
//! when a forced Wait is later woken, `WaitForkBot::on_wake` delegates to `WakeVPolicy` (1-step V(s') over R), never
//! reading the hidden bag. A rollout that ends in a death gives the exact WDL one-hot; a survivor at `t + horizon_ms`
//! is leaf-evaluated with `VNet::eval_state` on the terminal `View` + `Switch::encode_tools` (`--vnet`; without it the
//! leaf falls back to draw `(0, 1, 0)`).
//!
//! Targets: continuous soft WDL `cand_wdl[i] = mean_k y^(k)(s, a_i)` and Boltzmann policy `softmax(S / tau)` with
//! `S = pW - lambda * pL` over the forked candidates only; every other candidate is masked with `-1.0` in both policy
//! and cand_wdl. Records are written as atomic `.azd` FORMAT_VERSION=2 shards of `--shard-games` games with
//! `FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL` (+ `FLAG_OPP_SIDE` and censor flags); the main game's exact timeline labels
//! are attached. `--agree` evaluates every sampled position in two independent chance passes and prints Pearson r,
//! Spearman rho over `(S(wait) - S(lock))` deltas, top-1 agreement (overall and margin >= 0.05), leaf-eval fraction
//! and core-seconds/position.
mod wake_policy;

use bench::switch::{make_switch, Mode, Switch};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use v3core::azdata::{
    self, Record, FLAG_CENSORED_20S, FLAG_CENSORED_30S, FLAG_HAS_CAND_WDL, FLAG_LABEL_VALID,
    FLAG_OPP_SIDE, N_AUX, POLICY_MASK,
};
use v3core::ccsearch::CcStyleBot;
use v3core::encode::{encode_cand, encode_state, CandInfo, CandMode, Tools, WaitKind, CAND, STATE};
use v3core::game::{
    match_run, match_start, Action, Bag, Bot, MatchConfig, MatchResult, MatchState, Rng, View,
    WakeInfo,
};
use v3core::movegen::Move;
use v3core::vnet::{wdl_probs, Scratch, VNet};
use wake_policy::WakeVPolicy;

const DEFAULT_ME: &str = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20";
const DEFAULT_OPP: &str = "mix";
/// Base of the chance-seed derivation (independent of the option and of the pass).
const CHANCE_BASE: u64 = 0x5746_4b31_0000_0001;

type Pre = ([Box<dyn Bot>; 2], MatchState);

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
    max_waits: usize,
    max_wake_eval: usize,
    lambda: f32,
    tau: f32,
    agree: bool,
    shard_games: usize,
    allow_bare_env: bool,
    overwrite: bool,
    any_normal: bool,
}

fn parse_args() -> Result<Args, String> {
    let av: Vec<String> = std::env::args().collect();
    if av.len() < 5 {
        return Err("usage: waitfork <games> <threads> <seed0> <out_dir> [options]".into());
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
        horizon_ms: 12_000,
        rollout_nodes: 6000,
        max_per_game: 3,
        max_waits: 3,
        max_wake_eval: 8,
        lambda: 3.0,
        tau: 0.15,
        agree: false,
        shard_games: 50,
        allow_bare_env: false,
        overwrite: false,
        any_normal: false,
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
            "--overwrite" => {
                a.overwrite = true;
                i += 1;
                continue;
            }
            "--any-normal" => {
                a.any_normal = true;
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
            "--max-waits" => a.max_waits = num(v, key)? as usize,
            "--max-wake-eval" => a.max_wake_eval = num(v, key)? as usize,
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

/// Production environment guard (same 5-var check as modefork).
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
        ^ 0x7761_6974_666b_0001;
    mix64(pass_base ^ mix64(pos))
}

fn pass_base(base: u64, pass: u32) -> u64 {
    base.wrapping_add(pass as u64 * 0x9E37_79B9_7F4A_7C15)
}

/// Immediate synchronized CRN redraw on a cloned `MatchState` (same exact bag redraw as `game.rs`'s `reseed`, with
/// `chance_seed` in place of the delayed reseed; `MatchState::reseed` cleared so `match_run` does not redraw again).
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
struct SharedStats {
    positions: AtomicU64,
    records: AtomicU64,
    leaf: AtomicU64,
    futures: AtomicU64,
    wakes: AtomicU64,
    forced_hit: AtomicU64,
    forced_miss: AtomicU64,
}

/// Rollout bot for our side: wraps the forked production `Switch`, the wake policy, the policy's net scratch, the
/// one-shot forced decision/candidate and the shared wake counter. `choose_action` plays the forced candidate via
/// `Switch::play_wake_candidate` at exactly decision `forced_dec` (uniformly for Lock and Wait; increments `sw.n`
/// once); `on_wake` counts the wake and delegates to `WakeVPolicy`.
struct WaitForkBot {
    sw: Switch,
    wake_policy: WakeVPolicy,
    scratch: Scratch,
    forced_dec: u32,
    forced_cand: (Move, CandInfo),
    fired: Arc<AtomicBool>,
    wakes_counter: Arc<SharedStats>,
}

impl Bot for WaitForkBot {
    fn name(&self) -> String {
        self.sw.name()
    }
    fn choose(&mut self, v: &View) -> Option<Move> {
        self.sw.choose(v)
    }
    fn choose_action(&mut self, v: &View) -> Option<Action> {
        if self.sw.n == self.forced_dec && !self.fired.load(Ordering::Relaxed) {
            self.fired.store(true, Ordering::Relaxed);
            return Some(self.sw.play_wake_candidate(v, &self.forced_cand));
        }
        self.sw.choose_action(v)
    }
    fn on_wake(&mut self, v: &View, w: &WakeInfo) -> Action {
        self.wakes_counter.wakes.fetch_add(1, Ordering::Relaxed);
        self.wake_policy
            .choose_wake_action(&mut self.sw, v, w, &mut self.scratch)
            .0
    }
    /// Downcast hook: leaf evaluation and node capping reach the inner production Switch.
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(&mut self.sw)
    }
    fn box_clone(&self) -> Box<dyn Bot> {
        Box::new(WaitForkBot {
            sw: self.sw.fork(),
            wake_policy: self.wake_policy.clone(),
            scratch: Scratch::default(),
            forced_dec: self.forced_dec,
            forced_cand: self.forced_cand.clone(),
            fired: self.fired.clone(),
            wakes_counter: self.wakes_counter.clone(),
        })
    }
}

#[derive(Clone)]
struct ForkOpt {
    name: &'static str,
    ci: usize,
    cand: (Move, CandInfo),
}

struct SampleBase {
    game: usize,
    seed: u64,
    side: usize,
    dec: u32,
    t: u32,
    cands: Vec<(Move, CandInfo)>,
    opts: Vec<ForkOpt>,
    state: Vec<f32>,
    base_attack: (u32, u32),
}

fn wait_kind_name(k: WaitKind) -> &'static str {
    match k {
        WaitKind::BeforeConfirm => "wait_before_confirm",
        WaitKind::BeforeOppClear => "wait_before_opp_clear",
        WaitKind::Max => "wait_max",
        WaitKind::BeforeCap => "wait_before_cap",
        WaitKind::None => "wait",
    }
}

/// Build the exact candidate list (`sw.candidates(&v)` WITH waits enabled), the tools/state at the paused pre state,
/// and the forked options: opt 0 = first plain Normal candidate (Lock), then up to `max_waits` distinct waits.
/// Returns None when there is no plain Normal candidate or no wait candidate (position skipped without consuming a
/// sample slot).
fn build_sample(
    pre: &Pre,
    game: usize,
    seed: u64,
    side: usize,
    t_dec: u32,
    dec: u32,
    a: &Args,
) -> Option<SampleBase> {
    let v = View {
        me: &pre.1.ps[side],
        opp: &pre.1.ps[1 - side],
        now: t_dec,
    };
    let mut probe = clone_bots(&pre.0);
    let sw = sw_of(&mut probe[side]);
    let cands = sw.candidates(&v);
    let lock_idx = cands
        .iter()
        .position(|c| c.1.mode == CandMode::Normal && c.1.plan.is_none())?;
    let wait_idxs: Vec<usize> = (0..cands.len()).filter(|&i| cands[i].1.plan.is_some()).collect();
    if wait_idxs.is_empty() || a.max_waits == 0 {
        return None;
    }
    let lock_mv = cands[lock_idx].0;
    let lock_key = (v3core::movegen::place_key(&lock_mv.pl), lock_mv.hold);
    // Order waits: opt 0's placement tier first, then the others; within each tier prefer diverse WaitKinds in the
    // order BeforeConfirm, BeforeOppClear, Max, BeforeCap.
    let kind_order = [
        WaitKind::BeforeConfirm,
        WaitKind::BeforeOppClear,
        WaitKind::Max,
        WaitKind::BeforeCap,
    ];
    let mut ordered: Vec<usize> = Vec::new();
    for tier_lock in [true, false] {
        let tier: Vec<usize> = wait_idxs
            .iter()
            .copied()
            .filter(|&i| {
                ((v3core::movegen::place_key(&cands[i].0.pl), cands[i].0.hold) == lock_key)
                    == tier_lock
            })
            .collect();
        let mut rank = 0usize;
        loop {
            let mut any = false;
            for want in kind_order {
                let of_kind: Vec<usize> = tier
                    .iter()
                    .copied()
                    .filter(|&i| cands[i].1.wait == want)
                    .collect();
                if let Some(&i) = of_kind.get(rank) {
                    if !ordered.contains(&i) {
                        ordered.push(i);
                    }
                    any = true;
                }
            }
            if !any {
                break;
            }
            rank += 1;
        }
    }
    for &i in &wait_idxs {
        if !ordered.contains(&i) {
            ordered.push(i);
        }
    }
    let mut opts: Vec<ForkOpt> = Vec::new();
    opts.push(ForkOpt {
        name: "lock",
        ci: lock_idx,
        cand: cands[lock_idx].clone(),
    });
    let mut seen: Vec<(v3core::board::Placement, bool, u32, u32)> = Vec::new();
    for &i in &ordered {
        if opts.len() - 1 >= a.max_waits {
            break;
        }
        let c = &cands[i];
        let p = c.1.plan.as_ref().unwrap();
        let key = (c.0.pl, c.0.hold, p.t_b, p.lt);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        opts.push(ForkOpt {
            name: wait_kind_name(c.1.wait),
            ci: i,
            cand: c.clone(),
        });
    }
    if opts.len() <= 1 {
        return None;
    }
    let tools: Tools = sw.encode_tools(&v, Default::default());
    let mut state = Vec::with_capacity(STATE);
    encode_state(v.me, v.opp, v.now, &tools, &mut state);
    let base_attack = (pre.1.ps[side].attack_total, pre.1.ps[1 - side].attack_total);
    Some(SampleBase {
        game,
        seed,
        side,
        dec,
        t: t_dec,
        cands,
        opts,
        state,
        base_attack,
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
    wake_policy: &WakeVPolicy,
    scratch: &mut Scratch,
    stats: &Arc<SharedStats>,
) -> ([f32; 3], bool) {
    let mut bots = clone_bots(&pre.0);
    let mut st = pre.1.clone();
    st.tl = None;
    redraw_now(&mut st, chance);
    cap_bot_nodes(&mut bots[0], a.rollout_nodes);
    cap_bot_nodes(&mut bots[1], a.rollout_nodes);
    let fired = Arc::new(AtomicBool::new(false));
    {
        let inner = sw_of(&mut bots[sb.side]).fork();
        bots[sb.side] = Box::new(WaitForkBot {
            sw: inner,
            wake_policy: wake_policy.clone(),
            scratch: Scratch::default(),
            forced_dec: sb.dec,
            forced_cand: opt.cand.clone(),
            fired: fired.clone(),
            wakes_counter: stats.clone(),
        });
    }
    let rcfg = MatchConfig {
        preview: base_cfg.preview,
        time_cap_ms: base_cfg.time_cap_ms.min(sb.t.saturating_add(a.horizon_ms)),
        seed: base_cfg.seed,
        start: base_cfg.start,
        reseed: None,
    };
    let r = match_run(&mut bots, &rcfg, &mut st, None).expect("rollout match ends");
    if fired.load(Ordering::Relaxed) {
        stats.forced_hit.fetch_add(1, Ordering::Relaxed);
    } else {
        stats.forced_miss.fetch_add(1, Ordering::Relaxed);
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
    wake_policy: &WakeVPolicy,
    scratch: &mut Scratch,
    stats: &Arc<SharedStats>,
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
                let (y, leaf) = rollout_one(
                    pre, sb, opt, cs, base_cfg, a, net, wake_policy, scratch, stats,
                );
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
                (
                    o.ci,
                    [(m[0] * inv) as f32, (m[1] * inv) as f32, (m[2] * inv) as f32],
                )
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
            leaf: leaf_total,
            futures: futures_total,
            elapsed,
            scores0,
            scores1,
        },
    }
}

struct ShardSink {
    out_dir: PathBuf,
    shard_games: usize,
    total_games: usize,
    seed0: u64,
    overwrite: bool,
    pending: HashMap<usize, BTreeMap<usize, Vec<Record>>>,
    files: Vec<PathBuf>,
}
impl ShardSink {
    fn new(
        out_dir: &Path,
        shard_games: usize,
        total_games: usize,
        seed0: u64,
        overwrite: bool,
    ) -> ShardSink {
        ShardSink {
            out_dir: out_dir.to_path_buf(),
            shard_games: shard_games.max(1),
            total_games,
            seed0,
            overwrite,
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
            if !path.exists() || self.overwrite {
                let bytes = azdata::encode_file(&all);
                let tmp = path.with_extension("azd.tmp");
                std::fs::write(&tmp, &bytes)
                    .map_err(|e| format!("write {}: {e}", tmp.display()))?;
                if path.exists() {
                    if let Err(e) = std::fs::remove_file(&path) {
                        let _ = std::fs::remove_file(&tmp);
                        return Err(format!("replace {}: {e}", path.display()));
                    }
                }
                if let Err(e) = std::fs::rename(&tmp, &path) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!("rename {}: {e}", path.display()));
                }
            }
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

/// Whole-game stratified target times in [5_000, 150_000] ms for `n` sample slots.
fn target_time(k: usize, n: usize) -> u32 {
    if n <= 1 {
        5_000
    } else {
        5_000 + (150_000u32 - 5_000) * k as u32 / (n as u32 - 1)
    }
}

fn run_game(
    g: usize,
    a: &Args,
    net: &Option<Arc<VNet>>,
    wake_policy: &WakeVPolicy,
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
    // Production rules for the main game and for all rollouts (the vnet is only used for wake policy + leaf eval).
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

    let mut total = 0usize;
    let mut last_normal: Option<u32> = None;
    let mut evals: Vec<GameEval> = Vec::new();
    let mut finished: Option<MatchResult> = None;

    if a.max_per_game == 0 {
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
                    let (mode, n_dec) = {
                        let s = sw_of(&mut bots[side]);
                        (s.mode, s.n)
                    };
                    let target = target_time(total, a.max_per_game);
                    let spacing_ok = last_normal.map_or(true, |d| n_dec >= d + 12);
                    if mode == Mode::Normal && t_dec >= target && spacing_ok {
                        let high_lev = if a.any_normal {
                            true
                        } else {
                            let me = &st.ps[side];
                            let opp = &st.ps[1 - side];
                            me.total_incoming() > 0
                                || opp.clear_end.is_some()
                                || opp.board.height_max() >= 10
                                || {
                                    let v = View {
                                        me,
                                        opp,
                                        now: t_dec,
                                    };
                                    let fc_lines: f32 =
                                        bench::switch::forecast_net_cached(&v, 2500)
                                            .iter()
                                            .map(|&(_, l)| l as f32)
                                            .sum();
                                    fc_lines >= 2.0
                                }
                        };
                        if high_lev {
                            let mut pre: Pre = (clone_bots(&bots), st.clone());
                            pre.1.tl = None;
                            if let Some(sb) = build_sample(&pre, g, seed, side, t_dec, n_dec, a) {
                                let ev = evaluate_sample(
                                    &pre, &sb, &cfg, a, net, wake_policy, scratch, stats,
                                );
                                total += 1;
                                last_normal = Some(n_dec);
                                evals.push(ev);
                            }
                        }
                    }
                }
            }
            if total >= a.max_per_game {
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
    total_wakes: u64,
    wait_better_pct: f64,
    forced_hit: u64,
    forced_miss: u64,
    shard_files: Vec<PathBuf>,
}

fn run(a: &Args) -> Result<RunStats, String> {
    check_env(a)?;
    // The vnet is passed through --vnet: it drives WakeVPolicy and the leaf evaluation, never the rule chooser.
    // V3_VNET_WAIT=1 enables wait candidates in the sampled candidate lists.
    v3core::cfg::set("V3_VNET", Some(""));
    v3core::cfg::set("V3_VNET_WAIT", Some("1"));
    let net: Option<Arc<VNet>> = match &a.vnet {
        Some(p) => Some(Arc::new(
            VNet::load(p.to_str().ok_or_else(|| format!("bad --vnet path {:?}", p))?)
                .map_err(|e| format!("load vnet {}: {e}", p.display()))?,
        )),
        None => None,
    };
    let wake_policy = WakeVPolicy {
        net: net.clone(),
        lambda: a.lambda,
        max_eval: a.max_wake_eval,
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
        a.overwrite,
    )));
    let next = Arc::new(AtomicUsize::new(0));
    let wall0 = std::time::Instant::now();
    let mut hs = Vec::new();
    for _ in 0..a.threads {
        let (a, net, wp, stats, poslog, sink, next) = (
            a.clone(),
            net.clone(),
            wake_policy.clone(),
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
                run_game(g, &a, &net, &wp, &stats, &poslog, &sink, &mut scratch)?;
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
                    first_err = Some("waitfork worker panicked".into());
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
    let total_wakes = stats.wakes.load(Ordering::Relaxed);
    let forced_hit = stats.forced_hit.load(Ordering::Relaxed);
    let forced_miss = stats.forced_miss.load(Ordering::Relaxed);
    let mut log = poslog.lock().unwrap().clone();
    log.sort_by_key(|p| (p.game, p.dec, p.t, p.side));
    let total_elapsed: f64 = log.iter().map(|p| p.elapsed).sum();
    let core_s_per_pos = if positions > 0 {
        total_elapsed / positions as f64
    } else {
        0.0
    };
    let better = log
        .iter()
        .filter(|p| {
            p.scores0.len() >= 2
                && p.scores0[1..]
                    .iter()
                    .cloned()
                    .fold(f32::NEG_INFINITY, f32::max)
                    > p.scores0[0]
        })
        .count();
    let wait_better_pct = if positions > 0 {
        100.0 * better as f64 / positions as f64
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
        "waitfork games={} positions={} records={} total_wakes={} wait_better_pct={:.1} leaf_eval={}/{} leaf_eval_pct={:.1} wall_s={:.3} core_s_per_pos={:.4} core_s_per_pos_pass={:.4} forced_hit={} forced_miss={}",
        a.games,
        positions,
        records,
        total_wakes,
        wait_better_pct,
        leaf,
        futures,
        100.0 * leaf_rate,
        wall_s,
        core_s_per_pos,
        if a.agree { core_s_per_pos / 2.0 } else { core_s_per_pos },
        forced_hit,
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
        total_wakes,
        wait_better_pct,
        forced_hit,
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

/// `--agree`: Pearson r and Spearman rho over `(S(wait) - S(lock))` advantage deltas (one per wait option per
/// position) across pass 0 vs pass 1, plus top-1 agreement (overall and margin >= 0.05).
fn print_agree(log: &[PosStat], a: &Args) {
    let mut n = 0usize;
    let mut leaf = 0u64;
    let mut futures = 0u64;
    let mut elapsed = 0.0f64;
    let mut ds0: Vec<f64> = Vec::new();
    let mut ds1: Vec<f64> = Vec::new();
    let mut top1_same = 0usize;
    let mut top1_margin_n = 0usize;
    let mut top1_margin_same = 0usize;
    let mut wait_better = 0usize;
    for p in log {
        if p.scores0.len() < 2 || p.scores1.len() < 2 {
            continue;
        }
        n += 1;
        leaf += p.leaf;
        futures += p.futures;
        elapsed += p.elapsed;
        let m = p.scores0.len().min(p.scores1.len());
        for j in 1..m {
            ds0.push((p.scores0[j] - p.scores0[0]) as f64);
            ds1.push((p.scores1[j] - p.scores1[0]) as f64);
        }
        let t0 = argmax(&p.scores0);
        let t1 = argmax(&p.scores1);
        if t0 == t1 {
            top1_same += 1;
        }
        if margin_max_second(&p.scores0) >= 0.05 {
            top1_margin_n += 1;
            if t0 == t1 {
                top1_margin_same += 1;
            }
        }
        let best_wait = p.scores0[1..].iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        if best_wait > p.scores0[0] {
            wait_better += 1;
        }
    }
    let pr = pearson(&ds0, &ds1);
    let sr = spearman(&ds0, &ds1);
    let fmt = |x: Option<f64>| match x {
        Some(v) if v.is_finite() => format!("{v:.4}"),
        _ => "nan".into(),
    };
    let leaf_pct = if futures > 0 {
        100.0 * leaf as f64 / futures as f64
    } else {
        0.0
    };
    let core = if n > 0 {
        elapsed / n as f64
    } else {
        0.0
    };
    let top1_pct = if n > 0 {
        100.0 * top1_same as f64 / n as f64
    } else {
        0.0
    };
    let margin_pct = if top1_margin_n > 0 {
        100.0 * top1_margin_same as f64 / top1_margin_n as f64
    } else {
        0.0
    };
    let wait_better_pct = if n > 0 {
        100.0 * wait_better as f64 / n as f64
    } else {
        0.0
    };
    println!(
        "AGREE kind=waitfork positions={} wait_better_pct={:.1} leaf_eval_pct={:.1} core_s_per_pos={:.4} core_s_per_pos_pass={:.4} pearson_r={} spearman_rho={} top1_agree_pct={:.1} top1_margin05_n={} top1_margin05_agree_pct={:.1} (lambda={} tau={})",
        n,
        wait_better_pct,
        leaf_pct,
        core,
        if a.agree { core / 2.0 } else { core },
        fmt(pr),
        fmt(sr),
        top1_pct,
        top1_margin_n,
        margin_pct,
        a.lambda,
        a.tau,
    );
}

fn main() {
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("waitfork: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(&a) {
        eprintln!("waitfork: {e}");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::board::Board;
    use v3core::game::PlayerState;
    use v3core::movegen::gen_moves;
    use v3core::piece::Piece;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    struct CfgGuard {
        saved: Vec<(String, Option<String>)>,
    }
    impl CfgGuard {
        fn save(keys: &[&str]) -> CfgGuard {
            CfgGuard {
                saved: keys
                    .iter()
                    .map(|k| (k.to_string(), v3core::cfg::var(k).ok()))
                    .collect(),
            }
        }
    }
    impl Drop for CfgGuard {
        fn drop(&mut self) {
            for (k, v) in &self.saved {
                v3core::cfg::set(k, v.as_deref());
            }
        }
    }

    const CFG_KEYS: [&str; 31] = [
        "V3_FC_THETA", "V3_THETA", "V3_PLAN", "V3_PLANW", "V3_PRED", "V3_PRED_THR",
        "V3_PRED_THR_RE", "V3_PRED_THR_LATE", "V3_REUSE", "V3_TIMECAP", "V3_MAXH", "V3_VNET",
        "V3_VNET_WAIT", "V3_VNET_SCOPE", "V3_SURV", "V3_TRIG", "V3_FIRE", "V3_STARTS", "V3_PC",
        "V3_NFORK", "V3_ABORT", "V3_SVETO", "V3_CAND_STACK_NODES", "V3_CAND_STACK_K",
        "V3_CAND_ABORT_NODES", "V3_RETRIG", "V3_REXEC", "V3_REND", "V3_CAND_EQ", "V3_CX_FC",
        "V3_PC_NODES",
    ];

    const THETA: &str = include_str!("../../../../runs/tune5/theta_snap_0850.json");

    fn setup_policy_cfg() {
        // Caller keeps the CfgGuard alive; this helper sets the deterministic policy-test settings.
        v3core::cfg::set("V3_FC_THETA", Some(THETA.trim()));
        v3core::cfg::set("V3_VNET", None);
        v3core::cfg::set("V3_VNET_WAIT", Some("1"));
        for k in [
            "V3_PLAN",
            "V3_SURV",
            "V3_PRED",
            "V3_TRIG",
            "V3_VNET_SCOPE",
            "V3_CAND_EQ",
        ] {
            v3core::cfg::set(k, None);
        }
        v3core::cfg::set("V3_CAND_STACK_NODES", Some("600"));
        v3core::cfg::set("V3_CAND_ABORT_NODES", Some("600"));
        v3core::cfg::set("V3_PC_NODES", Some("5000"));
    }

    fn make_test_switch() -> Switch {
        let (mut sw, _) = make_switch("own1#ren=20", 600, 99, None, 20);
        sw.seed_game(4242);
        sw
    }

    /// Wait plan setup identical to `chooser.rs::wake_action_passes_real_wake_feat`.
    fn build_wait(
        me: &v3core::game::PlayerState,
        op: &v3core::game::PlayerState,
        spawn: u32,
    ) -> Option<v3core::game::WaitPlan> {
        let rules = bench::waitcand::stall_rules();
        let routes =
            stall_algo::stall_routes(&me.board, me.current, me.hold, me.queue.first().copied(), &rules);
        let v0 = View {
            me,
            opp: op,
            now: spawn,
        };
        let mut ms = Vec::new();
        gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut ms);
        for m in &ms {
            let Some(r) = bench::waitcand::route_for(&routes, m) else {
                continue;
            };
            for (p, _k) in bench::waitcand::make_waits(&v0, spawn, r, m, spawn + m.time_ms, &rules) {
                if p.t_b > spawn + 1 {
                    return Some(p);
                }
            }
        }
        None
    }

    #[test]
    fn wake_policy_zero_hidden_bag_leak() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cfg = CfgGuard::save(&CFG_KEYS);
        setup_policy_cfg();
        // Midgame position: a low stack on both sides, non-empty incoming for me.
        let mut me = PlayerState::new(11, 5);
        let mut op = PlayerState::new(12, 5);
        me.board = Board::from_strings(&["###....###", "####...###", "####...###"]);
        op.board = Board::from_strings(&["##......##", "###....###"]);
        me.incoming.push(v3core::game::Incoming {
            lines: 2,
            confirm_at: 2500,
        });
        me.pending = 1;
        let plan = build_wait(&me, &op, 0).expect("a wait plan from the midgame board");
        let now = plan.t_b - 1;
        let v = View {
            me: &me,
            opp: &op,
            now,
        };
        let w = v3core::game::WakeInfo {
            plan: plan.clone(),
            started_at: 0,
            opp_locked: true,
            opp_rose: false,
            confirmed: 0,
        };
        let net = Arc::new(VNet::from_bytes(&v3core::vnet::random_v3_bytes(7)).unwrap());
        let wp = WakeVPolicy {
            net: Some(net),
            lambda: 3.0,
            max_eval: 8,
        };
        let mut sw1 = make_test_switch();
        let mut sc1 = Scratch::default();
        let (a1, i1) = wp.choose_wake_action(&mut sw1, &v, &w, &mut sc1);
        // Completely different real hidden bags for both players.
        let mut me2 = me.clone();
        let mut op2 = op.clone();
        me2.bag = Bag::new(0xDEAD_BEEF ^ 0x1234_5678);
        op2.bag = Bag::new(0xCAFE_BABE ^ 0x8765_4321);
        let v2 = View {
            me: &me2,
            opp: &op2,
            now,
        };
        let mut sw2 = make_test_switch();
        let mut sc2 = Scratch::default();
        let (a2, i2) = wp.choose_wake_action(&mut sw2, &v2, &w, &mut sc2);
        assert_eq!(i1, i2, "chosen candidate index must not depend on the hidden bags");
        assert_eq!(a1, a2, "chosen action must be bit-identical under different hidden bags");
    }

    #[test]
    fn wake_policy_avoids_dying_move() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cfg = CfgGuard::save(&CFG_KEYS);
        setup_policy_cfg();
        // 14-row stack with column 9 open: a vertical I clears 4 rows and cancels pending; a horizontal I locks on
        // top and dies under the rising pending garbage.
        let mut me = PlayerState::new(11, 5);
        me.board = Board::default();
        for y in 0..14 {
            me.board.rows[y] = 0x1FF; // columns 0..8 filled, column 9 open
        }
        me.current = Piece::I;
        me.queue = vec![Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
        me.seen = vec![
            Piece::I,
            Piece::T,
            Piece::L,
            Piece::J,
            Piece::S,
            Piece::Z,
            Piece::O,
        ];
        me.hold = None;
        me.pending = 0;
        me.ready_at = 0;
        me.last_lock = 0;
        let op = PlayerState::new(12, 5);
        let plan = build_wait(&me, &op, 0).expect("a wait plan from the high board");
        // The plan was built without pending garbage; now add pending garbage to the woken position.
        me.pending = 8;
        me.queue = vec![Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
        let now = 0u32;
        let v = View {
            me: &me,
            opp: &op,
            now,
        };
        let w = v3core::game::WakeInfo {
            plan: plan.clone(),
            started_at: 0,
            opp_locked: true,
            opp_rose: false,
            confirmed: 0,
        };
        // Precondition: R contains both a dying and a surviving plain lock.
        let mut probe = make_test_switch();
        let cands = probe.wake_candidates(&v, &w);
        let (mut dying, mut surviving) = (0usize, 0usize);
        for (mv, ci) in &cands {
            if ci.plan.is_none() {
                let lt = now + ci.time_ms.max(1);
                if bench::waitcand::dies_at(&me, mv, lt) {
                    dying += 1;
                } else {
                    surviving += 1;
                }
            }
        }
        assert!(
            dying >= 1,
            "precondition: at least one move in R dies (got dying={dying}, surviving={surviving}, cands={})",
            cands.len()
        );
        assert!(
            surviving >= 1,
            "precondition: at least one move in R survives (got dying={dying}, surviving={surviving}, cands={})",
            cands.len()
        );
        let net = Arc::new(VNet::from_bytes(&v3core::vnet::random_v3_bytes(9)).unwrap());
        let wp = WakeVPolicy {
            net: Some(net),
            lambda: 3.0,
            max_eval: 256,
        };
        let mut sw = make_test_switch();
        let mut scratch = Scratch::default();
        let (action, _idx) = wp.choose_wake_action(&mut sw, &v, &w, &mut scratch);
        match action {
            Action::Lock { mv, lt, .. } => {
                assert!(
                    !bench::waitcand::dies_at(&me, &mv, lt),
                    "policy must pick a surviving move, chose {mv:?} at {lt}"
                );
            }
            Action::Wait(_) => panic!("policy must pick a surviving lock, not keep waiting"),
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
    fn smoke_waitfork_writes_valid_azd_v2_and_wakes() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cfg = CfgGuard::save(&CFG_KEYS);
        for k in CFG_KEYS {
            v3core::cfg::set(k, None);
        }
        v3core::cfg::set("V3_FC_THETA", Some(THETA.trim()));
        // CPU-light smoke: cheap candidate searches are enough to exercise the wake policy and the fork pipeline.
        v3core::cfg::set("V3_CAND_STACK_NODES", Some("600"));
        v3core::cfg::set("V3_CAND_ABORT_NODES", Some("600"));
        v3core::cfg::set("V3_PC_NODES", Some("5000"));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/waitfork_tests")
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
            max_per_game: 2,
            max_waits: 3,
            max_wake_eval: 4,
            lambda: 3.0,
            tau: 0.15,
            agree: true,
            shard_games: 50,
            allow_bare_env: true,
            overwrite: false,
            any_normal: true,
        };
        let ra = run(&mk(dir_a.clone())).expect("smoke run a");
        assert!(ra.positions > 0, "no positions sampled");
        assert!(ra.records > 0, "no records written");
        assert!(ra.leaf_rate > 0.0, "leaf evaluations did not run: {}", ra.leaf_rate);
        assert!(ra.total_wakes > 0, "no wait was woken and handled by WakeVPolicy");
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
                assert!(unmasked.len() >= 2, "need at least 2 forked candidates (lock + wait)");
                let psum: f32 = unmasked.iter().map(|&i| policy[i]).sum();
                assert!((psum - 1.0).abs() < 1e-4, "policy sum {psum}");
                for i in 0..n_cands {
                    if policy[i] < 0.0 {
                        assert_eq!(policy[i], -1.0);
                        assert_eq!(&wdl[3 * i..3 * i + 3], &[-1.0, -1.0, -1.0]);
                    } else {
                        let s: f32 = wdl[3 * i..3 * i + 3].iter().sum();
                        assert!((s - 1.0).abs() < 1e-4, "cand_wdl row sum {s}");
                    }
                }
            }
        }
        // Deterministic re-run gives bit-identical shard files.
        let rb = run(&mk(dir_b.clone())).expect("smoke run b");
        assert_eq!(ra.positions, rb.positions);
        assert_eq!(ra.records, rb.records);
        assert_eq!(ra.total_wakes, rb.total_wakes);
        assert_eq!(ra.leaf_rate, rb.leaf_rate);
        let mut fb: Vec<PathBuf> = std::fs::read_dir(&dir_b)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map_or(false, |x| x == "azd"))
            .collect();
        fb.sort();
        let na: Vec<String> = fa
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        let nb: Vec<String> = fb
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(na, nb, "shard file names differ between runs");
        for (pa, pb) in fa.iter().zip(fb.iter()) {
            assert_eq!(
                std::fs::read(pa).unwrap(),
                std::fs::read(pb).unwrap(),
                "shard bytes differ between runs"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
