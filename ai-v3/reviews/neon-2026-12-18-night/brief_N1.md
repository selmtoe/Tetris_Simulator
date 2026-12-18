# BRIEF: Near-Horizon Scoring, Per-Choice Agreement, Dual-Score Control, and Rollout Cost Caps in `modefork.rs`

## 1. Goal

Upgrade `bench/src/bin/modefork.rs` (and ONLY `bench/src/bin/modefork.rs`, including its inline `#[cfg(test)] mod tests`) so that `modefork` can:
1. Score forked rollout branches directly from **near-horizon outcomes** over `[t, t + H]` (`--score near`) without needing a leaf value network, while keeping the existing leaf-bootstrapped WDL mode (`--score wdl`) intact for comparison and backwards compatibility.
2. Output **per-choice reproducibility statistics** (`Start-Normal`, `Fire-Stack`, `Abort-Stack`, and `Pc-Normal` when PCs are enabled) in `--agree`, plus **near-horizon outcome diagnostics** (`NEAR_STATS`).
3. Run an **apples-to-apples dual-score control in a single `--agree` run**: when `--score near --agree --vnet <path>` is passed (or `--score wdl --agree`), evaluate both `near` and `wdl` scores on the **exact same sampled positions and rollout trajectories**, printing `AGREE` and `AGREE_PAIR` blocks for both modes with zero extra rollouts.
4. Apply **rollout-only cost caps** (`RolloutSwitch` wrapper inside `modefork.rs`) that reduce `V3_PRED` (`opp_forecast`) and safe-height `V3_SURV=2` (`surv_fork`) overhead strictly inside rollouts—never touching the main sampling game, never mutating process-global `v3core::cfg`, and never touching any file outside `bench/src/bin/modefork.rs`.
5. Drop PC forks by default (`--max-pc-per-game` default `0`, and omit `CandMode::Pc` from forked options when `max_pc_per_game == 0`) and enforce a strict horizon guard (`t_dec + horizon_ms <= cfg.time_cap_ms`) so every branch of every sampled position runs the exact same horizon `H`.

**Strict scope constraint:** Do NOT modify any file other than `bench/src/bin/modefork.rs`. Production code (`core/`, `bench/src/lib.rs`, `bench/src/chooser.rs`, `bench/src/pool.rs`, `train/`, etc.) must remain completely untouched.

---

## 2. Files to Read First

Read these files (read-only except `modefork.rs`) to match all types, visibility, and conventions exactly:
- `bench/src/bin/modefork.rs` (full file — the ONLY file you will modify)
- `bench/src/lib.rs` (specifically `Switch` fields around lines 771–818, `surv_fork` lines 1116–1204, `choose_with_candidates` lines 2435–2961, `choose_impl_mode` lines 3035–3215)
- `core/src/game.rs` (`PlayerState`, `total_incoming()`, `max_ren`, `Bot` trait, `MatchState`, `MatchResult`, `match_run`)
- `core/src/azdata.rs` (`Record`, `POLICY_MASK`, `FLAG_HAS_CAND_WDL`, `FORMAT_VERSION`)
- `core/src/board.rs` (`Board::height_max`)

---

## 3. Exact Specification of Changes in `bench/src/bin/modefork.rs`

### 3.1. New Types and CLI Options

