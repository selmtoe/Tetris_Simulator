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
use bench::switch::{make_switch, Cand, CandScope, Mode, ModeAt, ModeChooser, Switch};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScoreMode {
    Wdl,
    Near,
    /// Pure empirical near-horizon WDL: `cand_wdl = forked_emp = [p_kill_H, p_alive_H, p_die_H]`,
    /// `score = p_kill_H - lambda * p_die_H` (no hand-tuned proxy terms, no leaf VNet call).
    Emp,
}
impl ScoreMode {
    fn parse(s: &str) -> Result<ScoreMode, String> {
        match s {
            "wdl" => Ok(ScoreMode::Wdl),
            "near" => Ok(ScoreMode::Near),
            "emp" => Ok(ScoreMode::Emp),
            _ => Err(format!("--score: expected wdl|near|emp, got {s:?}")),
        }
    }
    fn name(self) -> &'static str {
        match self {
            ScoreMode::Wdl => "wdl",
            ScoreMode::Near => "near",
            ScoreMode::Emp => "emp",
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
    normal_skip_n: u32,
    max_pc_per_game: usize,
    normal_t_min: u32,
    normal_t_max: u32,
    overwrite: bool,
    score: ScoreMode,
    near_atk_w: f32,
    near_atk_scale: f32,
    near_me_danger_w: f32,
    near_opp_danger_w: f32,
    near_ren_w: f32,
    rollout_pred_stride: u32,
    rollout_surv_min_h: u32,
    rollout_no_new_start: bool,
    opp_pred_stride: u32,
    boundary_sample: bool,
    start_rule_limit: usize,
    fire_rule_limit: usize,
    stack_min_sp: u32,
    max_per_stack: usize,
    early_start_prob: f32,
    late_normal_min_t: u32,
    rand_stack_sp: bool,
    /// Weighted multi-opponent distribution (`--opp-weights`); None = legacy `--opp` handling.
    opp_weights: Option<Vec<(String, u32)>>,
    /// Optional on-policy / DAgger policy VNet weights (`--policy-vnet`); None = legacy behavior.
    policy_vnet: Option<PathBuf>,
    policy_scope: CandScope,
    policy_lambda: f32,
    policy_eps: f32,
    policy_max_dloss: f32,
    policy_game_prob: f32,
    policy_rollout: bool,
}

/// Parse `--opp-weights <spec>`: comma-separated `name=weight` entries, names accepted with or
/// without `pool:` and normalized to `pool:<name>`; `pc`/`pool:pc` are explicitly forbidden.
fn parse_opp_weights(spec: &str) -> Result<Vec<(String, u32)>, String> {
    let mut out: Vec<(String, u32)> = Vec::new();
    let mut total: u64 = 0;
    for entry in spec.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            return Err("--opp-weights: empty entry".into());
        }
        let (name, weight_s) = entry
            .split_once('=')
            .ok_or_else(|| format!("--opp-weights: expected name=weight, got {entry:?}"))?;
        let name = name.trim();
        let weight_s = weight_s.trim();
        let lower = name.to_ascii_lowercase();
        let bare = lower.strip_prefix("pool:").unwrap_or(&lower);
        if bare == "pc" {
            return Err(format!(
                "--opp-weights: opponent {name:?} is forbidden: PC opponents are forbidden in ai-v3 learning (fixed rule: the opponent never PCs)"
            ));
        }
        if !matches!(bare, "switch" | "openren" | "prod" | "atk" | "strong") {
            return Err(format!(
                "--opp-weights: unknown opponent {name:?} (allowed: switch, openren, prod, atk, strong)"
            ));
        }
        let pool_name = format!("pool:{bare}");
        if out.iter().any(|(n, _)| n == &pool_name) {
            return Err(format!("--opp-weights: duplicate opponent {name:?}"));
        }
        let weight: u32 = weight_s
            .parse()
            .map_err(|_| format!("--opp-weights: bad integer weight {weight_s:?} for {name:?}"))?;
        total = total
            .checked_add(weight as u64)
            .ok_or_else(|| "--opp-weights: total weight overflow".to_string())?;
        if total > u32::MAX as u64 {
            return Err("--opp-weights: total weight must be <= u32::MAX".into());
        }
        out.push((pool_name, weight));
    }
    if total == 0 {
        return Err("--opp-weights: total weight must be > 0".into());
    }
    Ok(out)
}

