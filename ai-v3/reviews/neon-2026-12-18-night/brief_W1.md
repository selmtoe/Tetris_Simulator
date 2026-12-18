# BRIEF W1: Fast AzDataset + V-only Fast Path + Phase-2 Fork Training Support

## Goal
Make `train/az_data.py` and `train/az_train.py` fast on 2-3 GB v2 `.azd` datasets (especially during V-only training while CPU is busy) and fully ready for Phase-2 `modefork` training (loading Phase-1 checkpoints, optional V-branch freezing, fork-only Q/policy losses, fork batch oversampling, and separated fork validation metrics).

Do NOT change any `.azd` binary format, `.az` weight format, or `.io` check format. Do NOT touch any Rust files.

## Files to Read (relative to `ai-v3/`)
- `train/az_data.py`
- `train/az_train.py`
- `train/az_model.py` (read-only reference)
- `models/az/layout.json` (read-only reference)

## Exact Changes

### 1. `train/az_data.py`
1. **Single-pass metadata scan in `AzDataset._scan()`**:
   - Currently `_scan()` opens and mmaps every `.azd` file twice (pass 1 to count records, pass 2 to fill arrays).
   - Rewrite `_scan()` to scan each file ONCE: validate header/layout compatibility, validate record boundaries and trailing bytes identically to the current error messages/conditions (`AzDataError`), collect per-file compact metadata arrays (lists or pre-grown chunks), and concatenate once at the end into exact-dtype arrays (`file_idx int32`, `offset int64`, `n_cands int32`, `chosen int32`, `flags uint32`, `t_ms int32`, `decision int32`, `game_id int32`, `result int8`, `aux float32[N, n_aux]`).
2. **Optional RAM cache for `state` (`cache_states=False`)**:
   - Add `cache_states=False` parameter to `AzDataset.__init__(..., cache_states=False)` and forward `**kwargs` through `open_dataset`.
   - Add methods `state_cache_bytes(self) -> int` (returns `len(self) * self.state_size * 4`) and `enable_state_cache(self) -> None` (idempotent: reads all `state` rows sequentially by file into a single contiguous `np.ndarray` `self._state_cache` of shape `(N, state_size)`, dtype `np.float32`). If `cache_states=True` in `__init__`, populate `self._state_cache` during the single scan pass (or right after).
   - Clear `self._state_cache = None` in `close()`? No — keep `self._state_cache` accessible until GC (only close OS file/mmap handles in `close()`).
3. **Fast file-handle lookup**:
   - When `len(self.paths) <= self.max_open`, store open `(f, mm)` pairs in a flat list `self._fast_handles` indexed by `fi` so `_get_handle(fi)` is O(1) without `OrderedDict.move_to_end` on every record. Keep the LRU `OrderedDict` path intact when `len(self.paths) > self.max_open`. Ensure `close()` closes all open pairs in both modes.
4. **`state_only=False` fast path in `AzDataset.fetch_batch(self, indices, state_only=False)`**:
   - Keep default `state_only=False` fully backwards-compatible (exact same keys, shapes, dtypes, and values).
   - When `state_only=True`:
     - Read ONLY `state` (from `self._state_cache[idx]` via a single vectorized gather if cached; otherwise read only the `state` slice from mmap, skipping `cands`, `policy`, `cand_wdl`).
     - Return `Batch` with `state [B, STATE]`, empty `cands [0, CAND]`, empty `owner [0]`, empty `policy [0]`, empty `cand_wdl [0, 3]`, `chosen_row` filled with `-1` `[B]`, and `flags`, `result`, `aux`, `game_id`.
   - When `state_only=False`:
     - If `self._state_cache is not None`, copy `state = self._state_cache[idx]` vectorized instead of re-reading `state` from mmap.
     - Compute `owner = np.repeat(np.arange(B, dtype=np.int64), n_cands_b)` vectorized instead of inside the Python loop.
     - Only allocate/copy `cand_wdl` rows where `flags & FLAG_HAS_CAND_WDL` is set (keeping `-1.0` elsewhere).

### 2. `train/az_train.py`
1. **V-only training & evaluation fast path**:
   - Define `v_only = (args.q_weight == 0.0 and args.pol_weight == 0.0)`.
   - In `_batch_losses(net, tb, args)`:
     - When `args.q_weight == 0.0 and args.pol_weight == 0.0`: call `_, v_wdl, v_aux = net.eval_state(tb["st"])` directly! Do NOT execute `net.cand_out` (saves ~85% GPU FLOPs and avoids AdamW decaying unused candidate branch weights). Return `(total, l_v, l_aux, zero, zero)`.
   - In `evaluate(net, ds, indices, batch_size=256, device=None, state_only=False)`:
     - When `state_only=True`: fetch with `ds.fetch_batch(idx, state_only=True)` and call `net.eval_state(st)` directly. Candidate/fork metrics are `float("nan")` and counts `0`.
     - In `main()`, pass `state_only=v_only` during training and epoch validation, while `write_io(net, ds, ...)` at export time MUST keep `state_only=False` so `.io` checks both state and candidate heads!
