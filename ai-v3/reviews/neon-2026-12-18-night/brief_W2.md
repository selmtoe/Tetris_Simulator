# BRIEF W2: Fix Multi-Class Brier Bug + Gate G5 Report & Time-to-End Diagnostics in `train/az_eval.py`

## Goal
1. Fix a critical 3x scaling bug in `train/az_eval.py`'s multi-class Brier score (`mean()` over all `N*3` elements instead of standard `sum(axis=-1).mean()` used in `train/az_train.py`).
2. Add Gate G5 diagnostic metrics to `train/az_eval.py`: constant-prior & heuristic deltas (WDL CE, WDL Brier, died20 BCE/Brier/AUC), an explicit G5 pass/fail checklist block, and `V(s)` / `died20` breakdowns by estimated time-to-end (`tte_est`), within losing games (`result == -1`), and by match clock (`t_ms`).
3. Speed up `az_eval.py` on 2-3 GB datasets by skipping candidate loading when gathering states for baseline fitting and adding a `--state-only` flag for V-only models.

Do NOT modify `train/az_data.py`, `train/az_train.py`, `train/az_model.py`, or any Rust files.

## Files to Read (relative to `ai-v3/`)
- `train/az_eval.py`
- `train/az_train.py` (read-only reference — see line 222 for standard Brier score)
- `train/az_data.py` (read-only reference)
- `models/az/layout.json` (read-only reference)

## Exact Changes in `train/az_eval.py`

### 1. Fix Multi-Class Brier Score (Critical Bugfix)
In three places, replace `((probs - onehot) ** 2).mean()` with `((probs - onehot) ** 2).sum(axis=-1).mean()` so `wdl_brier` matches Brier (1950) and `train/az_train.py:222` (range `[0, 2]`, e.g., uniform `[1/3, 1/3, 1/3]` gives `2/3 = 0.6667`):
- `state_value_metrics()` (~line 702)
- `heuristic_baseline_metrics()` constant prior (~line 1082)
- `heuristic_baseline_metrics()` heuristic logistic (~line 1096)

### 2. Constant `died20` Prior + Baseline Deltas + Gate G5 Summary
1. In `heuristic_baseline_metrics()`:
   - On the same uncensored `fit20` / `eval20` slices used for the binary logistic `died20` baseline, compute the constant `died20` prior `p0 = clip(mean(y20_fit), 1e-12, 1 - 1e-12)` and record in `const`:
     - `died20_n`, `died20_prior`, `died20_bce` (`binary_bce_from_logits(log(p0/(1-p0)), y20_eval)`), `died20_brier` (`mean((p0 - y20_eval)**2)`).
2. Add helper `compute_deltas_and_g5(state_overall, aux_metrics, baselines)` returning `(deltas, g5)`:
   - `deltas["vs_constant"]`: `wdl_ce`, `wdl_brier`, `died20_bce`, `died20_brier` (each `net - const`, `None` if either is `None`; negative is better).
   - `deltas["vs_heuristic"]`: `wdl_ce`, `wdl_brier`, `roc_auc_loss`, `roc_auc_win`, `died20_roc_auc`, `died20_bce`, `died20_brier` (`net - heur`).
   - `g5`: exact Gate G5 checks:
     - `ce_delta_ok`: `deltas["vs_constant"]["wdl_ce"] is not None and deltas["vs_constant"]["wdl_ce"] <= -0.05`
     - `brier_delta_ok`: `deltas["vs_constant"]["wdl_brier"] is not None and deltas["vs_constant"]["wdl_brier"] <= -0.03`
     - `died20_auc_ok`: `aux_metrics["died20"]["roc_auc"] is not None and aux_metrics["died20"]["roc_auc"] >= 0.80`
     - `loss_auc_ok`: `state_overall["roc_auc_loss"] is not None and state_overall["roc_auc_loss"] >= 0.65`
     - `loss_auc_target_ok`: `state_overall["roc_auc_loss"] is not None and state_overall["roc_auc_loss"] >= 0.70`
     - `pass`: `ce_delta_ok and brier_delta_ok and died20_auc_ok and loss_auc_ok`
     - Include thresholds in the dict for self-documenting JSON.
3. Attach `deltas` and `g5` to the top-level JSON `report` dict, and print a clear `5) Baseline deltas & Gate G5 check` section in `render_report()`.
4. Add CLI flag `--fail-on-g5` (`action="store_true"`, default `False`): if set and `not report["g5"]["pass"]`, exit with code `1` (otherwise exit `0` as before).

### 3. Time-to-End (`tte_est`), Within-Loss `died20`, and Match-Clock (`t_ms`) Breakdowns
1. **Per-game end-time estimate**:
   - Compute unique game key per record in the full valid dataset: if `ds` exposes `file_idx` and `paths`, use `(os.path.dirname(os.path.abspath(ds.paths[fi])), int(game_id))`; otherwise `(0, int(game_id))`.
   - For each unique game key `gk`, `end_t_ms[gk] = max(t_ms)` over all records in `gk`.
   - For each eval record `i`, `tte_est_s[i] = max(0.0, (end_t_ms[gk_i] - t_ms[i]) / 1000.0)`.
   - Note in the report that `tte_est` is estimated from `max(t_ms)` per game (~1-2 s resolution).
