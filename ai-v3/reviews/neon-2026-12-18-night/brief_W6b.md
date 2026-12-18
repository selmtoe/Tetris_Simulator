# BRIEF W6b: K-Fold Eval, Per-TTE Heuristic Comparison, Temperature Calibration Diagnostic, Fork Kind Breakdown & Multi-Fold Aggregator (`train/az_eval.py`)

## Goal
Extend `train/az_eval.py` with the exact diagnostic tools needed for 5-fold architecture selection, overconfidence analysis on `20-80s`, and Phase-2 fork evaluation:
1. Add `--val-fold <k>` (matching `az_train.py`: `game_id % val_mod == val_fold`).
2. Add heuristic WDL CE / `AUC_L` / `AUC_W` per `tte_bin` in Section 6A (`by_tte_decided`) so `Net vs Heuristic` is visible separately in `0-10s`, `10-20s`, `20-40s`, `40-80s`, `80s+`.
3. Add a read-only post-hoc temperature scaling diagnostic (`temp_diag`) measuring optimal scalar `T` and raw vs temperature-scaled WDL CE / ECE (overall and on `20-80s` decided records) to quantify logit overconfidence without leaking val into the model.
4. Add Phase-2 fork breakdown by decision kind (`normal_start`, `stack_step`, `pc`, `wait_fork`) in Section 4 (`candidates["fork_by_kind"]`).
5. Add `--summary-json <r0.json> [r1.json ...]` mode to aggregate multi-fold JSON reports into a clean `mean ± std` comparison table (no `--model` or `--data` required when `--summary-json` is passed).

CRITICAL INVARIANTS:
- Do NOT edit `train/az_data.py`, `train/az_model.py`, `train/az_train.py`, or ANY Rust files.
- Keep all existing JSON keys and CLI flags 100% backwards-compatible.

## Files to Read (relative to `ai-v3/`)
- `train/az_eval.py`
- `train/test_az_eval.py`
- `core/src/encode.rs` (read-only reference for `CandMode` 0..6 and `WaitKind` 0..4 offsets in `CAND=299`)
- `models/az/layout.json` (read-only reference)

## Exact Changes in `train/az_eval.py`

### 1. `--val-fold` Support
- Add `--val-fold` (int, default `0`) to `parse_args()`.
- Validate `0 <= args.val_fold < args.val_mod` when `not args.all_records and args.val_mod > 0` (raise `EvalError` otherwise).
- Change `eval_mask = (game_ids % args.val_mod) == args.val_fold` and `split_desc = f"game_id % {args.val_mod} == {args.val_fold}"`.
- Record `val_fold=int(args.val_fold)` in `report["config"]`.

### 2. Per-TTE Heuristic WDL Metrics in Section 6A (`by_tte_decided`)
- In `heuristic_baseline_metrics(...)`: also return `wdl_logp_eval_all` (shape `[n_eval, 3]` log-probabilities from `model_wdl` on `X_eval`, or `None` if unavailable) and pop it before saving `report["baselines"]` (just like `p20_eval_all` is already handled!).
- In `temporal_breakdowns(...)`: accept optional `heur_wdl_logp=None`. For each bin in `by_tte_decided`, compute heuristic `heur_wdl_ce`, `heur_roc_auc_loss`, `heur_roc_auc_win` on the exact same `sub` indices (using `state_value_metrics(heur_wdl_logp[sub], results[sub])` since `log_softmax` of log-probs is identity!).
- Add `hCE` and `hAUC_L` columns to table 6A in `render_report()`.

### 3. Read-Only Temperature Calibration Diagnostic (`report["calibration_diag"]`)
- Add pure-numpy helper `fit_temperature(v_logits, results)`:
  - Minimize WDL cross-entropy `CE(v_logits / T, cls)` over `T > 0` using deterministic 1D golden-section search on `log(T) in [log(0.25), log(4.0)]` (60 iterations -> precision `< 1e-6`, zero optimizer/torch dependency, never fails).
  - Return dict: `n`, `optimal_T`, `raw_wdl_ce`, `scaled_wdl_ce`, `ce_gain` (`scaled - raw`, negative = over/under-confidence fixed), `raw_ece`, `scaled_ece`.
- Compute `report["calibration_diag"] = {"overall": fit_temperature(v_logits, results), "tte_20_80s": fit_temperature(v_logits[m_20_80], results[m_20_80])}` where `m_20_80 = (results != 0) & (tte_s >= 20.0) & (tte_s < 80.0)`.
- Print a compact 2-line calibration diagnostic under Section 1 (right after `ECE (P_V loss) = ...`).