2. **RAM state cache & 1-thread batch prefetch**:
   - Add CLI flag `--cache-states-mb` (int, default `1500`; `0` disables): after opening `ds`, if `args.cache_states_mb > 0` and `ds.state_cache_bytes() <= args.cache_states_mb * 1024 * 1024`, call `ds.enable_state_cache()` and print `state_cache enabled (X.X MB)`.
   - Add CLI flag `--prefetch` (int, default `1`; `0` disables): use a single background thread (`concurrent.futures.ThreadPoolExecutor(max_workers=1)`) to prefetch the next batch (`ds.fetch_batch(next_idx, state_only=v_only)`) while the current batch runs its forward/backward step. Use `pin_memory()` + `.to(device, non_blocking=True)` when `device.type == "cuda"`. The exact batch sequence must remain 100% deterministic (same batch indices and weight updates as `--prefetch 0`).
   - Print per-epoch timing breakdown: `fetch=X.Xs step=X.Xs` in the epoch log line.
3. **Phase-2 checkpoint / `.az` initialization and V-branch freezing**:
   - Add `--init-ckpt <path.pt>` and `--init-az <path.az>` (mutually exclusive; raise `SystemExit` if both passed).
     - `--init-ckpt`: load checkpoint with `torch.load(path, map_location="cpu", weights_only=False)` (fallback cleanly if older torch), accept either `ckpt["state_dict"]` or raw state dict, load into `net` with `strict=True`, and print confirmation.
     - `--init-az`: add a clean helper `load_az_weights(net, path)` that parses the v3 `"V3AZ"` header, verifies layout/variant/shape match `net`, and loads every tensor in exact `az_model.AzNet.export` order (`convs` or `conv1,conv2`, then `state, v_wdl, v_aux, cand, joint, dq_wdl, pol`). Verify exact roundtrip with `net.export()`.
   - Add `--freeze-v` (`action="store_true"`):
     - Freezes trunk (`conv1`/`conv2` or `convs`), `state`, `v_wdl`, `v_aux` by setting `requires_grad_(False)` on their parameters.
     - Pass ONLY `[p for p in net.parameters() if p.requires_grad]` to `AdamW`. Raise `SystemExit` if `--freeze-v` is combined with `q_weight == 0.0 and pol_weight == 0.0`.
     - When `args.freeze_v` is set during `_batch_losses`, compute `(hs, v_wdl, v_aux)` under `torch.no_grad()` with dropout temporarily disabled on `eval_state` (e.g., save/set `net.dropout = 0.0` during `eval_state` only, restore for `cand_out`), and run `q_wdl, pol = net.cand_out(hs[owner], v_wdl[owner], ca, detach_v=True)`. Set `l_v = zero`, `l_aux = zero` (skipping wasted V/aux loss backward).
4. **Phase-2 fork-only Q/policy supervision & fork oversampling**:
   - Add `--q-fork-only` (`action="store_true"`): extend `q_supervised_losses(q_wdl, cand_wdl, flags, chosen_row, cls, fork_only=False)` and `q_loss(..., fork_only=False)`. When `fork_only=True`, skip the `traj = (~is_fork) & (ch >= 0)` term so ONLY soft `cand_wdl` rows (`cand_wdl[:, 0] >= 0.0`) supervise `Q`.
   - Add `--pol-fork-only` (`action="store_true"`): when True in `_batch_losses`, for any position `b` where `(flags[b] & FLAG_HAS_CAND_WDL) == 0`, replace its `policy` rows with `-1.0` before calling `masked_policy_loss`.
   - Add `--fork-batch-frac` (float, default `0.0`, must be in `[0.0, 1.0]`):
     - Partition `train_idx` into `fork_train` (`(flags & FLAG_HAS_CAND_WDL) != 0`) and `traj_train` (the rest). Print `fork_train`, `fork_val` counts at startup.
     - When `args.fork_batch_frac > 0.0` and both `fork_train.size > 0` and `traj_train.size > 0`:
       - If `args.fork_batch_frac >= 1.0`: sample purely from `fork_train`.
       - Else: each batch takes `n_fork = max(1, min(args.batch - 1, int(round(args.batch * args.fork_batch_frac))))` indices from a deterministically shuffled cycling cursor over `fork_train` plus `args.batch - n_fork` from the epoch's permutation of `traj_train`. In `--epochs` mode, an epoch covers all of `traj_train` once (`ceil(traj_train.size / (batch - n_fork))` steps).