/// Policy (`--policy-vnet`) chooser with the explicit CLI settings; never allows PC mode candidates.
fn make_policy_chooser(net: &VNet, a: &Args) -> bench::chooser::VNetChooser {
    let mut ch = bench::chooser::VNetChooser::new(net.clone(), a.policy_lambda, a.policy_eps);
    ch.scope = a.policy_scope;
    ch.max_dloss = a.policy_max_dloss;
    ch.pol_w = 0.0;
    ch.allow_pc = false;
    ch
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
        horizon_ms: 25_000,
        rollout_nodes: 3000,
        max_per_game: 4,
        kinds: Kinds::Both,
        lambda: 3.0,
        tau: 0.15,
        agree: false,
        shard_games: 50,
        allow_bare_env: false,
        normal_skip_n: 6,
        max_pc_per_game: 0,
        normal_t_min: 5_000,
        normal_t_max: 150_000,
        overwrite: false,
        score: ScoreMode::Near,
        near_atk_w: 0.40,
        near_atk_scale: 20.0,
        near_me_danger_w: 0.60,
        near_opp_danger_w: 0.25,
        near_ren_w: 0.0,
        rollout_pred_stride: 4,
        rollout_surv_min_h: 10,
        rollout_no_new_start: false,
        opp_pred_stride: 1,
        boundary_sample: false,
        start_rule_limit: 1,
        fire_rule_limit: 1,
        stack_min_sp: 5,
        max_per_stack: 0,
        early_start_prob: 1.0,
        late_normal_min_t: 0,
        rand_stack_sp: false,
        opp_weights: None,
        policy_vnet: None,
        policy_scope: CandScope::Mode,
        policy_lambda: 10.0,
        policy_eps: 0.15,
        policy_max_dloss: 0.0,
        policy_game_prob: 1.0,
        policy_rollout: false,
    };
    let num = |v: &str, key: &str| -> Result<u64, String> {
        v.parse::<u64>().map_err(|_| format!("{key}: bad number {v:?}"))
    };
    let mut i = 5usize;
    let mut opp_explicit = false;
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
            "--rollout-no-new-start" => {
                a.rollout_no_new_start = true;
                i += 1;
                continue;
            }
            "--boundary-sample" => {
                a.boundary_sample = true;
                i += 1;
                continue;
            }
            "--rand-stack-sp" => {
                a.rand_stack_sp = true;
                i += 1;
                continue;
            }
            "--policy-rollout" => {
                a.policy_rollout = true;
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
            "--opp" => {
                a.opp = v.clone();
                opp_explicit = true;
            }
            "--opp-weights" => a.opp_weights = Some(parse_opp_weights(v)?),
            "--vnet" => a.vnet = Some(PathBuf::from(v)),
            "--policy-vnet" => a.policy_vnet = Some(PathBuf::from(v)),
            "--policy-scope" => a.policy_scope = CandScope::parse(v)?,
            "--policy-lambda" => a.policy_lambda = v.parse().map_err(|_| format!("--policy-lambda: bad value {v:?}"))?,
            "--policy-eps" => a.policy_eps = v.parse().map_err(|_| format!("--policy-eps: bad value {v:?}"))?,
            "--policy-max-dloss" => a.policy_max_dloss = v.parse().map_err(|_| format!("--policy-max-dloss: bad value {v:?}"))?,
            "--policy-game-prob" => a.policy_game_prob = v.parse().map_err(|_| format!("--policy-game-prob: bad value {v:?}"))?,
            "--k" => a.k = num(v, key)? as u32,
            "--horizon-ms" => a.horizon_ms = num(v, key)? as u32,
            "--rollout-nodes" => a.rollout_nodes = num(v, key)? as usize,
            "--max-per-game" => a.max_per_game = num(v, key)? as usize,
            "--kinds" => a.kinds = Kinds::parse(v)?,
            "--lambda" => a.lambda = v.parse().map_err(|_| format!("--lambda: bad value {v:?}"))?,
            "--tau" => a.tau = v.parse().map_err(|_| format!("--tau: bad value {v:?}"))?,
            "--shard-games" => a.shard_games = num(v, key)? as usize,
            "--normal-skip-n" => a.normal_skip_n = num(v, key)? as u32,
            "--max-pc-per-game" => a.max_pc_per_game = num(v, key)? as usize,
            "--normal-t-min" => a.normal_t_min = num(v, key)? as u32,
            "--normal-t-max" => a.normal_t_max = num(v, key)? as u32,
            "--score" => a.score = ScoreMode::parse(v)?,
            "--near-atk-w" => a.near_atk_w = v.parse().map_err(|_| format!("--near-atk-w: bad value {v:?}"))?,
            "--near-atk-scale" => a.near_atk_scale = v.parse().map_err(|_| format!("--near-atk-scale: bad value {v:?}"))?,
            "--near-me-danger-w" => a.near_me_danger_w = v.parse().map_err(|_| format!("--near-me-danger-w: bad value {v:?}"))?,
            "--near-opp-danger-w" => a.near_opp_danger_w = v.parse().map_err(|_| format!("--near-opp-danger-w: bad value {v:?}"))?,
            "--near-ren-w" => a.near_ren_w = v.parse().map_err(|_| format!("--near-ren-w: bad value {v:?}"))?,
            "--rollout-pred-stride" => a.rollout_pred_stride = num(v, key)? as u32,
            "--rollout-surv-min-h" => a.rollout_surv_min_h = num(v, key)? as u32,
            "--opp-pred-stride" => a.opp_pred_stride = num(v, key)? as u32,
            "--start-rule-limit" => a.start_rule_limit = num(v, key)? as usize,
            "--fire-rule-limit" => a.fire_rule_limit = num(v, key)? as usize,
            "--stack-min-sp" => a.stack_min_sp = num(v, key)? as u32,
            "--max-per-stack" => a.max_per_stack = num(v, key)? as usize,
            "--early-start-prob" => a.early_start_prob = v.parse().map_err(|_| format!("--early-start-prob: bad value {v:?}"))?,
            "--late-normal-min-t" => a.late_normal_min_t = num(v, key)? as u32,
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
    for (name, x) in [
        ("--near-atk-w", a.near_atk_w),
        ("--near-me-danger-w", a.near_me_danger_w),
        ("--near-opp-danger-w", a.near_opp_danger_w),
        ("--near-ren-w", a.near_ren_w),
    ] {
        if !x.is_finite() || x < 0.0 {
            return Err(format!("{name} must be finite and >= 0"));
        }
    }
    if !a.near_atk_scale.is_finite() || a.near_atk_scale <= 0.0 {
        return Err("--near-atk-scale must be finite and > 0".into());
    }
    if a.rollout_pred_stride < 1 {
        return Err("--rollout-pred-stride must be >= 1".into());
    }
    if a.opp_pred_stride < 1 {
        return Err("--opp-pred-stride must be >= 1".into());
    }
    if a.normal_t_max < a.normal_t_min {
        return Err(format!(
            "--normal-t-max ({}) must be >= --normal-t-min ({})",
            a.normal_t_max, a.normal_t_min
        ));
    }
    if !a.early_start_prob.is_finite() || !(0.0..=1.0).contains(&a.early_start_prob) {
        return Err(format!(
            "--early-start-prob ({}) must be finite and in [0.0, 1.0]",
            a.early_start_prob
        ));
    }
    if a.opp_weights.is_some() && opp_explicit && a.opp != "mix" {
        return Err(format!(
            "--opp-weights can only be combined with --opp mix (or the default --opp); got --opp {:?}",
            a.opp
        ));
    }
    if a.policy_rollout && a.policy_vnet.is_none() {
        return Err("--policy-rollout requires --policy-vnet".into());
    }
    if !a.policy_lambda.is_finite() {
        return Err("--policy-lambda must be finite".into());
    }
    if !a.policy_eps.is_finite() {
        return Err("--policy-eps must be finite".into());
    }
    if !a.policy_max_dloss.is_finite() {
        return Err("--policy-max-dloss must be finite".into());
    }
    if !a.policy_game_prob.is_finite() || !(0.0..=1.0).contains(&a.policy_game_prob) {
        return Err(format!(
            "--policy-game-prob ({}) must be finite and in [0.0, 1.0]",
            a.policy_game_prob
        ));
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

/// Uniform integer in `[lo, hi]` from a game RNG (u64 span so full u32 ranges are safe).
fn rand_range(rng: &mut Rng, lo: u32, hi: u32) -> u32 {
    if hi <= lo {
        return lo;
    }
    let span = (hi as u64 - lo as u64) + 1;
    lo + (rng.next_u64() % span) as u32
}

/// Deterministic per-game sampling plan (NormalStart time strata, StackStep height targets, PC bonus).
struct GameSamplePlan {
    normal_targets: Vec<u32>,
    stack_rng: Rng,
    next_sp_target: u32,
}

impl GameSamplePlan {
    fn new(seed: u64, normal_limit: usize, t_min: u32, t_max: u32, late_normal_min_t: u32) -> GameSamplePlan {
        let mut rng = Rng::new(seed ^ 0x5A39_0001_5A39_0001);
        let t_max = t_max.max(t_min);
        let base = t_min.saturating_add(30_000).min(t_max).max(t_min);
        let mut normal_targets: Vec<u32> = Vec::with_capacity(normal_limit);
        if normal_limit > 0 {
            if late_normal_min_t > t_min && normal_limit >= 2 {
                // Split the normal budget between an early window [t_min, split] and a late window
                // [split, t_max]; each window gets evenly spaced random targets (ascending after sort).
                let split = late_normal_min_t.min(t_max).max(t_min);
                let early_n = normal_limit / 2;
                let late_n = normal_limit - early_n;
                normal_targets.extend(Self::stratified_targets(&mut rng, t_min, split, early_n));
                normal_targets.extend(Self::stratified_targets(&mut rng, split, t_max, late_n));
                normal_targets.sort_unstable();
            } else {
                // Slot 0: early time, so even short 20-35 s games produce a NormalStart sample.
                normal_targets.push(rand_range(&mut rng, t_min, base));
                let m = normal_limit - 1;
                if m > 0 {
                    let lo = base as u64;
                    let hi = t_max as u64;
                    let width = hi.saturating_sub(lo);
                    for i in 0..m {
                        let a = lo + (width * i as u64) / m as u64;
                        let b = if i + 1 == m {
                            hi
                        } else {
                            let e = lo + (width * (i + 1) as u64) / m as u64;
                            e.saturating_sub(1).max(a)
                        };
                        normal_targets.push(rand_range(&mut rng, a as u32, b as u32));
                    }
                }
                normal_targets.sort_unstable();
            }
        }
        let mut stack_rng = Rng::new(rng.next_u64());
        let next_sp_target = 2 + stack_rng.below(5);
        GameSamplePlan { normal_targets, stack_rng, next_sp_target }
    }
    /// `n` random targets spread over `n` equal sub-intervals of `[lo, hi]`, one draw each.
    fn stratified_targets(rng: &mut Rng, lo: u32, hi: u32, n: usize) -> Vec<u32> {
        let hi = hi.max(lo);
        let mut out = Vec::with_capacity(n);
        if n == 0 {
            return out;
        }
        let lo64 = lo as u64;
        let width = hi as u64 - lo64;
        for i in 0..n {
            let a = lo64 + (width * i as u64) / n as u64;
            let b = if i + 1 == n {
                hi as u64
            } else {
                let e = lo64 + (width * (i + 1) as u64) / n as u64;
                e.saturating_sub(1).max(a)
            };
            out.push(rand_range(rng, a as u32, b as u32));
        }
        out
    }
    fn draw_stack_target(&mut self) -> u32 {
        2 + self.stack_rng.below(5)
    }
}

/// Push the NormalStart skip window `dec .. dec + normal_skip_n` (deduplicated) into `skip_at`. Only the
/// Normal branch of a NormalStart fork gets the window; StartStack and Pc keep the production trigger behavior.
fn push_normal_skip_window(
    skip_at: &mut Vec<u32>,
    kind: Kind,
    mode: CandMode,
    dec: u32,
    normal_skip_n: u32,
) {
    if kind != Kind::NormalStart || mode != CandMode::Normal {
        return;
    }
    for d in dec..dec.saturating_add(normal_skip_n) {
        if !skip_at.contains(&d) {
            skip_at.push(d);
        }
    }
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

/// Clone every public field of `MatchState` EXCEPT `tl` (always `None`), avoiding copying the growing
/// per-second timeline vector. Used for the lightweight pre-decision snapshots of `--boundary-sample`.
fn clone_match_state_no_tl(st: &MatchState) -> MatchState {
    MatchState {
        ps: st.ps.clone(),
        rng: st.rng.clone(),
        planned: st.planned,
        rise_at: st.rise_at,
        reseed: st.reseed,
        tl: None,
        wait: st.wait.clone(),
    }
}

struct NoopBot;
impl Bot for NoopBot {
    fn name(&self) -> String { "noop".into() }
    fn choose(&mut self, _v: &View) -> Option<Move> { None }
    fn box_clone(&self) -> Box<dyn Bot> { Box::new(NoopBot) }
}

/// Rollout-only cost cap: temporarily raises the wrapped Switch's `surv_off` flag around one decision so
/// V3_PRED / V3_SURV=2 work is skipped at decisions where it cannot change the outcome we need. The flag is
/// always restored before returning; process-global `v3core::cfg` is never touched.
struct RolloutSwitch {
    inner: Box<dyn Bot>, // always wraps a Switch
    forced_dec: Option<u32>,
    pred_allow_from: u32,
    pred_stride: u32,
    surv_min_h: u32,
    /// Suppress V3_PRED on every Mode::Normal decision of the wrapped switch (no unintended new REN
    /// starts during the rollout window). Mode::Stack keeps its V3_SURV=2 behavior intact.
    no_new_start: bool,
}
impl RolloutSwitch {
    fn should_suppress_with(
        forced_dec: Option<u32>,
        pred_allow_from: u32,
        pred_stride: u32,
        surv_min_h: u32,
        no_new_start: bool,
        sw: &Switch,
        v: &View,
    ) -> bool {
        if sw.surv_off {
            return false;
        }
        if forced_dec == Some(sw.n) {
            return true;
        }
        match sw.mode {
            Mode::Normal => {
                if no_new_start {
                    return true;
                }
                if sw.skip_at.contains(&sw.n) {
                    return true;
                }
                if pred_stride > 1 {
                    if sw.n < pred_allow_from
                        || (sw.n - pred_allow_from) % pred_stride != 0
                    {
                        return true;
                    }
                }
                false
            }
            Mode::Stack => {
                if surv_min_h == 0 {
                    return false;
                }
                let me_proj_h = v.me.board.height_max().max(0) as u32 + v.me.total_incoming();
                let opp_h = v.opp.board.height_max().max(0) as u32;
                if me_proj_h < surv_min_h && v.opp.ren < 0 && opp_h < 12 {
                    return true;
                }
                if me_proj_h < surv_min_h.saturating_add(4)
                    && v.me.total_incoming() < 4
                    && v.opp.ren < 0
                    && sw.sp % 2 == 1
                {
                    return true;
                }
                false
            }
            Mode::Ren | Mode::Done => false,
        }
    }

    fn should_suppress(&self, sw: &Switch, v: &View) -> bool {
        Self::should_suppress_with(
            self.forced_dec,
            self.pred_allow_from,
            self.pred_stride,
            self.surv_min_h,
            self.no_new_start,
            sw,
            v,
        )
    }

    fn set_surv_off(&mut self, off: bool) {
        if let Some(sw) = self
            .inner
            .as_any_mut()
            .and_then(|a| a.downcast_mut::<Switch>())
        {
            sw.surv_off = off;
        }
    }

    fn gated_call<R, F>(&mut self, v: &View, f: F) -> R
    where
        F: FnOnce(&mut Box<dyn Bot>, &View) -> R,
    {
        let (forced_dec, pred_allow_from, pred_stride, surv_min_h, no_new_start) = (
            self.forced_dec,
            self.pred_allow_from,
            self.pred_stride,
            self.surv_min_h,
            self.no_new_start,
        );
        let (prev, suppress) = {
            let sw = self
                .inner
                .as_any_mut()
                .and_then(|a| a.downcast_mut::<Switch>())
                .expect("RolloutSwitch wraps Switch");
            let prev = sw.surv_off;
            let suppress = !prev
                && Self::should_suppress_with(
                    forced_dec,
                    pred_allow_from,
                    pred_stride,
                    surv_min_h,
                    no_new_start,
                    sw,
                    v,
                );
            (prev, suppress)
        };
        if suppress {
            self.set_surv_off(true);
        }
        let result = f(&mut self.inner, v);
        self.set_surv_off(prev);
        result
    }
}
impl Bot for RolloutSwitch {
    fn name(&self) -> String { self.inner.name() }
    fn choose(&mut self, v: &View) -> Option<Move> {
        self.gated_call(v, |b, v| b.choose(v))
    }
    fn choose_action(&mut self, v: &View) -> Option<v3core::game::Action> {
        self.gated_call(v, |b, v| b.choose_action(v))
    }
    fn on_wake(&mut self, v: &View, w: &v3core::game::WakeInfo) -> v3core::game::Action {
        self.inner.on_wake(v, w)
    }
    fn reset(&mut self) { self.inner.reset(); }
    fn seed_game(&mut self, s: u64) { self.inner.seed_game(s); }
    fn box_clone(&self) -> Box<dyn Bot> {
        Box::new(RolloutSwitch {
            inner: self.inner.box_clone(),
            forced_dec: self.forced_dec,
            pred_allow_from: self.pred_allow_from,
            pred_stride: self.pred_stride,
            surv_min_h: self.surv_min_h,
            no_new_start: self.no_new_start,
        })
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> { Some(self) }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> { Some(self) }
}

fn sw_of(b: &mut Box<dyn Bot>) -> &mut Switch {
    let a = b.as_any_mut().expect("switch");
    if a.is::<Switch>() {
        a.downcast_mut::<Switch>().expect("switch")
    } else if a.is::<RolloutSwitch>() {
        let rs = a.downcast_mut::<RolloutSwitch>().expect("rollout switch");
        sw_of(&mut rs.inner)
    } else {
        panic!("switch")
    }
}

/// Cap the rollout search node budgets (Switch normal/stack/renner, CcStyleBot, PcBot's inner bot).
fn cap_bot_nodes(bot: &mut Box<dyn Bot>, cap: usize) {
    if let Some(rs) = bot.as_any_mut().and_then(|a| a.downcast_mut::<RolloutSwitch>()) {
        cap_bot_nodes(&mut rs.inner, cap);
        return;
    }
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

#[derive(Clone, Copy, Debug)]
struct RolloutOutcome {
    /// Some(true) = opponent died (we killed), Some(false) = we died, None = both alive or simultaneous death.
    killed_or_died: Option<bool>,
    both_dead: bool,
    /// (me_atk_end - me_atk_0) - (opp_atk_end - opp_atk_0)
    d_atk: i32,
    /// me.board.height_max().max(0) as u32 + me.total_incoming()
    /// NOTE: PlayerState::total_incoming() ALREADY includes pending; do NOT add pending again!
    me_proj_h: u32,
    /// opp.board.height_max().max(0) as u32 + opp.total_incoming()
    opp_proj_h: u32,
    /// Max REN index achieved by `side` strictly inside [t, t+H] (-1 if no clear).
    max_ren: i32,
    /// Exact WDL if winner is Some; else leaf V(s_T) when evaluated, or [0, 1, 0] otherwise.
    wdl: [f32; 3],
    /// Empirical within-H WDL: [1,0,0] if kill, [0,0,1] if die, [0,1,0] otherwise.
    emp_wdl: [f32; 3],
    /// True iff both players survived to the horizon (neither died).
    leaf: bool,
    follow_hits: u64,
}

/// Quadratic danger above knee 12, saturated at 22.
fn terminal_danger(proj_h: u32) -> f32 {
    let x = ((proj_h as f32 - 12.0) / 10.0).clamp(0.0, 1.0);
    x * x
}

/// Near-horizon score for one rollout.
fn near_score_one(o: &RolloutOutcome, a: &Args) -> f32 {
    match o.killed_or_died {
        Some(true) => 1.0,
        Some(false) => -a.lambda,
        None if o.both_dead => 0.0,
        None => {
            let s_atk = a.near_atk_w * ((o.d_atk as f32) / a.near_atk_scale).tanh();
            let s_opp_d = a.near_opp_danger_w * terminal_danger(o.opp_proj_h);
            let s_me_d = a.near_me_danger_w * terminal_danger(o.me_proj_h);
            let s_ren = if a.near_ren_w > 0.0 {
                let r = o.max_ren.clamp(0, 15) as f32 / 15.0;
                a.near_ren_w * r
            } else {
                0.0
            };
            s_atk + s_opp_d - s_me_d + s_ren
        }
    }
}

#[derive(Default)]
struct ForceHit {
    calls: AtomicU64,
    exact: AtomicU64,
    fallback: AtomicU64,
    miss: AtomicU64,
    pc_follow_hits: AtomicU64,
}

/// One-shot candidate override: picks the sampled representative `(move, mode)` at exact decision `dec`, and keeps
/// production rules everywhere else (`choose_candidate` returns `None` for n != dec). For a multi-piece Pc fork it
/// also follows the remaining `pc_pieces - 1` perfect-clear moves at the next decisions (within 8 decisions of `dec`).
/// `V3_VNET` is never installed on the forked switch, so no net chooser overrides the rules during the rollout.
struct ForceCand {
    dec: u32,
    mv: Move,
    mode: CandMode,
    cand_idx: usize,
    hit: Arc<ForceHit>,
    pc_follow_left: Arc<AtomicU64>,
    /// On-policy continuation after the forced decision (`--policy-rollout`); None = production rules only.
    after_dec: Option<bench::chooser::VNetChooser>,
    /// Suppress the policy chooser on Normal decisions during the rollout (`--rollout-no-new-start`).
    no_new_start: bool,
}
impl ModeChooser for ForceCand {
    fn choose_mode(&mut self, _v: &View, _at: ModeAt, _n: u32, rule: Mode) -> Mode {
        rule
    }
    fn wants_candidates(&self) -> bool {
        false
    }
    fn candidate_scope(&self) -> CandScope {
        self.after_dec
            .as_ref()
            .map_or(CandScope::All, |c| c.candidate_scope())
    }
    fn wants_candidates_in(&self, mode: Mode, n: u32) -> bool {
        if n == self.dec {
            true
        } else if n > self.dec
            && n <= self.dec.saturating_add(8)
            && self.pc_follow_left.load(Ordering::Relaxed) > 0
        {
            true
        } else if n > self.dec {
            match &self.after_dec {
                Some(ch) => {
                    if self.no_new_start && mode == Mode::Normal {
                        false
                    } else {
                        ch.wants_candidates_in(mode, n)
                    }
                }
                None => false,
            }
        } else {
            false
        }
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
        v: &View,
        tools: &Tools,
        n: u32,
        cands: &[Cand],
        rule: usize,
    ) -> Option<usize> {
        if n != self.dec {
            if n > self.dec && self.pc_follow_left.load(Ordering::Relaxed) > 0 {
                let pc = cands
                    .iter()
                    .position(|c| c.1.mode == CandMode::Pc && c.1.plan.is_none());
                if let Some(i) = pc {
                    self.pc_follow_left.fetch_sub(1, Ordering::Relaxed);
                    self.hit.pc_follow_hits.fetch_add(1, Ordering::Relaxed);
                    return Some(i);
                }
                // PC completed / interrupted by garbage or a mode change: production rules take over cleanly.
                self.pc_follow_left.store(0, Ordering::Relaxed);
            }
            if n > self.dec {
                if let Some(ch) = self.after_dec.as_mut() {
                    return ch.choose_candidate(v, tools, n, cands, rule);
                }
            }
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
            pc_follow_left: self.pc_follow_left.clone(),
            after_dec: self.after_dec.clone(),
            no_new_start: self.no_new_start,
        })
    }
}

#[derive(Clone, Debug)]
struct ForkOpt {
    name: &'static str,
    ci: usize,
    mv: Move,
    mode: CandMode,
    /// Number of pieces in the Pc plan (0 for non-Pc forks).
    pc_pieces: usize,
}

struct SampleBase {
    game: usize,
    seed: u64,
    side: usize,
    kind: Kind,
    dec: u32,
    t: u32,
    sp: u32,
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
fn build_sample(
    pre: &Pre,
    game: usize,
    seed: u64,
    side: usize,
    kind: Kind,
    t_dec: u32,
    dec: u32,
    sp: u32,
    include_pc: bool,
    surv_fire: bool,
) -> Option<SampleBase> {
    let v = View {
        me: &pre.1.ps[side],
        opp: &pre.1.ps[1 - side],
        now: t_dec,
    };
    let mut probe = clone_bots(&pre.0);
    let sw = sw_of(&mut probe[side]);
    let mut cands = sw.candidates(&v);
    // Defensive: modefork records must never contain wait candidates (regardless of V3_VNET_WAIT).
    cands.retain(|c| c.1.plan.is_none());
    if surv_fire {
        for c in cands.iter_mut() {
            if c.1.mode == CandMode::Stack {
                c.1.dies = true;
            }
        }
    }
    let mut opts: Vec<ForkOpt> = Vec::new();
    match kind {
        Kind::NormalStart => {
            let normal = first_mode(&cands, CandMode::Normal)?;
            let start = first_mode(&cands, CandMode::StartStack)?;
            opts.push(ForkOpt { name: "normal", ci: normal, mv: cands[normal].0, mode: CandMode::Normal, pc_pieces: 0 });
            opts.push(ForkOpt { name: "start_stack", ci: start, mv: cands[start].0, mode: CandMode::StartStack, pc_pieces: 0 });
            if include_pc {
                if let Some(pc) = first_mode(&cands, CandMode::Pc) {
                    let pieces = bench::pc::plan_now(v.me, v.now).map_or(0, |pl| pl.pieces);
                    opts.push(ForkOpt { name: "pc", ci: pc, mv: cands[pc].0, mode: CandMode::Pc, pc_pieces: pieces });
                }
            }
        }
        Kind::StackStep => {
            let stack = first_mode(&cands, CandMode::Stack)?;
            let fire = first_mode(&cands, CandMode::Fire)?;
            let abort = first_mode(&cands, CandMode::Abort)?;
            opts.push(ForkOpt { name: "stack", ci: stack, mv: cands[stack].0, mode: CandMode::Stack, pc_pieces: 0 });
            opts.push(ForkOpt { name: "fire", ci: fire, mv: cands[fire].0, mode: CandMode::Fire, pc_pieces: 0 });
            opts.push(ForkOpt { name: "abort", ci: abort, mv: cands[abort].0, mode: CandMode::Abort, pc_pieces: 0 });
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
        sp,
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

/// Active target arrays for a score mode: `(scores, forked_targets)`.
/// Wdl: soft leaf WDL scores/targets; Near: hand-tuned near scores with empirical targets;
/// Emp: pure empirical near-horizon targets with S = p_kill_H - lambda * p_die_H.
fn active_targets_for(
    score: ScoreMode,
    forked_wdl: &[(usize, [f32; 3])],
    forked_emp: &[(usize, [f32; 3])],
    near_scores: &[f32],
    lambda: f32,
) -> (Vec<f32>, Vec<(usize, [f32; 3])>) {
    match score {
        ScoreMode::Wdl => (advantage_scores(forked_wdl, lambda), forked_wdl.to_vec()),
        ScoreMode::Near => (near_scores.to_vec(), forked_emp.to_vec()),
        ScoreMode::Emp => (advantage_scores(forked_emp, lambda), forked_emp.to_vec()),
    }
}

/// Boltzmann policy over explicit `(candidate_index, score)` pairs. Every entry not present in `scored` is
/// masked with `POLICY_MASK` (-1.0).
fn boltzmann_policy(n_cands: usize, scored: &[(usize, f32)], tau: f32) -> Vec<f32> {
    let mut policy = vec![POLICY_MASK; n_cands];
    if scored.is_empty() {
        return policy;
    }
    let scaled: Vec<f64> = scored.iter().map(|&(_, s)| s as f64 / tau as f64).collect();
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
    for (k, &(ci, _)) in scored.iter().enumerate() {
        if ci < n_cands {
            policy[ci] = e[k] as f32;
        }
    }
    policy
}

/// Soft WDL targets and Boltzmann policy over the forked candidates only. Every non-forked candidate gets
/// `cand_wdl = [-1, -1, -1]` and `POLICY_MASK` (-1.0).
fn target_arrays_with_scores(
    n_cands: usize,
    scored: &[(usize, f32)],
    cand_wdls: &[(usize, [f32; 3])],
    tau: f32,
) -> (Vec<f32>, Vec<f32>) {
    let mut cand_wdl = vec![-1.0f32; n_cands * 3];
    for &(ci, y) in cand_wdls {
        if ci >= n_cands {
            continue;
        }
        cand_wdl[3 * ci] = y[0];
        cand_wdl[3 * ci + 1] = y[1];
        cand_wdl[3 * ci + 2] = y[2];
    }
    let policy = boltzmann_policy(n_cands, scored, tau);
    (policy, cand_wdl)
}

/// Backwards-compatible WDL target helper (existing unit test calls this directly).
fn target_arrays(
    n_cands: usize,
    forked: &[(usize, [f32; 3])],
    lambda: f32,
    tau: f32,
) -> (Vec<f32>, Vec<f32>) {
    let scores = advantage_scores(forked, lambda);
    let scored: Vec<(usize, f32)> = forked
        .iter()
        .zip(scores.iter())
        .map(|(&(ci, _), &s)| (ci, s))
        .collect();
    target_arrays_with_scores(n_cands, &scored, forked, tau)
}

/// Evaluates one rollout branch and returns its near-horizon outcome (with exact or leaf WDL according to
/// `--score` / `--agree` gating).
fn rollout_one(
    pre: &Pre,
    sb: &SampleBase,
    opt: &ForkOpt,
    chance: u64,
    base_cfg: &MatchConfig,
    a: &Args,
    net: &Option<Arc<VNet>>,
    policy_net: &Option<Arc<VNet>>,
    scratch: &mut Scratch,
    stats: &SharedStats,
) -> RolloutOutcome {
    let mut bots = clone_bots(&pre.0);
    let mut st = pre.1.clone();
    st.tl = None;
    st.ps[sb.side].max_ren = -1;
    redraw_now(&mut st, chance);
    cap_bot_nodes(&mut bots[0], a.rollout_nodes);
    cap_bot_nodes(&mut bots[1], a.rollout_nodes);
    let hit = Arc::new(ForceHit::default());
    let pc_follow_left = Arc::new(AtomicU64::new(if opt.mode == CandMode::Pc {
        opt.pc_pieces.saturating_sub(1) as u64
    } else {
        0
    }));
    let after_dec = if a.policy_rollout {
        policy_net.as_ref().map(|pn| make_policy_chooser(pn, a))
    } else {
        None
    };
    {
        let sw = sw_of(&mut bots[sb.side]);
        sw.chooser = Some(Box::new(ForceCand {
            dec: sb.dec,
            mv: opt.mv,
            mode: opt.mode,
            cand_idx: opt.ci,
            hit: hit.clone(),
            pc_follow_left: pc_follow_left.clone(),
            after_dec,
            no_new_start: a.rollout_no_new_start,
        }));
        push_normal_skip_window(&mut sw.skip_at, sb.kind, opt.mode, sb.dec, a.normal_skip_n);
    }
    if a.rollout_pred_stride > 1
        || a.rollout_surv_min_h > 0
        || a.rollout_no_new_start
        || a.opp_pred_stride > 1
    {
        let allow_from = if sb.kind == Kind::NormalStart && opt.mode == CandMode::Normal {
            sb.dec.saturating_add(a.normal_skip_n)
        } else {
            sb.dec
        };
        for idx in 0..2 {
            let is_switch = bots[idx]
                .as_any_mut()
                .and_then(|x| x.downcast_mut::<Switch>())
                .is_some();
            if is_switch {
                let old = std::mem::replace(&mut bots[idx], Box::new(NoopBot));
                let (forced_dec, pred_allow_from, pred_stride, no_new_start) = if idx == sb.side {
                    (
                        Some(sb.dec),
                        allow_from,
                        a.rollout_pred_stride,
                        a.rollout_no_new_start,
                    )
                } else {
                    (None, 0, a.opp_pred_stride, false)
                };
                bots[idx] = Box::new(RolloutSwitch {
                    inner: old,
                    forced_dec,
                    pred_allow_from,
                    pred_stride,
                    surv_min_h: a.rollout_surv_min_h,
                    no_new_start,
                });
            }
        }
        debug_assert!(
            (0..2).all(|i| {
                !bots[i]
                    .as_any_mut()
                    .and_then(|x| x.downcast_mut::<Switch>())
                    .is_some()
            })
        );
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
    let follow_hits = hit.pc_follow_hits.load(Ordering::Relaxed);
    if calls == 0 {
        stats.forced_miss.fetch_add(1, Ordering::Relaxed);
    } else {
        stats.forced_exact.fetch_add(exact, Ordering::Relaxed);
        stats.forced_fallback.fetch_add(fallback, Ordering::Relaxed);
        stats.forced_miss.fetch_add(miss, Ordering::Relaxed);
    }
    if follow_hits > 0 {
        stats.pc_follow_hits.fetch_add(follow_hits, Ordering::Relaxed);
    }

    let d_atk = (st.ps[sb.side].attack_total as i32 - sb.base_attack.0 as i32)
        - (st.ps[1 - sb.side].attack_total as i32 - sb.base_attack.1 as i32);
    let me_proj_h = st.ps[sb.side].board.height_max().max(0) as u32
        + st.ps[sb.side].total_incoming();
    let opp_proj_h = st.ps[1 - sb.side].board.height_max().max(0) as u32
        + st.ps[1 - sb.side].total_incoming();
    let max_ren = st.ps[sb.side].max_ren;

    let mut killed_or_died: Option<bool> = None;
    let mut both_dead = false;
    let mut emp_wdl = [0.0, 1.0, 0.0];
    let mut leaf = false;
    let mut wdl = [0.0, 1.0, 0.0];
    if r.winner == Some(sb.side) {
        killed_or_died = Some(true);
        emp_wdl = [1.0, 0.0, 0.0];
        wdl = [1.0, 0.0, 0.0];
    } else if r.winner == Some(1 - sb.side) {
        killed_or_died = Some(false);
        emp_wdl = [0.0, 0.0, 1.0];
        wdl = [0.0, 0.0, 1.0];
    } else if !st.ps[sb.side].alive && !st.ps[1 - sb.side].alive {
        both_dead = true;
        emp_wdl = [0.0, 1.0, 0.0];
        wdl = [0.0, 1.0, 0.0];
    } else {
        // Both alive at t + H: leaf-evaluate only for WDL scoring or the dual-score control.
        leaf = true;
        if let Some(net) = net {
            if a.score == ScoreMode::Wdl || a.agree {
                let leaf_now = r.time_ms;
                let leaf_view = View {
                    me: &st.ps[sb.side],
                    opp: &st.ps[1 - sb.side],
                    now: leaf_now,
                };
                let leaf_tools = sw_of(&mut bots[sb.side]).encode_tools(&leaf_view, Default::default());
                let mut leaf_state = Vec::with_capacity(STATE);
                encode_state(leaf_view.me, leaf_view.opp, leaf_now, &leaf_tools, &mut leaf_state);
                let so = net.eval_state(&leaf_state, scratch);
                wdl = wdl_probs(&so.v_wdl);
            }
        }
    }

    RolloutOutcome {
        killed_or_died,
        both_dead,
        d_atk,
        me_proj_h,
        opp_proj_h,
        max_ren,
        wdl,
        emp_wdl,
        leaf,
        follow_hits,
    }
}

#[derive(Clone, Debug)]
struct PosStat {
    game: usize,
    dec: u32,
    t: u32,
    side: usize,
    kind: Kind,
    /// Observed production rule mode of this decision. Legacy sampling defaults to Normal for
    /// NormalStart and Stack for StackStep; `--boundary-sample` stores the exact observed rule
    /// (Normal/StartStack for Normal decisions, Stack/Fire/Abort for Stack decisions).
    rule_mode: CandMode,
    /// Production stack stop reason observed on the main-game step (`--boundary-sample` only; 0 otherwise).
    fire_stop_reason: u8,
    /// Opponent identity tag (`azdata::OPP_TAG_*`, bits 12..14 of Record.flags; 0 = unknown/legacy).
    opp_tag: u32,
    sp: u32,
    has_pc: bool,
    pc_follow_hits: u64,
    leaf: u64,
    futures: u64,
    elapsed: f64,
    scores0: Vec<f32>,
    scores1: Vec<f32>,
    ctrl_scores0: Vec<f32>,
    ctrl_scores1: Vec<f32>,
    near_futures: u64,
    near_kills: u64,
    near_dies: u64,
    near_alive: u64,
    near_abs_datk_sum: f64,
    near_me_danger_sum: f64,
    near_opp_danger_sum: f64,
    near_max_ren_sum: f64,
    /// Pass-0 per-option empirical counts aligned with the option order: [kills, dies, alive]
    /// (alive includes both-alive-at-horizon and simultaneous death).
    opt_emp: Vec<[u64; 3]>,
    /// Parallel option names (e.g. "normal", "start_stack", "pc", "stack", "fire", "abort").
    opt_names: Vec<&'static str>,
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
    policy_net: &Option<Arc<VNet>>,
    scratch: &mut Scratch,
    stats: &SharedStats,
    rule_opt: Option<CandMode>,
) -> GameEval {
    let passes: u32 = if a.agree { 2 } else { 1 };
    let n_cands = sb.cands.len();
    let ctrl_mode = if a.agree {
        match a.score {
            ScoreMode::Near if net.is_some() => Some(ScoreMode::Wdl),
            ScoreMode::Wdl => Some(ScoreMode::Near),
            // Emp control: Wdl when a VNet leaf was evaluated, otherwise Near on the exact same rollouts.
            ScoreMode::Emp if net.is_some() => Some(ScoreMode::Wdl),
            ScoreMode::Emp => Some(ScoreMode::Near),
            _ => None,
        }
    } else {
        None
    };
    let mut recs: Vec<Record> = Vec::new();
    let mut scores_by_pass: Vec<Vec<f32>> = Vec::new();
    let mut ctrl_scores_by_pass: Vec<Vec<f32>> = Vec::new();
    let mut opt_emp_pass0: Vec<[u64; 3]> = Vec::new();
    let mut leaf_total = 0u64;
    let mut futures_total = 0u64;
    let mut pc_follow_total = 0u64;
    let mut near_futures = 0u64;
    let mut near_kills = 0u64;
    let mut near_dies = 0u64;
    let mut near_alive = 0u64;
    let mut near_abs_datk_sum = 0.0f64;
    let mut near_me_danger_sum = 0.0f64;
    let mut near_opp_danger_sum = 0.0f64;
    let mut near_max_ren_sum = 0.0f64;
    let t0 = std::time::Instant::now();
    let k = a.k as u32;
    let inv = 1.0 / k as f64;
    for pass in 0..passes {
        let pb = pass_base(CHANCE_BASE, pass);
        let mut sum_wdl = vec![[0.0f64; 3]; n_cands];
        let mut sum_emp = vec![[0.0f64; 3]; n_cands];
        let mut sum_near = vec![0.0f64; n_cands];
        for f in 0..k {
            let cs = chance_seed(pb, sb.seed, sb.dec, f);
            for opt in &sb.opts {
                let o = rollout_one(pre, sb, opt, cs, base_cfg, a, net, policy_net, scratch, stats);
                pc_follow_total += o.follow_hits;
                let y = &mut sum_wdl[opt.ci];
                y[0] += o.wdl[0] as f64;
                y[1] += o.wdl[1] as f64;
                y[2] += o.wdl[2] as f64;
                let e = &mut sum_emp[opt.ci];
                e[0] += o.emp_wdl[0] as f64;
                e[1] += o.emp_wdl[1] as f64;
                e[2] += o.emp_wdl[2] as f64;
                sum_near[opt.ci] += near_score_one(&o, a) as f64;
                near_futures += 1;
                match o.killed_or_died {
                    Some(true) => near_kills += 1,
                    Some(false) => near_dies += 1,
                    None => {}
                }
                if o.leaf {
                    near_alive += 1;
                    near_abs_datk_sum += o.d_atk.abs() as f64;
                    near_me_danger_sum += terminal_danger(o.me_proj_h) as f64;
                    near_opp_danger_sum += terminal_danger(o.opp_proj_h) as f64;
                    leaf_total += 1;
                }
                near_max_ren_sum += o.max_ren.max(0) as f64;
                futures_total += 1;
            }
        }
        let forked_wdl: Vec<(usize, [f32; 3])> = sb
            .opts
            .iter()
            .map(|o| {
                let m = sum_wdl[o.ci];
                (o.ci, [(m[0] * inv) as f32, (m[1] * inv) as f32, (m[2] * inv) as f32])
            })
            .collect();
        let forked_emp: Vec<(usize, [f32; 3])> = sb
            .opts
            .iter()
            .map(|o| {
                let m = sum_emp[o.ci];
                (o.ci, [(m[0] * inv) as f32, (m[1] * inv) as f32, (m[2] * inv) as f32])
            })
            .collect();
        let near_scores: Vec<f32> = sb
            .opts
            .iter()
            .map(|o| (sum_near[o.ci] * inv) as f32)
            .collect();
        let wdl_scores = advantage_scores(&forked_wdl, a.lambda);
        let emp_scores = advantage_scores(&forked_emp, a.lambda);
        let (active_scores, active_wdls) = active_targets_for(
            a.score,
            &forked_wdl,
            &forked_emp,
            &near_scores,
            a.lambda,
        );
        scores_by_pass.push(active_scores.clone());
        if let Some(cm) = ctrl_mode {
            let cs = match cm {
                ScoreMode::Wdl => wdl_scores.clone(),
                ScoreMode::Near => near_scores.clone(),
                ScoreMode::Emp => emp_scores.clone(),
            };
            ctrl_scores_by_pass.push(cs);
        }
        if pass == 0 {
            opt_emp_pass0 = sb
                .opts
                .iter()
                .map(|o| {
                    let m = sum_emp[o.ci];
                    // sum_emp accumulates o.emp_wdl = [kill, alive, die]; store [kills, dies, alive].
                    [m[0].round() as u64, m[2].round() as u64, m[1].round() as u64]
                })
                .collect();
            let scored: Vec<(usize, f32)> = sb
                .opts
                .iter()
                .zip(active_scores.iter())
                .map(|(o, &s)| (o.ci, s))
                .collect();
            let (policy, cand_wdl) =
                target_arrays_with_scores(n_cands, &scored, &active_wdls, a.tau);
            let mut cands_flat = Vec::with_capacity(n_cands * CAND);
            for (_, ci) in &sb.cands {
                encode_cand(ci, &mut cands_flat);
            }
            let chosen = if let Some(rm) = rule_opt {
                sb.opts
                    .iter()
                    .find(|o| o.mode == rm)
                    .map(|o| o.ci as u32)
                    .unwrap_or_else(|| {
                        if active_scores.is_empty() {
                            sb.opts.first().map_or(0, |o| o.ci as u32)
                        } else {
                            sb.opts[argmax(&active_scores)].ci as u32
                        }
                    })
            } else if active_scores.is_empty() {
                sb.opts.first().map_or(0, |o| o.ci as u32)
            } else {
                sb.opts[argmax(&active_scores)].ci as u32
            };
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
    let ctrl_scores0 = ctrl_scores_by_pass.get(0).cloned().unwrap_or_default();
    let ctrl_scores1 = ctrl_scores_by_pass.get(1).cloned().unwrap_or_default();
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
            rule_mode: match sb.kind {
                Kind::NormalStart => CandMode::Normal,
                Kind::StackStep => CandMode::Stack,
            },
            fire_stop_reason: 0,
            opp_tag: azdata::OPP_TAG_UNKNOWN,
            sp: sb.sp,
            has_pc: sb.has_pc,
            pc_follow_hits: pc_follow_total,
            leaf: leaf_total,
            futures: futures_total,
            elapsed,
            scores0,
            scores1,
            ctrl_scores0,
            ctrl_scores1,
            near_futures,
            near_kills,
            near_dies,
            near_alive,
            near_abs_datk_sum,
            near_me_danger_sum,
            near_opp_danger_sum,
            near_max_ren_sum,
            opt_emp: opt_emp_pass0,
            opt_names: sb.opts.iter().map(|o| o.name).collect(),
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
    pc_positions: AtomicU64,
    pc_follow_hits: AtomicU64,
    policy_games: AtomicU64,
    policy_mode_overrides: AtomicU64,
}

/// Shard file path: `shard{:04}_s{:08x}_g{:06}-{:06}.azd` (existing naming: `first`/`last` are inclusive games).
fn shard_path(out_dir: &Path, shard: usize, seed0: u64, first: usize, last: usize) -> PathBuf {
    out_dir.join(format!(
        "shard{:04}_s{:08x}_g{:06}-{:06}.azd",
        shard, seed0, first, last
    ))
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
            let path = shard_path(&self.out_dir, shard, self.seed0, first, last.saturating_sub(1));
            // Atomic shard write: bytes to <path>.tmp, remove old <path> (Windows rename requirement), rename.
            let tmp = PathBuf::from(format!("{}.tmp", path.display()));
            let bytes = azdata::encode_file(&all);
            if let Err(e) = std::fs::write(&tmp, &bytes) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("write {}: {e}", tmp.display()));
            }
            if path.exists() {
                if let Err(e) = std::fs::remove_file(&path) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!("remove old {}: {e}", path.display()));
                }
            }
            if let Err(e) = std::fs::rename(&tmp, &path) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("rename {}: {e}", path.display()));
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

fn opp_spec_for(opp: &str, opp_weights: Option<&[(String, u32)]>, seed: u64) -> String {
    if let Some(ws) = opp_weights {
        let total: u32 = ws.iter().map(|(_, w)| *w).sum();
        debug_assert!(total > 0, "--opp-weights total weight must be > 0");
        let mut r = Rng::new(seed ^ 0x4d46_4d49_5800_0001).below(total) as u32;
        for (name, w) in ws {
            if r < *w {
                return name.clone();
            }
            r -= *w;
        }
        return ws
            .last()
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| DEFAULT_OPP.to_string());
    }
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

/// Exact production rule mode of a decision whose candidate-path `BranchInfo::ov` incremented:
/// returns the rule mode (the row `rm` with a new override count) mapped to `CandMode`.
fn ov_rule_mode(before: &[[u32; 7]; 7], after: &[[u32; 7]; 7]) -> Option<CandMode> {
    for rm in 0..7 {
        for cm in 0..7 {
            if after[rm][cm] > before[rm][cm] {
                return match rm {
                    0 => Some(CandMode::Normal),
                    1 => Some(CandMode::StartStack),
                    2 => Some(CandMode::Stack),
                    3 => Some(CandMode::Fire),
                    4 => Some(CandMode::Ren),
                    5 => Some(CandMode::Abort),
                    6 => Some(CandMode::Pc),
                    _ => None,
                };
            }
        }
    }
    None
}

fn run_game(
    g: usize,
    a: &Args,
    net: &Option<Arc<VNet>>,
    policy_net: &Option<Arc<VNet>>,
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
    let use_policy_main = policy_net.is_some()
        && Rng::new(seed ^ 0xDA66_E200_0000_0001).chance(a.policy_game_prob as f64);
    let (mut sw, _info) = make_switch(&a.me, 600, 99, None, max_h);
    // Production rules for the main game and for all rollouts (V3_VNET is only used for leaf evaluation).
    // With `--policy-vnet` the main game (with probability `--policy-game-prob`) installs the policy VNetChooser
    // on our side; otherwise chooser stays None (exact legacy behavior).
    let main_chooser: Option<Box<dyn ModeChooser>> = if use_policy_main {
        policy_net
            .as_ref()
            .map(|pn| Box::new(make_policy_chooser(pn, a)) as Box<dyn ModeChooser>)
    } else {
        None
    };
    sw.chooser = main_chooser;
    if use_policy_main {
        stats.policy_games.fetch_add(1, Ordering::Relaxed);
    }
    let opp_spec = opp_spec_for(&a.opp, a.opp_weights.as_deref(), seed);
    let opp_tag = azdata::opp_tag_from_spec(&opp_spec);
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
    let max_pc_limit = if a.kinds == Kinds::Stack || a.max_per_game == 0 {
        0
    } else {
        a.max_pc_per_game
    };
    let sample_cap = a.max_per_game.saturating_add(max_pc_limit);
    let mut plan = GameSamplePlan::new(
        seed,
        normal_limit,
        a.normal_t_min,
        a.normal_t_max,
        a.late_normal_min_t,
    );

    let mut normal_count = 0usize;
    let mut stack_count = 0usize;
    let mut pc_count = 0usize;
    let mut total = 0usize;
    let mut last_normal: Option<u32> = None;
    let mut last_stack_sp: Option<u32> = None;
    let mut last_pc_dec: Option<u32> = None;
    let mut prev_sp: u32 = 0;
    let mut evals: Vec<GameEval> = Vec::new();
    let mut finished: Option<MatchResult> = None;

    if a.max_per_game == 0 || (normal_limit == 0 && stack_limit == 0 && max_pc_limit == 0) {
        finished = Some(match_run(&mut bots, &cfg, &mut st, None).expect("match ends"));
    } else if a.boundary_sample {
        // 1-step retrospective boundary sampling: clone the main game right before a production decision,
        // execute exactly ONE decision step on the real main game, then label the clone with the observed
        // rule mode (Normal/StartStack for Normal decisions, Stack/Fire/Abort for Stack decisions).
        let start_rule_cap = if a.kinds != Kinds::Stack {
            a.start_rule_limit
        } else {
            0
        };
        let fire_rule_cap = if a.kinds != Kinds::Normal {
            a.fire_rule_limit
        } else {
            0
        };
        let mut regular_normal_count = 0usize;
        let mut start_rule_count = 0usize;
        let mut regular_stack_count = 0usize;
        let mut fire_rule_count = 0usize;
        let mut last_start_rule_dec: Option<u32> = None;
        let mut last_fire_rule_dec: Option<u32> = None;
        // Per-stack-cycle budgets (`--max-per-stack`) and randomized stack-height trigger (`--rand-stack-sp`).
        let mut reg_stack_seq: u32 = 0;
        let mut reg_stack_in_seq: usize = 0;
        let mut fire_stack_seq: u32 = 0;
        let mut fire_stack_in_seq: usize = 0;
        let mut stack_sp_rng = Rng::new(seed ^ 0x57AC_5900_0000_0001);
        let mut cur_sp_target: u32 = a.stack_min_sp;
        // Per-game deterministic early StartStack gate (`--early-start-prob`).
        let allow_early_start = a.early_start_prob >= 1.0
            || (a.early_start_prob > 0.0
                && Rng::new(seed ^ 0xEA51_57A7_0000_0001).chance(a.early_start_prob as f64));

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
            let mut step_res: Option<MatchResult> = None;
            if let Some(t_dec) = our_pending_t {
                if t_dec == t_min && t_dec.saturating_add(a.horizon_ms) <= cfg.time_cap_ms {
                    let cur_starts: u32 = sw_of(&mut bots[side]).info.lock().unwrap().starts;
                    let (mode, n_dec, sp) = {
                        let s = sw_of(&mut bots[side]);
                        (s.mode, s.n, s.sp)
                    };
                    // A new stack cycle starts whenever the main game's `starts` counter changes.
                    if cur_starts != reg_stack_seq {
                        reg_stack_seq = cur_starts;
                        reg_stack_in_seq = 0;
                        cur_sp_target = a.stack_min_sp + stack_sp_rng.below(5);
                    }
                    if cur_starts != fire_stack_seq {
                        fire_stack_seq = cur_starts;
                        fire_stack_in_seq = 0;
                    }
                    let reg_stack_ok = regular_stack_count < stack_limit
                        && (a.max_per_stack == 0 || reg_stack_in_seq < a.max_per_stack);
                    let fire_rule_ok = fire_rule_count < fire_rule_cap
                        && (a.max_per_stack == 0 || fire_stack_in_seq < a.max_per_stack);
                    // Opportunistic PC bonus (same defensiveness as the legacy sampler: V3_PC never
                    // runs in Normal rollouts, but the candidate list may still contain a Pc plan).
                    let pc_bonus_eligible = a.kinds != Kinds::Stack
                        && mode == Mode::Normal
                        && pc_count < max_pc_limit
                        && last_pc_dec.map_or(true, |d| n_dec >= d + 6)
                        && bench::pc::plan_now(&st.ps[side], t_dec).is_some();
                    let normal_snap = mode == Mode::Normal
                        && (pc_bonus_eligible
                            || (start_rule_count < start_rule_cap
                                && last_start_rule_dec.map_or(true, |d| n_dec >= d + 6)
                                && (t_dec >= a.normal_t_min || allow_early_start))
                            || (regular_normal_count < normal_limit
                                && regular_normal_count < plan.normal_targets.len()
                                && t_dec >= plan.normal_targets[regular_normal_count]
                                && last_normal.map_or(true, |d| n_dec >= d + 12)));
                    let stack_snap =
                        mode == Mode::Stack && sp >= 2 && (reg_stack_ok || fire_rule_ok);
                    let pre_snap: Option<Pre> = if normal_snap || stack_snap {
                        Some((clone_bots(&bots), clone_match_state_no_tl(&st)))
                    } else {
                        None
                    };
                    // Exactly one main-game decision step.
                    let ov_before = sw_of(&mut bots[side]).info.lock().unwrap().ov;
                    step_res = match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1)));
                    let (mode_after, stop_reason_after, stack_end_t_after, ov_after) = {
                        let s = sw_of(&mut bots[side]);
                        let i = s.info.lock().unwrap();
                        (s.mode, i.stop_reason, i.stack_end_t, i.ov)
                    };
                    let rule_ov = ov_rule_mode(&ov_before, &ov_after);
                    let rule_mode_after = if mode == Mode::Normal {
                        rule_ov.unwrap_or(if mode_after == Mode::Stack {
                            CandMode::StartStack
                        } else {
                            CandMode::Normal
                        })
                    } else {
                        rule_ov.unwrap_or(match mode_after {
                            Mode::Ren => CandMode::Fire,
                            Mode::Normal | Mode::Done => CandMode::Abort,
                            Mode::Stack => CandMode::Stack,
                        })
                    };
                    let fire_stop_reason: u8 =
                        if mode == Mode::Stack
                            && (mode_after == Mode::Ren || rule_mode_after == CandMode::Fire)
                            && stack_end_t_after == t_dec
                        {
                            stop_reason_after
                        } else if mode == Mode::Stack && mode_after == Mode::Ren {
                            stop_reason_after
                        } else {
                            0
                        };
                    let surv_fire = fire_stop_reason == 12;
                    if let Some(mut pre) = pre_snap {
                        // (kind, observed rule_mode, is_pc_bonus)
                        let mut take: Option<(Kind, CandMode, bool)> = None;
                        let rule_mode = rule_mode_after;
                        if mode == Mode::Normal {
                            if pc_bonus_eligible {
                                take = Some((Kind::NormalStart, rule_mode, true));
                            } else if rule_mode == CandMode::StartStack
                                && start_rule_count < start_rule_cap
                                && last_start_rule_dec.map_or(true, |d| n_dec >= d + 6)
                                && (t_dec >= a.normal_t_min || allow_early_start)
                            {
                                take = Some((Kind::NormalStart, rule_mode, false));
                            } else if rule_mode == CandMode::Normal
                                && regular_normal_count < normal_limit
                                && regular_normal_count < plan.normal_targets.len()
                                && t_dec >= plan.normal_targets[regular_normal_count]
                                && last_normal.map_or(true, |d| n_dec >= d + 12)
                            {
                                take = Some((Kind::NormalStart, rule_mode, false));
                            }
                        } else {
                            let well = sw_of(&mut pre.0[side]).stack.w.st_well as i32;
                            let hf = v3core::features::plan_floor(
                                &pre.1.ps[side].board,
                                4,
                                Some(well),
                            )
                            .hf;
                            let me_h = pre.1.ps[side].board.height_max();
                            // total_incoming() ALREADY includes pending; never add pending again.
                            let me_inc = pre.1.ps[side].total_incoming();
                            let stack_sp_trigger = if a.rand_stack_sp {
                                sp >= cur_sp_target || me_h >= 14 || me_inc >= 4
                            } else {
                                sp >= a.stack_min_sp || hf >= 5 || me_h >= 12 || me_inc >= 4
                            };
                            if matches!(rule_mode, CandMode::Fire | CandMode::Abort)
                                && fire_rule_ok
                                && last_fire_rule_dec.map_or(true, |d| n_dec >= d + 6)
                            {
                                take = Some((Kind::StackStep, rule_mode, false));
                            } else if rule_mode == CandMode::Stack
                                && reg_stack_ok
                                && stack_sp_trigger
                                && last_stack_sp.map_or(true, |s| sp >= s + 3)
                            {
                                take = Some((Kind::StackStep, rule_mode, false));
                            }
                        }
                        if let Some((kind, rule_mode, pc_bonus)) = take {
                            if let Some(sb) = build_sample(
                                &pre,
                                g,
                                seed,
                                side,
                                kind,
                                t_dec,
                                n_dec,
                                sp,
                                a.max_pc_per_game > 0,
                                surv_fire,
                            ) {
                                let mut ev =
                                    evaluate_sample(&pre, &sb, &cfg, a, net, policy_net, scratch, stats, Some(rule_mode));
                                ev.stat.rule_mode = rule_mode;
                                ev.stat.fire_stop_reason = fire_stop_reason;
                                ev.stat.opp_tag = opp_tag;
                                match kind {
                                    Kind::NormalStart => {
                                        if pc_bonus {
                                            pc_count += 1;
                                            last_pc_dec = Some(n_dec);
                                            last_normal = Some(n_dec);
                                        } else if rule_mode == CandMode::StartStack {
                                            start_rule_count += 1;
                                            last_start_rule_dec = Some(n_dec);
                                            last_normal = Some(n_dec);
                                        } else {
                                            regular_normal_count += 1;
                                            last_normal = Some(n_dec);
                                        }
                                    }
                                    Kind::StackStep => {
                                        if matches!(rule_mode, CandMode::Fire | CandMode::Abort) {
                                            fire_rule_count += 1;
                                            fire_stack_in_seq += 1;
                                            last_fire_rule_dec = Some(n_dec);
                                            last_stack_sp = Some(sp);
                                        } else {
                                            regular_stack_count += 1;
                                            reg_stack_in_seq += 1;
                                            last_stack_sp = Some(sp);
                                        }
                                    }
                                }
                                evals.push(ev);
                            }
                        }
                    }
                } else {
                    step_res = match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1)));
                }
            } else {
                step_res = match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1)));
            }
            if let Some(r) = step_res {
                finished = Some(r);
                break;
            }
            if regular_normal_count >= normal_limit
                && start_rule_count >= start_rule_cap
                && regular_stack_count >= stack_limit
                && fire_rule_count >= fire_rule_cap
                && pc_count >= max_pc_limit
            {
                finished = Some(match_run(&mut bots, &cfg, &mut st, None).expect("match ends"));
                break;
            }
        }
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
                if t_dec == t_min {
                    let (mode, n_dec, sp) = {
                        let s = sw_of(&mut bots[side]);
                        (s.mode, s.n, s.sp)
                    };
                    // Entering a fresh stack (or a new stack after an old one ended) draws a new height target.
                    if sp <= 1 || sp < prev_sp {
                        plan.next_sp_target = plan.draw_stack_target();
                    }
                    prev_sp = sp;
                    if total < sample_cap
                        && t_dec.saturating_add(a.horizon_ms) <= cfg.time_cap_ms
                    {
                        let mut kind_opt: Option<Kind> = None;
                        let mut pc_bonus = false;
                        let mut regular_stack_hit = false;
                        // Opportunistic Pc bonus sample (does not consume normal_limit).
                        if a.kinds != Kinds::Stack
                            && pc_count < max_pc_limit
                            && mode == Mode::Normal
                            && last_pc_dec.map_or(true, |d| n_dec >= d + 6)
                            && bench::pc::plan_now(&st.ps[side], t_dec).is_some()
                        {
                            kind_opt = Some(Kind::NormalStart);
                            pc_bonus = true;
                        }
                        if kind_opt.is_none()
                            && mode == Mode::Normal
                            && normal_count < normal_limit
                            && normal_count < plan.normal_targets.len()
                            && t_dec >= plan.normal_targets[normal_count]
                            && last_normal.map_or(true, |d| n_dec >= d + 12)
                        {
                            kind_opt = Some(Kind::NormalStart);
                        }
                        if kind_opt.is_none() && mode == Mode::Stack && stack_count < stack_limit && sp >= 2 {
                            let regular = sp >= plan.next_sp_target
                                && last_stack_sp.map_or(true, |s| sp >= s + 3);
                            let high_danger = sp >= 4
                                && (st.ps[side].board.height_max() >= 12
                                    || st.ps[side].pending + st.ps[side].total_incoming() >= 4)
                                && last_stack_sp.map_or(true, |s| sp >= s + 2);
                            if regular || high_danger {
                                kind_opt = Some(Kind::StackStep);
                                regular_stack_hit = regular;
                            }
                        }
                        if let Some(kind) = kind_opt {
                            let mut pre: Pre = (clone_bots(&bots), st.clone());
                            pre.1.tl = None;
                            if let Some(sb) = build_sample(
                                &pre,
                                g,
                                seed,
                                side,
                                kind,
                                t_dec,
                                n_dec,
                                sp,
                                a.max_pc_per_game > 0,
                                false,
                            ) {
                                let mut ev =
                                    evaluate_sample(&pre, &sb, &cfg, a, net, policy_net, scratch, stats, None);
                                ev.stat.opp_tag = opp_tag;
                                match kind {
                                    Kind::NormalStart => {
                                        if pc_bonus {
                                            pc_count += 1;
                                            last_pc_dec = Some(n_dec);
                                            last_normal = Some(n_dec);
                                        } else {
                                            normal_count += 1;
                                            last_normal = Some(n_dec);
                                        }
                                    }
                                    Kind::StackStep => {
                                        stack_count += 1;
                                        last_stack_sp = Some(sp);
                                        if regular_stack_hit {
                                            plan.next_sp_target = sp
                                                .saturating_add(3)
                                                .saturating_add(plan.stack_rng.below(3));
                                        }
                                    }
                                }
                                total += 1;
                                evals.push(ev);
                            }
                        }
                    }
                }
            }
            if normal_count >= normal_limit
                && stack_count >= stack_limit
                && pc_count >= max_pc_limit
            {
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
    // Telemetry: total mode-changing candidate overrides the policy chooser made on our side.
    {
        let ov = sw_of(&mut bots[side]).info.lock().unwrap().ov;
        let total: u64 = ov.iter().flatten().map(|&x| x as u64).sum();
        if total > 0 {
            stats.policy_mode_overrides.fetch_add(total, Ordering::Relaxed);
        }
    }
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
            rec.flags |= FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL | azdata::opp_tag_flag(opp_tag);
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
        if ev.stat.has_pc {
            stats.pc_positions.fetch_add(1, Ordering::Relaxed);
        }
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
    pc_positions: u64,
    pc_follow_hits: u64,
    shards_skipped: usize,
    skipped_games: usize,
    normal_t_median_s: f64,
    stack_sp_median: f64,
    stack_sp_max: u32,
    policy_games: u64,
    policy_mode_overrides: u64,
    shard_files: Vec<PathBuf>,
}