2. **Breakdown A — `temporal["by_tte_decided"]`**:
   - Filter to eval records with `result != 0` (decided games).
   - Bins of `tte_est_s`: `[0, 10)`, `[10, 20)`, `[20, 40)`, `[40, 80)`, `[80, inf)`.
   - For each bin report: `label`, `n`, `wdl_ce`, `wdl_brier`, `const_wdl_ce` (using global `const["prior"]`), `const_wdl_brier`, `roc_auc_loss`, `roc_auc_win`, `died20_n` (uncensored in bin), `died20_pos_rate`, `died20_bce`, `died20_roc_auc`, and `heur_died20_roc_auc` (from the fitted logistic `died20` model on eval features!).
3. **Breakdown B — `temporal["died20_within_losses"]`**:
   - Filter to eval records with `result == -1` and `(flags & FLAG_CENSORED_20S) == 0`.
   - Report `n`, `pos_rate`, `net_bce`, `net_brier`, `net_roc_auc`, `heur_bce`, `heur_brier`, `heur_roc_auc`.
   - (This directly measures whether `died20` distinguishes imminent death `<=20s` from earlier moments `>20s` inside losing games, immune to opponent-identity shortcuts.)
4. **Breakdown C — `temporal["by_clock_t"]`**:
   - Over ALL eval records, bin `t_ms / 1000.0` into `[0, 30)`, `[30, 90)`, `[90, inf)`.
   - For each bin report: `label`, `n`, `wdl_ce`, `roc_auc_loss`, `died20_n`, `died20_pos_rate`, `died20_roc_auc`, `heur_died20_roc_auc`.
5. Store under `report["temporal"]` in JSON and render compact readable tables in `render_report()` as section `6) Temporal breakdown (estimated time-to-end, within-loss died20, match clock)`.
   - Note: return `model20` (or eval predictions `p20_eval_all` for all eval rows) from `heuristic_baseline_metrics` so the temporal tables can report `heur_died20_roc_auc` per bucket cleanly without refitting!

### 4. Performance: `--state-only` & Fast `gather_states`
1. Add helper `_fetch_batch_state_only(ds, indices)`:
   - Calls `ds.fetch_batch(indices, state_only=True)` inside a `try ... except TypeError:` fallback to `ds.fetch_batch(indices)` (so `az_eval.py` works seamlessly both before and after W1 is merged!).
   - Also update `_P2DatasetAdapter.fetch_batch(self, indices, **kwargs)` to forward `**kwargs` cleanly.
2. Use `_fetch_batch_state_only` inside `gather_states()` so fitting the heuristic baseline on 90% train split never loads candidate arrays!
3. Add CLI flag `--state-only` (`action="store_true"`):
   - When set, `run_evaluation()` uses `_fetch_batch_state_only` and calls `net.eval_state(st)` directly (falling back to `net(st, empty_ca, empty_owner)` if `eval_state` is absent), skipping all candidate forward passes and setting `candidates["skipped_state_only"] = True`.

## Tests That Must Pass
Create `train/test_az_eval.py` (Python `unittest`, CPU-only, runs in <15 s):
1. **Brier formula parity**: verify `state_value_metrics` and `heuristic_baseline_metrics` return exact standard multi-class Brier `((probs - onehot)**2).sum(-1).mean()` (specifically uniform `[1/3,1/3,1/3]` gives `2/3`, NOT `2/9`, and matches `az_train.py:222`).
2. **Baseline deltas & G5 verdict**: construct synthetic predictions + results:
   - Case A (strong calibrated predictions) -> `g5["pass"] == True`, all 4 checks True, exact delta numbers.
   - Case B (constant predictions) -> `g5["pass"] == False`, `ce_delta_ok == False`, `brier_delta_ok == False`.
3. **Temporal breakdowns**: build a synthetic v2 `.azd` with 20 games (10 wins, 10 losses, 1 draw) spanning `t_ms = 0..100_000` where `died20 = 1` iff `result == -1` and `end_ms - t_ms <= 20_000`, and a v3 `.az` model:
   - Verify `by_tte_decided` bucket `n` sums exactly to the count of decided eval records.
   - Verify `by_clock_t` bucket `n` sums exactly to `n_eval`.
   - Verify `died20_within_losses` has `0 < pos_rate < 1` and finite `net_roc_auc` and `heur_roc_auc`.
4. **`--state-only` exact parity**: run `az_eval.main()` with and without `--state-only` on the same synthetic `.azd` and `.az` (both `conv2d` and `conv1d`); assert `state`, `aux`, `baselines`, `deltas`, `g5`, and `temporal` JSON sections match to `1e-6`, and `--fail-on-g5` returns exit code `1` on a random-weight net.

## How to Measure
Run `py -3.11 train/test_az_eval.py` and print one sample rendered report from the synthetic test in `results.md` to confirm formatting and legibility.

## What to Write in `results.md`
1. Summary of the Brier fix and new JSON schema keys (`deltas`, `g5`, `temporal`, `--state-only`, `--fail-on-g5`).
2. Test pass/fail output (`py -3.11 train/test_az_eval.py`).
3. Sample rendered text output of sections 3, 5, and 6.
4. Any edge cases handled (empty bins, all-draw splits, older `AzDataset` without `state_only` kwarg).