5. **Separated fork validation metrics & checkpoint selection**:
   - In `evaluate(..., state_only=False)`:
     - Track fork-only metrics in addition to all existing keys (do NOT rename/remove any existing keys!):
       - `val_fork_q_ce`: mean soft cross-entropy over `cand_wdl[:, 0] >= 0.0` rows
       - `val_fork_pol_ce`: mean `masked_policy_loss` over positions with `FLAG_HAS_CAND_WDL != 0`
       - `val_fork_top1`: fraction of fork positions (with `>= 2` valid `cand_wdl` rows) where `argmax(P_Q(W) - 3*P_Q(L)) == argmax(tgt_W - 3*tgt_L)`
       - `val_fork_r`: Pearson correlation between predicted `P_Q(W) - 3*P_Q(L)` and target `tgt_W - 3*tgt_L` across all valid fork rows (pure numpy; `nan` if <2 rows or zero variance)
       - `val_fork_rows`, `val_fork_positions`
     - Append `val_fork_q_ce=... val_fork_pol_ce=... val_fork_top1=... val_fork_r=...` in `format_metrics` whenever `val_fork_rows > 0`.
   - Update `_best_score(metrics, q_weight, has_fork, freeze_v=False, pol_weight=0.0, q_fork_only=False)` (keep backwards-compatible signature when optional kwargs are omitted!):
     - If `freeze_v` and finite `val_fork_q_ce`: return `val_fork_q_ce + (pol_weight * val_fork_pol_ce if pol_weight > 0 and finite else 0.0)`.
     - Else if `q_weight > 0` and `has_fork` and finite `val_fork_q_ce`: return `val_v_ce + q_weight * val_fork_q_ce` (preferring clean fork Q CE over trajectory-diluted `val_q_ce`).
     - Else keep existing fallback (`val_v_ce + val_q_ce` if `q_weight > 0 and has_fork`, else `val_v_ce`).

## Tests That Must Pass
Create `train/test_az_pipeline.py` (using Python `unittest`, CPU-only, runs in <15 s) covering:
1. **Single-pass `AzDataset` parity**: write synthetic v2 `.azd` with mixed trajectory, state-only (`n_cands=0`), and fork (`FLAG_HAS_CAND_WDL`) records across 3 shards; assert `AzDataset` metadata & `fetch_batch` match `az_data.load()` bit-for-bit, both with `cache_states=False` and `cache_states=True`, and with `max_open=2` (LRU) vs `max_open=64` (fast list).
2. **`state_only=True` parity**: `fetch_batch(idx, state_only=True)["state"]` matches `fetch_batch(idx, state_only=False)["state"]` bit-for-bit, and `cands.shape == (0, CAND)`.
3. **V-only training bit-identity & weight-decay protection**: run 3 steps on CPU with `--q-weight 0 --pol-weight 0 --prefetch 0` vs `--prefetch 1` -> identical weights; verify `cand`/`joint`/`dq_wdl`/`pol` parameters are completely UNCHANGED after training with `--q-weight 0 --pol-weight 0 --weight-decay 1e-1`!
4. **`--init-az` and `--init-ckpt` roundtrip**: export a net to `.az` and `.pt` (both `conv2d` and `conv1d`), reload via `--init-az` and `--init-ckpt`, verify max abs weight diff `== 0.0`.
5. **`--freeze-v`**: run 5 steps on fork records with `--freeze-v --q-weight 1.0 --pol-weight 0.5`; assert trunk/`state`/`v_wdl`/`v_aux` parameters have `0.0` change while `cand`/`joint`/`dq_wdl`/`pol` parameters DO change and fork loss decreases.
6. **`--q-fork-only` and `--pol-fork-only`**: on a mixed batch (trajectory + fork records), assert that changing `result`/`policy` of trajectory records produces **exact zero change** in `l_q` (with `--q-fork-only`) and `l_pol` (with `--pol-fork-only`), and that masked candidates (`cand_wdl[:,0] < 0` or `policy < 0`) receive exact zero gradient.
7. **`--fork-batch-frac 0.5`**: on 40 trajectory + 4 fork train records, verify every batch contains fork records and fork validation metrics (`val_fork_q_ce`, `val_fork_top1`, `val_fork_r`) are finite and reported.
8. Also run `py -3.11 train/az_model.py selftest <tmp>` and `py -3.11 train/az_data.py --check <tmp.azd>` to verify zero regressions.

## How to Measure
In `train/test_az_pipeline.py` (or a small timing benchmark inside the test), generate a synthetic 4,000-record v2 `.azd` (~45 MB, 8 cands/record) and time 1 epoch (`batch=256`, CPU) of:
- `fetch_batch(state_only=False, cache_states=False)` vs `fetch_batch(state_only=True, cache_states=True)`
- `az_train.py` V-only (`--q-weight 0 --pol-weight 0`) before vs after (or `state_only` vs full forward).

## What to Write in `results.md`
1. Summary of all changes in `train/az_data.py` and `train/az_train.py` (exact new flags and defaults).
2. Test results (all unit tests pass/fail + exact command run).
3. Synthetic throughput measurement table (`fetch_batch` ms/epoch and V-only step time, `state_only` + `cache_states` speedup factor).
4. Any edge cases or compatibility notes.
