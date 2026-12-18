# BRIEF: Modefork boundary-sampling & dies parity fixes, `V3_VNET_PC` OOD guard, and unbiased `net vs rule` fork lift in `az_eval.py`

## 1. Goal
Fix four concrete defects found in the G6-A audit and code review before launching Phase-2A data collection and paired-seed match gating, while leaving the production bot (`core/` and `bench/src/lib.rs`) **100% untouched**:
1. **`bench/src/bin/modefork.rs` (`--boundary-sample` StartStack coverage)**: Remove the `normal_t_min..=normal_t_max` time-window gate from `start_rule` capture (which was discarding >70% of production opening/late `StartStack` decisions); keep only the outer horizon guard `t_dec + horizon_ms <= cfg.time_cap_ms`.
2. **`bench/src/bin/modefork.rs` (`V3_SURV=2` `dies` train/inference parity, `Fire_surv`/`Fire_plan` diagnostics, `pos_nontie_pct`, and `Record.chosen = rule_ci`)**:
   - After the 1-step main-game advance in `--boundary-sample`, read `stop_reason` from `bots[side]`. When `rule_mode == CandMode::Fire && stop_reason == 12` (`V3_SURV=2`), mark `c.1.dies = true` on every `CandMode::Stack` candidate before `encode_cand`, matching live `Switch::choose_with_candidates` (`bench/src/lib.rs:2695`).
   - Emit `Fire_surv` (`stop_reason == 12`) and `Fire_plan` (`stop_reason == 13`) breakdowns in `EMP_STATS` and `PAIR_STATS` (when non-empty).
   - Add `pos_nontie_pct` (`100 * pos / (pos + neg)`, or `0.0` when `pos + neg == 0`) to every `PAIR_STATS` line.
   - In `--boundary-sample` mode, store the observed production rule candidate's index in `Record.chosen` (falling back to the existing score argmax only when `!a.boundary_sample` or when the observed `rule_mode` is not among `sb.opts`).
3. **`bench/src/chooser.rs` + `runs/az/gate.sh` (`V3_VNET_PC` OOD guard)**:
   - Because Phase-2A drops PC (`--max-pc-per-game 0`), `CandMode::Pc` receives zero Q supervision yet `Switch::choose_with_candidates` still appends `CandMode::Pc` under `V3_VNET_SCOPE=mode`. Add `allow_pc: bool` (env `V3_VNET_PC`, default `true` / `"1"`; `"0"` disables picking non-rule `CandMode::Pc` candidates and excludes them from policy `log_softmax` normalization).
   - Pass through and log `V3_VNET_PC` in `runs/az/gate.sh` (`gate_meta.txt`, echo banner, and `unset` in baseline pass).
4. **`train/az_eval.py` + `train/test_az_eval.py` (unbiased `net vs rule` simulated `VNetChooser` sweep in Section 7 `fork_lift`)**:
   - Add `--max-dloss` (float, default `0.02`) and compute unbiased `rule_policy` metrics plus a simulated `VNetChooser` `override_sweep` (`eps` in `[0.0, 0.02, 0.05, 0.10, 0.15, 0.20, 0.30]`, respecting `cand.dies`, `max_dloss`, and `S = P_Q(W) - lambda * P_Q(L)`) for both `normal_start` and `stack_step` using `Record.chosen` as the rule candidate.

## 2. Hard Constraints
- **DO NOT MODIFY** anything under `core/` or `bench/src/lib.rs`.
- Production fixed-seed behavior must remain byte-for-byte identical (`core/examples/fixed20.rs` hash `f83d975e9f8678d9`).
- Only modify:
  - `bench/src/bin/modefork.rs`
  - `bench/src/chooser.rs`
  - `runs/az/gate.sh`
  - `train/az_eval.py`
  - `train/test_az_eval.py`
- No new crates or Python dependencies. Pure Rust std + existing workspace deps; pure numpy/torch/stdlib in Python.

## 3. Files to Read First
- `bench/src/bin/modefork.rs` (especially lines 834-935, 1191-1445, 1620-1820, 2364-2553, 4164-4398)
- `bench/src/chooser.rs` (lines 1-160, 445-540, 700-893)
- `bench/src/lib.rs` (read-only reference: lines 2505-2525, 2665-2705, 3260-3278, 3337-3345 to verify `stop_reason` 12 vs 13 and `c.1.dies = true` behavior)
- `core/src/encode.rs` (read-only reference: lines 121-125, 245-264 to verify `dies` offset in `CAND`)
- `runs/az/gate.sh` (lines 17-30, 151-195, 250-260)
- `train/az_eval.py` (lines 975-1355, 1860-1985, 2100-2285)
- `train/test_az_eval.py` (entire file, especially any Section 7 / `fork_lift` tests)

