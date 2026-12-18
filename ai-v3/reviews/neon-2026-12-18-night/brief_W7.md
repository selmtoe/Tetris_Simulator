# BRIEF W7: Phase-2A Readiness — `runs/az/gate.sh` Chooser Logging, `runs/az/train_phase2a.sh`, and End-to-End Integration Test

## Goal
Make the Phase-2A loop (`modefork` shards -> frozen-V head warmup -> optional joint fine-tune -> `az_eval` -> `azcheck` -> `V3_VNET_SCOPE=mode` `runs/az/gate.sh`) 100% turnkey and verified end-to-end without touching any Rust source files or heavy CPU:
1. Update `runs/az/gate.sh` to log and forward the new W3 chooser env vars (`V3_VNET_SCOPE`, `V3_VNET_WAIT`, `V3_VNET_POL_W`, `V3_VNET_MAX_DLOSS`) cleanly (zero behavior change when unset!).
2. Create `runs/az/train_phase2a.sh`: a clean, documented, `--dry-run`-capable script for Phase-2A training (`--init-az` + `--freeze-v` + `--q-fork-only` + `--pol-fork-only` stage 1, optional unfrozen `--fork-batch-frac` stage 2, `azcheck check/speed`, `az_eval`).
3. Create `train/test_phase2_e2e.py`: a fast CPU-only integration test (runs in <15 s) exercising the ENTIRE Phase-2A training + export + eval + `gate_stats` pipeline on synthetic v2 trajectory + `modefork`-like shards (including `NormalStart`, `StackStep`, `Pc` fork records).

CRITICAL INVARIANTS:
- Touch ONLY `runs/az/gate.sh`, `runs/az/train_phase2a.sh` (NEW), and `train/test_phase2_e2e.py` (NEW).
- Do NOT modify `train/az_model.py`, `train/az_train.py`, `train/az_eval.py`, `train/az_data.py`, `runs/az/gate_stats.py`, or ANY Rust files.
- Do NOT run `cargo build` or heavy multi-game matches.

## Files to Read (relative to `ai-v3/`)
- `runs/az/gate.sh`
- `runs/az/gate_stats.py` (read-only reference)
- `train/az_train.py` (read-only reference for exact CLI flags)
- `train/az_eval.py` (read-only reference for exact CLI flags)
- `train/az_data.py` (read-only reference)
- `models/az/layout.json` (read-only reference)

## Exact Changes

### 1. `runs/az/gate.sh`
1. In the header comment (lines 17-26) and the startup echo block (line 222), display:
   `scope=${V3_VNET_SCOPE:-all} wait=${V3_VNET_WAIT:-0} pol_w=${V3_VNET_POL_W:-0} max_dloss=${V3_VNET_MAX_DLOSS:-0.02}`
   alongside `lambda` and `eps`.
2. In `run_pass()`:
   - When `vnet` is empty (baseline = production rule chooser), ALSO `unset V3_VNET_SCOPE V3_VNET_WAIT V3_VNET_POL_W V3_VNET_MAX_DLOSS V3_VNET_LAMBDA V3_VNET_EPS` inside the subshell (defensive cleanliness; production already ignores them when `V3_VNET` is unset).
   - When `vnet` is non-empty, keep inheriting `V3_VNET_SCOPE`, `V3_VNET_WAIT`, `V3_VNET_POL_W`, `V3_VNET_MAX_DLOSS`, `V3_VNET_LAMBDA`, `V3_VNET_EPS` unchanged, and write a tiny `$OUT/gate_meta.txt` recording `ME`, `GATE_OPP`, `WEIGHTS`, `BASE_VNET`, `SEED0`, `GAMES`, `NODES`, and all `V3_VNET_*` env values for full reproducibility.
3. Preserve exit codes (`0 PASS_*`, `1 FAIL`, `2 usage error`), `GATE_SUITE=1`, `GATE_BASE_ONLY=1`, and all existing CLI arguments 100% unchanged.

### 2. `runs/az/train_phase2a.sh` (NEW, `chmod +x`)
Clean bash script taking named flags or positional args with clear `--help` and `--dry-run`:
- Required inputs:
  - `--init-az <v1_best.az>` (Phase-1 state value model)
  - `--fork-data <dir_or_glob>` (Phase-2A `modefork` shards)
  - `--out-dir <dir>` (output directory for `.az`, `.io`, `.pt`, logs, eval JSON)
- Optional inputs (with sensible defaults):
  - `--p1-data <dir>` (Phase-1 shards for optional Stage-2 unfrozen joint fine-tune; if omitted, runs Stage-1 frozen-V only)
  - `--arch-flags "<flags>"` (default `"--variant conv2d --channels 16,24,16 --strides 1,2,1 --pool 2,5 --hs 128"`)
  - `--stage1-epochs 12`, `--stage1-lr 1e-3`, `--stage1-batch 128`
  - `--stage2-epochs 4`, `--stage2-lr 1e-4`, `--stage2-batch 256`, `--fork-batch-frac 0.5`
  - `--pol-weight 0.5`, `--q-weight 1.0`, `--dq-reg 1e-4`, `--dropout 0.1`, `--val-mod 5`, `--seed 0`, `--device auto`
  - `--dry-run` (prints the exact commands without executing)