Add `ScoreMode`:
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScoreMode {
    Wdl,
    Near,
}
impl ScoreMode {
    fn parse(s: &str) -> Result<ScoreMode, String> {
        match s {
            "wdl" => Ok(ScoreMode::Wdl),
            "near" => Ok(ScoreMode::Near),
            _ => Err(format!("--score: expected wdl|near, got {s:?}")),
        }
    }
    fn name(self) -> &'static str {
        match self {
            ScoreMode::Wdl => "wdl",
            ScoreMode::Near => "near",
        }
    }
}
```

Update `Args` fields and defaults in `parse_args()`:
- Change existing defaults:
  - `horizon_ms`: `25_000` (was `15_000`)
  - `rollout_nodes`: `3000` (was `6000`)
  - `max_pc_per_game`: `0` (was `1`)
- Add new fields to `Args`:
  - `score: ScoreMode` — CLI `--score <wdl|near>`, default `ScoreMode::Near`
  - `near_atk_w: f32` — CLI `--near-atk-w <f32>`, default `0.40`
  - `near_atk_scale: f32` — CLI `--near-atk-scale <f32>`, default `20.0`
  - `near_me_danger_w: f32` — CLI `--near-me-danger-w <f32>`, default `0.60`
  - `near_opp_danger_w: f32` — CLI `--near-opp-danger-w <f32>`, default `0.25`
  - `near_ren_w: f32` — CLI `--near-ren-w <f32>`, default `0.0`
  - `rollout_pred_stride: u32` — CLI `--rollout-pred-stride <u32>`, default `4`
  - `rollout_surv_min_h: u32` — CLI `--rollout-surv-min-h <u32>`, default `10`

Add validation in `parse_args()`:
- `near_atk_w`, `near_me_danger_w`, `near_opp_danger_w`, `near_ren_w`: must be finite and `>= 0.0`.
- `near_atk_scale`: must be finite and `> 0.0`.
- `rollout_pred_stride`: must be `>= 1` (`1` disables striding).
- (`rollout_surv_min_h == 0` is valid and disables Stack-mode `V3_SURV` gating.)

### 3.2. Near-Horizon Score Formula

Define a pure, unit-testable struct and functions:
```rust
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
```

Danger function (quadratic above knee 12, saturated at 22):
```rust
fn terminal_danger(proj_h: u32) -> f32 {
    let x = ((proj_h as f32 - 12.0) / 10.0).clamp(0.0, 1.0);
    x * x
}
```

Near-horizon score for one rollout:
```rust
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
```
Notice the invariants with default parameters (`lambda=3.0, atk_w=0.40, me_danger_w=0.60, opp_danger_w=0.25, ren_w=0.0`):
- Kill = `+1.0` strictly dominates any alive score (`<= +0.65`).
- Death = `-3.0` is strictly worse than any alive score (`>= -1.00`).

### 3.3. Tracking `max_ren` Inside `[t, t+H]` and Leaf Evaluation Gating

Inside `rollout_one`:
1. Right after `let mut st = pre.1.clone();`, reset `st.ps[sb.side].max_ren = -1;`. (`PlayerState::max_ren` is never read by search/encoding/Switch logic, and `apply_move_at` updates `st.max_ren = st.max_ren.max(st.ren)` on every clearing lock, so `st.ps[sb.side].max_ren` after `match_run` gives the exact lock-level max REN achieved within `[t, t+H]`.)
2. Compute `d_atk`:
   ```rust
   let d_atk = (st.ps[sb.side].attack_total as i32 - sb.base_attack.0 as i32)
       - (st.ps[1 - sb.side].attack_total as i32 - sb.base_attack.1 as i32);
   ```
3. Compute `me_proj_h` and `opp_proj_h` using `board.height_max().max(0) as u32 + total_incoming()` (again: `total_incoming()` already includes `pending`!).
4. Compute `killed_or_died`, `both_dead`, `emp_wdl`, and `leaf`:
   - If `r.winner == Some(sb.side)`: `killed_or_died = Some(true)`, `emp_wdl = [1.0, 0.0, 0.0]`, `wdl = [1.0, 0.0, 0.0]`, `leaf = false`.
   - Else if `r.winner == Some(1 - sb.side)`: `killed_or_died = Some(false)`, `emp_wdl = [0.0, 0.0, 1.0]`, `wdl = [0.0, 0.0, 1.0]`, `leaf = false`.
   - Else if `!st.ps[sb.side].alive && !st.ps[1 - sb.side].alive`: `killed_or_died = None`, `both_dead = true`, `emp_wdl = [0.0, 1.0, 0.0]`, `wdl = [0.0, 1.0, 0.0]`, `leaf = false`.
   - Else (both alive at `t + H`): `killed_or_died = None`, `both_dead = false`, `emp_wdl = [0.0, 1.0, 0.0]`, `leaf = true`.
5. **Leaf `VNet::eval_state` gating:** Only run `encode_tools` + `encode_state` + `net.eval_state` when `leaf == true` AND `net.is_some()` AND `(a.score == ScoreMode::Wdl || a.agree)`.
   - Thus `--score near` without `--agree` (or without `--vnet`) does **zero** leaf net evaluations and zero leaf `encode_tools` calls.
   - And `--score near --agree --vnet <path>` computes `wdl` via `VNet::eval_state` on the exact same leaf state for the cheap control.

### 3.4. Rollout-Only Cost Caps via `RolloutSwitch` Wrapper

Create a private wrapper `RolloutSwitch` inside `bench/src/bin/modefork.rs` (do NOT touch `bench/src/lib.rs` and do NOT call `v3core::cfg::set` inside `rollout_one`!):

```rust
struct NoopBot;
impl Bot for NoopBot {
    fn name(&self) -> String { "noop".into() }
    fn choose(&mut self, _v: &View) -> Option<Move> { None }
    fn box_clone(&self) -> Box<dyn Bot> { Box::new(NoopBot) }
}

