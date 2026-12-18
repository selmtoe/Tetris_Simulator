# DeepSeek Job Brief: Phase-2A Diagnostics (`--ablate-plane`, per-action AUC) & `train_phase2a.sh` Horizon/Policy Fixes

## Goal
Prepare the Python evaluation and Phase-2A training driver so that as soon as `data/mf_p2a_r1` finishes collecting, we can:
1. Train Phase-2A cleanly on 25 s horizon targets (`--wdl-horizon-ms 25000`) with pure Q loss (`--pol-weight 0`, avoiding `K=1` Boltzmann policy Jensen distortion) and configurable `--max-dloss` / `--lambda-val`.
2. Measure whether the trained `VNet` actually reads the 24x10 2D board planes for `Q_25(StartStack)` / `Q_25(Normal)` via a clean `--ablate-plane` diagnostic in `train/az_eval.py`.
3. Inspect per-action `kill_25` / `die_25` ROC-AUC and `normal_start` metrics broken down by the production rule's choice (`rule == Normal` vs `rule == StartStack`).

Production Rust binaries and models MUST NOT be touched. This job modifies ONLY Python/shell files and Python unit tests.

## Files to Read (copy these into the job workspace)
- `train/az_eval.py`
- `train/test_az_eval.py`
- `runs/az/train_phase2a.sh`
- `train/az_data.py` (read-only reference)
- `train/az_model.py` (read-only reference)
- `train/az_train.py` (read-only reference, verify CLI flags `--wdl-horizon-ms`, `--pol-weight`, etc.)
- `models/az/layout.json` (read-only reference)

## Exact Changes Required

### 1. `train/az_eval.py`
1. **Add `--ablate-plane` CLI flag**:
   - `ap.add_argument("--ablate-plane", default="none", choices=["none", "all", "me", "opp", "cand"], help="zero out 24x10 board plane(s) in net inputs before forward pass to diagnose 2D board reliance")`
   - Pass `ablate_plane=args.ablate_plane` into `run_evaluation(...)` (default `"none"` so existing callers keep exact behavior).
   - Inside `run_evaluation`, right after constructing `st_np` (and `ca_np` when `not state_only`), work on copies (never mutate cached dataset arrays in place) and zero out the exact board-plane slices using `L`:
     - `plane_len = int(L["PLANE"])` (240)
     - `side_len = int(L["SIDE"])`
     - `cand_plane_off = int(L["CAND_MODES"]) + 8` (verify against `dies_off = int(L["CAND_MODES"]) + 8 + int(L["PLANE"]) + int(L["COLSUM"]) + 2` at line 1233)
     - If `ablate_plane in ("me", "all")`: `st_np[:, 0:plane_len] = 0.0`
     - If `ablate_plane in ("opp", "all")`: `st_np[:, side_len:side_len + plane_len] = 0.0`
     - If `(not state_only) and ablate_plane in ("cand", "all") and ca_np.shape[0] > 0`: `ca_np[:, cand_plane_off:cand_plane_off + plane_len] = 0.0`
   - Do NOT alter `extract_heuristic_features` / baseline inputs (baselines stay on original unablated states so deltas remain directly comparable).
   - Record `ablate_plane=str(args.ablate_plane)` in `report["config"]`.
   - In `render_report`, if `report["config"].get("ablate_plane", "none") != "none"`, print a prominent line near the top:
     `ablate_plane: <mode>  (24x10 board plane(s) zeroed in net input only)`

2. **Fix hardcoded `3.0` in section 4 candidate `q_score` (`run_evaluation` + `render_report`)**:
   - At lines ~1319 and ~1405 in `run_evaluation`, replace `3.0` with `float(lambda_val)`:
     - `q_score = q_prob[:, 0] - float(lambda_val) * q_prob[:, 2]`
     - `targ_sc = tgt[valid, 0] - float(lambda_val) * tgt[valid, 2]`
   - In `render_report` (around line ~1943), display `report['config'].get('lambda_val', 3.0)` (formatted cleanly with `:g`) instead of hardcoded `3`.