### 4. Phase-2 Fork Breakdown by Decision Kind (`candidates["fork_by_kind"]`)
- In `run_evaluation(...)`, when `state_only=False` and `fork` is True (`flags & FLAG_HAS_CAND_WDL != 0`):
  - For the unmasked fork candidate rows `ca_valid = ca_np[sl][valid]` (where `valid = tgt[:, 0] >= 0.0`):
    - Decode candidate mode from `np.argmax(ca_valid[:, :7], axis=1)` (`0=Normal, 1=StartStack, 2=Stack, 3=Fire, 4=Ren, 5=Abort, 6=Pc`) and wait kind from `wait_off = CAND - 8` (`np.argmax(ca_valid[:, wait_off:wait_off+5], axis=1)`, non-zero = wait).
    - Classify the fork position into one of:
      - `"wait_fork"` if any valid row has `wait_kind > 0`
      - `"pc"` if mode `6` (`Pc`) is present among valid rows
      - `"normal_start"` if mode `0` (`Normal`) and mode `1` (`StartStack`) are present (without `Pc`)
      - `"stack_step"` if any of `{2, 3, 5}` (`Stack`/`Fire`/`Abort`) is present
      - `"other"` otherwise
    - Also track masked policy CE (`fork_pol_ce`) per kind over active policy rows (`policy >= 0.0` with `>= 2` rows and `sum > 0.5`).
  - Store `candidates["fork_by_kind"]` as a dict mapping each observed kind to `{n_positions, soft_ce_rows, q_soft_ce, pearson_r, top1_agreement, pol_ce}`. (Empty dict `{}` when no fork records or `--state-only`.)
  - Render a compact sub-table under Section 4 whenever `fork_by_kind` is non-empty.

### 5. Multi-Fold Aggregator (`--summary-json`)
- Make `--model` and `--data` optional in `argparse` ONLY when `--summary-json <p0.json> [p1.json ...]` is provided (still require both `--model` and `--data` in normal mode).
- Add `summarize_reports(paths)` that loads each JSON report and prints a clean table of per-fold values plus `mean ± std` (and `mean ± se`) across folds for:
  - `wdl_ce`, `wdl_brier`, `roc_auc_loss`, `died20_auc`, `within_loss_died20_auc`
  - `vs_constant.wdl_ce`, `vs_heuristic.wdl_ce`, `vs_heuristic.died20_roc_auc`
  - `tte 0-10s` (`wdl_ce`, `heur_wdl_ce`, `roc_auc_loss`), `tte 10-20s` (`wdl_ce`, `heur_wdl_ce`, `died20_roc_auc`, `heur_died20_roc_auc`), `tte 20-40s` (`wdl_ce`, `heur_wdl_ce`, `roc_auc_loss`)
  - `calibration_diag.overall.optimal_T`, `calibration_diag.overall.scaled_wdl_ce`
  - Optional `--out <summary.json>` writes the aggregated JSON dict.

## Tests That Must Pass
Extend `train/test_az_eval.py` (CPU-only, runs in <15 s):
1. All existing 5 tests pass unchanged.
2. **`test_val_fold_and_summary_json`**: evaluate synthetic dataset on `--val-mod 3 --val-fold 0, 1, 2` (saving 3 JSONs), verify each fold selects a disjoint non-empty subset covering all 21 games, and verify `--summary-json` runs cleanly and computes exact mean/std across the 3 folds.
3. **`test_per_tte_heuristic_and_temp_diag`**: verify every non-empty bin in `by_tte_decided` has finite `heur_wdl_ce`; construct deliberately overconfident logits (`3.0 * logits`) and verify `fit_temperature` finds `optimal_T > 2.0` and `scaled_wdl_ce < raw_wdl_ce`.
4. **`test_fork_by_kind_breakdown`**: write a synthetic `.azd` containing 1 `normal_start`, 1 `pc`, 1 `stack_step`, and 1 `wait_fork` record with `FLAG_HAS_CAND_WDL`; verify `candidates["fork_by_kind"]` classifies all 4 kinds accurately with finite `q_soft_ce` and `top1_agreement`.
5. Run `py -3.11 train/test_az_eval.py` and verify every test passes.

## What to Write in `results.md`
1. Summary of new CLI flags (`--val-fold`, `--summary-json`) and JSON keys (`heur_wdl_ce` in `by_tte_decided`, `calibration_diag`, `candidates.fork_by_kind`).
2. Full test output of `py -3.11 train/test_az_eval.py`.
3. Sample rendered output of Section 6A (with `hCE`/`hAUC_L`), calibration diagnostic, fork-by-kind table, and `--summary-json`.