- Pipeline steps:
  1. **Stage 1 (Frozen-V candidate head training on pure fork data)**:
     `py -3.11 train/az_train.py --data "$FORK_DATA" --init-az "$INIT_AZ" --freeze-v --q-fork-only --pol-fork-only --q-weight "$Q_WEIGHT" --pol-weight "$POL_WEIGHT" --dq-reg "$DQ_REG" $ARCH_FLAGS --dropout "$DROPOUT" --epochs "$STAGE1_EPOCHS" --batch "$STAGE1_BATCH" --lr "$STAGE1_LR" --weight-decay 1e-3 --val-mod "$VAL_MOD" --seed "$SEED" --device "$DEVICE" --out "$OUT_DIR/v2a_stage1.az" --save-ckpt "$OUT_DIR/v2a_stage1.pt"`
  2. **Stage 1 Verification**:
     - `azcheck check "$OUT_DIR/v2a_stage1.az" "$OUT_DIR/v2a_stage1.io"` (if `target/release/azcheck` or `azcheck.exe` exists; warn cleanly if not built)
     - `py -3.11 train/az_eval.py --model "$OUT_DIR/v2a_stage1.az" --data "$FORK_DATA" --val-mod "$VAL_MOD" --device "$DEVICE" --out "$OUT_DIR/eval_stage1_fork.json"`
  3. **Optional Stage 2 (if `--p1-data` provided — gentle unfrozen joint fine-tune with `--fork-batch-frac`)**:
     - Initializes from `--init-ckpt "$OUT_DIR/v2a_stage1.pt"`, trains on `"$P1_DATA" "$FORK_DATA"` with `--q-fork-only --pol-fork-only --fork-batch-frac "$FORK_BATCH_FRAC" --wdl-weight 1.0 --aux-weight 0.5 --q-weight "$Q_WEIGHT" --pol-weight "$POL_WEIGHT" --lr "$STAGE2_LR" --epochs "$STAGE2_EPOCHS"`, exports `v2a_stage2.az`, runs `azcheck check`, and evaluates BOTH fork data (`eval_stage2_fork.json`) and Phase-1 data (`eval_stage2_p1.json --state-only`, checking G5 does not regress!).
  4. Print the exact ready-to-run Phase-2A `gate.sh` screening command (`V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_POL_W=0.1 V3_VNET_MAX_DLOSS=0.02 ...`).

### 3. `train/test_phase2_e2e.py` (NEW, Python `unittest`, CPU-only, <15 s)
1. **`test_phase2a_stage1_and_stage2_roundtrip`**:
   - Generate two synthetic v2 `.azd` directories in a tempdir (`p1/` with 20 trajectory games; `fork/` with 20 `modefork`-like games containing `NormalStart`, `StackStep`, and `Pc` records with `FLAG_HAS_CAND_WDL`, masked non-fork rows `-1.0`, and learnable soft `cand_wdl` + Boltzmann `policy`).
   - Step 1: Run `az_train.main(...)` V-only on `p1/` (`--epochs 2 --val-mod 5 --q-weight 0 --pol-weight 0 --device cpu`) -> exports `v1.az`.
   - Step 2 (Phase-2A Stage 1): Run `az_train.main(...)` on `fork/` with `--init-az v1.az --freeze-v --q-fork-only --pol-fork-only --q-weight 1.0 --pol-weight 0.5 --epochs 4 --val-mod 5 --device cpu` -> exports `v2a_s1.az` + `v2a_s1.pt`.
     - Verify `v1.az` and `v2a_s1.az` produce **exact identical `v_wdl` and `v_aux`** (max abs diff `== 0.0`, proving V-branch was frozen!) while `q_wdl` and `pol` changed and `val_fork_q_ce` decreased!
   - Step 3 (Phase-2A Stage 2): Run `az_train.main(...)` on `[p1/, fork/]` with `--init-ckpt v2a_s1.pt --q-fork-only --pol-fork-only --fork-batch-frac 0.5 --epochs 2 --val-mod 5 --device cpu` -> exports `v2a_s2.az`.
     - Verify `az_eval.main(["--model", "v2a_s2.az", "--data", fork_dir, "--val-mod", "5", "--device", "cpu", "--out", report_json])` exits `0` and reports finite `fork_soft_ce`, `fork_pearson_r`, `fork_top1_agreement`.
2. **`test_gate_sh_syntax_and_dry_run`**:
   - Run `bash -n runs/az/gate.sh` and `bash -n runs/az/train_phase2a.sh` (if `bash` is on PATH) and `bash runs/az/train_phase2a.sh --dry-run --init-az foo.az --fork-data bar --out-dir baz` verifying exit code 0 and presence of `--freeze-v`, `--q-fork-only`, `--pol-fork-only`, `V3_VNET_SCOPE=mode`.

## Tests That Must Pass
- `py -3.11 train/test_phase2_e2e.py`
- `bash -n runs/az/gate.sh` and `bash -n runs/az/train_phase2a.sh`

## What to Write in `results.md`
1. Summary of updates to `runs/az/gate.sh`, `runs/az/train_phase2a.sh`, and `train/test_phase2_e2e.py`.
2. Full test output of `py -3.11 train/test_phase2_e2e.py` (confirming V-branch diff `== 0.0` in Stage 1 and clean `az_eval` in Stage 2).
3. Sample `--dry-run` output of `runs/az/train_phase2a.sh`.