3. **Add per-action kill/die AUC and `normal_start.by_rule` breakdown in `build_fork_lift` & `render_report`**:
   - Add a small helper `_action_wdl_stats(q_a, cw_a)` taking `[n, 3]` predicted probs `q_a` and `[n, 3]` empirical WDL `cw_a`:
     - If `n == 0`: return `{n: 0, pred_kill_mean: None, emp_kill_mean: None, pred_die_mean: None, emp_die_mean: None, roc_auc_kill: None, roc_auc_die: None}`.
     - Otherwise compute means of col 0 (`kill`) and col 2 (`die`), plus `roc_auc(cw_a[:, 0] >= 0.5, q_a[:, 0])` and `roc_auc(cw_a[:, 2] >= 0.5, q_a[:, 2])` (using the existing `roc_auc` function, which safely returns `None` if a class has 0 positives or 0 negatives).
   - In `build_fork_lift`:
     - Under `normal_start`, add `"per_action"`: `{"Normal": _action_wdl_stats(q[:, 0], cw[:, 0]), "StartStack": _action_wdl_stats(q[:, 1], cw[:, 1])}`.
     - Under `normal_start`, when `normal_rule` is present with matching length, add `"by_rule"` with keys `"rule_Normal"` (`rule == 0`) and `"rule_StartStack"` (`rule == 1`). For each split, report:
       - `n`, `pred_d_mean` (`mean(d_pred)`), `emp_d_mean` (`mean(d_emp)`), `d_pearson_r` (`pearson_r(d_pred, d_emp)`), `Normal`: `_action_wdl_stats(...)`, `StartStack`: `_action_wdl_stats(...)`.
     - Under `stack_step`, add `"per_action"`: `{"Stack": _action_wdl_stats(q[:, 0], cw[:, 0]), "Fire": _action_wdl_stats(q[:, 1], cw[:, 1]), "Abort": _action_wdl_stats(q[:, 2], cw[:, 2])}`.
   - In `render_report` section 7:
     - Under `normal_start`, render compact 1-line-per-action `per_action` stats (`predK/empK/AUC_K`, `predD/empD/AUC_D`) and a compact `by_rule` block (`rule_Normal`, `rule_StartStack`: `n`, `pred_d`, `emp_d`, `r`, `Start AUC_K/AUC_D`).
     - Under `stack_step`, render compact 1-line-per-action `per_action` stats (`Stack`, `Fire`, `Abort`).

### 2. `runs/az/train_phase2a.sh`
Keep full backwards compatibility when new flags are omitted, and add:
1. `--wdl-horizon-ms <ms>` (default `0`):
   - Validate non-negative integer.
   - When `WDL_HORIZON_MS > 0`, append `--wdl-horizon-ms "$WDL_HORIZON_MS"` to:
     - Stage 2 `train/az_train.py` command
     - Stage 1 `train/az_eval.py` command
     - Stage 2 fork `train/az_eval.py` command
     - Stage 2 Phase-1 `train/az_eval.py` command
2. `--lambda-val <f>` (default `3.0`) and `--max-dloss <f>` (default `0.02`):
   - Pass `--lambda-val "$LAMBDA_VAL" --max-dloss "$MAX_DLOSS"` to all fork `az_eval.py` calls (Stage 1 and Stage 2).
   - Print these exact values in `GATE_CMD` (`V3_VNET_LAMBDA=$LAMBDA_VAL V3_VNET_MAX_DLOSS=$MAX_DLOSS`).
3. Fix `V3_VNET_POL_W` in `GATE_CMD`:
   - If `POL_WEIGHT` is numerically zero (`0`, `0.0`, `0.00`, etc.), set `GATE_POL_W=0`; otherwise `GATE_POL_W=0.1`. Use `V3_VNET_POL_W=$GATE_POL_W` in `GATE_CMD`.