fn median_u32(v: &mut [u32]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_unstable();
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2] as f64
    } else {
        (v[n / 2 - 1] as f64 + v[n / 2] as f64) / 2.0
    }
}

fn run(a: &Args) -> Result<RunStats, String> {
    run_full(a).map(|(rs, _)| rs)
}

/// Same as `run`, additionally returning the sorted per-position log (used by unit tests).
fn run_full(a: &Args) -> Result<(RunStats, Vec<PosStat>), String> {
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
    let policy_net: Option<Arc<VNet>> = match &a.policy_vnet {
        Some(p) => Some(Arc::new(
            VNet::load(p.to_str().ok_or_else(|| format!("bad --policy-vnet path {:?}", p))?)
                .map_err(|e| format!("load policy vnet {}: {e}", p.display()))?,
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
    // Resume: before spawning workers, skip shards that already exist (unless --overwrite).
    let shard_games = a.shard_games.max(1);
    let n_shards = if a.games == 0 { 0 } else { (a.games + shard_games - 1) / shard_games };
    let mut skipped = vec![false; n_shards];
    let mut shards_skipped = 0usize;
    let mut skipped_games = 0usize;
    if !a.overwrite {
        for shard in 0..n_shards {
            let first = shard.saturating_mul(shard_games);
            let last_excl = ((shard + 1).saturating_mul(shard_games)).min(a.games);
            let path = shard_path(&a.out_dir, shard, a.seed0, first, last_excl.saturating_sub(1));
            if path.exists() {
                skipped[shard] = true;
                shards_skipped += 1;
                skipped_games += last_excl.saturating_sub(first);
            }
        }
    }
    let skipped = Arc::new(skipped);
    let next = Arc::new(AtomicUsize::new(0));
    let wall0 = std::time::Instant::now();
    let mut hs = Vec::new();
    for _ in 0..a.threads {
        let (a, net, policy_net, stats, poslog, sink, next, skipped) = (
            a.clone(),
            net.clone(),
            policy_net.clone(),
            stats.clone(),
            poslog.clone(),
            sink.clone(),
            next.clone(),
            skipped.clone(),
        );
        hs.push(std::thread::spawn(move || -> Result<(), String> {
            let mut scratch = Scratch::default();
            loop {
                let g = next.fetch_add(1, Ordering::SeqCst);
                if g >= a.games {
                    break;
                }
                if skipped
                    .get(g / a.shard_games.max(1))
                    .copied()
                    .unwrap_or(false)
                {
                    continue;
                }
                run_game(g, &a, &net, &policy_net, &stats, &poslog, &sink, &mut scratch)?;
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
    let pc_positions = stats.pc_positions.load(Ordering::Relaxed);
    let pc_follow_hits = stats.pc_follow_hits.load(Ordering::Relaxed);
    let mut log = poslog.lock().unwrap().clone();
    log.sort_by_key(|p| (p.game, p.dec, p.t, p.side));
    let mut normal_ts: Vec<u32> = log
        .iter()
        .filter(|p| p.kind == Kind::NormalStart)
        .map(|p| p.t)
        .collect();
    let mut stack_sps: Vec<u32> = log
        .iter()
        .filter(|p| p.kind == Kind::StackStep)
        .map(|p| p.sp)
        .collect();
    let normal_t_median_s = median_u32(&mut normal_ts) / 1000.0;
    let stack_sp_median = median_u32(&mut stack_sps);
    let stack_sp_max = stack_sps.iter().copied().max().unwrap_or(0);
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
    let policy_stats = if policy_net.is_some() {
        format!(
            " policy_games={} policy_rollout={} policy_mode_overrides={}",
            stats.policy_games.load(Ordering::Relaxed),
            if a.policy_rollout { 1 } else { 0 },
            stats.policy_mode_overrides.load(Ordering::Relaxed)
        )
    } else {
        String::new()
    };
    println!(
        "modefork score={} games={} positions={} records={} leaf_eval={}/{} ({:.1}%) wall_s={:.3} core_s_per_pos={:.4} core_s_per_pos_pass={:.4} forced_exact={} forced_fallback={} forced_miss={} pc_positions={} pc_follow_hits={} shards_skipped={} skipped_games={} normal_t_median_s={:.2} stack_sp_median={:.2} stack_sp_max={}{}",
        a.score.name(),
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
        pc_positions,
        pc_follow_hits,
        shards_skipped,
        skipped_games,
        normal_t_median_s,
        stack_sp_median,
        stack_sp_max,
        policy_stats,
    );
    print_near_stats(&log);
    print_emp_stats(&log, a.lambda);
    print_pair_stats(&log);
    print_clock_stats(&log);
    print_opp_stats(&log, a.lambda);
    if a.agree {
        print_agree(&log, a, net.is_some());
    }
    let rs = RunStats {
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
        pc_positions,
        pc_follow_hits,
        shards_skipped,
        skipped_games,
        normal_t_median_s,
        stack_sp_median,
        stack_sp_max,
        policy_games: stats.policy_games.load(Ordering::Relaxed),
        policy_mode_overrides: stats.policy_mode_overrides.load(Ordering::Relaxed),
        shard_files: files,
    };
    Ok((rs, log))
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

#[derive(Clone, Copy, Debug, Default)]
struct NearAgg {
    futures: u64,
    kills: u64,
    dies: u64,
    alive: u64,
    abs_datk: f64,
    me_danger: f64,
    opp_danger: f64,
    max_ren: f64,
}

fn near_agg(log: &[PosStat], kind: Option<Kind>) -> NearAgg {
    let mut agg = NearAgg::default();
    for p in log {
        if kind.map_or(false, |k| p.kind != k) {
            continue;
        }
        agg.futures += p.near_futures;
        agg.kills += p.near_kills;
        agg.dies += p.near_dies;
        agg.alive += p.near_alive;
        agg.abs_datk += p.near_abs_datk_sum;
        agg.me_danger += p.near_me_danger_sum;
        agg.opp_danger += p.near_opp_danger_sum;
        agg.max_ren += p.near_max_ren_sum;
    }
    agg
}

fn print_near_stats(log: &[PosStat]) {
    for (name, kind) in [
        ("normal_start", Some(Kind::NormalStart)),
        ("stack_step", Some(Kind::StackStep)),
        ("all", None),
    ] {
        let agg = near_agg(log, kind);
        if agg.futures == 0 {
            continue;
        }
        let f = agg.futures as f64;
        let al = agg.alive as f64;
        let mean_abs_datk = if agg.alive > 0 { agg.abs_datk / al } else { 0.0 };
        let mean_me_danger = if agg.alive > 0 { agg.me_danger / al } else { 0.0 };
        let mean_opp_danger = if agg.alive > 0 { agg.opp_danger / al } else { 0.0 };
        println!(
            "NEAR_STATS kind={} futures={} kill_pct={:.1} die_pct={:.1} alive_pct={:.1} mean_abs_datk={:.2} mean_me_danger={:.3} mean_opp_danger={:.3} mean_max_ren={:.2}",
            name,
            agg.futures,
            100.0 * agg.kills as f64 / f,
            100.0 * agg.dies as f64 / f,
            100.0 * agg.alive as f64 / f,
            mean_abs_datk,
            mean_me_danger,
            mean_opp_danger,
            agg.max_ren / f,
        );
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct PairDevStats {
    n: usize,
    pos0_pct: f64,
    neg0_pct: f64,
    tie0_pct: f64,
    pos_nontie_pct: f64,
    mean_d0: f64,
    std_d0: f64,
}

fn pair_dev_stats(d: &[f64]) -> PairDevStats {
    let n = d.len();
    if n == 0 {
        return PairDevStats::default();
    }
    let mut pos = 0usize;
    let mut neg = 0usize;
    let mut tie = 0usize;
    for &x in d {
        if x > 0.0 {
            pos += 1;
        } else if x < 0.0 {
            neg += 1;
        } else {
            tie += 1;
        }
    }
    let mean = d.iter().sum::<f64>() / n as f64;
    let var = d.iter().map(|&v| (v - mean) * (v - mean)).sum::<f64>() / n as f64;
    let nontie = pos + neg;
    let pos_nontie_pct = if nontie > 0 { 100.0 * pos as f64 / nontie as f64 } else { 0.0 };
    PairDevStats {
        n,
        pos0_pct: 100.0 * pos as f64 / n as f64,
        neg0_pct: 100.0 * neg as f64 / n as f64,
        tie0_pct: 100.0 * tie as f64 / n as f64,
        pos_nontie_pct,
        mean_d0: mean,
        std_d0: var.max(0.0).sqrt(),
    }
}

fn mode_rule_name(m: CandMode) -> &'static str {
    match m {
        CandMode::Normal => "Normal",
        CandMode::StartStack => "StartStack",
        CandMode::Stack => "Stack",
        CandMode::Fire => "Fire",
        CandMode::Ren => "Ren",
        CandMode::Abort => "Abort",
        CandMode::Pc => "Pc",
    }
}

fn matches_rule_filter(p: &PosStat, rule: &str) -> bool {
    match rule {
        "all" => true,
        "Fire_surv" => p.rule_mode == CandMode::Fire && p.fire_stop_reason == 12,
        "Fire_plan" => p.rule_mode == CandMode::Fire && p.fire_stop_reason == 13,
        other => mode_rule_name(p.rule_mode) == other,
    }
}

const NORMAL_RULE_FILTERS: [&str; 3] = ["all", "Normal", "StartStack"];
const STACK_RULE_FILTERS: [&str; 6] = ["all", "Stack", "Fire", "Abort", "Fire_surv", "Fire_plan"];

/// EMP_STATS lines: per `(kind, rule_filter)` group and per option, pass-0 empirical outcome counts.
fn emp_stats_lines(log: &[PosStat], lambda: f32) -> Vec<String> {
    let mut out = Vec::new();
    for (kind, kind_name, rules) in [
        (Kind::NormalStart, "normal_start", NORMAL_RULE_FILTERS.as_slice()),
        (Kind::StackStep, "stack_step", STACK_RULE_FILTERS.as_slice()),
    ] {
        for &rule in rules {
            let rows: Vec<&PosStat> = log
                .iter()
                .filter(|p| p.kind == kind && matches_rule_filter(p, rule))
                .collect();
            if rows.is_empty() {
                continue;
            }
            let mut order: Vec<&'static str> = Vec::new();
            let mut agg: HashMap<&'static str, [u64; 3]> = HashMap::new();
            for p in &rows {
                let n = p.opt_names.len().min(p.opt_emp.len());
                for j in 0..n {
                    let name = p.opt_names[j];
                    if !agg.contains_key(name) {
                        order.push(name);
                    }
                    let e = agg.entry(name).or_insert([0u64; 3]);
                    for c in 0..3 {
                        e[c] += p.opt_emp[j][c];
                    }
                }
            }
            for name in order {
                let c = agg.get(name).copied().unwrap_or([0; 3]);
                let (kills, dies, alive) = (c[0], c[1], c[2]);
                let futures = kills + dies + alive;
                let f = futures as f64;
                let (kp, dp, ap) = if futures > 0 {
                    (
                        100.0 * kills as f64 / f,
                        100.0 * dies as f64 / f,
                        100.0 * alive as f64 / f,
                    )
                } else {
                    (0.0, 0.0, 0.0)
                };
                let mean_s = if futures > 0 {
                    (kills as f64 - lambda as f64 * dies as f64) / f
                } else {
                    0.0
                };
                out.push(format!(
                    "EMP_STATS kind={kind_name} rule={rule} positions={} opt={name} futures={} kill_pct={:.1} die_pct={:.1} alive_pct={:.1} mean_s={:.4}",
                    rows.len(),
                    futures,
                    kp,
                    dp,
                    ap,
                    mean_s
                ));
            }
        }
    }
    out
}

fn print_emp_stats(log: &[PosStat], lambda: f32) {
    for line in emp_stats_lines(log, lambda) {
        println!("{line}");
    }
}

/// Rows for pass-0 reporting only (scores1 is not required: PAIR_STATS must work without --agree).
fn build_pass0_kind_rows(log: &[PosStat]) -> (Vec<KindRow<'_>>, Vec<KindRow<'_>>) {
    let normal_rows: Vec<KindRow> = log
        .iter()
        .filter_map(|p| {
            let n = if p.has_pc { 3 } else { 2 };
            if p.kind == Kind::NormalStart && p.scores0.len() >= n {
                Some(KindRow {
                    stat: p,
                    scores0: p.scores0[..n].to_vec(),
                    scores1: Vec::new(),
                })
            } else {
                None
            }
        })
        .collect();
    let stack_rows: Vec<KindRow> = log
        .iter()
        .filter_map(|p| {
            if p.kind == Kind::StackStep && p.scores0.len() >= 3 {
                Some(KindRow {
                    stat: p,
                    scores0: p.scores0[..3].to_vec(),
                    scores1: Vec::new(),
                })
            } else {
                None
            }
        })
        .collect();
    (normal_rows, stack_rows)
}

/// PAIR_STATS lines: pass-0 paired advantage statistics per (pair, rule_filter), unconditional (no --agree).
fn pair_stats_lines(log: &[PosStat]) -> Vec<String> {
    let (normal_rows, stack_rows) = build_pass0_kind_rows(log);
    let mut out = Vec::new();
    let groups: [(&str, &str, &[KindRow<'_>], usize, usize, &[&str]); 3] = [
        ("Start-Normal", "normal_start", &normal_rows, 0, 1, NORMAL_RULE_FILTERS.as_slice()),
        ("Fire-Stack", "stack_step", &stack_rows, 0, 1, &STACK_RULE_FILTERS[..3]),
        ("Abort-Stack", "stack_step", &stack_rows, 0, 2, &STACK_RULE_FILTERS[..4]),
    ];
    for (pair, _kind_name, rows, pair_a, pair_b, rules) in groups {
        for &rule in rules {
            let d: Vec<f64> = rows
                .iter()
                .filter(|r| matches_rule_filter(r.stat, rule))
                .map(|r| r.scores0[pair_b] as f64 - r.scores0[pair_a] as f64)
                .collect();
            let st = pair_dev_stats(&d);
            out.push(format!(
                "PAIR_STATS pair={pair} rule={rule} n={} pos0_pct={:.1} neg0_pct={:.1} tie0_pct={:.1} pos_nontie_pct={:.1} mean_d0={:.4} std_d0={:.4}",
                st.n, st.pos0_pct, st.neg0_pct, st.tie0_pct, st.pos_nontie_pct, st.mean_d0, st.std_d0
            ));
        }
        if pair == "Fire-Stack" {
            for &rule in &["Fire_surv", "Fire_plan"] {
                let d: Vec<f64> = rows
                    .iter()
                    .filter(|r| matches_rule_filter(r.stat, rule))
                    .map(|r| r.scores0[pair_b] as f64 - r.scores0[pair_a] as f64)
                    .collect();
                if d.is_empty() {
                    continue;
                }
                let st = pair_dev_stats(&d);
                out.push(format!(
                    "PAIR_STATS pair={pair} rule={rule} n={} pos0_pct={:.1} neg0_pct={:.1} tie0_pct={:.1} pos_nontie_pct={:.1} mean_d0={:.4} std_d0={:.4}",
                    st.n, st.pos0_pct, st.neg0_pct, st.tie0_pct, st.pos_nontie_pct, st.mean_d0, st.std_d0
                ));
            }
        }
    }
    out
}

fn print_pair_stats(log: &[PosStat]) {
    for line in pair_stats_lines(log) {
        println!("{line}");
    }
}

/// `CLOCK_STATS` lines: match-clock (< 30 s vs >= 30 s) distribution of the sampled positions, plus the
/// StartStack rule's < 5 s vs >= 5 s split.
fn clock_stats_lines(log: &[PosStat]) -> Vec<String> {
    let pct = |n: usize, total: usize| {
        if total > 0 {
            100.0 * n as f64 / total as f64
        } else {
            0.0
        }
    };
    let split = |pred: &dyn Fn(&PosStat) -> bool| {
        let (mut lt, mut ge) = (0usize, 0usize);
        for p in log.iter().filter(|p| pred(p)) {
            if p.t < 30_000 {
                lt += 1;
            } else {
                ge += 1;
            }
        }
        (lt, ge)
    };
    let mut out = Vec::new();
    let (lt, ge) = split(&|_| true);
    let total = lt + ge;
    out.push(format!(
        "CLOCK_STATS kind=all total={total} lt30={lt} ge30={ge} ge30_pct={:.1}",
        pct(ge, total)
    ));
    let (lt, ge) = split(&|p| p.kind == Kind::NormalStart);
    let total = lt + ge;
    let (mut sr_lt, mut sr_ge) = (0usize, 0usize);
    for p in log
        .iter()
        .filter(|p| p.kind == Kind::NormalStart && p.rule_mode == CandMode::StartStack)
    {
        if p.t < 5_000 {
            sr_lt += 1;
        } else {
            sr_ge += 1;
        }
    }
    out.push(format!(
        "CLOCK_STATS kind=normal_start total={total} lt30={lt} ge30={ge} ge30_pct={:.1} start_rule_lt5={sr_lt} start_rule_ge5={sr_ge}",
        pct(ge, total)
    ));
    let (lt, ge) = split(&|p| p.kind == Kind::StackStep);
    let total = lt + ge;
    out.push(format!(
        "CLOCK_STATS kind=stack_step total={total} lt30={lt} ge30={ge} ge30_pct={:.1}",
        pct(ge, total)
    ));
    out
}

fn print_clock_stats(log: &[PosStat]) {
    for line in clock_stats_lines(log) {
        println!("{line}");
    }
}

/// `OPP_COUNTS` + per-opponent-group (`ren` = switch|openren, `nonren` = prod|atk|strong) `OPP_EMP_STATS` /
/// `OPP_PAIR_STATS` lines, reusing the exact `emp_stats_lines` / `pair_stats_lines` logic on each group.
fn opp_stats_lines(log: &[PosStat], lambda: f32) -> Vec<String> {
    let (mut n_switch, mut n_prod, mut n_atk, mut n_openren, mut n_strong, mut n_unknown) =
        (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    for p in log {
        match p.opp_tag {
            azdata::OPP_TAG_SWITCH => n_switch += 1,
            azdata::OPP_TAG_PROD => n_prod += 1,
            azdata::OPP_TAG_ATK => n_atk += 1,
            azdata::OPP_TAG_OPENREN => n_openren += 1,
            azdata::OPP_TAG_STRONG => n_strong += 1,
            _ => n_unknown += 1,
        }
    }
    let total = log.len();
    let pct = |n: usize| {
        if total > 0 {
            100.0 * n as f64 / total as f64
        } else {
            0.0
        }
    };
    let ren = n_switch + n_openren;
    let nonren = n_prod + n_atk + n_strong;
    let mut out = vec![format!(
        "OPP_COUNTS switch={n_switch} prod={n_prod} atk={n_atk} openren={n_openren} strong={n_strong} unknown={n_unknown} ren_pct={:.1} nonren_pct={:.1}",
        pct(ren),
        pct(nonren)
    )];
    let groups: [(&str, fn(u32) -> bool); 2] = [
        ("ren", |tag| {
            tag == azdata::OPP_TAG_SWITCH || tag == azdata::OPP_TAG_OPENREN
        }),
        ("nonren", |tag| {
            tag == azdata::OPP_TAG_PROD || tag == azdata::OPP_TAG_ATK || tag == azdata::OPP_TAG_STRONG
        }),
    ];
    for (group, pred) in groups {
        let filtered: Vec<PosStat> = log.iter().filter(|p| pred(p.opp_tag)).cloned().collect();
        if filtered.is_empty() {
            continue;
        }
        for line in emp_stats_lines(&filtered, lambda) {
            let rest = line.strip_prefix("EMP_STATS ").unwrap_or(&line);
            out.push(format!("OPP_EMP_STATS opp_group={group} {rest}"));
        }
        for line in pair_stats_lines(&filtered) {
            let rest = line.strip_prefix("PAIR_STATS ").unwrap_or(&line);
            out.push(format!("OPP_PAIR_STATS opp_group={group} {rest}"));
        }
    }
    out
}

fn print_opp_stats(log: &[PosStat], lambda: f32) {
    for line in opp_stats_lines(log, lambda) {
        println!("{line}");
    }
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

#[derive(Clone, Copy, Debug, Default)]
struct PairAgreeStats {
    n: usize,
    pearson: Option<f64>,
    spearman: Option<f64>,
    sign_agree_pct: f64,
    pos0_pct: f64,
    margin05_n: usize,
    margin05_agree_pct: f64,
    mean_d0: f64,
    std_d0: f64,
}

fn pair_agree_stats(d0: &[f64], d1: &[f64]) -> PairAgreeStats {
    let n = d0.len().min(d1.len());
    if n == 0 {
        return PairAgreeStats::default();
    }
    let x = &d0[..n];
    let y = &d1[..n];
    let mut sign_same = 0usize;
    let mut pos0 = 0usize;
    let mut margin_n = 0usize;
    let mut margin_same = 0usize;
    for i in 0..n {
        let a = x[i];
        let b = y[i];
        if (a > 0.0 && b > 0.0) || (a < 0.0 && b < 0.0) || (a == 0.0 && b == 0.0) {
            sign_same += 1;
        }
        if a > 0.0 {
            pos0 += 1;
        }
        if a.abs() >= 0.05 {
            margin_n += 1;
            if (a > 0.0 && b > 0.0) || (a < 0.0 && b < 0.0) {
                margin_same += 1;
            }
        }
    }
    let mean = x.iter().sum::<f64>() / n as f64;
    let var = x.iter().map(|&v| (v - mean) * (v - mean)).sum::<f64>() / n as f64;
    PairAgreeStats {
        n,
        pearson: pearson(x, y),
        spearman: spearman(x, y),
        sign_agree_pct: 100.0 * sign_same as f64 / n as f64,
        pos0_pct: 100.0 * pos0 as f64 / n as f64,
        margin05_n: margin_n,
        margin05_agree_pct: if margin_n > 0 {
            100.0 * margin_same as f64 / margin_n as f64
        } else {
            0.0
        },
        mean_d0: mean,
        std_d0: var.max(0.0).sqrt(),
    }
}

fn fmt_opt(x: Option<f64>) -> String {
    match x {
        Some(v) if v.is_finite() => format!("{v:.4}"),
        _ => "nan".into(),
    }
}

fn build_kind_rows(log: &[PosStat], ctrl: bool) -> (Vec<KindRow<'_>>, Vec<KindRow<'_>>, Vec<KindRow<'_>>) {
    let normal_rows: Vec<KindRow> = log
        .iter()
        .filter_map(|p| {
            let (s0, s1) = if ctrl {
                (&p.ctrl_scores0, &p.ctrl_scores1)
            } else {
                (&p.scores0, &p.scores1)
            };
            let n = if p.has_pc { 3 } else { 2 };
            if p.kind == Kind::NormalStart && s0.len() >= n && s1.len() >= n {
                Some(KindRow {
                    stat: p,
                    scores0: s0[..n].to_vec(),
                    scores1: s1[..n].to_vec(),
                })
            } else {
                None
            }
        })
        .collect();
    let stack_rows: Vec<KindRow> = log
        .iter()
        .filter_map(|p| {
            let (s0, s1) = if ctrl {
                (&p.ctrl_scores0, &p.ctrl_scores1)
            } else {
                (&p.scores0, &p.scores1)
            };
            if p.kind == Kind::StackStep && s0.len() >= 3 && s1.len() >= 3 {
                Some(KindRow {
                    stat: p,
                    scores0: s0[..3].to_vec(),
                    scores1: s1[..3].to_vec(),
                })
            } else {
                None
            }
        })
        .collect();
    let pc_rows: Vec<KindRow> = normal_rows
        .iter()
        .filter(|r| r.stat.has_pc)
        .map(|r| KindRow {
            stat: r.stat,
            scores0: r.scores0.clone(),
            scores1: r.scores1.clone(),
        })
        .collect();
    (normal_rows, stack_rows, pc_rows)
}

fn print_pair_agree(score: &str, pair: &str, rows: &[KindRow], pair_a: usize, pair_b: usize) {
    let mut d0 = Vec::with_capacity(rows.len());
    let mut d1 = Vec::with_capacity(rows.len());
    for r in rows {
        d0.push(r.scores0[pair_b] as f64 - r.scores0[pair_a] as f64);
        d1.push(r.scores1[pair_b] as f64 - r.scores1[pair_a] as f64);
    }
    let st = pair_agree_stats(&d0, &d1);
    println!(
        "AGREE_PAIR score={score} pair={pair} n={} pearson_r={} spearman_rho={} sign_agree_pct={:.1} pos0_pct={:.1} margin05_n={} margin05_agree_pct={:.1} mean_d0={:.4} std_d0={:.4}",
        st.n,
        fmt_opt(st.pearson),
        fmt_opt(st.spearman),
        st.sign_agree_pct,
        st.pos0_pct,
        st.margin05_n,
        st.margin05_agree_pct,
        st.mean_d0,
        st.std_d0,
    );
}

/// Per-rule AGREE_PAIR: same key=value format as the overall AGREE_PAIR line, with the rule filter appended.
fn print_pair_agree_rule(
    score: &str,
    pair: &str,
    rule: &str,
    rows: &[KindRow],
    pair_a: usize,
    pair_b: usize,
) {
    let filtered: Vec<&KindRow> = rows
        .iter()
        .filter(|r| rule == "all" || mode_rule_name(r.stat.rule_mode) == rule)
        .collect();
    if filtered.is_empty() {
        return;
    }
    let mut d0 = Vec::with_capacity(filtered.len());
    let mut d1 = Vec::with_capacity(filtered.len());
    for r in filtered {
        d0.push(r.scores0[pair_b] as f64 - r.scores0[pair_a] as f64);
        d1.push(r.scores1[pair_b] as f64 - r.scores1[pair_a] as f64);
    }
    let st = pair_agree_stats(&d0, &d1);
    println!(
        "AGREE_PAIR score={score} pair={pair} n={} pearson_r={} spearman_rho={} sign_agree_pct={:.1} pos0_pct={:.1} margin05_n={} margin05_agree_pct={:.1} mean_d0={:.4} std_d0={:.4} rule={rule}",
        st.n,
        fmt_opt(st.pearson),
        fmt_opt(st.spearman),
        st.sign_agree_pct,
        st.pos0_pct,
        st.margin05_n,
        st.margin05_agree_pct,
        st.mean_d0,
        st.std_d0,
    );
}

fn print_mode_block(log: &[PosStat], a: &Args, mode: ScoreMode, ctrl: bool) {
    let (normal_rows, stack_rows, pc_rows) = build_kind_rows(log, ctrl);
    let score = mode.name();
    print_kind_agree("normal_start", &normal_rows, &[(0, 1)], a, score);
    print_kind_agree("stack_step", &stack_rows, &[(0, 1), (0, 2)], a, score);
    print_kind_agree("pc", &pc_rows, &[(0, 2)], a, score);
    print_pair_agree(score, "Start-Normal", &normal_rows, 0, 1);
    print_pair_agree(score, "Fire-Stack", &stack_rows, 0, 1);
    print_pair_agree(score, "Abort-Stack", &stack_rows, 0, 2);
    for rule in ["Normal", "StartStack"] {
        print_pair_agree_rule(score, "Start-Normal", rule, &normal_rows, 0, 1);
    }
    for rule in ["Stack", "Fire"] {
        print_pair_agree_rule(score, "Fire-Stack", rule, &stack_rows, 0, 1);
    }
    for rule in ["Stack", "Abort"] {
        print_pair_agree_rule(score, "Abort-Stack", rule, &stack_rows, 0, 2);
    }
    if !pc_rows.is_empty() {
        print_pair_agree(score, "Pc-Normal", &pc_rows, 0, 2);
    }
}

fn print_agree(log: &[PosStat], a: &Args, have_net: bool) {
    print_mode_block(log, a, a.score, false);
    let have_ctrl = log
        .iter()
        .any(|p| !p.ctrl_scores0.is_empty() && !p.ctrl_scores1.is_empty());
    if have_ctrl {
        let ctrl_mode = match a.score {
            ScoreMode::Near => ScoreMode::Wdl,
            ScoreMode::Wdl => ScoreMode::Near,
            // Same pair as evaluate_sample: Wdl when a VNet was available (leaf control), else Near.
            ScoreMode::Emp => {
                if have_net {
                    ScoreMode::Wdl
                } else {
                    ScoreMode::Near
                }
            }
        };
        print_mode_block(log, a, ctrl_mode, true);
    }
}

/// `pairs` are the (opt_0, opt_1) indices of the advantage pairs of the kind (pc uses Pc - Normal; stack_step is the
/// flattened `[S(fire) - S(stack), S(abort) - S(stack)]`). Top-1 is over all options in the row's score vector
/// (2-way for normal_start without Pc, 3-way for stack_step and pc rows).
fn print_kind_agree(
    kind: &str,
    rows: &[KindRow],
    pairs: &[(usize, usize)],
    a: &Args,
    score: &str,
) {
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
        "AGREE score={score} kind={kind} positions={} leaf_eval_pct={:.1} core_s_per_pos={:.4} core_s_per_pos_pass={:.4} pearson_r={} spearman_rho={} top1_agree_pct={:.1} top1_margin05_n={} top1_margin05_agree_pct={:.1} (lambda={} tau={})",
        acc.n,
        leaf_pct,
        core,
        if a.agree { core / 2.0 } else { core },
        fmt_opt(pr),
        fmt_opt(sr),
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
    use v3core::game::PlayerState;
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

    /// Simple fast legal-move bot for PC continuation tests (keeps the opponent alive without search).
    struct FirstMoveBot;
    impl Bot for FirstMoveBot {
        fn name(&self) -> String {
            "first".into()
        }
        fn choose(&mut self, v: &View) -> Option<Move> {
            let mut ms = Vec::new();
            gen_moves(
                &v.me.board,
                v.me.current,
                v.me.hold,
                v.me.queue.first().copied(),
                true,
                &mut ms,
            );
            ms.into_iter().min_by_key(|m| (m.time_ms, m.inputs))
        }
        fn box_clone(&self) -> Box<dyn Bot> {
            Box::new(FirstMoveBot)
        }
    }

    /// Tests that mutate `v3core::cfg` globals must run one at a time.
    static CFG_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    const TEST_CFG_KEYS: &[&str] = &[
        "V3_FC_THETA", "V3_THETA", "V3_PLAN", "V3_PLANW", "V3_PRED", "V3_PRED_THR",
        "V3_PRED_THR_RE", "V3_PRED_THR_LATE", "V3_REUSE", "V3_TIMECAP", "V3_MAXH", "V3_VNET",
        "V3_VNET_WAIT", "V3_VNET_SCOPE", "V3_SURV", "V3_TRIG", "V3_TRIG_MIN", "V3_FIRE", "V3_STARTS",
        "V3_PC", "V3_NFORK", "V3_ABORT", "V3_SVETO", "V3_CAND_STACK_NODES", "V3_CAND_STACK_K",
        "V3_CAND_ABORT_NODES", "V3_RETRIG", "V3_REXEC", "V3_REND", "V3_PC_NODES", "V3_PC_LINES",
        "V3_PC_DBG",
    ];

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

    fn prepare_test_cfg() -> Vec<(String, Option<String>)> {
        let saved = save_cfg(TEST_CFG_KEYS);
        for k in TEST_CFG_KEYS {
            v3core::cfg::set(k, None);
        }
        v3core::cfg::set(
            "V3_FC_THETA",
            Some(include_str!("../../../runs/tune5/theta_snap_0850.json").trim()),
        );
        saved
    }

    #[test]
    fn stratified_sampling_covers_midgame_and_varied_sp() {
        let mut slot0 = Vec::new();
        let mut slot1 = Vec::new();
        let mut stack_targets = Vec::new();
        for seed in 0..50u64 {
            let plan = GameSamplePlan::new(seed, 2, 5_000, 150_000, 0);
            assert_eq!(plan.normal_targets.len(), 2);
            let t0 = plan.normal_targets[0];
            let t1 = plan.normal_targets[1];
            assert!(t0 >= 5_000 && t0 <= 35_000, "seed {seed}: slot0 {t0}");
            assert!(t1 >= 35_000 && t1 <= 150_000, "seed {seed}: slot1 {t1}");
            assert!(t0 <= t1, "targets must be sorted: seed {seed} {t0} > {t1}");
            slot0.push(t0);
            slot1.push(t1);
            let sp = plan.next_sp_target;
            assert!((2..=6).contains(&sp), "seed {seed}: initial stack target {sp}");
            stack_targets.push(sp);
        }
        // Slot 0 stays in the early window; slot 1 covers the mid/late game with mean > 60 s.
        assert!(slot0.iter().all(|&t| (5_000..=35_000).contains(&t)));
        let mean1 = slot1.iter().map(|&t| t as f64).sum::<f64>() / slot1.len() as f64;
        assert!(mean1 > 60_000.0, "slot1 mean {mean1} ms is not midgame");
        assert!(slot1.iter().all(|&t| (35_000..=150_000).contains(&t)));
        assert!(*slot1.iter().min().unwrap() < 60_000 && *slot1.iter().max().unwrap() > 130_000,
            "slot1 does not span [35s,150s]: min {} max {}",
            slot1.iter().min().unwrap(), slot1.iter().max().unwrap());
        // Initial stack targets vary across 2..=6 instead of always 2.
        assert!(stack_targets.iter().all(|&s| (2..=6).contains(&s)));
        assert!(stack_targets.iter().any(|&s| s != 2), "stack targets are constant 2");
        let distinct: std::collections::BTreeSet<u32> = stack_targets.iter().copied().collect();
        assert!(distinct.len() >= 4, "stack targets cover too few values: {distinct:?}");
    }

    #[test]
    fn normal_skip_n_populates_skip_at_window() {
        let mut skip = Vec::new();
        push_normal_skip_window(&mut skip, Kind::NormalStart, CandMode::Normal, 10, 6);
        assert_eq!(skip, vec![10, 11, 12, 13, 14, 15]);
        // Idempotent / deduplicated.
        push_normal_skip_window(&mut skip, Kind::NormalStart, CandMode::Normal, 10, 6);
        assert_eq!(skip, vec![10, 11, 12, 13, 14, 15]);
        let mut overlap = vec![12u32];
        push_normal_skip_window(&mut overlap, Kind::NormalStart, CandMode::Normal, 10, 6);
        assert_eq!(overlap, vec![12, 10, 11, 13, 14, 15]);
        // n = 1 is the old one-decision behavior; n = 0 pushes nothing.
        let mut one = Vec::new();
        push_normal_skip_window(&mut one, Kind::NormalStart, CandMode::Normal, 7, 1);
        assert_eq!(one, vec![7]);
        let mut zero = Vec::new();
        push_normal_skip_window(&mut zero, Kind::NormalStart, CandMode::Normal, 7, 0);
        assert!(zero.is_empty());
        // StartStack and Pc branches must not touch the skip window.
        for mode in [CandMode::StartStack, CandMode::Pc] {
            let mut s = Vec::new();
            push_normal_skip_window(&mut s, Kind::NormalStart, mode, 10, 6);
            assert!(s.is_empty(), "{mode:?} must not push skip_at");
        }
        // StackStep never uses the Normal skip window.
        let mut st = Vec::new();
        push_normal_skip_window(&mut st, Kind::StackStep, CandMode::Normal, 10, 6);
        assert!(st.is_empty());
    }

    #[test]
    fn force_cand_continues_multi_piece_pc() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        let (mut sw, _info) = make_switch("own1", 600, 99, None, 20);
        sw.chooser = None;
        let mut bots: [Box<dyn Bot>; 2] = [Box::new(sw), Box::new(FirstMoveBot)];
        let cfg = MatchConfig {
            preview: 5,
            time_cap_ms: 20_000,
            seed: 0x1234_5678,
            start: None,
            reseed: None,
        };
        let mut st = match_start(&mut bots, &cfg);
        // 2-row board with a 4-column gap on the left; O, O fills it and clears both rows.
        let mut me = PlayerState::new(424242, 5);
        me.board.rows[0] = 0b1111110000;
        me.board.rows[1] = 0b1111110000;
        me.current = Piece::O;
        me.queue = vec![Piece::O, Piece::T, Piece::I, Piece::L, Piece::J];
        me.hold = None;
        st.ps[0] = me;
        let pl = bench::pc::plan_now(&st.ps[0], 0).expect("2-piece PC plan exists");
        assert_eq!(pl.pieces, 2, "expected a 2-piece PC");
        let hit = Arc::new(ForceHit::default());
        let follow_left = Arc::new(AtomicU64::new(pl.pieces.saturating_sub(1) as u64));
        {
            let sw = sw_of(&mut bots[0]);
            sw.chooser = Some(Box::new(ForceCand {
                dec: 0,
                mv: pl.first,
                mode: CandMode::Pc,
                cand_idx: 0,
                hit: hit.clone(),
                pc_follow_left: follow_left.clone(),
                after_dec: None,
                no_new_start: false,
            }));
        }
        // Step decision by decision until the board empties (before the third piece is planned).
        let mut pause = 0u32;
        let mut completed = false;
        for _ in 0..1000 {
            if match_run(&mut bots, &cfg, &mut st, Some(pause)).is_some() {
                break;
            }
            if st.ps[0].pieces >= 2 && st.ps[0].board.height_max() == 0 {
                completed = true;
                break;
            }
            let pend = pending_players(&st);
            if pend.is_empty() {
                let _ = match_run(&mut bots, &cfg, &mut st, None);
                break;
            }
            let t_min = pend.iter().map(|p| p.1).min().unwrap_or(0);
            pause = t_min.saturating_add(1);
        }
        let follow_hits = hit.pc_follow_hits.load(Ordering::Relaxed);
        assert!(follow_hits >= 1, "ForceCand followed 0 PC continuations (pieces {} height {})",
            st.ps[0].pieces, st.ps[0].board.height_max());
        assert!(completed, "PC did not complete: pieces {} height {} follow_hits {}",
            st.ps[0].pieces, st.ps[0].board.height_max(), follow_hits);
        assert_eq!(st.ps[0].board.height_max(), 0, "board not empty after PC");
        assert_eq!(st.ps[0].pieces, 2, "expected exactly two pieces for the PC");
        restore_cfg(&saved);
    }

    #[test]
    fn atomic_shard_resume_and_overwrite() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        v3core::cfg::set("V3_TIMECAP", Some("3000"));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/modefork_tests")
            .join(format!("shard_resume_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |out: PathBuf, overwrite: bool| Args {
            games: 2,
            threads: 1,
            seed0: 7,
            out_dir: out,
            me: "own1".into(),
            opp: DEFAULT_OPP.into(),
            vnet: None,
            k: 1,
            horizon_ms: 500,
            rollout_nodes: 100,
            max_per_game: 1,
            kinds: Kinds::Both,
            lambda: 3.0,
            tau: 0.15,
            agree: false,
            shard_games: 1,
            allow_bare_env: true,
            normal_skip_n: 6,
            max_pc_per_game: 0,
            normal_t_min: 0,
            normal_t_max: 0,
            overwrite,
            score: ScoreMode::Near,
            near_atk_w: 0.40,
            near_atk_scale: 20.0,
            near_me_danger_w: 0.60,
            near_opp_danger_w: 0.25,
            near_ren_w: 0.0,
            rollout_pred_stride: 4,
            rollout_surv_min_h: 10,
            rollout_no_new_start: false,
            opp_pred_stride: 1,
            boundary_sample: false,
            start_rule_limit: 1,
            fire_rule_limit: 1,
            stack_min_sp: 5,
            max_per_stack: 0,
            early_start_prob: 1.0,
            late_normal_min_t: 0,
            rand_stack_sp: false,
            opp_weights: None,
            policy_vnet: None,
            policy_scope: CandScope::Mode,
            policy_lambda: 10.0,
            policy_eps: 0.15,
            policy_max_dloss: 0.0,
            policy_game_prob: 1.0,
            policy_rollout: false,
        };
        let r1 = run(&mk(root.clone(), false)).expect("first shard run");
        assert_eq!(r1.shards_skipped, 0);
        let mut shards: Vec<PathBuf> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect();
        // No leftover .tmp files.
        assert!(
            shards.iter().all(|p| !p.to_string_lossy().ends_with(".tmp")),
            "leftover .tmp shard: {shards:?}"
        );
        shards.retain(|p| p.extension().map_or(false, |x| x == "azd"));
        shards.sort();
        assert_eq!(shards.len(), 2, "expected 2 shards, got {shards:?}");
        let orig0 = std::fs::read(&shards[0]).unwrap();
        let orig1 = std::fs::read(&shards[1]).unwrap();
        assert!(!orig0.is_empty() && !orig1.is_empty());
        // Sentinel into shard 0; remove shard 1 so the next run has exactly one skipped shard.
        let sentinel = b"MODE_FORK_SENTINEL_DO_NOT_TOUCH".to_vec();
        std::fs::write(&shards[0], &sentinel).unwrap();
        std::fs::remove_file(&shards[1]).unwrap();
        // Re-run without --overwrite: shard 0 untouched/skipped, shard 1 regenerated.
        let r2 = run(&mk(root.clone(), false)).expect("resume shard run");
        assert_eq!(r2.shards_skipped, 1, "existing shard 0 must be skipped");
        assert_eq!(r2.skipped_games, 1);
        assert_eq!(std::fs::read(&shards[0]).unwrap(), sentinel, "shard 0 was modified on resume");
        assert_eq!(std::fs::read(&shards[1]).unwrap(), orig1, "regenerated shard 1 differs");
        assert!(std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .all(|e| !e.path().to_string_lossy().ends_with(".tmp")));
        // Re-run with --overwrite: both shards rewritten deterministically to the original bytes.
        let r3 = run(&mk(root.clone(), true)).expect("overwrite shard run");
        assert_eq!(r3.shards_skipped, 0, "--overwrite must not skip");
        assert_eq!(std::fs::read(&shards[0]).unwrap(), orig0, "shard 0 not rewritten deterministically");
        assert_eq!(std::fs::read(&shards[1]).unwrap(), orig1, "shard 1 not rewritten deterministically");
        assert!(std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .all(|e| !e.path().to_string_lossy().ends_with(".tmp")));
        let _ = std::fs::remove_dir_all(&root);
        restore_cfg(&saved);
    }

    #[test]
    fn smoke_fork_with_random_vnet_writes_valid_azd_v2() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
            normal_skip_n: 6,
            max_pc_per_game: 1,
            normal_t_min: 5_000,
            normal_t_max: 150_000,
            overwrite: false,
            score: ScoreMode::Wdl,
            near_atk_w: 0.40,
            near_atk_scale: 20.0,
            near_me_danger_w: 0.60,
            near_opp_danger_w: 0.25,
            near_ren_w: 0.0,
            rollout_pred_stride: 1,
            rollout_surv_min_h: 0,
            rollout_no_new_start: false,
            opp_pred_stride: 1,
            boundary_sample: false,
            start_rule_limit: 1,
            fire_rule_limit: 1,
            stack_min_sp: 5,
            max_per_stack: 0,
            early_start_prob: 1.0,
            late_normal_min_t: 0,
            rand_stack_sp: false,
            opp_weights: None,
            policy_vnet: None,
            policy_scope: CandScope::Mode,
            policy_lambda: 10.0,
            policy_eps: 0.15,
            policy_max_dloss: 0.0,
            policy_game_prob: 1.0,
            policy_rollout: false,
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
                off += 28 + 4 * N_AUX + 4 * STATE;
                // Defensive wait stripping: every encoded candidate must have WaitKind::None.
                let cand_start = off;
                let wait_off = CAND - (v3core::encode::WAIT_KINDS + 3);
                for ci in 0..n_cands {
                    let base = cand_start + ci * CAND * 4 + wait_off * 4;
                    let wait: Vec<f32> = (0..v3core::encode::WAIT_KINDS)
                        .map(|k| f32::from_le_bytes(b[base + 4 * k..base + 4 * k + 4].try_into().unwrap()))
                        .collect();
                    assert_eq!(
                        wait,
                        vec![1.0, 0.0, 0.0, 0.0, 0.0],
                        "candidate {ci} leaked a wait candidate: {wait:?}"
                    );
                }
                off += 4 * n_cands * CAND;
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

    fn near_test_args(out_dir: PathBuf, vnet: Option<PathBuf>) -> Args {
        Args {
            games: 2,
            threads: 2,
            seed0: 1,
            out_dir,
            me: "own1".into(),
            opp: DEFAULT_OPP.into(),
            vnet,
            k: 2,
            horizon_ms: 2000,
            rollout_nodes: 400,
            max_per_game: 4,
            kinds: Kinds::Both,
            lambda: 3.0,
            tau: 0.15,
            agree: true,
            shard_games: 50,
            allow_bare_env: true,
            normal_skip_n: 6,
            max_pc_per_game: 0,
            normal_t_min: 5_000,
            normal_t_max: 150_000,
            overwrite: false,
            score: ScoreMode::Near,
            near_atk_w: 0.40,
            near_atk_scale: 20.0,
            near_me_danger_w: 0.60,
            near_opp_danger_w: 0.25,
            near_ren_w: 0.0,
            rollout_pred_stride: 4,
            rollout_surv_min_h: 10,
            rollout_no_new_start: false,
            opp_pred_stride: 1,
            boundary_sample: false,
            start_rule_limit: 1,
            fire_rule_limit: 1,
            stack_min_sp: 5,
            max_per_stack: 0,
            early_start_prob: 1.0,
            late_normal_min_t: 0,
            rand_stack_sp: false,
            opp_weights: None,
            policy_vnet: None,
            policy_scope: CandScope::Mode,
            policy_lambda: 10.0,
            policy_eps: 0.15,
            policy_max_dloss: 0.0,
            policy_game_prob: 1.0,
            policy_rollout: false,
        }
    }

    fn shard_files(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map_or(false, |x| x == "azd"))
            .collect();
        v.sort();
        v
    }

    fn assert_shards_eq(a: &[PathBuf], b: &[PathBuf]) {
        let na: Vec<String> = a
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        let nb: Vec<String> = b
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(na, nb, "shard file names differ");
        for (pa, pb) in a.iter().zip(b.iter()) {
            assert_eq!(
                std::fs::read(pa).unwrap(),
                std::fs::read(pb).unwrap(),
                "shard bytes differ: {} vs {}",
                pa.display(),
                pb.display()
            );
        }
    }

    fn check_near_shard(path: &Path) {
        let (fmt, enc, st, ca, naux, _, nrec) = read_azd(path);
        assert_eq!(fmt, 2);
        assert_eq!(fmt, azdata::FORMAT_VERSION);
        assert_eq!(enc, v3core::encode::ENCODE_VERSION);
        assert_eq!(st as usize, STATE);
        assert_eq!(ca as usize, CAND);
        assert_eq!(naux as usize, N_AUX);
        assert!(nrec > 0, "empty shard {}", path.display());
        let b = std::fs::read(path).unwrap();
        let mut off = azdata::HEADER_BYTES;
        while off < b.len() {
            let n_cands = u32::from_le_bytes(b[off..off + 4].try_into().unwrap()) as usize;
            let flags = u32::from_le_bytes(b[off + 8..off + 12].try_into().unwrap());
            assert!(flags & FLAG_LABEL_VALID != 0);
            assert!(flags & FLAG_HAS_CAND_WDL != 0);
            off += 28 + 4 * N_AUX + 4 * STATE + 4 * n_cands * CAND;
            let policy: Vec<f32> = (0..n_cands)
                .map(|i| f32::from_le_bytes(b[off + 4 * i..off + 4 * i + 4].try_into().unwrap()))
                .collect();
            off += 4 * n_cands;
            let wdl: Vec<f32> = (0..n_cands * 3)
                .map(|i| f32::from_le_bytes(b[off + 4 * i..off + 4 * i + 4].try_into().unwrap()))
                .collect();
            off += 12 * n_cands;
            let unmasked: Vec<usize> = (0..n_cands).filter(|&i| policy[i] >= 0.0).collect();
            assert!(unmasked.len() >= 2, "need at least 2 forked candidates");
            let psum: f32 = unmasked.iter().map(|&i| policy[i]).sum();
            assert!((psum - 1.0).abs() < 1e-4, "policy sum {psum}");
            for i in 0..n_cands {
                if policy[i] < 0.0 {
                    assert_eq!(policy[i], -1.0);
                    assert_eq!(&wdl[3 * i..3 * i + 3], &[-1.0, -1.0, -1.0]);
                } else {
                    assert!(policy[i] <= 1.0);
                    for k in 0..3 {
                        let x = wdl[3 * i + k];
                        assert!((0.0..=1.0).contains(&x), "cand_wdl[{i},{k}] = {x}");
                    }
                    let s: f32 = wdl[3 * i..3 * i + 3].iter().sum();
                    assert!((s - 1.0).abs() < 1e-4, "cand_wdl row sum {s}");
                }
            }
        }
        assert_eq!(off, b.len(), "trailing bytes in {}", path.display());
    }

    #[test]
    fn near_score_formula_bounds_and_asymmetry() {
        let args = near_test_args(PathBuf::new(), None);
        let base = RolloutOutcome {
            killed_or_died: Some(true),
            both_dead: false,
            d_atk: 0,
            me_proj_h: 0,
            opp_proj_h: 0,
            max_ren: -1,
            wdl: [0.0, 1.0, 0.0],
            emp_wdl: [0.0, 1.0, 0.0],
            leaf: false,
            follow_hits: 0,
        };
        assert_eq!(near_score_one(&base, &args), 1.0);
        let die = RolloutOutcome { killed_or_died: Some(false), ..base };
        assert_eq!(near_score_one(&die, &args), -args.lambda);
        assert_eq!(near_score_one(&die, &args), -3.0);
        let both = RolloutOutcome {
            killed_or_died: None,
            both_dead: true,
            ..base
        };
        assert_eq!(near_score_one(&both, &args), 0.0);

        let alive_prefix = RolloutOutcome {
            killed_or_died: None,
            both_dead: false,
            wdl: [0.0, 1.0, 0.0],
            emp_wdl: [0.0, 1.0, 0.0],
            leaf: true,
            ..base
        };
        let best = RolloutOutcome {
            d_atk: 1000,
            me_proj_h: 0,
            opp_proj_h: 30,
            max_ren: 0,
            ..alive_prefix
        };
        let sbest = near_score_one(&best, &args);
        assert!(sbest < 1.0, "best alive {sbest} must be < kill 1.0");
        assert!(
            (sbest - (args.near_atk_w + args.near_opp_danger_w)).abs() < 1e-5,
            "best alive {sbest}"
        );
        let worst = RolloutOutcome {
            d_atk: -1000,
            me_proj_h: 30,
            opp_proj_h: 0,
            max_ren: 0,
            ..alive_prefix
        };
        let sworst = near_score_one(&worst, &args);
        assert!(sworst > -args.lambda, "worst alive {sworst} must be > -lambda");
        assert!(
            (sworst + (args.near_atk_w + args.near_me_danger_w)).abs() < 1e-5,
            "worst alive {sworst}"
        );

        for h in 0..=12 {
            assert_eq!(terminal_danger(h), 0.0, "h={h}");
        }
        assert!((terminal_danger(16) - 0.16).abs() < 1e-6);
        for h in 22..=40 {
            assert_eq!(terminal_danger(h), 1.0, "h={h}");
        }

        let mut ren_args = args.clone();
        ren_args.near_ren_w = 0.1;
        let ren0 = RolloutOutcome { max_ren: 15, ..alive_prefix };
        let no_ren = RolloutOutcome { max_ren: 0, ..alive_prefix };
        assert_eq!(
            near_score_one(&RolloutOutcome { max_ren: 15, ..alive_prefix }, &args),
            near_score_one(&no_ren, &args)
        );
        assert!(
            (near_score_one(&ren0, &ren_args) - near_score_one(&no_ren, &ren_args) - 0.1).abs()
                < 1e-6
        );
        assert!(
            (near_score_one(&RolloutOutcome { max_ren: 20, ..alive_prefix }, &ren_args)
                - near_score_one(&no_ren, &ren_args)
                - 0.1)
                .abs()
                < 1e-6
        );
        assert!(
            (near_score_one(&RolloutOutcome { max_ren: -3, ..alive_prefix }, &ren_args)
                - near_score_one(&no_ren, &ren_args))
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn pair_agree_stats_math() {
        let d0 = [0.10, -0.20, 0.0, 0.04, -0.05];
        let d1 = [0.20, -0.10, 0.0, 0.06, 0.05];
        let st = pair_agree_stats(&d0, &d1);
        assert_eq!(st.n, 5);
        assert!((st.pearson.unwrap() - 0.9006481664890555).abs() < 1e-9);
        assert!((st.spearman.unwrap() - 0.9).abs() < 1e-12);
        assert!((st.sign_agree_pct - 80.0).abs() < 1e-12);
        assert!((st.pos0_pct - 40.0).abs() < 1e-12);
        assert_eq!(st.margin05_n, 3);
        assert!((st.margin05_agree_pct - 200.0 / 3.0).abs() < 1e-9);
        assert!((st.mean_d0 + 0.022).abs() < 1e-12);
        assert!((st.std_d0 - 0.10166612021711069).abs() < 1e-12);
        // Zero/zero is a sign agreement, but is excluded from the |d0| >= 0.05 filter.
        let t = pair_agree_stats(&[0.0, 0.0, 0.1], &[0.0, 0.2, 0.1]);
        assert_eq!(t.n, 3);
        assert!((t.sign_agree_pct - 200.0 / 3.0).abs() < 1e-9);
        assert!((t.pos0_pct - 100.0 / 3.0).abs() < 1e-9);
        assert_eq!(t.margin05_n, 1);
        assert_eq!(t.margin05_agree_pct, 100.0);
        // Degenerate and tie cases do not panic and yield nan correlations.
        let e = pair_agree_stats(&[], &[]);
        assert_eq!(e.n, 0);
        assert!(e.pearson.is_none() && e.spearman.is_none());
        assert_eq!(e.margin05_agree_pct, 0.0);
        let tie = pair_agree_stats(&[1.0, 1.0, 1.0], &[1.0, 1.0, 1.0]);
        assert!((tie.sign_agree_pct - 100.0).abs() < 1e-12);
        assert!((tie.mean_d0 - 1.0).abs() < 1e-12);
        assert!(tie.std_d0.abs() < 1e-12);
        assert!(tie.pearson.is_none() && tie.spearman.is_none());
    }

    #[test]
    fn rollout_switch_gating_and_restore() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        let (mut sw, _info) = make_switch("own1", 600, 99, None, 20);
        sw.chooser = None;
        sw.mode = Mode::Normal;
        sw.n = 3;
        let mut rs = RolloutSwitch {
            inner: Box::new(sw),
            forced_dec: Some(3),
            pred_allow_from: 10,
            pred_stride: 4,
            surv_min_h: 10,
            no_new_start: false,
        };
        // A separate Switch is inspected by `should_suppress` so the wrapper's inner borrow does not
        // collide with the immutable `&self` call; the wrapper around the first switch is exercised below.
        let (mut gate_sw, _info2) = make_switch("own1", 600, 99, None, 20);
        gate_sw.chooser = None;
        let mk_players = |me_h: usize, me_pending: u32, opp_h: usize, opp_ren: i32| {
            let mut me = PlayerState::new(11, 5);
            for y in 0..me_h {
                me.board.rows[y] = 0x3ff;
            }
            me.pending = me_pending;
            let mut opp = PlayerState::new(12, 5);
            for y in 0..opp_h {
                opp.board.rows[y] = 0x3ff;
            }
            opp.ren = opp_ren;
            (me, opp)
        };
        let (me, opp) = mk_players(0, 0, 0, -1);
        let v = View { me: &me, opp: &opp, now: 1000 };
        {
            gate_sw.mode = Mode::Normal;
            gate_sw.n = 3;
            assert!(rs.should_suppress(&gate_sw, &v), "forced decision must suppress");
            rs.forced_dec = None;
            gate_sw.skip_at = vec![5];
            gate_sw.n = 5;
            assert!(rs.should_suppress(&gate_sw, &v), "skip_at decision must suppress");
            gate_sw.skip_at.clear();
            gate_sw.n = 10;
            assert!(!rs.should_suppress(&gate_sw, &v), "n == pred_allow_from");
            gate_sw.n = 14;
            assert!(!rs.should_suppress(&gate_sw, &v), "n == pred_allow_from + 4");
            for n in [11u32, 12, 13] {
                gate_sw.n = n;
                assert!(rs.should_suppress(&gate_sw, &v), "strided Normal n={n}");
            }
        }
        // Mode::Stack gating at the default surv_min_h = 10.
        gate_sw.mode = Mode::Stack;
        {
            gate_sw.sp = 3;
            let (me, opp) = mk_players(8, 0, 5, -1);
            let v = View { me: &me, opp: &opp, now: 1000 };
            assert!(rs.should_suppress(&gate_sw, &v), "low safe stack, quiet opponent");
        }
        {
            gate_sw.sp = 3;
            let (me, opp) = mk_players(14, 0, 0, -1);
            let v = View { me: &me, opp: &opp, now: 1000 };
            assert!(!rs.should_suppress(&gate_sw, &v), "height >= surv_min_h+4 always runs");
            gate_sw.sp = 4;
            assert!(!rs.should_suppress(&gate_sw, &v), "height >= surv_min_h+4 regardless sp");
        }
        {
            gate_sw.sp = 3;
            let (me, opp) = mk_players(8, 0, 5, 0);
            let v = View { me: &me, opp: &opp, now: 1000 };
            assert!(!rs.should_suppress(&gate_sw, &v), "opponent RENing always runs V3_SURV");
        }
        {
            let (me, opp) = mk_players(11, 0, 5, -1);
            let v = View { me: &me, opp: &opp, now: 1000 };
            gate_sw.sp = 3;
            assert!(rs.should_suppress(&gate_sw, &v), "moderate height odd sp suppresses");
            gate_sw.sp = 4;
            assert!(!rs.should_suppress(&gate_sw, &v), "moderate height even sp runs");
            rs.surv_min_h = 0;
            gate_sw.sp = 3;
            assert!(!rs.should_suppress(&gate_sw, &v), "surv_min_h == 0 disables Stack gating");
            rs.surv_min_h = 10;
        }
        // Choose / choose_action through the wrapper restore surv_off to false.
        {
            let (me, opp) = mk_players(0, 0, 0, -1);
            let v = View { me: &me, opp: &opp, now: 1000 };
            {
                let sw = sw_of(&mut rs.inner);
                sw.mode = Mode::Normal;
                sw.skip_at = vec![sw.n];
                sw.surv_off = false;
            }
            let _ = rs.choose(&v);
            assert!(!sw_of(&mut rs.inner).surv_off, "choose leaked surv_off=true");
            {
                let sw = sw_of(&mut rs.inner);
                sw.mode = Mode::Normal;
                sw.skip_at = vec![sw.n];
                sw.surv_off = false;
            }
            let _ = rs.choose_action(&v);
            assert!(!sw_of(&mut rs.inner).surv_off, "choose_action leaked surv_off=true");
        }
        restore_cfg(&saved);
    }

    #[test]
    fn near_mode_smoke_no_vnet_and_dual_score_control() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/modefork_tests")
            .join(format!("near_smoke_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        let dir_c = root.join("c");
        let vnet_path = root.join("random_v3_s1.az");
        std::fs::write(&vnet_path, v3core::vnet::random_v3_bytes(1)).unwrap();

        let ra = run(&near_test_args(dir_a.clone(), None)).expect("near run a");
        assert!(ra.positions > 0, "no positions sampled");
        assert_eq!(ra.records, ra.positions, "one pass-0 record per sampled position");
        assert_eq!(ra.pc_positions, 0, "PC forks must be dropped when max_pc_per_game == 0");
        assert_eq!(ra.forced_miss, 0, "forced candidate misses");
        let fa = shard_files(&dir_a);
        assert!(!fa.is_empty(), "no .azd shard written");
        for p in &fa {
            check_near_shard(p);
        }

        let rb = run(&near_test_args(dir_b.clone(), None)).expect("near run b");
        assert_eq!(ra.positions, rb.positions);
        assert_eq!(ra.records, rb.records);
        let fb = shard_files(&dir_b);
        assert_shards_eq(&fa, &fb);

        let rc = run(&near_test_args(dir_c.clone(), Some(vnet_path.clone())))
            .expect("near dual-score control run");
        assert!(rc.positions > 0);
        assert!(rc.leaf_rate > 0.0, "control leaf evaluations did not run: {}", rc.leaf_rate);
        assert_eq!(rc.positions, ra.positions);
        assert_eq!(rc.records, ra.records);
        let fc = shard_files(&dir_c);
        assert!(!fc.is_empty());
        for p in &fc {
            check_near_shard(p);
        }
        assert_shards_eq(&fa, &fc);

        let _ = std::fs::remove_dir_all(&root);
        restore_cfg(&saved);
    }

    #[test]
    fn horizon_guard_skips_truncated_positions() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        v3core::cfg::set("V3_TIMECAP", Some("2000"));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/modefork_tests")
            .join(format!("horizon_guard_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut args = near_test_args(root.clone(), None);
        args.games = 1;
        args.threads = 1;
        args.seed0 = 7;
        args.k = 1;
        args.horizon_ms = 2500;
        args.rollout_nodes = 100;
        args.max_per_game = 1;
        args.normal_t_min = 0;
        args.normal_t_max = 0;
        args.agree = false;
        let r = run(&args).expect("horizon guard run");
        assert_eq!(r.positions, 0, "truncated position was sampled");
        assert_eq!(r.records, 0, "truncated position wrote a record");
        let _ = std::fs::remove_dir_all(&root);
        restore_cfg(&saved);
    }

    fn kv_map(line: &str) -> HashMap<String, String> {
        line.split_whitespace()
            .filter_map(|tok| tok.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect()
    }

    #[test]
    fn emp_score_matches_kill_minus_lambda_die_and_no_leaf_vnet() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/modefork_tests")
            .join(format!("emp_smoke_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        let dir_c = root.join("c");
        let vnet_path = root.join("random_v3_s1.az");
        std::fs::write(&vnet_path, v3core::vnet::random_v3_bytes(1)).unwrap();
        assert_eq!(ScoreMode::parse("emp").unwrap(), ScoreMode::Emp);
        assert_eq!(ScoreMode::Emp.name(), "emp");
        // Synthetic non-degenerate check: Emp uses forked_emp as targets and S = p_kill - lambda*p_die.
        let sw = vec![(0usize, [1.0, 0.0, 0.0]), (2usize, [0.0, 0.0, 1.0])];
        let se = vec![(0usize, [0.5, 0.25, 0.25]), (2usize, [0.25, 0.25, 0.5])];
        let sn = vec![0.1f32, 0.2f32];
        let (scores, wdls) = active_targets_for(ScoreMode::Emp, &sw, &se, &sn, 3.0);
        assert_eq!(wdls, se, "Emp cand_wdl must be forked_emp");
        assert!((scores[0] - (0.5 - 3.0 * 0.25)).abs() < 1e-6, "emp score[0]={}", scores[0]);
        assert!((scores[1] - (0.25 - 3.0 * 0.5)).abs() < 1e-6, "emp score[1]={}", scores[1]);
        let (n_scores, n_wdls) = active_targets_for(ScoreMode::Near, &sw, &se, &sn, 3.0);
        assert_eq!(n_scores, sn);
        assert_eq!(n_wdls, se);
        let (w_scores, w_wdls) = active_targets_for(ScoreMode::Wdl, &sw, &se, &sn, 3.0);
        assert_eq!(w_wdls, sw);
        assert!((w_scores[0] - 1.0).abs() < 1e-6 && (w_scores[1] + 3.0).abs() < 1e-6);

        let mut args_a = near_test_args(dir_a.clone(), None);
        args_a.k = 1;
        args_a.score = ScoreMode::Emp;
        args_a.agree = true;
        let (ra, log) = run_full(&args_a).expect("emp agree run");
        assert!(ra.positions > 0, "no positions sampled");
        assert_eq!(ra.records, ra.positions, "one pass-0 record per sampled position");
        assert_eq!(ra.forced_miss, 0, "forced candidate misses");
        // AGREE control for emp without vnet is ScoreMode::Near on the exact same rollouts.
        assert!(!log.is_empty());
        for p in &log {
            assert_eq!(
                p.ctrl_scores0.len(),
                p.scores0.len(),
                "Near control block must cover every forked option"
            );
            assert!(!p.scores1.is_empty(), "AGREE must compute pass 1");
        }
        // Shard targets: cand_wdl == forked_emp and policy == softmax((p_kill - lambda*p_die)/tau).
        for p in &shard_files(&dir_a) {
            let b = std::fs::read(p).unwrap();
            let mut off = azdata::HEADER_BYTES;
            let mut nrec = 0usize;
            while off < b.len() {
                let n_cands = u32::from_le_bytes(b[off..off + 4].try_into().unwrap()) as usize;
                let flags = u32::from_le_bytes(b[off + 8..off + 12].try_into().unwrap());
                assert!(flags & FLAG_HAS_CAND_WDL != 0);
                off += 28 + 4 * N_AUX + 4 * STATE + 4 * n_cands * CAND;
                let policy: Vec<f32> = (0..n_cands)
                    .map(|i| f32::from_le_bytes(b[off + 4 * i..off + 4 * i + 4].try_into().unwrap()))
                    .collect();
                off += 4 * n_cands;
                let wdl: Vec<f32> = (0..n_cands * 3)
                    .map(|i| f32::from_le_bytes(b[off + 4 * i..off + 4 * i + 4].try_into().unwrap()))
                    .collect();
                off += 12 * n_cands;
                let valid: Vec<usize> = (0..n_cands).filter(|&i| policy[i] >= 0.0).collect();
                assert!(valid.len() >= 2, "need at least 2 forked candidates");
                let mut scores = Vec::new();
                for &i in &valid {
                    let y = [wdl[3 * i], wdl[3 * i + 1], wdl[3 * i + 2]];
                    let s = y[0] - args_a.lambda * y[2];
                    scores.push(s as f64);
                    assert!(
                        (y[0] + y[1] + y[2] - 1.0).abs() < 1e-4,
                        "forked cand_wdl row must sum to 1"
                    );
                }
                let tau = args_a.tau as f64;
                let m = scores.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                let exps: Vec<f64> = scores.iter().map(|&s| ((s - m) / tau).exp()).collect();
                let z: f64 = exps.iter().sum();
                for (j, &ci) in valid.iter().enumerate() {
                    let want = (exps[j] / z) as f32;
                    assert!(
                        (policy[ci] - want).abs() < 1e-4,
                        "emp policy mismatch: {} vs {}",
                        policy[ci],
                        want
                    );
                }
                for i in 0..n_cands {
                    if policy[i] < 0.0 {
                        assert_eq!(&wdl[3 * i..3 * i + 3], &[-1.0, -1.0, -1.0]);
                    }
                }
                nrec += 1;
            }
            assert!(nrec > 0);
            assert_eq!(off, b.len());
        }
        // With --score emp (no --agree) the leaf VNet is not used: output must be bit-identical with or
        // without --vnet (the leaf is only evaluated for Wdl score or the AGREE Wdl control).
        let mut args_b = args_a.clone();
        args_b.out_dir = dir_b.clone();
        args_b.agree = false;
        args_b.vnet = Some(vnet_path.clone());
        let mut args_c = args_a.clone();
        args_c.out_dir = dir_c.clone();
        args_c.agree = false;
        args_c.vnet = None;
        let rb = run(&args_b).expect("emp vnet run");
        let rc = run(&args_c).expect("emp no-vnet run");
        assert_eq!(rb.positions, rc.positions);
        assert_eq!(rb.records, rc.records);
        assert_shards_eq(&shard_files(&dir_b), &shard_files(&dir_c));

        let _ = std::fs::remove_dir_all(&root);
        restore_cfg(&saved);
    }

    #[test]
    fn rollout_no_new_start_blocks_normal_starts_only() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        let mk_players = |me_h: usize, me_pending: u32, opp_h: usize, opp_ren: i32| {
            let mut me = PlayerState::new(11, 5);
            for y in 0..me_h {
                me.board.rows[y] = 0x3ff;
            }
            me.pending = me_pending;
            let mut opp = PlayerState::new(12, 5);
            for y in 0..opp_h {
                opp.board.rows[y] = 0x3ff;
            }
            opp.ren = opp_ren;
            (me, opp)
        };
        let (me, opp) = mk_players(0, 0, 0, -1);
        let v = View { me: &me, opp: &opp, now: 1000 };

        let (mut sw, _info) = make_switch("own1", 600, 99, None, 20);
        sw.chooser = None;
        let rs = RolloutSwitch {
            inner: Box::new(sw),
            forced_dec: None,
            pred_allow_from: 0,
            pred_stride: 1,
            surv_min_h: 0,
            no_new_start: true,
        };
        // OUR side: no_new_start suppresses every Mode::Normal decision regardless of n / skip_at / stride.
        sw = make_switch("own1", 600, 99, None, 20).0;
        sw.chooser = None;
        {
            let mut sw = sw;
            sw.mode = Mode::Normal;
            for n in [0u32, 1, 5, 50, 500] {
                sw.n = n;
                assert!(rs.should_suppress(&sw, &v), "Normal n={n} must suppress V3_PRED");
            }
            // surv_off always wins (returns false = no extra suppression needed).
            sw.surv_off = true;
            assert!(!rs.should_suppress(&sw, &v), "surv_off short-circuit must stay first");
            sw.surv_off = false;
            // Mode::Stack must NOT be suppressed when surv_min_h == 0 (V3_SURV=2 and V3_PLAN stay intact).
            sw.mode = Mode::Stack;
            for sp in [0u32, 1, 2, 3, 5, 10] {
                sw.sp = sp;
                sw.n = sp;
                assert!(!rs.should_suppress(&sw, &v), "Stack sp={sp} must not be suppressed");
            }
        }
        // Opponent side: no_new_start stays false and opp_pred_stride applies independently.
        let (mut opp_sw, _info) = make_switch("own1", 600, 99, None, 20);
        opp_sw.chooser = None;
        let opp_rs = RolloutSwitch {
            inner: Box::new(opp_sw),
            forced_dec: None,
            pred_allow_from: 0,
            pred_stride: 3,
            surv_min_h: 0,
            no_new_start: false,
        };
        let (mut gate_sw, _info2) = make_switch("own1", 600, 99, None, 20);
        gate_sw.chooser = None;
        gate_sw.mode = Mode::Normal;
        for n in 0..12u32 {
            gate_sw.n = n;
            let suppressed = opp_rs.should_suppress(&gate_sw, &v);
            assert_eq!(suppressed, n % 3 != 0, "opponent stride=3 at n={n}");
        }
        // forced_dec still suppresses on Stack turns too (forced candidate override decision).
        let forced_rs = RolloutSwitch {
            inner: Box::new(make_switch("own1", 600, 99, None, 20).0),
            forced_dec: Some(4),
            pred_allow_from: 0,
            pred_stride: 1,
            surv_min_h: 0,
            no_new_start: true,
        };
        gate_sw.mode = Mode::Stack;
        gate_sw.n = 4;
        gate_sw.surv_off = false;
        assert!(forced_rs.should_suppress(&gate_sw, &v));
        gate_sw.n = 5;
        assert!(!forced_rs.should_suppress(&gate_sw, &v));

        restore_cfg(&saved);
    }

    #[test]
    fn boundary_sample_captures_rule_modes_and_preserves_main_game() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();

        // (c) clone_match_state_no_tl drops tl while matching every other public MatchState field.
        {
            let mut bots: [Box<dyn Bot>; 2] = [Box::new(FirstMoveBot), Box::new(FirstMoveBot)];
            let cfg = MatchConfig {
                seed: 0x1234_5678,
                preview: 5,
                time_cap_ms: 180_000,
                start: None,
                reseed: None,
            };
            let mut st = match_start(&mut bots, &cfg);
            st.tl = Some(Vec::new());
            let _ = match_run(&mut bots, &cfg, &mut st, Some(2_000));
            assert!(!st.tl.as_ref().unwrap().is_empty(), "timeline was not populated");
            let c = clone_match_state_no_tl(&st);
            assert!(c.tl.is_none(), "clone_match_state_no_tl must drop tl");
            for i in 0..2 {
                let a = &st.ps[i];
                let b = &c.ps[i];
                assert_eq!(a.board, b.board);
                assert_eq!(a.current, b.current);
                assert_eq!(a.queue, b.queue);
                assert_eq!(a.hold, b.hold);
                assert_eq!(a.b2b, b.b2b);
                assert_eq!(a.ren, b.ren);
                assert_eq!(a.pending, b.pending);
                let ia: Vec<(u32, u32)> = a.incoming.iter().map(|x| (x.lines, x.confirm_at)).collect();
                let ib: Vec<(u32, u32)> = b.incoming.iter().map(|x| (x.lines, x.confirm_at)).collect();
                assert_eq!(ia, ib);
                assert_eq!(a.ready_at, b.ready_at);
                assert_eq!(a.last_lock, b.last_lock);
                assert_eq!(a.alive, b.alive);
                assert_eq!(a.pieces, b.pieces);
                assert_eq!(a.sent, b.sent);
                assert_eq!(a.received, b.received);
                assert_eq!(a.cleared, b.cleared);
                assert_eq!(a.attack_total, b.attack_total);
                assert_eq!(a.prev_ren, b.prev_ren);
                assert_eq!(a.max_ren, b.max_ren);
                assert_eq!(a.tspins, b.tspins);
                assert_eq!(a.tetrises, b.tetrises);
                assert_eq!(a.ren_hist, b.ren_hist);
                assert_eq!(a.last_pieces_ms, b.last_pieces_ms);
                assert_eq!(a.last_base_ms, b.last_base_ms);
                assert_eq!(a.seen, b.seen);
                assert_eq!(a.gmask, b.gmask);
                assert_eq!(a.cx_pend, b.cx_pend);
                assert_eq!(a.cx_inc, b.cx_inc);
                assert_eq!(a.clear_end, b.clear_end);
                let mut ba = a.bag.clone();
                let mut bb = b.bag.clone();
                let sa: Vec<Piece> = (0..14).map(|_| ba.next()).collect();
                let sb: Vec<Piece> = (0..14).map(|_| bb.next()).collect();
                assert_eq!(sa, sb, "bag state mismatch");
            }
            let mut ra = st.rng.clone();
            let mut rb = c.rng.clone();
            for _ in 0..5 {
                assert_eq!(ra.next_u64(), rb.next_u64(), "rng state mismatch");
            }
            assert_eq!(st.planned, c.planned);
            assert_eq!(st.rise_at, c.rise_at);
            assert_eq!(st.reseed, c.reseed);
            assert_eq!(st.wait, c.wait);
        }

        // (a)/(b) short real multi-game boundary-sample run.
        v3core::cfg::set("V3_TIMECAP", Some("60000"));
        // Production-like stack trigger: start stacking at a good well floor so the run exercises both
        // normal-start and stack-step rule modes (legacy test config has no predictor/trigger).
        v3core::cfg::set("V3_TRIG", Some("3"));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/modefork_tests")
            .join(format!("boundary_smoke_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut args = near_test_args(root.clone(), None);
        args.games = 2;
        args.threads = 1;
        args.seed0 = 7;
        args.k = 1;
        args.horizon_ms = 2000;
        args.rollout_nodes = 1000;
        args.max_per_game = 4;
        args.normal_t_min = 0;
        args.normal_t_max = 60000;
        args.score = ScoreMode::Emp;
        args.agree = false;
        args.boundary_sample = true;
        args.start_rule_limit = 1;
        args.fire_rule_limit = 1;
        args.stack_min_sp = 2;
        args.rollout_no_new_start = true;
        args.opp_pred_stride = 2;
        args.rollout_pred_stride = 1;
        args.rollout_surv_min_h = 0;
        let (r, log) = run_full(&args).expect("boundary sample run");
        assert!(r.positions > 0, "no boundary positions sampled");
        assert_eq!(r.positions, r.records as u64);
        assert_eq!(r.forced_fallback, 0, "boundary run had forced fallbacks");
        assert_eq!(r.forced_miss, 0, "boundary run had forced misses");
        assert!(!log.is_empty());
        let mut n_normal = 0usize;
        let mut n_stack = 0usize;
        for p in &log {
            match p.kind {
                Kind::NormalStart => {
                    n_normal += 1;
                    assert!(matches!(p.rule_mode, CandMode::Normal | CandMode::StartStack));
                }
                Kind::StackStep => {
                    n_stack += 1;
                    assert!(matches!(
                        p.rule_mode,
                        CandMode::Stack | CandMode::Fire | CandMode::Abort
                    ));
                }
            }
            assert_eq!(p.opt_names.len(), p.opt_emp.len());
            assert!(!p.opt_emp.is_empty());
        }
        assert!(n_normal > 0, "expected regular normal_start boundary samples");
        assert!(n_stack > 0, "expected stack_step boundary samples");
        assert!(
            log.iter().any(|p| p.kind == Kind::NormalStart && p.rule_mode == CandMode::Normal),
            "expected an observed Normal-rule normal_start"
        );
        assert!(
            log.iter().any(|p| p.kind == Kind::NormalStart && p.rule_mode == CandMode::StartStack),
            "expected an observed StartStack-rule normal_start"
        );
        assert!(
            log.iter().any(|p| p.kind == Kind::StackStep && p.rule_mode == CandMode::Fire),
            "expected an observed Fire-rule stack_step"
        );
        // (d) EMP_STATS aggregates the per-position counters exactly for rule=all.
        let emp_lines = emp_stats_lines(&log, args.lambda);
        for (kind_name, kind) in [
            ("normal_start", Kind::NormalStart),
            ("stack_step", Kind::StackStep),
        ] {
            let expected_pos = log.iter().filter(|p| p.kind == kind).count();
            let expected_fut: u64 = log
                .iter()
                .filter(|p| p.kind == kind)
                .map(|p| p.opt_emp.iter().map(|c| c[0] + c[1] + c[2]).sum::<u64>())
                .sum();
            let lines: Vec<&String> = emp_lines
                .iter()
                .filter(|l| {
                    let kv = kv_map(l);
                    kv.get("kind").map(String::as_str) == Some(kind_name)
                        && kv.get("rule").map(String::as_str) == Some("all")
                })
                .collect();
            if expected_pos == 0 {
                assert!(lines.is_empty());
                continue;
            }
            assert!(!lines.is_empty());
            let mut got_fut = 0u64;
            for l in &lines {
                let kv = kv_map(l);
                assert_eq!(kv["positions"].parse::<usize>().unwrap(), expected_pos);
                got_fut += kv["futures"].parse::<u64>().unwrap();
            }
            assert_eq!(got_fut, expected_fut, "EMP_STATS futures mismatch for {kind_name}");
        }
        // PAIR_STATS n matches the number of positions per kind for rule=all.
        let pair_lines = pair_stats_lines(&log);
        let find_pair = |pair: &str, rule: &str| -> Option<HashMap<String, String>> {
            pair_lines.iter().find_map(|l| {
                let kv = kv_map(l);
                if kv.get("pair").map(String::as_str) == Some(pair)
                    && kv.get("rule").map(String::as_str) == Some(rule)
                {
                    Some(kv)
                } else {
                    None
                }
            })
        };
        let sn = find_pair("Start-Normal", "all").expect("missing Start-Normal PAIR_STATS");
        assert_eq!(sn["n"].parse::<usize>().unwrap(), n_normal);
        assert!((sn["pos0_pct"].parse::<f64>().unwrap()
            + sn["neg0_pct"].parse::<f64>().unwrap()
            + sn["tie0_pct"].parse::<f64>().unwrap()
            - 100.0)
            .abs() < 1e-6);
        let fs = find_pair("Fire-Stack", "all").expect("missing Fire-Stack PAIR_STATS");
        let as_ = find_pair("Abort-Stack", "all").expect("missing Abort-Stack PAIR_STATS");
        assert_eq!(fs["n"].parse::<usize>().unwrap(), n_stack);
        assert_eq!(as_["n"].parse::<usize>().unwrap(), n_stack);

        // Exact aggregation math on synthetic positions.
        let mut p1 = log[0].clone();
        p1.kind = Kind::NormalStart;
        p1.rule_mode = CandMode::Normal;
        p1.has_pc = false;
        p1.opt_names = vec!["normal", "start_stack"];
        p1.opt_emp = vec![[2, 1, 1], [1, 2, 1]];
        p1.scores0 = vec![0.0, 0.5];
        p1.scores1 = vec![0.0, 0.5];
        let mut p2 = p1.clone();
        p2.rule_mode = CandMode::StartStack;
        p2.opt_emp = vec![[4, 0, 0], [0, 4, 0]];
        p2.scores0 = vec![0.2, 0.0];
        p2.scores1 = vec![0.2, 0.0];
        let synth = vec![p1, p2];
        let lines = emp_stats_lines(&synth, 3.0);
        let expect_lines = [
            "EMP_STATS kind=normal_start rule=all positions=2 opt=normal futures=8 kill_pct=75.0 die_pct=12.5 alive_pct=12.5 mean_s=0.3750",
            "EMP_STATS kind=normal_start rule=all positions=2 opt=start_stack futures=8 kill_pct=12.5 die_pct=75.0 alive_pct=12.5 mean_s=-2.1250",
            "EMP_STATS kind=normal_start rule=Normal positions=1 opt=normal futures=4 kill_pct=50.0 die_pct=25.0 alive_pct=25.0 mean_s=-0.2500",
            "EMP_STATS kind=normal_start rule=Normal positions=1 opt=start_stack futures=4 kill_pct=25.0 die_pct=50.0 alive_pct=25.0 mean_s=-1.2500",
            "EMP_STATS kind=normal_start rule=StartStack positions=1 opt=normal futures=4 kill_pct=100.0 die_pct=0.0 alive_pct=0.0 mean_s=1.0000",
            "EMP_STATS kind=normal_start rule=StartStack positions=1 opt=start_stack futures=4 kill_pct=0.0 die_pct=100.0 alive_pct=0.0 mean_s=-3.0000",
        ];
        assert_eq!(lines, expect_lines);
        let plines = pair_stats_lines(&synth);
        assert!(plines.iter().any(|l| l
            == "PAIR_STATS pair=Start-Normal rule=all n=2 pos0_pct=50.0 neg0_pct=50.0 tie0_pct=0.0 pos_nontie_pct=50.0 mean_d0=0.1500 std_d0=0.3500"));
        assert!(plines.iter().any(|l| l
            == "PAIR_STATS pair=Start-Normal rule=Normal n=1 pos0_pct=100.0 neg0_pct=0.0 tie0_pct=0.0 pos_nontie_pct=100.0 mean_d0=0.5000 std_d0=0.0000"));
        assert!(plines.iter().any(|l| l
            == "PAIR_STATS pair=Start-Normal rule=StartStack n=1 pos0_pct=0.0 neg0_pct=100.0 tie0_pct=0.0 pos_nontie_pct=0.0 mean_d0=-0.2000 std_d0=0.0000"));

        let _ = std::fs::remove_dir_all(&root);
        restore_cfg(&saved);
    }

    #[test]
    fn build_sample_surv_fire_marks_stack_dies_and_encodes_offset_287() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        v3core::cfg::set("V3_VNET_WAIT", Some("0"));
        v3core::cfg::set("V3_CAND_STACK_NODES", Some("200"));
        v3core::cfg::set("V3_CAND_ABORT_NODES", Some("200"));
        let (mut sw, _info) = make_switch("own1", 600, 99, None, 20);
        sw.chooser = None;
        let mut bots: [Box<dyn Bot>; 2] = [Box::new(sw), Box::new(FirstMoveBot)];
        let cfg = MatchConfig {
            preview: 5,
            time_cap_ms: 20_000,
            seed: 0x1234_5678,
            start: None,
            reseed: None,
        };
        let st = match_start(&mut bots, &cfg);
        {
            let s = sw_of(&mut bots[0]);
            s.chooser = None;
            s.mode = Mode::Stack;
            s.sp = 0;
            s.stack.w.st_well = 3;
        }
        let pre: Pre = (bots, st);
        let sb0 = build_sample(&pre, 0, 0x1234_5678, 0, Kind::StackStep, 0, 0, 0, false, false)
            .expect("baseline stack sample");
        let sb1 = build_sample(&pre, 0, 0x1234_5678, 0, Kind::StackStep, 0, 0, 0, false, true)
            .expect("surv_fire stack sample");
        assert_eq!(sb0.cands.len(), sb1.cands.len());
        assert!(sb1.cands.iter().any(|c| c.1.mode == CandMode::Stack), "need Stack candidates");
        assert!(sb1.cands.iter().any(|c| c.1.mode == CandMode::Fire), "need Fire candidate");
        for ((_, c0), (_, c1)) in sb0.cands.iter().zip(sb1.cands.iter()) {
            assert_eq!(c0.mode, c1.mode);
            match c1.mode {
                CandMode::Stack => {
                    assert!(c1.dies, "surv_fire must set dies on every Stack candidate")
                }
                CandMode::Fire | CandMode::Abort => {
                    assert_eq!(c0.dies, c1.dies, "{:?} dies must be unaffected", c1.mode)
                }
                _ => {}
            }
        }
        let dies_off = v3core::encode::CAND_MODES
            + 8
            + v3core::encode::PLANE
            + v3core::encode::COLSUM
            + 2;
        assert_eq!(dies_off, 287, "layout v5 dies offset");
        let mut saw_stack = false;
        let mut saw_surv_fire = false;
        for (_, ci) in &sb1.cands {
            let mut out = Vec::new();
            encode_cand(ci, &mut out);
            assert_eq!(out.len(), CAND);
            if ci.mode == CandMode::Stack {
                assert_eq!(out[dies_off], 1.0, "Stack dies bit must encode as 1.0");
                saw_stack = true;
            } else if ci.mode == CandMode::Fire && !ci.dies {
                assert_eq!(out[dies_off], 0.0, "surviving Fire dies bit must encode as 0.0");
                saw_surv_fire = true;
            }
        }
        assert!(saw_stack);
        assert!(saw_surv_fire, "expected a surviving Fire candidate on the empty board");
        restore_cfg(&saved);
    }

    #[test]
    fn boundary_start_rule_captures_opening_startstack_and_rule_chosen() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        v3core::cfg::set("V3_TIMECAP", Some("5000"));
        v3core::cfg::set("V3_TRIG", Some("99"));
        v3core::cfg::set("V3_TRIG_MIN", Some("0"));
        v3core::cfg::set("V3_CAND_STACK_NODES", Some("200"));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/modefork_tests")
            .join(format!("opening_start_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut args = near_test_args(root.clone(), None);
        args.games = 1;
        args.threads = 1;
        args.seed0 = 7;
        args.k = 1;
        args.horizon_ms = 500;
        args.rollout_nodes = 100;
        args.max_per_game = 1;
        args.kinds = Kinds::Normal;
        args.normal_t_min = 5_000;
        args.normal_t_max = 150_000;
        args.score = ScoreMode::Emp;
        args.agree = false;
        args.boundary_sample = true;
        args.start_rule_limit = 1;
        args.fire_rule_limit = 0;
        args.stack_min_sp = 2;
        args.rollout_pred_stride = 1;
        args.rollout_surv_min_h = 0;
        args.opp_pred_stride = 1;
        let (r, log) = run_full(&args).expect("opening boundary run");
        assert!(r.positions >= 1, "no boundary positions sampled");
        let p0 = log
            .iter()
            .find(|p| {
                p.kind == Kind::NormalStart
                    && p.rule_mode == CandMode::StartStack
                    && p.t == 0
            })
            .expect("opening StartStack at t_dec=0 must be captured even with normal_t_min=5000");
        assert_eq!(p0.rule_mode, CandMode::StartStack);
        assert_eq!(p0.fire_stop_reason, 0);
        let files = shard_files(&root);
        assert_eq!(files.len(), 1, "expected exactly one shard");
        let b = std::fs::read(&files[0]).unwrap();
        let mut off = azdata::HEADER_BYTES;
        let mut found_t0 = false;
        let mut nrec = 0usize;
        while off < b.len() {
            let n_cands = u32::from_le_bytes(b[off..off + 4].try_into().unwrap()) as usize;
            let chosen = u32::from_le_bytes(b[off + 4..off + 8].try_into().unwrap()) as usize;
            let flags = u32::from_le_bytes(b[off + 8..off + 12].try_into().unwrap());
            let t_ms = u32::from_le_bytes(b[off + 12..off + 16].try_into().unwrap());
            assert!(flags & FLAG_HAS_CAND_WDL != 0, "record missing FLAG_HAS_CAND_WDL");
            let cand_base = off + 28 + 4 * N_AUX + 4 * STATE;
            let modes: Vec<usize> = (0..n_cands)
                .map(|ci| {
                    let base = cand_base + ci * CAND * 4;
                    let mut best = 0usize;
                    let mut bestv = f32::NEG_INFINITY;
                    for k in 0..v3core::encode::CAND_MODES {
                        let v = f32::from_le_bytes(
                            b[base + 4 * k..base + 4 * k + 4].try_into().unwrap(),
                        );
                        if v > bestv {
                            bestv = v;
                            best = k;
                        }
                    }
                    best
                })
                .collect();
            if t_ms == 0 {
                found_t0 = true;
                assert_eq!(
                    modes.get(chosen).copied(),
                    Some(CandMode::StartStack as usize),
                    "Record.chosen must point at the observed StartStack rule candidate"
                );
                assert_eq!(
                    Some(chosen),
                    modes.iter().position(|&m| m == CandMode::StartStack as usize),
                    "Record.chosen must equal sb.opts' rule candidate index"
                );
            }
            off = cand_base + 4 * n_cands * CAND + 4 * n_cands;
            if flags & FLAG_HAS_CAND_WDL != 0 {
                off += 12 * n_cands;
            }
            nrec += 1;
        }
        assert_eq!(off, b.len(), "trailing bytes in shard");
        assert!(found_t0 && nrec >= 1, "missing opening record");
        let _ = std::fs::remove_dir_all(&root);
        restore_cfg(&saved);
    }

    #[test]
    fn fire_surv_fire_plan_and_pos_nontie_stats() {
        let mk = |rule_mode: CandMode,
                  fire_stop_reason: u8,
                  opt_names: Vec<&'static str>,
                  opt_emp: Vec<[u64; 3]>,
                  scores0: Vec<f32>| PosStat {
            game: 0,
            dec: 0,
            t: 0,
            side: 0,
            kind: Kind::StackStep,
            rule_mode,
            fire_stop_reason,
            opp_tag: 0,
            sp: 2,
            has_pc: false,
            pc_follow_hits: 0,
            leaf: 0,
            futures: 0,
            elapsed: 0.0,
            scores0,
            scores1: Vec::new(),
            ctrl_scores0: Vec::new(),
            ctrl_scores1: Vec::new(),
            near_futures: 0,
            near_kills: 0,
            near_dies: 0,
            near_alive: 0,
            near_abs_datk_sum: 0.0,
            near_me_danger_sum: 0.0,
            near_opp_danger_sum: 0.0,
            near_max_ren_sum: 0.0,
            opt_emp,
            opt_names,
        };
        let f1 = mk(
            CandMode::Fire,
            12,
            vec!["stack", "fire", "abort"],
            vec![[1, 2, 1], [2, 1, 1], [0, 3, 1]],
            vec![0.0, 0.5, -0.5],
        );
        let f2 = mk(
            CandMode::Fire,
            13,
            vec!["stack", "fire", "abort"],
            vec![[2, 0, 2], [1, 1, 2], [1, 2, 1]],
            vec![0.2, 0.0, 0.1],
        );
        let synth = vec![f1, f2];
        let lines = emp_stats_lines(&synth, 3.0);
        let surv: Vec<&String> = lines
            .iter()
            .filter(|l| l.starts_with("EMP_STATS kind=stack_step rule=Fire_surv "))
            .collect();
        let plan: Vec<&String> = lines
            .iter()
            .filter(|l| l.starts_with("EMP_STATS kind=stack_step rule=Fire_plan "))
            .collect();
        let want_surv = vec![
            "EMP_STATS kind=stack_step rule=Fire_surv positions=1 opt=stack futures=4 kill_pct=25.0 die_pct=50.0 alive_pct=25.0 mean_s=-1.2500",
            "EMP_STATS kind=stack_step rule=Fire_surv positions=1 opt=fire futures=4 kill_pct=50.0 die_pct=25.0 alive_pct=25.0 mean_s=-0.2500",
            "EMP_STATS kind=stack_step rule=Fire_surv positions=1 opt=abort futures=4 kill_pct=0.0 die_pct=75.0 alive_pct=25.0 mean_s=-2.2500",
        ];
        let want_plan = vec![
            "EMP_STATS kind=stack_step rule=Fire_plan positions=1 opt=stack futures=4 kill_pct=50.0 die_pct=0.0 alive_pct=50.0 mean_s=0.5000",
            "EMP_STATS kind=stack_step rule=Fire_plan positions=1 opt=fire futures=4 kill_pct=25.0 die_pct=25.0 alive_pct=50.0 mean_s=-0.5000",
            "EMP_STATS kind=stack_step rule=Fire_plan positions=1 opt=abort futures=4 kill_pct=25.0 die_pct=50.0 alive_pct=25.0 mean_s=-1.2500",
        ];
        assert_eq!(
            surv.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            want_surv
        );
        assert_eq!(
            plan.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            want_plan
        );
        let plines = pair_stats_lines(&synth);
        assert!(plines.iter().any(|l| l
            == "PAIR_STATS pair=Fire-Stack rule=all n=2 pos0_pct=50.0 neg0_pct=50.0 tie0_pct=0.0 pos_nontie_pct=50.0 mean_d0=0.1500 std_d0=0.3500"));
        assert!(plines.iter().any(|l| l
            == "PAIR_STATS pair=Fire-Stack rule=Fire_surv n=1 pos0_pct=100.0 neg0_pct=0.0 tie0_pct=0.0 pos_nontie_pct=100.0 mean_d0=0.5000 std_d0=0.0000"));
        assert!(plines.iter().any(|l| l
            == "PAIR_STATS pair=Fire-Stack rule=Fire_plan n=1 pos0_pct=0.0 neg0_pct=100.0 tie0_pct=0.0 pos_nontie_pct=0.0 mean_d0=-0.2000 std_d0=0.0000"));
        assert!(plines.iter().any(|l| l
            == "PAIR_STATS pair=Fire-Stack rule=Stack n=0 pos0_pct=0.0 neg0_pct=0.0 tie0_pct=0.0 pos_nontie_pct=0.0 mean_d0=0.0000 std_d0=0.0000"));
        let st_tie = pair_dev_stats(&[0.5, -0.2, 0.0]);
        assert_eq!(st_tie.n, 3);
        assert!((st_tie.pos_nontie_pct - 50.0).abs() < 1e-9);
        let st_zero = pair_dev_stats(&[0.0, 0.0]);
        assert_eq!(st_zero.pos_nontie_pct, 0.0);
    }

    #[test]
    fn late_normal_min_t_splits_targets_and_zero_matches_legacy() {
        // Legacy target construction (exact copy of the old algorithm) for comparison.
        fn legacy_plan(seed: u64, normal_limit: usize, t_min: u32, t_max: u32) -> Vec<u32> {
            let mut rng = Rng::new(seed ^ 0x5A39_0001_5A39_0001);
            let t_max = t_max.max(t_min);
            let base = t_min.saturating_add(30_000).min(t_max).max(t_min);
            let mut normal_targets: Vec<u32> = Vec::with_capacity(normal_limit);
            if normal_limit > 0 {
                normal_targets.push(rand_range(&mut rng, t_min, base));
                let m = normal_limit - 1;
                if m > 0 {
                    let lo = base as u64;
                    let hi = t_max as u64;
                    let width = hi.saturating_sub(lo);
                    for i in 0..m {
                        let a = lo + (width * i as u64) / m as u64;
                        let b = if i + 1 == m {
                            hi
                        } else {
                            let e = lo + (width * (i + 1) as u64) / m as u64;
                            e.saturating_sub(1).max(a)
                        };
                        normal_targets.push(rand_range(&mut rng, a as u32, b as u32));
                    }
                }
                normal_targets.sort_unstable();
            }
            normal_targets
        }
        let (t_min, t_max, split) = (5_000u32, 150_000u32, 30_000u32);
        for seed in 0..50u64 {
            let plan = GameSamplePlan::new(seed, 3, t_min, t_max, split);
            assert_eq!(plan.normal_targets.len(), 3, "seed {seed}");
            let early: Vec<u32> = plan
                .normal_targets
                .iter()
                .copied()
                .filter(|&t| t >= t_min && t <= split)
                .collect();
            let late: Vec<u32> = plan
                .normal_targets
                .iter()
                .copied()
                .filter(|&t| t >= split && t <= t_max)
                .collect();
            assert_eq!(early.len(), 1, "seed {seed}: targets {:?}", plan.normal_targets);
            assert_eq!(late.len(), 2, "seed {seed}: targets {:?}", plan.normal_targets);
            assert!(
                plan.normal_targets.windows(2).all(|w| w[0] <= w[1]),
                "targets must be sorted: seed {seed} {:?}",
                plan.normal_targets
            );
            // Default (0) and any value <= t_min preserve the exact legacy target sequence.
            let plan0 = GameSamplePlan::new(seed, 3, t_min, t_max, 0);
            let plan_le = GameSamplePlan::new(seed, 3, t_min, t_max, t_min);
            let legacy = legacy_plan(seed, 3, t_min, t_max);
            assert_eq!(plan0.normal_targets, legacy, "seed {seed}: late=0 diverged from legacy");
            assert_eq!(plan_le.normal_targets, legacy, "seed {seed}: late=t_min diverged from legacy");
            // normal_limit = 2 splits 1/1.
            let plan2 = GameSamplePlan::new(seed, 2, t_min, t_max, split);
            assert_eq!(plan2.normal_targets.len(), 2, "seed {seed}");
            let early2 = plan2.normal_targets.iter().filter(|&&t| t <= split).count();
            let late2 = plan2.normal_targets.iter().filter(|&&t| t >= split).count();
            assert_eq!((early2, late2), (1, 1), "seed {seed}: targets {:?}", plan2.normal_targets);
        }
        // late_normal_min_t <= t_min also keeps the legacy stream for normal_limit = 1.
        for seed in 0..10u64 {
            assert_eq!(
                GameSamplePlan::new(seed, 1, t_min, t_max, 0).normal_targets,
                legacy_plan(seed, 1, t_min, t_max)
            );
        }
    }

    #[test]
    fn boundary_sample_stratified_options_tags_and_stats() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        v3core::cfg::set("V3_TIMECAP", Some("20000"));
        v3core::cfg::set("V3_TRIG", Some("3"));
        v3core::cfg::set("V3_TRIG_MIN", Some("0"));
        v3core::cfg::set("V3_CAND_STACK_NODES", Some("200"));
        v3core::cfg::set("V3_CAND_ABORT_NODES", Some("200"));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/modefork_tests")
            .join(format!("boundary_strat_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut args = near_test_args(root.clone(), None);
        args.games = 4;
        args.threads = 1;
        args.seed0 = 7;
        args.opp = "mix".into();
        args.k = 1;
        args.horizon_ms = 500;
        args.rollout_nodes = 100;
        args.max_per_game = 8;
        args.kinds = Kinds::Both;
        args.normal_t_min = 0;
        args.normal_t_max = 60_000;
        args.late_normal_min_t = 30_000;
        args.max_per_stack = 1;
        args.early_start_prob = 0.5;
        args.rand_stack_sp = true;
        args.score = ScoreMode::Emp;
        args.agree = false;
        args.boundary_sample = true;
        args.start_rule_limit = 50;
        args.fire_rule_limit = 4;
        args.stack_min_sp = 2;
        args.rollout_no_new_start = true;
        args.rollout_pred_stride = 1;
        args.rollout_surv_min_h = 0;
        args.opp_pred_stride = 2;
        let (r, log) = run_full(&args).expect("stratified boundary sample run");
        assert!(r.positions > 0, "no positions sampled");
        assert_eq!(r.positions, r.records as u64);
        assert_eq!(r.forced_fallback, 0, "boundary run had forced fallbacks");
        assert_eq!(r.forced_miss, 0, "boundary run had forced misses");

        // Every PosStat carries a non-zero opponent tag matching the per-seed mix spec.
        for p in &log {
            let seed = args.seed0 + p.game as u64;
            let spec = opp_spec_for(&args.opp, args.opp_weights.as_deref(), seed);
            assert_eq!(p.opp_tag, azdata::opp_tag_from_spec(&spec), "game {}", p.game);
            assert_ne!(p.opp_tag & 0b111, 0, "game {} tag is zero", p.game);
        }
        // Every .azd record carries the matching non-zero FLAG_OPP_MASK tag.
        let files = shard_files(&root);
        assert_eq!(files.len(), 1, "expected one shard, got {files:?}");
        let b = std::fs::read(&files[0]).unwrap();
        let mut off = azdata::HEADER_BYTES;
        let mut nrec = 0usize;
        while off < b.len() {
            let n_cands = u32::from_le_bytes(b[off..off + 4].try_into().unwrap()) as usize;
            let flags = u32::from_le_bytes(b[off + 8..off + 12].try_into().unwrap());
            let game_id = u32::from_le_bytes(b[off + 20..off + 24].try_into().unwrap()) as usize;
            let tag = (flags & azdata::FLAG_OPP_MASK) >> azdata::FLAG_OPP_SHIFT;
            assert_ne!(tag, 0, "record game {game_id} has no opponent tag (flags {flags:#x})");
            let spec = opp_spec_for(&args.opp, args.opp_weights.as_deref(), args.seed0 + game_id as u64);
            assert_eq!(tag, azdata::opp_tag_from_spec(&spec), "record game {game_id}");
            off += 28 + 4 * N_AUX + 4 * STATE + 4 * n_cands * CAND + 4 * n_cands;
            if flags & FLAG_HAS_CAND_WDL != 0 {
                off += 12 * n_cands;
            }
            nrec += 1;
        }
        assert_eq!(off, b.len(), "trailing bytes in shard");
        assert_eq!(nrec as u64, r.records, "record count mismatch");

        // At most one regular Stack sample per observed stack cycle (a cycle starts at each
        // StartStack-ruled NormalStart sample; start_rule_limit is high enough that none are missed).
        let mut by_game: BTreeMap<usize, Vec<&PosStat>> = BTreeMap::new();
        for p in &log {
            by_game.entry(p.game).or_default().push(p);
        }
        let mut n_regular_stack = 0usize;
        let mut n_start_marks = 0usize;
        for (game, ps) in &by_game {
            let mut reg_in_cycle = 0usize;
            for p in ps {
                if p.kind == Kind::NormalStart && p.rule_mode == CandMode::StartStack {
                    reg_in_cycle = 0;
                    n_start_marks += 1;
                }
                if p.kind == Kind::StackStep && p.rule_mode == CandMode::Stack {
                    reg_in_cycle += 1;
                    n_regular_stack += 1;
                    assert!(
                        reg_in_cycle <= 1,
                        "game {game} has {reg_in_cycle} regular Stack samples in one stack cycle"
                    );
                }
            }
        }
        assert!(n_regular_stack > 0, "run did not exercise regular Stack samples");
        assert!(n_start_marks > 0, "run did not exercise StartStack markers");

        // CLOCK_STATS lines are well formed and internally consistent.
        let cl = clock_stats_lines(&log);
        assert_eq!(cl.len(), 3);
        assert!(cl[0].starts_with("CLOCK_STATS kind=all total="));
        assert!(cl[1].starts_with("CLOCK_STATS kind=normal_start total="));
        assert!(cl[1].contains("start_rule_lt5=") && cl[1].contains("start_rule_ge5="));
        assert!(cl[2].starts_with("CLOCK_STATS kind=stack_step total="));
        let parse_kv = |line: &str| -> HashMap<String, String> {
            line.split_whitespace()
                .filter_map(|tok| tok.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let all_kv = parse_kv(&cl[0]);
        assert_eq!(
            all_kv["total"].parse::<usize>().unwrap(),
            log.len(),
            "CLOCK_STATS all total"
        );
        assert_eq!(
            all_kv["lt30"].parse::<usize>().unwrap() + all_kv["ge30"].parse::<usize>().unwrap(),
            log.len()
        );
        let ns_kv = parse_kv(&cl[1]);
        let n_ns = log.iter().filter(|p| p.kind == Kind::NormalStart).count();
        assert_eq!(ns_kv["total"].parse::<usize>().unwrap(), n_ns);
        let ss_kv = parse_kv(&cl[2]);
        let n_ss = log.iter().filter(|p| p.kind == Kind::StackStep).count();
        assert_eq!(ss_kv["total"].parse::<usize>().unwrap(), n_ss);

        // OPP_COUNTS and OPP_EMP_STATS / OPP_PAIR_STATS lines are well formed.
        let ol = opp_stats_lines(&log, args.lambda);
        assert!(ol[0].starts_with("OPP_COUNTS switch="));
        let oc = parse_kv(&ol[0]);
        for key in ["switch", "prod", "atk", "openren", "strong", "unknown", "ren_pct", "nonren_pct"] {
            assert!(oc.contains_key(key), "OPP_COUNTS missing {key}: {}", ol[0]);
        }
        assert_eq!(
            oc["switch"].parse::<usize>().unwrap()
                + oc["prod"].parse::<usize>().unwrap()
                + oc["atk"].parse::<usize>().unwrap()
                + oc["openren"].parse::<usize>().unwrap()
                + oc["strong"].parse::<usize>().unwrap()
                + oc["unknown"].parse::<usize>().unwrap(),
            log.len()
        );
        assert_eq!(oc["unknown"].parse::<usize>().unwrap(), 0);
        let ren_n = log
            .iter()
            .filter(|p| p.opp_tag == azdata::OPP_TAG_SWITCH || p.opp_tag == azdata::OPP_TAG_OPENREN)
            .count();
        let nonren_n = log
            .iter()
            .filter(|p| {
                p.opp_tag == azdata::OPP_TAG_PROD
                    || p.opp_tag == azdata::OPP_TAG_ATK
                    || p.opp_tag == azdata::OPP_TAG_STRONG
            })
            .count();
        assert_eq!(
            oc["switch"].parse::<usize>().unwrap() + oc["openren"].parse::<usize>().unwrap(),
            ren_n
        );
        assert_eq!(
            oc["prod"].parse::<usize>().unwrap()
                + oc["atk"].parse::<usize>().unwrap()
                + oc["strong"].parse::<usize>().unwrap(),
            nonren_n
        );
        for (group, count) in [("ren", ren_n), ("nonren", nonren_n)] {
            let emp: Vec<&String> = ol
                .iter()
                .filter(|l| l.starts_with(&format!("OPP_EMP_STATS opp_group={group} ")))
                .collect();
            let pair: Vec<&String> = ol
                .iter()
                .filter(|l| l.starts_with(&format!("OPP_PAIR_STATS opp_group={group} ")))
                .collect();
            if count > 0 {
                assert!(!emp.is_empty(), "missing OPP_EMP_STATS for non-empty group {group}");
                assert!(!pair.is_empty(), "missing OPP_PAIR_STATS for non-empty group {group}");
                for l in emp.iter().chain(pair.iter()) {
                    let kv = parse_kv(l);
                    assert_eq!(kv.get("opp_group").map(String::as_str), Some(group));
                    assert!(kv.get("n").is_some() || kv.get("positions").is_some());
                }
            } else {
                assert!(emp.is_empty() && pair.is_empty(), "empty group {group} must not print stats");
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        restore_cfg(&saved);
    }

    #[test]
    fn opp_weights_parse_distribution_and_reject_pc() {
        let w = parse_opp_weights("switch=20,openren=15,prod=35,atk=30").expect("parse weights");
        assert_eq!(
            w,
            vec![
                ("pool:switch".to_string(), 20),
                ("pool:openren".to_string(), 15),
                ("pool:prod".to_string(), 35),
                ("pool:atk".to_string(), 30),
            ]
        );
        let ws = parse_opp_weights(" strong = 50 , switch = 50 ").expect("parse strong/switch");
        assert_eq!(
            ws,
            vec![
                ("pool:strong".to_string(), 50),
                ("pool:switch".to_string(), 50),
            ]
        );
        let ws_no_prefix = parse_opp_weights("strong=50,switch=50").expect("parse no prefix");
        assert_eq!(ws_no_prefix, ws);
        // Zero-weight entries are ignored while the total stays positive.
        let wz = parse_opp_weights("switch=0,strong=70,atk=30").expect("zero-weight entry");
        let mut seen: HashMap<String, usize> = HashMap::new();
        for seed in 0..2000u64 {
            let spec = opp_spec_for("mix", Some(&wz), 5000 + seed);
            *seen.entry(spec).or_default() += 1;
        }
        assert!(!seen.contains_key("pool:switch"), "zero-weight entry was selected: {seen:?}");
        assert_eq!(seen.len(), 2);
        assert!(seen["pool:strong"] > 1000);
        // Distribution over seeds matches 20/15/35/30 weights (deterministic).
        let mut counts: HashMap<String, usize> = HashMap::new();
        let n = 20_000usize;
        for seed in 0..n as u64 {
            let spec = opp_spec_for("mix", Some(&w), 1000 + seed);
            *counts.entry(spec).or_default() += 1;
        }
        assert_eq!(counts.len(), 4, "expected 4 opponents: {counts:?}");
        for (name, weight) in [
            ("pool:switch", 20usize),
            ("pool:openren", 15),
            ("pool:prod", 35),
            ("pool:atk", 30),
        ] {
            let expected = n * weight / 100;
            let got = *counts.get(name).unwrap_or(&0);
            assert!(
                (got as i64 - expected as i64).abs() < 350,
                "{name} count {got} far from expected {expected}: {counts:?}"
            );
        }
        // PC opponents are explicitly rejected, with or without the pool: prefix.
        for spec in ["pc=10,switch=90", "pool:pc=10", "PC=10,switch=90", "switch=90,pool:pc=10"] {
            let err = parse_opp_weights(spec).expect_err(spec);
            assert!(
                err.contains("PC opponents are forbidden"),
                "pc rejection message missing for {spec}: {err}"
            );
        }
        // Unknown names, non-integer weights, zero total, duplicates and malformed entries are rejected.
        for bad in [
            "foo=10",
            "pool:foo=10",
            "switch=1.5",
            "switch=-1",
            "switch=0,atk=0",
            "switch=10,pool:switch=5",
            "switch=10,switch=10",
            "switch=10,",
            "switch",
        ] {
            assert!(parse_opp_weights(bad).is_err(), "spec {bad:?} should be rejected");
        }
        // Legacy path is untouched when opp_weights is None.
        assert_eq!(opp_spec_for("pool:atk", None, 123), "pool:atk");
        let mut legacy: HashMap<String, usize> = HashMap::new();
        for seed in 0..2000u64 {
            let spec = opp_spec_for("mix", None, 5000 + seed);
            *legacy.entry(spec).or_default() += 1;
        }
        assert_eq!(
            legacy.keys().cloned().collect::<std::collections::BTreeSet<_>>(),
            ["pool:switch", "pool:openren", "pool:prod", "pool:atk"]
                .iter()
                .map(|s| s.to_string())
                .collect()
        );
    }

    #[test]
    fn ov_rule_mode_maps_every_rule_row() {
        let before = [[0u32; 7]; 7];
        assert_eq!(ov_rule_mode(&before, &before), None);
        let expected = [
            CandMode::Normal,
            CandMode::StartStack,
            CandMode::Stack,
            CandMode::Fire,
            CandMode::Ren,
            CandMode::Abort,
            CandMode::Pc,
        ];
        for (rm, want) in expected.iter().enumerate() {
            let mut after = before;
            after[rm][(rm + 1) % 7] = 1;
            assert_eq!(ov_rule_mode(&before, &after), Some(*want), "rule row {rm}");
        }
        // Only an increment counts (unchanged larger counts are not an override at this decision).
        let mut prev = before;
        prev[2][3] = 5;
        assert_eq!(ov_rule_mode(&prev, &prev), None);
        // A rule Fire -> Stack override (VNetChooser picks Stack over rule Fire): row 3, column 2.
        let mut after = before;
        after[3][2] = 1;
        assert_eq!(ov_rule_mode(&before, &after), Some(CandMode::Fire));
    }

    #[test]
    fn policy_vnet_rollout_boundary_sample_smoke() {
        let _guard = CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = prepare_test_cfg();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/modefork_tests")
            .join(format!("policy_boundary_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let vnet_path = root.join("random_policy_19.az");
        std::fs::write(&vnet_path, bench::chooser::random_weights_bytes(19)).unwrap();
        v3core::cfg::set("V3_TIMECAP", Some("60000"));
        v3core::cfg::set("V3_TRIG", Some("3"));
        let out_dir = root.join("out");
        let mut args = near_test_args(out_dir.clone(), None);
        args.games = 4;
        args.threads = 1;
        args.seed0 = 11;
        args.k = 1;
        args.horizon_ms = 8000;
        args.rollout_nodes = 1000;
        args.max_per_game = 2;
        args.normal_t_min = 0;
        args.normal_t_max = 60000;
        args.score = ScoreMode::Emp;
        args.agree = false;
        args.boundary_sample = true;
        args.start_rule_limit = 1;
        args.fire_rule_limit = 1;
        args.stack_min_sp = 2;
        args.rollout_no_new_start = false;
        args.opp_pred_stride = 1;
        args.rollout_pred_stride = 1;
        args.rollout_surv_min_h = 0;
        args.policy_vnet = Some(vnet_path);
        args.policy_scope = CandScope::Mode;
        args.policy_lambda = 10.0;
        args.policy_eps = -1000.0;
        args.policy_max_dloss = 0.0;
        args.policy_game_prob = 1.0;
        args.policy_rollout = true;
        let (r, log) = run_full(&args).expect("policy boundary sample run");
        assert!(r.positions > 0, "no boundary positions sampled");
        assert_eq!(r.positions, r.records as u64);
        assert_eq!(r.forced_fallback, 0, "policy run had forced fallbacks");
        assert_eq!(r.forced_miss, 0, "policy run had forced misses");
        assert_eq!(r.policy_games, 4, "policy main game must be installed on all 4 games");
        assert!(
            r.policy_mode_overrides > 0,
            "VNetChooser (eps=-1000) should have overridden some production rule modes"
        );
        // Every sampled rule_mode is a production rule mode (not a mode chosen by the policy net).
        let mut n_override_rule_modes = 0usize;
        for p in &log {
            match p.kind {
                Kind::NormalStart => {
                    assert!(
                        matches!(p.rule_mode, CandMode::Normal | CandMode::StartStack),
                        "NormalStart rule_mode must be Normal/StartStack, got {:?}",
                        p.rule_mode
                    );
                    n_override_rule_modes += 1;
                }
                Kind::StackStep => {
                    assert!(
                        matches!(p.rule_mode, CandMode::Stack | CandMode::Fire | CandMode::Abort),
                        "StackStep rule_mode must be Stack/Fire/Abort, got {:?}",
                        p.rule_mode
                    );
                    n_override_rule_modes += 1;
                }
            }
            assert_eq!(p.opt_names.len(), p.opt_emp.len());
        }
        assert!(n_override_rule_modes > 0);
        // Valid `.azd` records were emitted: header + at least one well-formed record.
        let files = shard_files(&out_dir);
        assert_eq!(files.len(), 1, "expected one shard, got {files:?}");
        for f in &files {
            let (fmt, enc, st, ca, naux, _, nrec) = read_azd(f);
            assert_eq!(fmt, azdata::FORMAT_VERSION);
            assert_eq!(enc, v3core::encode::ENCODE_VERSION);
            assert_eq!(st as usize, STATE);
            assert_eq!(ca as usize, CAND);
            assert_eq!(naux as usize, N_AUX);
            assert!(nrec > 0, "empty shard {}", f.display());
        }
        let _ = std::fs::remove_dir_all(&root);
        restore_cfg(&saved);
    }
}