## 4. Exact Changes

### 4.1 `bench/src/bin/modefork.rs`
1. **Unblock opening and late `StartStack` capture in `--boundary-sample`** (around lines 1677-1723):
   - In `normal_snap`: change
     ```rust
     || (start_rule_count < start_rule_cap
         && t_dec >= a.normal_t_min
         && t_dec <= a.normal_t_max
         && last_start_rule_dec.map_or(true, |d| n_dec >= d + 6))
     ```
     to:
     ```rust
     || (start_rule_count < start_rule_cap
         && last_start_rule_dec.map_or(true, |d| n_dec >= d + 6))
     ```
     (The outer guard `t_dec.saturating_add(a.horizon_ms) <= cfg.time_cap_ms` at line 1665 remains enforced.)
   - Keep `regular_normal` sampling using `plan.normal_targets` (which uses `a.normal_t_min..=a.normal_t_max`).
2. **Capture `stop_reason` and propagate `surv_fire` (`dies = true`) into `build_sample`**:
   - Right after `step_res = match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1)));` (around line 1697):
     ```rust
     let (mode_after, stop_reason_after) = {
         let s = sw_of(&mut bots[side]);
         (s.mode, s.info.lock().unwrap().stop_reason)
     };
     ```
   - Compute `let fire_stop_reason: u8 = if mode == Mode::Stack && mode_after == Mode::Ren { stop_reason_after } else { 0 };` and `let surv_fire = fire_stop_reason == 12;`.
   - Add parameter `surv_fire: bool` to `build_sample(...)` (legacy call site passes `false`). Inside `build_sample`, right after `cands.retain(|c| c.1.plan.is_none());`, add:
     ```rust
     if surv_fire {
         for c in cands.iter_mut() {
             if c.1.mode == CandMode::Stack {
                 c.1.dies = true;
             }
         }
     }
     ```
     (Do NOT change rollout behavior: `rollout_one` still forces `(opt.mv, opt.mode)` cleanly via `ForceCand`.)
3. **Store `rule_ci` in `Record.chosen` when `--boundary-sample` is active**:
   - Add `rule_opt: Option<CandMode>` parameter to `evaluate_sample(...)` (legacy sampler passes `None`; `--boundary-sample` passes `Some(rule_mode)`).
   - Inside `evaluate_sample` (pass 0 record construction, around line 1375):
     ```rust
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
     ```
4. **Add `fire_stop_reason: u8` to `PosStat` and print `Fire_surv` / `Fire_plan` sub-breakdowns + `pos_nontie_pct`**:
   - Add `fire_stop_reason: u8` to `PosStat` (default `0` in `evaluate_sample`; set to `fire_stop_reason` in `--boundary-sample` right next to `ev.stat.rule_mode = rule_mode;`).
   - Add `pos_nontie_pct: f64` to `PairDevStats`:
     ```rust
     let nontie = pos + neg;
     let pos_nontie_pct = if nontie > 0 { 100.0 * pos as f64 / nontie as f64 } else { 0.0 };
     ```
     Include `pos_nontie_pct={:.1}` in `PAIR_STATS` format string right after `tie0_pct={:.1}`:
     `"PAIR_STATS pair={pair} rule={rule} n={} pos0_pct={:.1} neg0_pct={:.1} tie0_pct={:.1} pos_nontie_pct={:.1} mean_d0={:.4} std_d0={:.4}"`
   - Update rule filter matching in `emp_stats_lines` and `pair_stats_lines` with a helper:
     ```rust
     fn matches_rule_filter(p: &PosStat, rule: &str) -> bool {
         match rule {
             "all" => true,
             "Fire_surv" => p.rule_mode == CandMode::Fire && p.fire_stop_reason == 12,
             "Fire_plan" => p.rule_mode == CandMode::Fire && p.fire_stop_reason == 13,
             other => mode_rule_name(p.rule_mode) == other,
         }
     }
     ```
   - In `emp_stats_lines`, include `"Fire_surv"` and `"Fire_plan"` in `STACK_RULE_FILTERS` (since empty groups are already skipped by `if rows.is_empty() { continue; }`, legacy/synthetic logs without `fire_stop_reason` produce no extra lines).
   - In `pair_stats_lines`, for `"Fire-Stack"`, after printing `["all", "Stack", "Fire"]`, also print `"Fire_surv"` and `"Fire_plan"` lines **whenever `d` is non-empty** (`if !d.is_empty()`).
   - Update the 3 exact-string `PAIR_STATS` assertions in `boundary_sample_captures_rule_modes_and_preserves_main_game` (lines 4388-4393) for the new `pos_nontie_pct=...` field.