4. Add `--run-ablate-plane` boolean flag (default `0` / off):
   - When enabled, after Stage 1 fork eval (and after Stage 2 fork eval when `--p1-data` is set), run an additional `train/az_eval.py` command with `--ablate-plane all` writing to:
     - `$OUT_DIR/eval_stage1_fork_ablate_plane.json`
     - `$OUT_DIR/eval_stage2_fork_ablate_plane.json`
   - When `DRY_RUN != 1`, print a concise Python one-liner delta summary comparing the normal fork report vs the plane-ablated report (`q_ce`, `delta_q_vs_v`, `StartStack roc_auc_kill`, `StartStack roc_auc_die`).
5. Update `usage()` and header comments to document all new options cleanly.
   - Note: Do NOT change the existing default `ARCH_FLAGS` value if any existing test asserts it, OR check if any script/test depends on it — keeping defaults backwards-compatible while letting callers pass `--arch-flags`, `--wdl-horizon-ms 25000`, `--pol-weight 0`, `--max-dloss 0.08`, `--run-ablate-plane` is safest.

### 3. `train/test_az_eval.py`
Add focused CPU-only unit tests (using synthetic `.azd` data and fast fake nets, matching the file's existing style):
1. `test_ablate_plane_modes`: Build a tiny stub net whose V logits read `st[:, 0:PLANE]` and `st[:, SIDE:SIDE+PLANE]` and whose Q logits read `ca[:, CAND_MODES+8:CAND_MODES+8+PLANE]`. Verify:
   - `"none"` produces non-zero plane-driven outputs;
   - `"me"` zeros only `me` plane contribution;
   - `"opp"` zeros only `opp` plane contribution;
   - `"cand"` zeros only `cand` plane contribution (leaving `V` unchanged);
   - `"all"` zeros all three, does NOT mutate the underlying dataset array, and records `report["config"]["ablate_plane"] == "all"` plus renders the header note.
2. `test_section4_uses_lambda_val`: Verify `run_evaluation(..., lambda_val=1.0)` vs `lambda_val=5.0` changes `mean_within_pos_q_score_std` and `fork_pearson_r` / `fork_top1_agreement` accordingly (proving `3.0` is no longer hardcoded).
3. `test_fork_lift_per_action_auc_and_by_rule`: Construct synthetic `normal_start` (with mixed `rule == 0` and `rule == 1`, binary empirical `kill`/`die` outcomes) and `stack_step` fork records; verify exact `per_action` means and `roc_auc_kill` / `roc_auc_die`, exact `by_rule` counts and `d_pearson_r`, and verify `render_report` prints them without error and JSON serializes cleanly via `_json_safe`.
4. `test_train_phase2a_dry_run_flags` (if bash is available in the test environment; gracefully skip only if `bash` is unavailable): Run `runs/az/train_phase2a.sh --dry-run` both with legacy flags (verify backwards compatibility) and with `--wdl-horizon-ms 25000 --pol-weight 0 --max-dloss 0.08 --lambda-val 3 --run-ablate-plane --p1-data ...` (verify `--wdl-horizon-ms 25000` appears in Stage 2 train + eval commands, `--ablate-plane all` appears, and `GATE_CMD` contains `V3_VNET_POL_W=0`, `V3_VNET_MAX_DLOSS=0.08`, `V3_VNET_LAMBDA=3`).

## Tests That Must Pass
- `py -3.11 -m unittest train/test_az_eval.py -v` (every existing + new test must pass with 0 failures and 0 errors)
- `bash -n runs/az/train_phase2a.sh` (syntax check passes)
- Dry-run check of `runs/az/train_phase2a.sh` with both default flags and new flags (`--wdl-horizon-ms 25000 --pol-weight 0 --max-dloss 0.08 --run-ablate-plane`).

## How to Measure & What to Write in `results.md`
1. Exact list of modified files and summary of every change.
2. Full test output of `py -3.11 -m unittest train/test_az_eval.py -v` (pass count and elapsed time).
3. Output of `bash -n runs/az/train_phase2a.sh` and the exact `--dry-run` stdout for the 25 s `--pol-weight 0 --max-dloss 0.08 --run-ablate-plane` invocation.
4. Any edge cases verified (e.g., `state_only=True` + `--ablate-plane all`, empty `rule_StartStack` split, single-class empirical `kill`/`die` returning `roc_auc=None` safely).