struct RolloutSwitch {
    inner: Box<dyn Bot>, // always wraps a Switch
    forced_dec: Option<u32>,
    pred_allow_from: u32,
    pred_stride: u32,
    surv_min_h: u32,
}
```

Implement `RolloutSwitch::should_suppress(&self, sw: &Switch, v: &View) -> bool`:
1. If `sw.surv_off`: return `false` (already off; do not disturb).
2. If `self.forced_dec == Some(sw.n)`: return `true` (decision is already forced by `ForceCand::force_candidate`; avoids wasted 60k `opp_forecast` or 420k `surv_fork`).
3. Match `sw.mode`:
   - `Mode::Normal`:
     - If `sw.skip_at.contains(&sw.n)`: return `true` (`skip_at` forces `trig = false` anyway, so running `V3_PRED` is pure waste).
     - If `self.pred_stride > 1`:
       - If `sw.n < self.pred_allow_from` || `(sw.n - self.pred_allow_from) % self.pred_stride != 0`: return `true`.
     - Else `false`.
   - `Mode::Stack`:
     - If `self.surv_min_h == 0`: return `false`.
     - `let me_proj_h = v.me.board.height_max().max(0) as u32 + v.me.total_incoming();`
     - `let opp_h = v.opp.board.height_max().max(0) as u32;`
     - If `me_proj_h < self.surv_min_h && v.opp.ren < 0 && opp_h < 12`: return `true` (low safe stack, quiet opponent).
     - If `me_proj_h < self.surv_min_h.saturating_add(4) && v.me.total_incoming() < 4 && v.opp.ren < 0 && sw.sp % 2 == 1`: return `true` (moderate height, low incoming, opponent not RENing: check `V3_SURV=2` on even `sp` only).
     - Else `false` (`me_proj_h >= surv_min_h + 4`, or `total_incoming >= 4`, or `opp.ren >= 0`: ALWAYS run full `V3_SURV=2`).
   - `Mode::Ren | Mode::Done`: return `false`.

Implement `Bot` for `RolloutSwitch`:
- `choose(&mut self, v: &View)`: save `prev = sw.surv_off`; if `!prev && should_suppress` set `sw.surv_off = true`; call `self.inner.choose(v)`; restore `sw.surv_off = prev`; return result.
- `choose_action(&mut self, v: &View)`: same save/set/call `self.inner.choose_action(v)`/restore pattern! (Important: `match_run` calls `choose_action`, which delegates to `Switch::choose` internally.)
- `on_wake`, `name`, `reset`, `seed_game`, `box_clone`, `as_any`, `as_any_mut`: delegate properly (`as_any` / `as_any_mut` return `Some(self)`).

Update `sw_of(b: &mut Box<dyn Bot>) -> &mut Switch` so it unwraps `RolloutSwitch` transparently (needed at the end of `rollout_one` for `encode_tools` when leaf `V(s_T)` is evaluated).

In `rollout_one`:
- Only wrap a `Switch` in `RolloutSwitch` when `a.rollout_pred_stride > 1 || a.rollout_surv_min_h > 0`. (When `rollout_pred_stride == 1 && rollout_surv_min_h == 0`, do NOT wrap at all -> bit-identical to legacy uncapped rollouts.)
- Wrap BOTH `bots[sb.side]` and `bots[1 - sb.side]` if they downcast to `Switch` (after installing `ForceCand` and `push_normal_skip_window` on `bots[sb.side]` and running `cap_bot_nodes` on both):
  - For `bots[sb.side]`: `forced_dec = Some(sb.dec)`, `pred_allow_from = if sb.kind == Kind::NormalStart && opt.mode == CandMode::Normal { sb.dec.saturating_add(a.normal_skip_n) } else { sb.dec }`.
  - For `bots[1 - sb.side]`: `forced_dec = None`, `pred_allow_from = 0`.
- Remember to call `cap_bot_nodes` BEFORE wrapping (or make `cap_bot_nodes` unwrap `RolloutSwitch` too).

### 3.5. Target Arrays, PC Dropping, and Horizon Guard

1. Refactor target generation so Boltzmann policy takes explicit `(cand_idx, score)` pairs:
   - `boltzmann_policy(n_cands: usize, scored: &[(usize, f32)], tau: f32) -> Vec<f32>`
   - `target_arrays_with_scores(n_cands: usize, scored: &[(usize, f32)], cand_wdls: &[(usize, [f32; 3])], tau: f32) -> (Vec<f32>, Vec<f32>)`
   - Keep `advantage_scores` and `target_arrays` (delegating to the new helper) so existing unit test `boltzmann_policy_and_cand_wdl_masking` stays passing untouched.
   - Under `--score wdl`: `scores` = `advantage_scores(&mean_wdl, a.lambda)`, `cand_wdl` = `mean_wdl` (with leaf `V(s_T)`).
   - Under `--score near`: `scores` = mean of `near_score_one` over `k` futures, `cand_wdl` = mean of `emp_wdl` (`[p_kill_H, p_alive_H, p_die_H]`) over `k` futures. `chosen` = `argmax` of `scores`.
2. Drop PC when `max_pc_per_game == 0`:
   - Pass `include_pc: bool` (`a.max_pc_per_game > 0`) into `build_sample`; only push `CandMode::Pc` into `opts` when `include_pc` is `true`.
3. Horizon truncation guard in `run_game`:
   - Before evaluating a candidate sample moment at `t_dec`, check `t_dec.saturating_add(a.horizon_ms) <= cfg.time_cap_ms`. If `t_dec + horizon_ms > cfg.time_cap_ms`, skip sampling at this turn (so all sampled positions have full horizon `H`).

### 3.6. `--agree` Output: Per-Choice Stats, Dual-Score Control, and `NEAR_STATS`

1. Extend `PosStat` to carry:
   - `scores0: Vec<f32>`, `scores1: Vec<f32>` (active `--score` mode)
   - `ctrl_scores0: Vec<f32>`, `ctrl_scores1: Vec<f32>` (populated during `--agree` when a control mode is available: `wdl` when `a.score == ScoreMode::Near && a.vnet.is_some()`, or `near` when `a.score == ScoreMode::Wdl`; empty otherwise)
   - Near-horizon aggregate counts per position (across all rollouts evaluated for this position):
     `near_futures: u64`, `near_kills: u64`, `near_dies: u64`, `near_alive: u64`, `near_abs_datk_sum: f64`, `near_me_danger_sum: f64`, `near_opp_danger_sum: f64`, `near_max_ren_sum: f64`.
     (Accumulate `near_abs_datk_sum`, `near_me_danger_sum`, `near_opp_danger_sum` over `alive` futures; accumulate `near_max_ren_sum` over all futures using `o.max_ren.max(0) as f64`.)
2. Update the main `modefork` summary line to include `score={}` (`wdl` or `near`), keeping all existing fields intact.
3. Always print `NEAR_STATS` lines (for `kind=normal_start`, `kind=stack_step`, `kind=all` when `near_futures > 0`):
   ```text
   NEAR_STATS kind=<kind> futures=<N> kill_pct=<f:.1> die_pct=<f:.1> alive_pct=<f:.1> mean_abs_datk=<f:.2> mean_me_danger=<f:.3> mean_opp_danger=<f:.3> mean_max_ren=<f:.2>
   ```
4. Update `print_agree`:
   - Print `AGREE` lines prefixed with `score=<mode>`:
     ```text
     AGREE score=<mode> kind=<kind> positions=<N> leaf_eval_pct=<f:.1> core_s_per_pos=<f:.4> core_s_per_pos_pass=<f:.4> pearson_r=<r> spearman_rho=<rho> top1_agree_pct=<f:.1> top1_margin05_n=<M> top1_margin05_agree_pct=<f:.1> (lambda=<l> tau=<t>)
     ```
   - Print **per-choice** `AGREE_PAIR` lines for each pair:
     - `Start-Normal` on `normal_rows`: `d = scores[1] - scores[0]`
     - `Fire-Stack` on `stack_rows`: `d = scores[1] - scores[0]`
     - `Abort-Stack` on `stack_rows`: `d = scores[2] - scores[0]`
     - `Pc-Normal` on `pc_rows` (only if `!pc_rows.is_empty()`): `d = scores[2] - scores[0]`
     Exact format:
     ```text
     AGREE_PAIR score=<mode> pair=<name> n=<N> pearson_r=<r> spearman_rho=<rho> sign_agree_pct=<f:.1> pos0_pct=<f:.1> margin05_n=<M> margin05_agree_pct=<f:.1> mean_d0=<f:.4> std_d0=<f:.4>
     ```
     Definitions:
     - `sign_agree_pct`: `100.0 * count((d0 > 0 && d1 > 0) || (d0 < 0 && d1 < 0) || (d0 == 0 && d1 == 0)) / n`
     - `pos0_pct`: `100.0 * count(d0 > 0.0) / n`
     - `margin05_n`: `count(d0.abs() >= 0.05)`
     - `margin05_agree_pct`: `100.0 * count(d0.abs() >= 0.05 && ((d0 > 0 && d1 > 0) || (d0 < 0 && d1 < 0))) / margin05_n` (or `0.0` if `margin05_n == 0`)
     - `mean_d0`, `std_d0`: mean and population std of `d0` across the `n` positions.
   - If the control score mode is populated (`ctrl_scores0` non-empty on rows), print a second full block of `AGREE` and `AGREE_PAIR` lines for the control mode (`score=wdl` if active is `near`, or `score=near` if active is `wdl`).

---

## 4. Tests That Must Pass

1. **All existing unit tests in `bench/src/bin/modefork.rs`** must continue to pass without weakening any assertion:
   - `redraw_now_synchronizes_both_players_and_is_deterministic`
   - `boltzmann_policy_and_cand_wdl_masking`
   - `pearson_and_spearman_math`
   - `stratified_sampling_covers_midgame_and_varied_sp`
   - `normal_skip_n_populates_skip_at_window`
   - `force_cand_continues_multi_piece_pc`
   - `atomic_shard_resume_and_overwrite` (update its `Args` struct literal for the new fields)
   - `smoke_fork_with_random_vnet_writes_valid_azd_v2` (set `score: ScoreMode::Wdl`, `rollout_pred_stride: 1`, `rollout_surv_min_h: 0`, `max_pc_per_game: 1` so it tests backwards-compatible `wdl` mode)
2. **Add these 5 new unit tests in `bench/src/bin/modefork.rs`**:
   - `near_score_formula_bounds_and_asymmetry`:
     - Verify kill = `+1.0`, death = `-lambda` (`-3.0`), simultaneous death = `0.0`.
     - Verify alive extreme best (`d_atk = 1000, opp_proj_h = 30, me_proj_h = 0`) is strictly `< 1.0` and equals `near_atk_w + near_opp_danger_w` within `1e-5`.
     - Verify alive extreme worst (`d_atk = -1000, me_proj_h = 30, opp_proj_h = 0`) is strictly `> -lambda` and equals `-(near_atk_w + near_me_danger_w)` within `1e-5`.
     - Verify `terminal_danger(h) == 0.0` for `h <= 12`, `0.16` for `h = 16`, `1.0` for `h >= 22`.
     - Verify `near_ren_w == 0.0` ignores `max_ren`, while `near_ren_w = 0.1` adds `0.1 * clamp(max_ren, 0, 15) / 15.0`.
   - `pair_agree_stats_math`:
     - Test the helper computing `AGREE_PAIR` stats on hand-constructed `(d0, d1)` vectors (including ties, signs, `|d0| >= 0.05` filtering, `pos0_pct`, `mean_d0`, `std_d0`, `pearson_r`, `spearman_rho`).
   - `rollout_switch_gating_and_restore`:
     - Construct a `Switch` and wrap it in `RolloutSwitch`; verify `should_suppress` returns:
       - `true` on `forced_dec == Some(n)`,
       - `true` on `Mode::Normal` inside `skip_at`,
       - `false` on `Mode::Normal` at `n == pred_allow_from` and `pred_allow_from + 4`, `true` at `+1, +2, +3`,
       - `true` on `Mode::Stack` when `me_proj_h < 10 && opp.ren < 0 && opp_h < 12`,
       - `false` on `Mode::Stack` when `me_proj_h >= 14` (regardless of `sp % 2`),
       - `false` on `Mode::Stack` when `opp.ren >= 0` (even if `me_proj_h < 10`),
       - `true` on `Mode::Stack` when `me_proj_h == 11 && me.total_incoming() == 0 && opp.ren < 0 && sp == 3`, and `false` when `sp == 4`,
     - Call `choose` / `choose_action` through `RolloutSwitch` and verify `inner.surv_off` is restored to `false` afterwards.
   - `near_mode_smoke_no_vnet_and_dual_score_control`:
     - Run `modefork` with `ScoreMode::Near`, `vnet: None`, `agree: true`, `max_pc_per_game: 0`, `rollout_pred_stride: 4`, `rollout_surv_min_h: 10`, `games: 2, k: 2, horizon_ms: 2000, rollout_nodes: 400`.
     - Verify: `positions > 0`, `records == positions`, `pc_positions == 0`, `forced_miss == 0`, valid `.azd` v2 records (policy sums to 1 over forked options, `-1.0` elsewhere; `cand_wdl` in `[0, 1]` and sums to 1 over forked options, `-1.0` elsewhere), and bit-identical shards on a second run.
     - Run again with `ScoreMode::Near`, `vnet: Some(random_vnet)`, `agree: true`, and verify `leaf_rate > 0.0` (control leaf evals ran) and shards are still valid `.azd` v2 and bit-identical to the `vnet: None` shards (proving `--vnet` in `--score near --agree` only affects control statistics and NEVER alters the written `.azd` training records!).
   - `horizon_guard_skips_truncated_positions`:
     - Set `V3_TIMECAP = 2000`, `horizon_ms = 2500`, `normal_t_min = 0, normal_t_max = 0`; verify `positions == 0` (no truncated position sampled).

---

## 5. How to Build, Test, and Measure

Run inside your workspace copy:
1. Build and run all unit tests in `modefork`:
   - `cargo test --release -p bench --bin modefork`
   - (If `third_party/cold-clear-reference` is not present in the isolated worker copy, use `cargo test --release -p bench --no-default-features --bin modefork` and note this in `results.md`; do NOT leave any edits in `Cargo.toml`.)
2. Run a tiny CLI smoke benchmark (e.g., 4 games, `k=2`, `horizon-ms 5000`, `--allow-bare-env`, `--score near --agree`, comparing `--rollout-pred-stride 4 --rollout-surv-min-h 10 --rollout-nodes 3000` vs `--rollout-pred-stride 1 --rollout-surv-min-h 0 --rollout-nodes 6000`) to confirm the CLI flags, `NEAR_STATS`, `AGREE`, and `AGREE_PAIR` output format and speedup.

---

## 6. What to Write in `results.md`

Write a concise `results.md` containing:
1. **Changed files** (confirming ONLY `bench/src/bin/modefork.rs` was modified).
2. **Design summary**: exact CLI flags added, defaults, `RolloutSwitch` gating rules, and confirmation that `vnet: Some(...)` with `--score near --agree` produces bit-identical `.azd` shards to `vnet: None`.
3. **Test results**: exact command run and full test pass list (all 8 existing + 5 new tests).
4. **CLI smoke output**: verbatim `modefork`, `NEAR_STATS`, `AGREE`, and `AGREE_PAIR` lines (including dual-score control output with a random vnet) and wall/core-s timing comparison between capped and uncapped rollouts.
