# BRIEF W6a: K-Fold Split, v3-Foldable BatchNorm, Weight EMA, and Per-Aux Loss Weights (`train/az_model.py`, `train/az_train.py`)

## Goal
Upgrade `train/az_model.py` and `train/az_train.py` for clean 5-fold cross-validation and stronger, better-calibrated V/Q training WITHOUT changing the binary `.az` `FILE_VERSION = 3` format or any Rust files:
1. Add `--val-fold <k>` so `game_split` can evaluate any fold `game_id % val_mod == val_fold`.
2. Add optional BatchNorm (`--bn`, default off) to `AzNet` hidden layers, with **exact algebraic BN folding into Conv/Linear weights inside `AzNet.export()`** so exported `.az` files remain 100% standard `FILE_VERSION = 3` and pass `azcheck check` with zero Rust changes and zero inference overhead.
3. Add optional Exponential Moving Average of model weights (`--ema-decay`, default `0.0`) with early-step warmup, evaluated at validation and exported when best.
4. Expose per-auxiliary-term weights (`--d20-weight`, `--a30-weight`, `--r60-weight`, defaults `1.0`) and log individual sub-losses `l_d20`, `l_a30`, `l_r60`.

CRITICAL INVARIANTS:
- Do NOT edit `train/az_data.py`, `train/az_eval.py`, or ANY Rust file.
- Do NOT change the `V3AZ` v3 binary header/tensor layout or `.io` version-3 format.
- With default flags (`--val-fold 0`, `--bn` off, `--ema-decay 0.0`, aux sub-weights `1.0`), behavior and weights must remain 100% backwards-compatible with all existing tests in `train/test_az_pipeline.py`.

## Files to Read (relative to `ai-v3/`)
- `train/az_model.py`
- `train/az_train.py`
- `train/test_az_pipeline.py`
- `models/az/layout.json` (read-only reference)

## Exact Changes

### 1. `train/az_model.py`
1. Add `bn=False` parameter to `AzNet.__init__(..., dropout=0.0, bn=False)` and store `self.bn = bool(bn)`.
2. When `self.bn` is True, create BatchNorm layers strictly BEFORE ReLU (never on output heads `v_wdl`, `v_aux`, `dq_wdl`, `pol`):
   - `conv1d`: `self.bn_conv1 = nn.BatchNorm1d(self.c1)`, `self.bn_conv2 = nn.BatchNorm1d(self.c2)`
   - `conv2d`: `self.conv_bns = nn.ModuleList([nn.BatchNorm2d(c) for c in self.channels])`
   - linear hidden layers: `self.bn_state = nn.BatchNorm1d(hs)`, `self.bn_cand = nn.BatchNorm1d(hc)`, `self.bn_joint = nn.BatchNorm1d(hj)`
   When `self.bn` is False, do NOT register any BN submodules so existing `state_dict` keys are 100% unchanged!