### 4.2 `bench/src/chooser.rs`
1. Add `pub allow_pc: bool` to `VNetChooser`:
   - `VNetChooser::new`: initialize `allow_pc: true` (preserves all existing callers and tests).
   - `Clone` impl: copy `allow_pc`.
   - `VNetChooser::from_env`: parse `V3_VNET_PC` (unset or `""`/`"1"`/`"true"`/`"yes"` case-insensitive -> `true`; `"0"`/`"false"`/`"no"` case-insensitive -> `false`; anything else panics with a clear message `"V3_VNET_PC: bad value ..."`).
2. Respect `allow_pc` in `eval_cands` and `pick`:
   - In `eval_cands`: compute policy softmax `m` and `z` over indices where `self.allow_pc || cands[i].1.mode != v3core::encode::CandMode::Pc` (if none match, fall back to all indices so `lse` is always finite). When `self.allow_pc == true`, results are bit-identical to before.
   - In `pick`:
     ```rust
     let allowed = |i: usize| self.allow_pc || i == rule || cands[i].1.mode != v3core::encode::CandMode::Pc;
     let any_survives = cands.iter().enumerate().any(|(i, (_, c))| allowed(i) && !c.dies);
     ```
     and in `eligible(i)`: return `false` first if `!allowed(i)`.
     (Thus when `V3_VNET_PC=0`, `VNetChooser` never overrides a non-Pc rule with an untrained `CandMode::Pc` candidate.)

### 4.3 `runs/az/gate.sh`
1. Document `V3_VNET_PC` next to `V3_VNET_WAIT` in the header comments.
2. In `write_gate_meta`: log `printf 'V3_VNET_PC=%s\n' "${V3_VNET_PC-<unset>}"`.
3. In `run_pass` baseline branch (line 189): include `V3_VNET_PC` in the `unset` list.
4. In the startup banner (line 254): include `pc=${V3_VNET_PC:-1}`.

### 4.4 `train/az_eval.py`
1. Add CLI argument `--max-dloss` (float, default `0.02`, must be finite) to `parse_args`, store `max_dloss` in `report["config"]`, and pass `max_dloss=float(args.max_dloss)` to `run_evaluation` and `build_fork_lift`.
2. Add constant `RULE_OVERRIDE_EPS_GRID = [0.0, 0.02, 0.05, 0.10, 0.15, 0.20, 0.30]`.
3. Compute `dies_off = int(L["CAND_MODES"]) + 8 + int(L["PLANE"]) + int(L["COLSUM"]) + 2` (equals `287` for layout v5 `CAND=299`, matching `core/src/encode.rs:255`).
4. In `run_evaluation`, for each fork record (`FLAG_HAS_CAND_WDL`):
   - Extract `dies_v = (ca_np[sl][valid][:, dies_off] > 0.5)` (`bool` array over unmasked fork rows) and map `chosen_local[i]` to its local index within the unmasked fork rows (`valid_indices = np.nonzero(valid)[0]`; find `pos_in_valid` where `valid_indices[pos_in_valid] == chosen_local[i]`, else `-1`).
   - For `normal_start` (`0 in by_mode and 1 in by_mode`, `rows2 = [by_mode[0], by_mode[1]]`): also append `dies_v[rows2]` to `fl_acc["normal_dies"]`, and append `0` if `pos_in_valid == by_mode[0]`, `1` if `pos_in_valid == by_mode[1]`, else `-1` to `fl_acc["normal_rule"]`.
   - For `stack_step` (`all(m_v in by_mode for m_v in (2, 3, 5))`, `rows3 = [by_mode[2], by_mode[3], by_mode[5]]`): also append `dies_v[rows3]` to `fl_acc["stack_dies"]`, and append `0`/`1`/`2` if `pos_in_valid` equals `by_mode[2]`/`by_mode[3]`/`by_mode[5]`, else `-1` to `fl_acc["stack_rule"]`.
