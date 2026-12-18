# BRIEF: Near-Horizon Pure-WDL Modefork (`--score emp`, `--rollout-no-new-start`, Boundary Sampling) & Aligned `WDL_H` Training/Eval

## Goal
Re-align the ai-v3 AlphaZero training pipeline to a unified, proxy-free near-horizon target **`WDL_H = [kill_H, alive_H, die_H]`** (`H = 25,000 ms`) across BOTH the state value head `V(s)` and the candidate advantage head `Q(s, a) = V(s) + dq(s, a)`, trained via unbiased multinomial cross-entropy (no sharp per-position Boltzmann targets). Specifically:

1. In `ai-v3/bench/src/bin/modefork.rs`:
   - Add pure empirical near-horizon scoring (`--score emp`), eliminating hand-tuned proxy terms (`d_atk`, `danger`) while preserving existing `wdl` and `near` modes and all existing tests.
   - Add `--rollout-no-new-start` (suppresses `V3_PRED` on OUR side's `Mode::Normal` turns inside rollouts while keeping `Mode::Stack` `V3_SURV=2` 100% intact) and `--opp-pred-stride <N>` (controls opponent `Switch` `Mode::Normal` `V3_PRED` stride independently). This simultaneously fixes commitment asymmetry (`Normal`/`Abort` re-triggering a REN 1.5 s later) and eliminates ~85% of rollout `V3_PRED` (60k-node `opp_forecast`) CPU cost.
   - Add 1-step retrospective boundary sampling (`--boundary-sample`) that captures BOTH regular positions and the exact production decision boundaries (`rule == StartStack`, `rule == Fire`, `rule == Abort`), with per-rule empirical outcome reporting (`EMP_STATS` and per-rule `AGREE_PAIR` / `PAIR_STATS`).
2. In `ai-v3/train/az_train.py` and `ai-v3/train/az_eval.py`:
   - Add `--wdl-horizon-ms <H>` (default `0` = legacy full-game WDL, bit-identical when `0`) to relabel trajectory records into `[kill_H, alive_H, die_H]` keyed strictly by `(dirname(abspath(file)), game_id)`, masking censored time-cap draws.
   - Add a held-out fork calibration & unbiased policy-lift evaluation section to `az_eval.py` (comparing `Q_H` against `state-only V_H`, constant priors, constant action choices, `Start-Normal` threshold sweep, and decile calibration).

**CRITICAL PRODUCTION CONSTRAINT:**
Do **NOT** modify any production bot or core engine files (`ai-v3/core/**`, `ai-v3/bench/src/lib.rs`, `ai-v3/bench/src/chooser.rs`, `ai-v3/bench/src/cands.rs`, `ai-v3/bench/src/waitcand.rs`, `ai-v3/bench/src/pool.rs`, `ai-v3/bench/src/pc.rs`). Only touch:
- `ai-v3/bench/src/bin/modefork.rs`
- `ai-v3/train/az_train.py`
- `ai-v3/train/az_eval.py`
- Python unit tests (e.g. `ai-v3/train/test_wdl_horizon.py` or existing test files under `ai-v3/train/`)

## Files to Read First
- `ai-v3/bench/src/bin/modefork.rs` (especially `Args`, `ScoreMode`, `RolloutSwitch`, `rollout_one`, `evaluate_sample`, `run_game`, `PosStat`, `print_near_stats`, `print_agree`, and `mod tests`)
- `ai-v3/bench/src/lib.rs` (read-only! Verify `Switch` public fields, `Switch::surv_off` effects at lines ~2371, ~3039, ~3195, and `v3core::features::plan_floor`)
- `ai-v3/core/src/game.rs` (read-only! Verify `MatchState` public fields and `match_run` pause semantics)
- `ai-v3/core/src/azdata.rs` (read-only! Verify flags `FLAG_CENSORED_20S`, `FLAG_HAS_CAND_WDL`, `Record` layout)
- `ai-v3/train/az_train.py` (full file)
- `ai-v3/train/az_eval.py` (full file, especially temporal `tte_est` game-key grouping and candidate/fork metrics)
- `ai-v3/train/az_data.py` (read-only! Verify `AzDataset` metadata arrays: `file_idx`, `paths`, `game_id`, `t_ms`, `result`, `flags`, `aux`)

## Exact Changes

### Part 1: `ai-v3/bench/src/bin/modefork.rs`

1. **`ScoreMode::Emp` (`--score emp`)**:
   - Extend `ScoreMode` enum with `Emp` (`"emp"`). Keep the existing default `ScoreMode::Near` so all 13 existing unit tests remain backward-compatible.
   - For `ScoreMode::Emp`:
     - Leaf net `VNet` is NOT called at `t + H` (except if `--agree` is passed with `--vnet`, where `Wdl` control is still computed; without `--vnet`, no control needed).
     - `active_wdls` = `forked_emp` (`[p_kill_H, p_alive_H, p_die_H]`, mean over `K` rollouts of `o.emp_wdl`).
     - `active_scores` = `advantage_scores(&forked_emp, a.lambda)` (`= p_kill_H - lambda * p_die_H`).
     - `cand_wdl` written to the `.azd` `Record` is `forked_emp` on the forked option indices and `[-1, -1, -1]` on all non-forked candidates (same masking rules as existing modes).
     - For `--score emp` without `--vnet` and with `--agree`: optionally run `ScoreMode::Near` as the control block (same rollouts, zero extra rollout cost!) so we can inspect `emp` vs `near` side-by-side on the exact same rollouts. When `--vnet` IS provided with `--score emp --agree`, keep `ScoreMode::Wdl` as control (or print `near` too if cheap).

2. **Rollout `V3_PRED` controls (`--rollout-no-new-start`, `--opp-pred-stride`)**:
   - Add CLI flags:
     - `--rollout-no-new-start` (boolean flag, default `false`).
     - `--opp-pred-stride <u32>` (default `1`, must be `>= 1`).
   - Extend `RolloutSwitch` with field `no_new_start: bool`.
   - In `RolloutSwitch::should_suppress_with(...)`:
     - Keep `if sw.surv_off { return false; }` and `if forced_dec == Some(sw.n) { return true; }`.
     - In `Mode::Normal`: if `no_new_start` is `true`, return `true` unconditionally (suppresses `V3_PRED` / 60k-node `opp_forecast` on all `Mode::Normal` decisions of that wrapped `Switch`, preventing unintended new REN starts during the rollout window while leaving `CcStyleBot` normal play 100% untouched). Otherwise preserve existing `skip_at` and `pred_stride` logic.
     - In `Mode::Stack`: preserve existing `surv_min_h` logic unchanged (so when `--rollout-surv-min-h 0`, `should_suppress_with` ALWAYS returns `false` on `Mode::Stack` turns, keeping `V3_SURV=2` and `V3_PLAN` 100% intact!).
   - In `rollout_one`:
     - Wrap `Switch` bots whenever `a.rollout_pred_stride > 1 || a.rollout_surv_min_h > 0 || a.rollout_no_new_start || a.opp_pred_stride > 1`.
     - For `idx == sb.side` (our side): `no_new_start = a.rollout_no_new_start`, `pred_stride = a.rollout_pred_stride`, `surv_min_h = a.rollout_surv_min_h`.
     - For `idx != sb.side` (opponent side): `no_new_start = false`, `pred_stride = a.opp_pred_stride`, `surv_min_h = a.rollout_surv_min_h`.
     - Note: verify with a unit test that when `--rollout-no-new-start` is enabled and `surv_min_h == 0`, our `Normal` branch stays in `Mode::Normal` for the full rollout without calling `V3_PRED` starts, while our `StartStack` / `Stack` branch still enters `Mode::Stack`, keeps `V3_SURV=2` active, and transitions cleanly.

3. **Lightweight `MatchState` snapshot & 1-step Retrospective Boundary Sampling (`--boundary-sample`)**:
   - Add CLI flags:
     - `--boundary-sample` (boolean flag, default `false` so existing behavior/tests are unchanged).
     - `--start-rule-limit <usize>` (default `1`): max bonus `NormalStart` samples per game where production `Switch` chooses `StartStack` (`Normal -> Stack`).
     - `--fire-rule-limit <usize>` (default `1`): max bonus `StackStep` samples per game where production `Switch` chooses `Fire` (`Stack -> Ren`) or `Abort` (`Stack -> Normal | Done`).
     - `--stack-min-sp <u32>` (default `5`): minimum `sp` for regular (`rule == Stack`) `StackStep` samples when `--boundary-sample` is enabled.
   - Add helper `fn clone_match_state_no_tl(st: &MatchState) -> MatchState` that clones every public field of `MatchState` EXCEPT setting `tl: None` (avoiding copying the growing per-second timeline vector).
   - Add `rule_mode: CandMode` to `PosStat` (default `CandMode::Normal` for `NormalStart` and `CandMode::Stack` for `StackStep` in legacy mode, or exact observed `rule_mode` when `--boundary-sample` is enabled).
   - In `run_game`, when `a.boundary_sample` is `true`:
     - Track `regular_normal_count` (cap `normal_limit`), `start_rule_count` (cap `if a.kinds != Kinds::Stack { a.start_rule_limit } else { 0 }`), `regular_stack_count` (cap `stack_limit`), `fire_rule_count` (cap `if a.kinds != Kinds::Normal { a.fire_rule_limit } else { 0 }`), `pc_count` (cap `max_pc_limit`).
     - Before stepping `match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1)))`, if `our_pending_t == Some(t_min)` and `t_dec.saturating_add(a.horizon_ms) <= cfg.time_cap_ms`:
       - Determine if this turn is a snapshot candidate (only clone `(clone_bots(&bots), clone_match_state_no_tl(&st))` when actually needed!):
         - `Mode::Normal`: snapshot if:
           - `pc_bonus` condition holds, OR
           - (`start_rule_count < start_rule_cap && t_dec >= a.normal_t_min && t_dec <= a.normal_t_max && last_start_rule_dec.map_or(true, |d| n_dec >= d + 6)`), OR
           - (`regular_normal_count < normal_limit && regular_normal_count < plan.normal_targets.len() && t_dec >= plan.normal_targets[regular_normal_count] && last_normal.map_or(true, |d| n_dec >= d + 12)`).
         - `Mode::Stack`: snapshot if `sp >= 2` and (`fire_rule_count < fire_rule_cap` || `regular_stack_count < stack_limit`).
       - Execute the 1-decision main-game step: `let step_res = match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1)));`.
       - Read `mode_after = sw_of(&mut bots[side]).mode`.
       - If we took a `pre_snap`:
         - For `mode == Mode::Normal`:
           - `rule_mode = if mode_after == Mode::Stack { CandMode::StartStack } else { CandMode::Normal }`.
           - Priority order:
             1. `pc_bonus` (if `pc_count < max_pc_limit` and `pc::plan_now` found one)
             2. `rule_mode == CandMode::StartStack && start_rule_count < start_rule_cap && last_start_rule_dec.map_or(true, |d| n_dec >= d + 6)` -> take as `NormalStart`, increment `start_rule_count`, set `last_start_rule_dec = Some(n_dec)` and `last_normal = Some(n_dec)`.
             3. `rule_mode == CandMode::Normal && regular_normal_count < normal_limit && regular_normal_count < plan.normal_targets.len() && t_dec >= plan.normal_targets[regular_normal_count] && last_normal.map_or(true, |d| n_dec >= d + 12)` -> take as `NormalStart`, increment `regular_normal_count`, set `last_normal = Some(n_dec)`.
         - For `mode == Mode::Stack`:
           - `rule_mode = match mode_after { Mode::Ren => CandMode::Fire, Mode::Normal | Mode::Done => CandMode::Abort, Mode::Stack => CandMode::Stack }`.
           - Compute `well = sw_of(&mut pre_snap.0[side]).stack.w.st_well as i32`, `hf = v3core::features::plan_floor(&pre_snap.1.ps[side].board, 4, Some(well)).hf`, `me_h = pre_snap.1.ps[side].board.height_max()`, `me_inc = pre_snap.1.ps[side].total_incoming()`. (Note: `total_incoming()` ALREADY includes `pending`; do NOT add `pending` again!)
           - Priority order:
             1. `matches!(rule_mode, CandMode::Fire | CandMode::Abort) && fire_rule_count < fire_rule_cap && last_fire_rule_dec.map_or(true, |d| n_dec >= d + 6)` -> take as `StackStep`, increment `fire_rule_count`, set `last_fire_rule_dec = Some(n_dec)`, `last_stack_sp = Some(sp)`.
             2. `rule_mode == CandMode::Stack && regular_stack_count < stack_limit && (sp >= a.stack_min_sp || hf >= 5 || me_h >= 12 || me_inc >= 4) && last_stack_sp.map_or(true, |s| sp >= s + 3)` -> take as `StackStep`, increment `regular_stack_count`, set `last_stack_sp = Some(sp)`.
         - If taken, call `build_sample` + `evaluate_sample` on `pre_snap` and store `ev.stat.rule_mode = rule_mode`.
       - If `step_res` was `Some(r)`, set `finished = Some(r); break;`.
       - Early fast-forward to end of game ONLY when ALL caps (`regular_normal_count >= normal_limit && start_rule_count >= start_rule_cap && regular_stack_count >= stack_limit && fire_rule_count >= fire_rule_cap && pc_count >= max_pc_limit`) are reached.
     - Note: in existing `modefork.rs` line 1566, `st.ps[side].pending + st.ps[side].total_incoming()` double-counted `pending` because `total_incoming()` already includes `pending`. In the new `--boundary-sample` branch, use `total_incoming()` cleanly without double counting.

4. **Per-Option & Per-Rule Diagnostic Reporting**:
   - Store per-option empirical counts `(kills, dies, alive)` for pass 0 in `PosStat` (e.g., `opt_emp: Vec<[u64; 3]>` aligned with `sb.opts`, and `opt_names: Vec<&'static str>`).
   - Print `EMP_STATS` lines unconditionally (even WITHOUT `--agree`!) at the end of `run()`:
     - For each `(kind, rule_filter)` group:
       - `normal_start` (`rule=all`, `rule=Normal`, `rule=StartStack`)
       - `stack_step` (`rule=all`, `rule=Stack`, `rule=Fire`, `rule=Abort`)
     - Print:
       `EMP_STATS kind=<k> rule=<r> positions=<n> opt=<name> futures=<f> kill_pct=<..> die_pct=<..> alive_pct=<..> mean_s=<..>`
       (one line per option in that group, where `mean_s = (kills - lambda * dies) / futures`).
   - Also print `PAIR_STATS` lines unconditionally (even WITHOUT `--agree`, using pass-0 `scores0`!):
     - `Start-Normal` (`rule=all`, `rule=Normal`, `rule=StartStack`)
     - `Fire-Stack` (`rule=all`, `rule=Stack`, `rule=Fire`)
     - `Abort-Stack` (`rule=all`, `rule=Stack`, `rule=Fire`)
     - Columns: `n`, `pos0_pct` (fraction with `d0 > 0`), `neg0_pct` (`d0 < 0`), `tie0_pct` (`d0 == 0`), `mean_d0`, `std_d0`.
   - Keep existing `modefork ...`, `NEAR_STATS`, `AGREE`, and `AGREE_PAIR` output formats intact so no existing log parser or test breaks.

---

### Part 2: `ai-v3/train/az_train.py` & `ai-v3/train/az_eval.py`

1. **Unified Near-Horizon Target (`--wdl-horizon-ms <H>`) in BOTH `az_train.py` and `az_eval.py`**:
   - Add CLI flag `--wdl-horizon-ms` (`int`, default `0`).
   - When `H == 0`: **100% unchanged legacy behavior** (full-game `result` -> class 0/1/2, zero masking on `l_v`).
   - When `H > 0`:
     - Write a shared helper function (e.g., `compute_horizon_targets(ds, horizon_ms)` in `az_train.py`, imported or mirrored cleanly in `az_eval.py`) that computes `(cls_h, v_valid_h)` over the entire dataset `ds` once at startup:
       - Group all records `0..len(ds)` by game key `(os.path.dirname(os.path.abspath(ds.paths[int(ds.file_idx[i])])), int(ds.game_id[i]))`. (NEVER bare `game_id`, because multiple directories can share `game_id` 0..N-1!)
       - For each game key, compute `t_end_est = max(t_ms)` over all records in that game.
       - For each record `i`:
         - `dt = int(t_end_est[g]) - int(ds.t_ms[i])`
         - `r = int(ds.result[i])`
         - `censored = (r == 0 and dt < H) or (H <= 20000 and bool(int(ds.flags[i]) & FLAG_CENSORED_20S))`
         - `v_valid_h[i] = not censored`
         - If `r > 0 and dt <= H`: `cls_h[i] = 0` (`kill_H`)
         - Else if `r < 0`:
           - If `H == 20000 and not bool(int(ds.flags[i]) & FLAG_CENSORED_20S)`: `cls_h[i] = 2 if float(ds.aux[i, 0]) > 0.5 else 1` (exact!)
           - Else: `cls_h[i] = 2 if dt <= H else 1` (`die_H` vs `alive_H`)
         - Else: `cls_h[i] = 1` (`alive_H`)
     - In `az_train.py`:
       - Pass `cls_h` and `v_valid_h` per batch (`tb["cls"]`, `tb["v_valid"]`).
       - Compute `l_v` as mean cross-entropy strictly over `v_valid == True` rows (safe `0.0` if empty).
       - On non-fork trajectory rows in `q_supervised_losses`, also skip rows where `v_valid == False` (fork rows with `cand_wdl[:, 0] >= 0.0` are ALWAYS supervised by `cand_wdl` directly, unaffected by `v_valid`).
       - Print the relabeled `W/D/L` (i.e. `kill_H/alive_H/die_H`) share and `v_valid` count at startup when `H > 0`.
       - In `evaluate(...)`: compute `val_v_ce`, `val_v_brier`, `val_loss_auc` (`die_H` AUC), and also `val_win_auc` (`kill_H` AUC) strictly over `v_valid == True` rows using `cls_h`!
     - In `az_eval.py`:
       - Support `--wdl-horizon-ms` (default `0`) using the exact same `compute_horizon_targets` logic!
       - Compute section 1 (State Value `V(s)`: CE, Brier, predicted vs empirical `[kill_H, alive_H, die_H]` means, `roc_auc_loss` = `die_H` AUC, `roc_auc_win` = `kill_H` AUC, 10-bin reliability table for `P_V(die_H)`, and per-mode breakdown) and section 3/5 (constant & heuristic baselines + deltas) on `(cls_h, v_valid_h)`!

2. **Held-Out Fork Calibration & Unbiased Policy-Lift Report in `az_eval.py`**:
   - When fork records (`FLAG_HAS_CAND_WDL != 0` with `>= 2` unmasked `cand_wdl` rows) exist in the evaluation split and `--state-only` is NOT set, add a clean section **`7) Held-out fork Q calibration & unbiased policy lift`** (printed to stdout and included in `--out <report.json>` under `"fork_lift"`):
     - Use `--lambda-val` (float, default `3.0`) for score `S = p_0 - lambda * p_2`.
     - **CE comparison on all unmasked fork rows (`cand_wdl[:, 0] >= 0`)**:
       - `q_ce`: cross-entropy of `softmax(q_wdl)` vs `cand_wdl`
       - `v_only_ce`: cross-entropy of `softmax(v_wdl[owner])` vs `cand_wdl` (measures exact gain from `dq_wdl` over state-only `V`!)
       - `const_ce`: cross-entropy of empirical mean `cand_wdl` prior vs `cand_wdl`
       - Print `delta_q_vs_v = q_ce - v_only_ce` and `delta_q_vs_const = q_ce - const_ce`.
     - **Decode each forked candidate's `CandMode`** from candidate row `ca[:, 0:7]` (`argmax` of the 7-way mode one-hot: `0=Normal, 1=StartStack, 2=Stack, 3=Fire, 4=Ren, 5=Abort, 6=Pc`).
     - **Group forked positions into:**
       - `normal_start`: positions having unmasked `Normal` (0) and `StartStack` (1) candidates.
       - `stack_step`: positions having unmasked `Stack` (2), `Fire` (3), and `Abort` (5) candidates.
     - For `normal_start` (unbiased empirical `S_emp = cw[0] - lambda * cw[2]`):
       - Report `n`, `always_Normal` mean `S_emp`, `always_StartStack` mean `S_emp`, `net_argmax` (`S_pred(Start) > S_pred(Normal)`) mean `S_emp` + `start_rate`.
       - Threshold sweep: for `eps` in `[-0.20, -0.10, -0.05, 0.0, 0.05, 0.10, 0.20]`, print `start_rate`, empirical `mean_S` of taking Start when `S_pred(Start) - S_pred(Normal) >= eps` else Normal, and empirical `mean_d` (`S_emp(Start) - S_emp(Normal)`) on the taken subset.
       - 10-decile (or 5-quantile if `n < 100`) calibration table of predicted `d_pred = S_pred(Start) - S_pred(Normal)` vs actual empirical `d_emp = S_emp(Start) - S_emp(Normal)` (mean pred, mean actual, count per bin).
     - For `stack_step`:
       - Report `n`, `always_Stack`, `always_Fire`, `always_Abort`, `net_argmax` (3-way) mean `S_emp` and chosen-mode shares (`stack%`, `fire%`, `abort%`), plus pairwise `Fire-Stack` and `Abort-Stack` `net_argmax` vs constant baselines and 5-quantile calibration of `d_pred` vs `d_emp`.
   - Keep `--val-fold` supported in `az_eval.py` (check if `--val-fold` already exists; if not, add `--val-fold` default `0` matching `az_train.py`!).

## Tests That Must Pass
1. **Existing Rust tests** (all must pass unchanged):
   - `cargo test --release -p v3core --lib --no-default-features`
   - `cargo test --release -p bench --lib --no-default-features`
   - `cargo test --release -p bench --bin modefork --no-default-features` (all 13 existing tests + new tests below)
2. **New Rust unit tests in `ai-v3/bench/src/bin/modefork.rs`**:
   - `emp_score_matches_kill_minus_lambda_die_and_no_leaf_vnet`: verify `--score emp` produces `cand_wdl == forked_emp` and `scores == p_kill - lambda * p_die` with `vnet = None`, and `AGREE` runs cleanly.
   - `rollout_no_new_start_blocks_normal_starts_only`: verify `RolloutSwitch` with `no_new_start = true` and `surv_min_h = 0` returns `true` on `Mode::Normal` turns (suppressing `V3_PRED`), returns `false` on `Mode::Stack` turns (preserving `V3_SURV=2`), and leaves opponent `no_new_start = false` with `opp_pred_stride` applied independently.
   - `boundary_sample_captures_rule_modes_and_preserves_main_game`: run a short synthetic/real multi-game test with `--boundary-sample` and verify: (a) `forced_fallback == 0`, `forced_miss == 0`, (b) `PosStat::rule_mode` matches the actual transition of the main game, (c) `clone_match_state_no_tl` drops `tl` while matching all other `MatchState` fields, (d) `EMP_STATS` and `PAIR_STATS` aggregate accurately.
3. **New Python unit tests (`ai-v3/train/test_wdl_horizon.py`)**:
   - `test_horizon_targets_multi_dir_no_game_id_collision`: build two temp dirs with identical `game_id = 0` but different durations (`30 s` win vs `200 s` loss) and assert `compute_horizon_targets` keys by `(dirname, game_id)` with zero collision and exact `kill_H / alive_H / die_H` labels + censoring mask for time-cap draws.
   - `test_horizon_targets_exact_died20`: verify `H = 20000` uses exact `aux[:, 0]` when uncensored.
   - `test_train_and_eval_wdl_horizon_end_to_end`: write synthetic trajectory `.azd` + fork `.azd` shards, run `az_train.py --wdl-horizon-ms 25000` (state-only V -> `.az` -> frozen-V fork Q with `--pol-weight 0.0`), run `az_eval.py --wdl-horizon-ms 25000` on both, and assert:
     - `az_train.py --wdl-horizon-ms 0` matches legacy behavior,
     - `fork_lift` JSON keys (`q_ce`, `v_only_ce`, `const_ce`, `normal_start`, `stack_step`, calibration bins) are populated and finite,
     - exported `.az` loads cleanly in `azcheck check` (if built) or `load_az_weights`.
4. **Production invariance**:
   - Confirm `git status` / diff shows ZERO changes to `core/`, `bench/src/lib.rs`, `chooser.rs`, `cands.rs`, `waitcand.rs`, `pool.rs`, `pc.rs`.
   - If buildable in the workspace, run `cargo run --release -p v3core --example fixed20 --no-default-features` and confirm hash `f83d975e9f8678d9`.

## How to Measure
- Run all unit tests above (Rust + Python).
- Run a tiny 4-game smoke test of `modefork` (`--allow-bare-env` if `runs/long1/env.sh` is absent in the worker sandbox, or with `runs/long1/env.sh` if present):
  `modefork 4 2 900000 <tmp_dir> --opp mix --score emp --k 1 --horizon-ms 15000 --rollout-nodes 2000 --rollout-no-new-start --opp-pred-stride 4 --rollout-surv-min-h 0 --boundary-sample --max-per-game 4 --overwrite`
  and verify stdout prints `modefork score=emp ...`, `EMP_STATS ...`, `PAIR_STATS ...`, `forced_fallback=0`, `forced_miss=0`, and that `az_eval.py --wdl-horizon-ms 15000` reads the produced `.azd` shard cleanly and prints section `7) Held-out fork Q calibration & unbiased policy lift`.

## What to Write in `results.md`
1. Exact list of modified / added files (explicitly confirming zero edits to production files).
2. Summary of new CLI flags and exact label / metric definitions (`ScoreMode::Emp`, `RolloutSwitch` `no_new_start` + `opp_pred_stride`, `--boundary-sample`, `--wdl-horizon-ms`, `fork_lift`).
3. Full test outputs (Rust unit tests, Python unit tests, `fixed20` hash if available).
4. Exact stdout of the 4-game `modefork` smoke test (`modefork`, `EMP_STATS`, `PAIR_STATS`) and `az_eval.py` section 7 output on the smoke shard.
5. Any caveats, edge cases, or assumptions discovered during implementation.