3. Add a safe helper `_apply_bn(bn, x)`:
   - For `BatchNorm1d`: if `bn.training and x.shape[0] <= 1`: fall back to `F.batch_norm(x, bn.running_mean, bn.running_var, bn.weight, bn.bias, training=False, momentum=0.0, eps=bn.eps)` (prevents PyTorch's `B == 1` training crash on small/tail batches or 1-candidate batches!).
   - Otherwise return `bn(x)`.
4. Wire `_apply_bn` in `trunk()`, `eval_state()`, and `cand_out()` between each Conv/Linear and its `F.relu(...)` (and before dropout).
5. Add exact algebraic folding helper `fold_bn(weight, bias, bn)` (float64 intermediate for accuracy, returning float32 numpy arrays):
   - `w = weight.detach().cpu().double()`, `b = bias.detach().cpu().double()`
   - `mean = bn.running_mean.detach().cpu().double()`, `var = bn.running_var.detach().cpu().double()`
   - `gamma = bn.weight.detach().cpu().double()`, `beta = bn.bias.detach().cpu().double()`
   - `scale = gamma / torch.sqrt(var + float(bn.eps))`
   - Reshape `scale` to `(-1,) + (1,) * (w.ndim - 1)` for `w_fold = w * scale_view`, and `b_fold = (b - mean) * scale + beta`.
   - Return `(w_fold.float().contiguous().numpy().astype("<f4"), b_fold.float().contiguous().numpy().astype("<f4"))`.
6. Update `AzNet.export(path, version=None)`:
   - Keep the exact `V3AZ` `FILE_VERSION = 3` header and module order (`trunk, state, v_wdl, v_aux, cand, joint, dq_wdl, pol`).
   - For each module with an attached BN (when `self.bn` is True), write `fold_bn(m.weight, m.bias, bn)` instead of raw `(m.weight, m.bias)`. Output heads (`v_wdl`, `v_aux`, `dq_wdl`, `pol`) are written raw.
   - Note: in `eval()` mode, `net(st, ca, owner)` produces outputs mathematically identical (within `~1e-6`) to a non-BN `AzNet` loaded with the exported folded v3 weights, so `write_io(net, ...)` stays compatible with `azcheck check`!

### 2. `train/az_train.py`
1. **K-fold support (`--val-fold`)**:
   - Update `game_split(game_id, val_mod, val_fold=0)`: validate `0 <= int(val_fold) < int(val_mod)` when `val_mod > 0`, and set `val_mask = (gid % int(val_mod)) == int(val_fold)`. Keep default `val_fold=0` backwards-compatible.
   - Add CLI flag `--val-fold` (int, default `0`). Validate `0 <= args.val_fold < args.val_mod` when `args.val_mod > 0` (raise `SystemExit` otherwise). Print `val_mod` and `val_fold` in startup summary.
2. **Foldable BatchNorm (`--bn`) & `--freeze-v` safety**:
   - Add CLI flag `--bn` (`action="store_true"`, default `False`), pass `bn=args.bn` to `AzNet(...)`, and store `"bn": bool(args.bn)` in `--save-ckpt` dict.
   - Raise `SystemExit` if `--bn` is combined with `--init-az` (v3 `.az` weights already have BN folded; use `--init-ckpt` to resume a `--bn` model, or omit `--bn` when initializing from a folded `.az` file!).
   - In `freeze_v_branch(net)`: also freeze `bn_conv1`/`bn_conv2` or `conv_bns` and `bn_state` if `net.bn` is True.
   - Add helper `set_frozen_bn_eval(net)`: when `args.freeze_v and net.bn`, call `.eval()` on trunk BN layers and `net.bn_state` right after `net.train()` in every epoch/step setup so frozen BN running stats never drift!
   - When `args.bn` is True, build `AdamW` with two param groups: decay `args.weight_decay` on non-BN parameters with `ndim >= 2`, and `weight_decay=0.0` on BN parameters (so `weight_decay=1e-2` does not squash BN gammas). When `args.bn` is False, keep the exact single-group `AdamW(trainable, lr=args.lr, weight_decay=args.weight_decay)` for bit-identity.
3. **Exponential Moving Average (`--ema-decay`)**:
   - Add CLI flag `--ema-decay` (float, default `0.0`, validate `0.0 <= d < 1.0`, raise `SystemExit` otherwise).
   - Add a small helper class `ModelEMA(net, decay)`:
     - Keeps a CPU/device shadow `state_dict` initialized as a clone of `net.state_dict()` (after `--init-ckpt`/`--init-az` and `.to(device)`).
     - `update(net, step)`: computes warmup-adjusted decay `d = min(self.decay, (1.0 + step) / (10.0 + step))`; for each key in `net.state_dict()`: if key is a floating-point trainable parameter (`requires_grad=True`), `shadow.mul_(d).add_(cur, alpha=1.0 - d)`; otherwise (buffers like BN `running_mean`/`running_var`/`num_batches_tracked`, or frozen params) `shadow.copy_(cur)`.
     - Context manager `apply_to(net)`: swaps `shadow` into `net` (keeping a backup of live weights), yields, and restores live weights in `finally`.
   - When `ema is not None`: call `ema.update(net, global_step)` after every `opt.step()`; run epoch/final `evaluate(...)` inside `with ema.apply_to(net):`, and capture `best_state` from the EMA weights!
4. **Per-auxiliary-term weights & logging**:
   - Update `aux_loss(v_aux, aux_t, flags, d20_weight=1.0, a30_weight=1.0, r60_weight=1.0, return_parts=False)`:
     - Computes `l_d20`, `l_a30`, `l_r60` exactly as before, and `total = d20_weight * l_d20 + a30_weight * l_a30 + r60_weight * l_r60`.
     - If `return_parts=True`, return `(total, l_d20, l_a30, l_r60)`; default `return_parts=False` returns `total` (100% backwards-compatible!).
   - Add CLI flags `--d20-weight`, `--a30-weight`, `--r60-weight` (float, defaults `1.0`, must be `>= 0.0`).
   - Print `l_d20=... l_a30=... l_r60=...` in epoch training log lines (after `l_aux`).

## Tests That Must Pass
Extend `train/test_az_pipeline.py` (CPU-only, runs in <20 s):
1. All existing tests pass unchanged.
2. **`test_w6a_val_fold_partition`**: over 25 games with `val_mod=5`, verify folds `0..4` partition all records with zero overlap between any two folds and zero game leak between train/val in every fold; invalid `val_fold >= val_mod` raises error.
3. **`test_w6a_bn_folding_exact_v3_parity`**:
   - For BOTH `conv2d` and `conv1d`, construct `AzNet(..., bn=True)`, run 3 training steps on synthetic data (including a `B=1` batch so `B=1` BN safety is verified!) to populate non-trivial BN running stats and gamma/beta.
   - Export to `.az` via `net.export(path)` (verify `FILE_VERSION == 3` and exact byte size matches non-BN `AzNet`!).
   - Load the exported `.az` into a fresh **non-BN** `AzNet(..., bn=False)` using `az_train.load_az_weights(...)`.
   - Run both `net.eval()` (`bn=True`) and `loaded.eval()` (`bn=False`) on the same `(st, ca, owner)`: assert max abs diff on `v_wdl`, `v_aux`, `q_wdl`, and `pol` is `< 1e-5`!
4. **`test_w6a_bn_freeze_v_keeps_running_stats_fixed`**:
   - Train a `--bn` model for 2 steps, save `.pt`, reload with `--init-ckpt ... --bn --freeze-v --q-weight 1.0 --pol-weight 0.5` for 3 steps on fork records: assert trunk/`bn_state` weights AND `running_mean`/`running_var` have `0.0` change while candidate branch updates.
5. **`test_w6a_ema_updates_and_exports_ema_weights`**:
   - Train 4 steps with `--ema-decay 0.9` vs `--ema-decay 0.0`: verify EMA weights differ from final raw weights, remain finite, and `evaluate`/exported `.az` uses EMA weights.
6. **`test_w6a_aux_subweights`**:
   - Verify `aux_loss(..., d20_weight=3.0, a30_weight=0.0, r60_weight=0.0)` equals `3.0 * l_d20` exactly and yields zero gradient on `v_aux[:, 1]` and `v_aux[:, 2]`.
7. Run `py -3.11 train/test_az_pipeline.py` and verify every test passes.

## What to Write in `results.md`
1. Summary of all changes and new CLI flags (`--val-fold`, `--bn`, `--ema-decay`, `--d20-weight`, `--a30-weight`, `--r60-weight`).
2. Full test output of `py -3.11 train/test_az_pipeline.py`, including the exact max abs diff of BN-folded v3 export vs PyTorch `bn=True` eval for both `conv2d` and `conv1d`.
3. Confirmation that no Rust files or `.az`/`.azd`/`.io` binary formats were changed.