5. In `build_fork_lift(acc, lambda_val, max_dloss=0.02)`:
   - Add a helper `_simulate_rule_override(q, cw, dies, rule_idx, lam, max_dloss, eps_grid)`:
     - Filter strictly to positions with `0 <= rule_idx < K` (return `None` if 0 such positions).
     - Baseline `rule_policy`: for each position $i$ with rule index $r = \text{rule\_idx}[i]$, evaluate empirical score $S_{\text{emp}}[i, r] = \text{cw}[i, r, 0] - \lambda \cdot \text{cw}[i, r, 2]$, empirical kill $\text{cw}[i, r, 0]$, empirical die $\text{cw}[i, r, 2]$. Report `n`, `mean_S_emp`, `emp_kill_rate`, `emp_die_rate`, and `rule_counts` (count per option index).
     - For each `eps` in `eps_grid`, replicate exact `VNetChooser::pick` on the `K` options:
       - `any_survives = not all(dies[i, :])`
       - `rule_dies = bool(dies[i, r])`
       - `rule_loss = q[i, r, 2]`
       - Option `a` is eligible iff `(not (any_survives and dies[i, a]))` and `(rule_dies or a == r or q[i, a, 2] <= rule_loss + max_dloss)`.
       - Pick `best` = argmax of `s_pred[i, a]` over eligible `a` (ties broken by smallest index, matching `chooser.rs:123` strict `>`).
       - Final choice `pick = best if (best != r and s_pred[i, best] > s_pred[i, r] + eps) else r`.
       - Aggregate: `eps`, `override_rate`, `n_overrides`, `mean_S_emp`, `delta_vs_rule`, `emp_kill_rate`, `emp_die_rate`, `delta_die_rate`.
   - Attach the result as `normal["rule_override"]` and `stack["rule_override"]` (when non-`None`), and render a compact table in `render_report` Section 7 right under `normal_start` and `stack_step` (with header note `"rule = Record.chosen (production rule on --boundary-sample shards)"` and `max_dloss`).
   - Keep full backwards compatibility with callers that omit `max_dloss` (default `0.02`) or pass datasets where `rule_idx` is `-1` (omit `rule_override` cleanly without error).

## 5. Required Tests
1. **Rust unit tests** (must ALL pass with `cargo test --no-default-features -p bench --bin modefork` and `cargo test --no-default-features -p bench chooser`):
   - All existing tests in `bench/src/bin/modefork.rs` and `bench/src/chooser.rs` pass (updating only the 3 synthetic `PAIR_STATS` string assertions in `modefork.rs` for `pos_nontie_pct`).
   - New test in `bench/src/bin/modefork.rs`:
     - Verify `start_rule` captures an opening `StartStack` at `t_dec == 0` even when `normal_t_min == 5_000` (e.g., with `V3_TRIG=99, V3_TRIG_MIN=0`).
     - Verify `build_sample(..., surv_fire = true)` sets `c.1.dies = true` on all `CandMode::Stack` candidates and leaves `CandMode::Fire` / `CandMode::Abort` unaffected, and that encoded `cands` float at offset `287` is `1.0` for `Stack` and `0.0` for surviving `Fire`.
     - Verify `Record.chosen` equals the observed rule candidate index in `--boundary-sample` mode.
     - Verify `emp_stats_lines` and `pair_stats_lines` emit exact `Fire_surv` (`fire_stop_reason=12`), `Fire_plan` (`fire_stop_reason=13`), and `pos_nontie_pct` values on synthetic `PosStat` rows.
   - New test in `bench/src/chooser.rs`:
     - Verify `VNetChooser::from_env` parses `V3_VNET_PC=0` -> `allow_pc == false`, `V3_VNET_PC=1` / unset -> `allow_pc == true`, and rejects invalid values.
     - Construct a candidate list `[Normal (rule=0), Pc]` where `Pc` has strictly higher `Q` score (or set `eps = -1e6`, `max_dloss = 1e9`), verify `allow_pc == false` refuses `Pc` and returns `Normal` (`rule`), while `allow_pc == true` selects `Pc`, and verify `pol_w > 0` excludes `Pc` from `log_pi` normalization when `allow_pc == false`.
2. **Python unit tests** (`py -3.11 -m unittest train/test_az_eval.py -v` and any other `train/test_*.py`):
   - Add unit test in `train/test_az_eval.py` covering `rule_override` in `build_fork_lift` / `render_report`:
     - Synthetic `normal_start` and `stack_step` fork records with known `q`, `cand_wdl`, `chosen` (`rule_idx`), and `dies` (at offset `287`).
     - Assert exact hand-calculated `rule_policy.mean_S_emp`, `override_rate`, `delta_vs_rule`, `delta_die_rate`, verifying BOTH safety gates: (a) a candidate with `dies=True` is never chosen while another candidate survives, and (b) a candidate with `q_p_die > q_p_die[rule] + max_dloss` is blocked when `not rule_dies`.
3. **Production invariance check** (verification command for integrator, if running inside full repo):
   - `git diff -- core/ bench/src/lib.rs` must be empty.
   - `cargo run --release -p v3core --example fixed20` hash remains `f83d975e9f8678d9`.

## 6. How to Measure & What to Write in `results.md`
Write `results.md` containing:
1. Exact list of modified files and line-level summary of each change.
2. Full test output summary (exact commands run and pass/fail counts for `modefork`, `chooser`, `test_az_eval.py`, and any other `train/test_*.py`).
3. Confirmation that `core/` and `bench/src/lib.rs` were not modified.
4. Any edge cases encountered and how they were verified.
