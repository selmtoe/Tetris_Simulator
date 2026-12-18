## 08:05–10:15 ウィンドウの決定（Neon Check 2c）

### 全体方針と優先判断

`shard_0000.azd` の `died20` 正常化（敗戦側 11.7% / 非敗戦側 0%）を確認済み。10:50 ハード停止で約 9 シャード（~1,800 試合・~2.2 GB・~21.5 万レコード）が見込めるため、**20 スレッドの `actor` 収集には一切触らず**、空きリソース（無制限 DeepSeek ワーカー＋10:15 まで完全空きの RTX 5060 GPU）を「学習が最良のアーキテクチャで速く・正しく回り、Phase 2（モード＋PC→待ち）へ即座に接続できる状態」の完成に集中投入します。

実コードを精査した結果、提案項目に加えて **今夜 10:15 の学習と 11:05 の Gate G6 に直結する重大バグ・欠陥が 4 箇所** 見つかりました。

#### 実コード精査で見つかった重大リスク（すべて本ウィンドウで潰す）
1. **学習スループットと Phase-2 希釈の二重欠陥**（[az_data.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_data.py#L277-L370), [az_data.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_data.py#L424-L491), [az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L114-L147), [az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L408-L422)）
   - **V-only 学習の 5〜10 倍ロス**：`--q-weight 0 --pol-weight 0` でも毎エポック `cands`（全容量の ~92% ≒ 2 GB）を Python ループで mmap コピーし、GPU で約 170 万候補の Conv2d を空回しして `0.0` を掛けている（さらに `_scan()` が 2.2 GB を 2 パス走査し、`AdamW` が未使用候補枝へ weight decay を掛ける）。`actor` 並列下では CPU 律速で 10:15–10:45 に収まらなくなるリスクが高い。
   - **Phase-2 の 30:1 希釈と転移学習欠落**：現行 [az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L114-L132) は Phase-1 軌跡行（`chosen` 1 試合勝敗）と Phase-2 `modefork` 行を無重み平均し、`pol` も通常手探索ソフトマックスで希釈する。また `--init-ckpt` / `--init-az` / `--freeze-v` / `--q-fork-only` / `--pol-fork-only` / `--fork-batch-frac` がなく、`evaluate()` も fork 専用の検証指標を分離していない。
2. **`az_eval.py` の Brier スコア 1/3 バグ**（[az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py#L702), [az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py#L1082), [az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py#L1096)）
   - [az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L222) は標準多クラス Brier（3 クラス和、範囲 `[0, 2]`）だが、`az_eval.py` は全要素 `.mean()`（1/3 倍）になっており、G5 基準 `val_v_brier <= val_const_brier - 0.03` が**誤 FAIL** する。さらに `gather_states`（[az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py#L1330-L1356)）が学習側 18 万件の 10 特徴抽出のためだけに 2 GB の `cands` を丸ごと読み捨てている。
3. **`V3_VNET_SCOPE=mode` の未完成＋`Switch::candidates` の待ちリーク**（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1353-L1359), [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2473-L2881), [chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L69-L139)）
   - `V3_VNET_SCOPE=mode` が `Mode::Normal` の `norm.truncate(1)` しかせず、`StartStack` 2 手・`Stack` 4 手・`Mode::Ren`（未学習の `Ren vs Normal` 判定＋毎手 6k 探索）を素通ししている。
   - [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1354) の `Switch::candidates` が `V3_VNET_WAIT=0` を読まず無条件で `add_turn_waits` を呼ぶため、[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L1011) の `V3_VNET_WAIT=0` が効かず、毎 `NormalStart` で `stall_routes` の浪費と待ち候補混入が起きている。
   - [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2879) で `Stack`/`Ren` 時に `pc_plan=None` 固定渡しになり、低盤面で学習時 `encode_tools` と不一致。
4. **`modefork.rs` の 4 つの実務欠陥（11:05 Gate G6 前に必直）**（[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L418-L466), [modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L540-L551), [modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L766-L783), [modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L900-L938)）
   - **極端なサンプリング偏り**：毎試合 `t ≈ 5s, 8s` の Normal と `sp = 2, 5` の浅い Stack を取った瞬間にサンプリングを打ち切るため、中終盤の `NormalStart` と高段危険 `StackStep` (`sp >= 6`) が **0 件** になる。
   - **PC 候補の過小評価＋希少性**：PC は 0.3% しか当たらず、当たっても 1 手目しか強制しないため 2 手目で 6k 探索が PC を放棄してしまう。
   - **`NormalStart` の `skip_at` 1 手問題**：`V3_PRED` がトリガーする局面で `Normal` 枝を選んでも 1 手後（`sb.dec + 1`）で即座に積み始めてしまい、枝の差が潰れる。
   - **非原子書出し＋再開未対応**：Phase-2 長時間収集で中断再開できない。

#### 採否一覧（08:05–10:15 実行計画）

| ID | 内容 | 採否 | 担当 | 変更ファイル（完全非重複） | 投入順 |
|---|---|---|---|---|---|
| **W1** | 学習スループット改善（単パススキャン・`state_only`・RAM キャッシュ・1 スレッド先読み）＋ Phase-2 分岐学習対応（`--init-ckpt`/`--init-az`/`--freeze-v`/`--q-fork-only`/`--pol-fork-only`/`--fork-batch-frac`・`val_fork_*`） | **採用（拡張）** | **DeepSeek** | `train/az_data.py`, `train/az_train.py`, `train/test_az_pipeline.py` | **08:05 即投入** |
| **W2** | `az_eval.py` Brier バグ修正＋G5 判定・定数/ヒューリスティック差分・`tte_est`/敗戦内/試合時刻別 `V`/`died20` AUC・`--state-only` 高速化 | **採用（バグ修正込）** | **DeepSeek** | `train/az_eval.py`, `train/test_az_eval.py` | **08:05 即投入** |
| **W3** | `VNetChooser` `CandScope::{All,Mode,Normal}` 完成＋`V3_VNET_WAIT=0` 修正＋`pc_checked` 修正＋高速 1 候補構築 | **採用（バグ修正込）** | **DeepSeek** | `bench/src/lib.rs` (chooser/cand 経路のみ), `bench/src/chooser.rs` | **08:05 即投入** |
| **W4** | `modefork.rs` 全試合サンプリング化・機会的 PC 収集＋多手 PC 継続・`--normal-skip-n`・原子書出し/再開・防御的 wait 除去 | **新規追加（G6 必須）** | **DeepSeek** | `bench/src/bin/modefork.rs` | **08:05 即投入** |
| **W5** | Phase-2B 準備：独立バイナリ `waitfork`＋隠し袋リーク無し 1-step $V(s')$ 起床ポリシー（`OppFc` キャッシュ再利用） | **採用（独立分離）** | **DeepSeek** | `bench/src/bin/waitfork/{main.rs,wake_policy.rs}`（既存変更ゼロ） | **W3/W4 完了後（~08:50）投入** *(Rust 同時コンパイルを最大 2 本に制限し `actor` を守る)* |
| **C1** | 空き GPU での事前アーキテクチャ＆正則化探索（v3 互換 `strides=1,2,1`・`pool=2,5`・`channels`/`hs`・`dropout`/`wd`/`aux_weight`）＋ W1 前後スループット実測＋全ジョブ統合・検証 | **採用（新規設計）** | **CLAUDE** | 実験ログ・統合のみ（本番無変更） | **08:05–10:15 継続** |

#### 今夜あえて不採用・先送りにするもの（理由）
- **`FILE_VERSION = 4`（モデル構造の破壊的変更：2 層 state MLP・BatchNorm 等）**：不採用。現行 v3（[vnet.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/vnet.rs#L265-L283)）はすでに任意の `channels`/`strides`/`pool` をサポートしており、最大の構造的弱点である「1 層目 `stride=2` による 10→5 列エイリアシング」と「`state` 平坦線形層への 72% パラメータ集中」は **v3 バイナリ無変更のまま** C1 の GPU 探索（`strides=1,2,1`, `pool=2,5`, `channels=24,32,24 hs=96` 等）で検証できる。v3 で頭打ちが実測された場合にのみ次サイクルで v4 を検討する。
- **`fc10`（10 秒予測）の接続**：不採用。1 手数十 ms のコストが掛かり、収集中の Phase-1 データ（`fc10=0`）とも分布不一致になる。
- **通常手トップ 8 間のロールアウト分岐**：不採用（`polnoise` で再現率 0–19% と反証済み）。Phase 2 はモード・PC・待ちの高レバレッジ判断に絞る。

---

## DeepSeek BRIEFs（完全自給・英語・各 30–60 分・ファイル完全分離）

### W1 — Training Throughput & Phase-2 Fork Training Support (`train/az_data.py`, `train/az_train.py`)

````markdown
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
````

---

### W2 — `az_eval.py` Brier Bugfix & Gate G5 Report Additions (`train/az_eval.py`)

````markdown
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
````

---

### W3 — `VNetChooser` Mode-Only Scope & Inference Bugfixes (`bench/src/chooser.rs`, `bench/src/lib.rs`)

````markdown
# BRIEF W3: Clean `VNetChooser` Mode-Only Scope (`CandScope::Mode`) + Candidate/Tools Bugfixes

## Goal
Make `V3_VNET_SCOPE=mode` a true, fast, leak-free mode-only chooser for Phase-2A evaluation, and fix two subtle inference bugs found in `bench/src/lib.rs`:
1. `V3_VNET_SCOPE=mode` currently still generates 2 `StartStack` candidates, 4 `Stack` candidates, and runs candidate evaluation + 6k search in `Mode::Ren` / `Mode::Done`.
2. `Switch::candidates(&v)` ignores `V3_VNET_WAIT=0` and always runs `add_turn_waits` (causing `modefork.rs` to waste `stall_routes` CPU and include wait candidates).
3. `choose_with_candidates` passes `pc_plan = None` to `encode_tools_with_pc` during `Stack` and `Ren` turns without calling `pc::plan_now`, mismatching `actor`/`modefork`'s `encode_tools` on low boards.

CRITICAL INVARIANT: Production behavior when `V3_VNET` is unset (`Switch::chooser = None`) MUST NOT CHANGE by a single move (`core/examples/fixed20.rs` hash `f83d975e9f8678d9` and `bench/src/bin/swfixed.rs` identical). Do NOT edit `core/` or the `chooser == None` path of `Switch::choose_impl_mode`.

## Files to Read (relative to `ai-v3/`)
- `bench/src/chooser.rs`
- `bench/src/lib.rs` (focus on `switch` module: `ModeChooser` L220-265, `encode_tools_with_pc` L833-855, `candidates` L1306-1363, `choose_paced` L1875-1906, `choose_with_candidates` L2410-2924, `choose_impl_mode` L2940-2946)
- `bench/src/cands.rs` (read-only reference)
- `bench/src/waitcand.rs` (read-only reference)

## Exact Changes

### 1. `bench/src/lib.rs` (`pub mod switch`)
1. **Add `CandScope` enum**:
   ```rust
   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub enum CandScope { All, Mode, Normal }
   impl CandScope {
       pub fn parse(s: &str) -> Result<CandScope, String> {
           match s.trim().to_ascii_lowercase().as_str() {
               "" | "all" => Ok(CandScope::All),
               "mode" => Ok(CandScope::Mode),
               "normal" => Ok(CandScope::Normal),
               other => Err(format!("V3_VNET_SCOPE: expected all|mode|normal, got {other:?}")),
           }
       }
   }
   ```
2. **Extend `ModeChooser` trait (backwards-compatible defaults)**:
   - `fn candidate_scope(&self) -> CandScope { CandScope::All }`
   - `fn wants_candidates_in(&self, _mode: Mode, n: u32) -> bool { self.wants_candidates_at(n) }`
   - Update the two dispatch sites (`choose_impl_mode` ~L2943 and `choose_paced` ~L1879) to call `c.wants_candidates_in(self.mode, self.n)` instead of `c.wants_candidates_at(self.n)`.
   - Notice: when `self.chooser` is `None`, nothing executes — production path is 100% untouched.
3. **Fix `Switch::candidates(&mut self, v: &View)` (~L1309-1362)**:
   - Parse scope cleanly via `CandScope::parse(&v3core::cfg::var("V3_VNET_SCOPE").unwrap_or_default()).unwrap_or(CandScope::All)`.
   - In `CandScope::Mode`:
     - `Mode::Normal`: keep ONLY top 1 `Normal` move, top 1 `StartStack` move (`k = 1`), and optional `Pc` move.
     - `Mode::Stack`: keep ONLY top 1 `Stack` move (`k = 1`), optional `Fire`, optional `Abort`.
     - `Mode::Done`: keep ONLY top 1 `Normal` move.
   - **Fix `V3_VNET_WAIT=0` leak (~L1353)**:
     - Check `let wait_on = self.wake_ctx.is_some() || v3core::cfg::var("V3_VNET_WAIT").map_or(true, |x| x.trim() != "0");`
     - Only call `add_turn_waits` when `wait_on` is true (always run `restrict_to_r` + `add_wake_waits` when `self.wake_ctx.is_some()`).
     - Preserves legacy behavior when `V3_VNET_WAIT` is unset while making `V3_VNET_WAIT=0` (used by `modefork.rs`) actually disable `add_turn_waits`!
4. **Fix `Switch::choose_with_candidates` (~L2413-2923)**:
   - Read effective scope from the chooser:
     `let scope = self.chooser.as_ref().map_or(CandScope::All, |c| c.candidate_scope());`
   - Track `let mut pc_checked = false;` (set `true` whenever `crate::pc::plan_now` is called in `Br::Normal`).
   - In **`Br::Normal`**:
     - When `scope == CandScope::Mode`:
       - Fast 1-candidate path: when `rule_start == false`, build ONLY the single production Normal candidate via `normal_single_cand` (using `normal_keep` tree for its PV line) instead of `normal_list_from_tree(..., CAND_K)` (avoids ~8-12 wasted `pv_line_filled` calls!). When `rule_start == true`, similarly keep only the top 1 Normal candidate (`cand_normal_list_tree` truncated to 1 or single move from clone).
       - For `StartStack` and `Pc`: only add when `self.mode == Mode::Normal && allow_trigger` (do NOT offer `StartStack`/`Pc` on a forced fallback turn from `V3_DEADMAX`/`V3_SABORT`/`Mode::Done`!). Use `k = 1` (NOT `V3_CAND_STACK_K`) when `scope == CandScope::Mode`.
   - In **`Br::Stack`**:
     - When `self.sp >= self.max_pieces` transitions to `Mode::Ren` (~L2534-2542): if `scope == CandScope::Mode`, increment `self.n += 1` and immediately return `self.ren_move(v, spec)` (matching production L3113 + L3265, without entering `Br::Ren` candidate evaluation!).
     - Use `let stack_k = if scope == CandScope::Mode { 1 } else { cand_env_usize("V3_CAND_STACK_K", 4) };` in BOTH the `reason != 0` (~L2656) and `reason == 0` (~L2716) blocks!
     - Keep `if surv_fire { for c in stack_cands.iter_mut() { c.1.dies = true; } }` strictly intact so `V3_SURV=2` safety gate is NEVER bypassed!
   - **Skip unnecessary `encode_tools` + chooser call when trivial**:
     - If `forced.is_none()` and `out.len() == 1` and `rule == 0`: skip `encode_tools` and `choose_candidate`, set `idx = 0` directly!
   - **Fix `encode_tools` PC mismatch (~L2879)**:
     - Replace `self.encode_tools_with_pc(v, wake_feat, pc_plan.as_ref())` with:
       `let tools = if pc_checked { self.encode_tools_with_pc(v, wake_feat, pc_plan.as_ref()) } else { self.encode_tools(v, wake_feat) };`

### 2. `bench/src/chooser.rs`
1. Re-export `pub use crate::switch::CandScope;` (and alias `pub type VNetScope = CandScope;`).
2. Add `pub scope: CandScope` field to `VNetChooser`:
   - `VNetChooser::new(...)` initializes `scope: CandScope::All`.
   - `VNetChooser::from_env()` parses `V3_VNET_SCOPE` (default `"all"`) via `CandScope::parse`, panicking clearly on invalid values.
   - `Clone` copies `self.scope`.
3. In `VNetChooser::pick(...)`:
   - Early return `if cands.len() <= 1 || rule >= cands.len() { return rule; }` before calling `eval_cands` (avoids redundant encoding/inference on 1-candidate lists).
4. In `impl ModeChooser for VNetChooser`:
   - `fn candidate_scope(&self) -> CandScope { self.scope }`
   - `fn wants_candidates_in(&self, mode: Mode, _n: u32) -> bool`:
     ```rust
     match self.scope {
         CandScope::All => true,
         CandScope::Mode => matches!(mode, Mode::Normal | Mode::Stack),
         CandScope::Normal => matches!(mode, Mode::Normal | Mode::Done),
     }
     ```

## Tests That Must Pass
Add comprehensive unit tests in `bench/src/chooser.rs` (under `mod tests`):
1. `mode_scope_normal_and_stack_candidate_sets`:
   - Using a Spy chooser with `candidate_scope() == CandScope::Mode` (and `VNetChooser` with `scope = CandScope::Mode`), verify:
     - In `Mode::Normal` (with `V3_VNET_WAIT=0`): candidates have `count(Normal) == 1`, `count(StartStack) <= 1`, `count(Pc) <= 1`, `count(wait) == 0`.
     - In `Mode::Stack`: candidates have `count(Stack) <= 1`, `count(Fire) <= 1`, `count(Abort) <= 1`, `count(Normal) == 0`.
     - In `Mode::Stack` under `V3_SURV=2` on the tall-danger test board: `Stack` has `dies == true`, `rule` is `Fire`, and `VNetChooser` with `scope = Mode`, `eps = -1e6`, `max_dloss = 1e9` still selects `Fire` (transitions to `Mode::Ren`).
2. `mode_scope_skips_ren_and_done_and_eps_huge_matches_production`:
   - Verify `VNetChooser { scope: CandScope::Mode, .. }` returns `wants_candidates_in(Mode::Ren, 0) == false` and `wants_candidates_in(Mode::Done, 0) == false`.
   - Run Normal, Stack, and Ren sequences with `V3_VNET_SCOPE=mode` and `V3_VNET_EPS=1000000` vs production (`V3_VNET` unset): assert move-for-move and mode-for-mode bit-identity!
   - Verify `CandScope::parse` accepts `"all"`, `"mode"`, `"normal"` and rejects `"typo"`.
3. `vnet_wait_zero_disables_waits_in_switch_candidates`:
   - Verify that with `V3_VNET_WAIT=0`, `sw.candidates(&v)` returns zero candidates with `c.1.plan.is_some()`.
4. Run:
   - `cargo test -p bench --lib --no-default-features`
   - `cargo run --release -p v3core --example fixed20` (verify hash is STILL `f83d975e9f8678d9`).
   - Do NOT run heavy multi-game benchmarks (`swfixed` will be verified by Claude after collection stops).

## What to Write in `results.md`
1. Exact list of changes in `bench/src/lib.rs` and `bench/src/chooser.rs`.
2. Unit test counts and pass/fail results (`cargo test -p bench --lib --no-default-features`), including `fixed20` hash confirmation.
3. Confirmation that the production path (`Switch::chooser == None`) is untouched.
4. Any edge cases encountered (e.g., `Br::Stack` piece-cap transition to `Mode::Ren` under `CandScope::Mode`, `allow_trigger == false` fallback turns).
````

---

### W4 — `modefork.rs` Whole-Game Sampling, PC Continuation, Skip-Window & Atomic Shard Fixes (`bench/src/bin/modefork.rs`)

````markdown
# BRIEF W4: Fix Sampling Bias, PC Rollout Continuation, Normal Skip-Window, and Atomic Shards in `bench/src/bin/modefork.rs`

## Goal
Fix four critical data-quality and reliability defects in `bench/src/bin/modefork.rs` before Gate G6 (`modefork --agree`) and Phase-2 fork collection:
1. **Severe early-game sampling bias**: currently `modefork.rs` grabs the first 2 Normal turns (`t >= 5000`, gap 12 -> always `t ≈ 5s, 8s`) and first 2 Stack turns (`sp = 2, 5`) of every game, then stops sampling — yielding 0 midgame/lategame `NormalStart` samples and 0 tall/dangerous `StackStep` (`sp >= 6`) samples.
2. **PC scarcity & broken multi-piece PC rollouts**: PC candidates appear in <0.5% of turns, and when forked, `ForceCand` only forces piece 1 (`pl.first`), so 6k-node `CcSearch` immediately abandons the 2-4 piece PC on piece 2.
3. **`NormalStart` 1-move skip contamination**: `sw.skip_at.push(sb.dec)` only skips stack-start for 1 decision; on trigger turns `V3_PRED` immediately starts stacking on `sb.dec + 1`, collapsing the signal difference between `Normal` and `StartStack`.
4. **Defensive wait removal + atomic shard writes + shard resume**: strip any leaked wait candidates in `build_sample`, write shards via `.tmp` + rename, and skip existing complete shards unless `--overwrite`.

Do NOT modify `core/`, `bench/src/lib.rs`, or any production code. Only edit `bench/src/bin/modefork.rs`.

## Files to Read (relative to `ai-v3/`)
- `bench/src/bin/modefork.rs`
- `bench/src/pc.rs` (read-only reference for `crate::pc::plan_now`)
- `bench/src/lib.rs` (read-only reference for `Switch::candidates`, `ModeChooser`, `skip_at`)
- `core/src/azdata.rs` (read-only reference)

## Exact Changes in `bench/src/bin/modefork.rs`

### 1. New CLI Options (backwards-compatible defaults)
Add to `Args` and `parse_args()`:
- `--normal-skip-n <u32>` (default `6`): on the `Normal` branch of `Kind::NormalStart`, push `sb.dec .. sb.dec.saturating_add(a.normal_skip_n)` into `sw.skip_at` (when `0`, pushes nothing; when `1`, old behavior).
- `--max-pc-per-game <usize>` (default `1`): opportunistic bonus `NormalStart` samples whenever `mode == Mode::Normal && bench::pc::plan_now(&st.ps[side], t_dec).is_some()` (min spacing 6 decisions from prior PC sample), without consuming `normal_limit`. (Set to `0` if `a.kinds == Kinds::Stack` or `a.max_per_game == 0`.)
- `--normal-t-min <u32>` (default `5_000`) and `--normal-t-max <u32>` (default `150_000`): time range for stratified `NormalStart` target times (validate `t_max >= t_min`).
- `--overwrite` (bool flag, default `false`): rewrite existing shards instead of skipping them.

### 2. Whole-Game Stratified Sampling Plan (Deterministic per Game)
Add a small deterministic helper `struct GameSamplePlan` initialized from `Rng::new(seed ^ 0x5A39_0001_5A39_0001)`:
1. **`NormalStart` target times (`normal_targets: Vec<u32>`)**:
   - Generate `normal_limit` sorted target times:
     - Slot 0: uniform in `[t_min, t_min.saturating_add(30_000).min(t_max)]` (ensures even short 20-35 s games produce a `NormalStart` sample!).
     - Remaining `m = normal_limit - 1` slots (if any): split `[t_min.saturating_add(30_000).min(t_max), t_max]` into `m` equal strata and pick one uniform time per stratum.
   - At runtime, a `Mode::Normal` turn is sampled for regular `NormalStart` when `normal_count < normal_limit && t_dec >= plan.normal_targets[normal_count] && last_normal.map_or(true, |d| n_dec >= d + 12)`.
   - Keep `build_sample` check safe: if a game is shorter than later targets, that's fine (already-sampled slots still produce records).
2. **`StackStep` varied-height & high-danger sampling**:
   - Track `prev_sp: u32`, `next_sp_target: u32`, and `stack_rng: Rng`.
   - Whenever entering a fresh stack (`sp <= 1 || sp < prev_sp`), draw `next_sp_target = 2 + stack_rng.below(5)` (`2..=6`).
   - At a `Mode::Stack` decision with `stack_count < stack_limit && sp >= 2`:
     - Sample if:
       - regular target hit: `sp >= next_sp_target && last_stack_sp.map_or(true, |s| sp >= s + 3)` (on hit, advance `next_sp_target = sp + 3 + stack_rng.below(3)`), OR
       - high-danger priority hit: `sp >= 4 && (st.ps[side].board.height_max() >= 12 || st.ps[side].pending + st.ps[side].total_incoming() >= 4) && last_stack_sp.map_or(true, |s| sp >= s + 2)`.
3. **Opportunistic `Pc` sampling**:
   - Whenever `a.kinds != Kinds::Stack && pc_count < max_pc_limit && mode == Mode::Normal && last_pc_dec.map_or(true, |d| n_dec >= d + 6)`:
     - Check `bench::pc::plan_now(&st.ps[side], t_dec).is_some()` (O(1) fast rejection when `height_max > 4`).
     - If `Some`: sample this turn as `Kind::NormalStart` (guaranteed `has_pc == true`!), increment `pc_count`, update `last_pc_dec = Some(n_dec)` (and `last_normal = Some(n_dec)` so it doesn't double-sample the exact same turn!).
4. **Loop termination**:
   - Only jump straight to `match_run(..., None)` when `normal_count >= normal_limit && stack_count >= stack_limit && pc_count >= max_pc_limit` (not when `total >= a.max_per_game` if PC bonus slots remain, or cap total at `a.max_per_game + max_pc_limit`).

### 3. Multi-Piece `Pc` Continuation in `ForceCand` & `rollout_one`
1. In `ForkOpt`, add `pc_pieces: usize` (`0` for non-Pc; for `CandMode::Pc`, capture `pl.pieces` from `bench::pc::plan_now(v.me, v.now)` in `build_sample`).
2. In `ForceCand`:
   - Add `pc_follow_left: Arc<AtomicU64>` (initialized to `opt.pc_pieces.saturating_sub(1) as u64` for `opt.mode == CandMode::Pc`, else `0`), and `pc_follow_hits: Arc<AtomicU64>` on `ForceHit`.
   - `wants_candidates_at(&self, n: u32) -> bool`:
     - Return `true` if `n == self.dec` OR (`n > self.dec && n <= self.dec + 8 && self.pc_follow_left.load(Ordering::Relaxed) > 0`).
   - `force_candidate(&self, n: u32) -> Option<(Move, CandMode)>`:
     - Same as before for `n == self.dec`; returns `None` for `n > self.dec`.
   - `choose_candidate(&mut self, v: &View, _tools: &Tools, n: u32, cands: &[Cand], _rule: usize) -> Option<usize>`:
     - For `n > self.dec`: if `self.pc_follow_left.load(Ordering::Relaxed) > 0`:
       - Look for `CandMode::Pc` in `cands` (`c.1.mode == CandMode::Pc && c.1.plan.is_none()`).
       - If found (`Some(i)`): decrement `pc_follow_left` by 1, increment `hit.pc_follow_hits`, return `Some(i)`!
       - If NOT found (PC completed or interrupted by garbage or mode changed): store `0` into `pc_follow_left` and return `None` (production rules take over cleanly).
   - Ensure `box_clone` clones the `Arc` handles properly.
3. In `rollout_one`:
   - For `sb.kind == Kind::NormalStart && opt.mode == CandMode::Normal`: push every `d` in `sb.dec .. sb.dec.saturating_add(a.normal_skip_n)` into `sw.skip_at` (deduplicated).

### 4. Defensive Wait Stripping, Atomic Shard Writes, Resume & Summary Diagnostics
1. In `build_sample`: right after `let mut cands = sw.candidates(&v);`, retain ONLY non-wait candidates: `cands.retain(|c| c.1.plan.is_none());` (so zero wait candidates ever pollute `modefork` records regardless of `V3_VNET_WAIT`).
2. In `ShardSink`:
   - Add shard path helper `shard_path(out_dir, shard, seed0, first, last)` (keep the exact existing naming `shard{:04}_s{:08x}_g{:06}-{:06}.azd` so existing tests/tools stay compatible!).
   - Write atomically: write bytes to `<path>.tmp`, remove old `<path>` if it exists (Windows rename requirement), then `std::fs::rename(&tmp, &path)`.
   - In `run()`: before spawning workers, inspect all shard ranges `0..n_shards`; if `!a.overwrite && shard_path(...).exists()`, mark that shard skipped (do not run its games!) and track `shards_skipped` / `skipped_games`.
3. Add to `PosStat` and final summary stdout:
   - `sp: u32` (for StackStep), `pc_positions`, `pc_follow_hits`, `shards_skipped`, `normal_t_median_s`, `stack_sp_median`, `stack_sp_max`.

## Tests That Must Pass
Extend `#[cfg(test)] mod tests` in `bench/src/bin/modefork.rs`:
1. **`stratified_sampling_covers_midgame_and_varied_sp`**:
   - Construct `GameSamplePlan` over 50 seeds with `normal_limit = 2, t_min = 5000, t_max = 150000`; assert slot 0 is in `[5000, 35000]`, slot 1 spans `[35000, 150000]` with mean > 60s, and initial stack targets span `2..=6` (not constant 2).
2. **`normal_skip_n_populates_skip_at_window`**:
   - Verify the skip-window helper populates `dec .. dec + normal_skip_n` on `Normal` branch and does NOT push anything on `StartStack` or `Pc`.
3. **`force_cand_continues_multi_piece_pc`**:
   - Set up a 2-piece PC board (e.g., 2 rows with 4-col gap, `O, O`, matching `bench/src/pc.rs` test) and run a short `match_run` with `ForceCand` (`mode = CandMode::Pc`, `pc_pieces = 2`): assert `pc_follow_hits >= 1` and the board empties (PC actually completes!).
4. **`atomic_shard_resume_and_overwrite`**:
   - Run 2 games with `shard_games = 1` (writes 2 shards, no leftover `.tmp`), write a sentinel into shard 0, re-run without `--overwrite` -> shard 0 untouched (`shards_skipped == 1`), re-run with `--overwrite` -> shard 0 rewritten deterministically to original bytes.
5. **Existing `smoke_fork_with_random_vnet_writes_valid_azd_v2`** passes AND assert EVERY candidate row in the written `.azd` has `WaitKind::None` (zero wait leakage!).
6. Run:
   - `cargo test -p bench --bin modefork --no-default-features`
   - `cargo run --release -p v3core --example fixed20` (must remain `f83d975e9f8678d9`).

## What to Write in `results.md`
1. Summary of all 4 fixes and new CLI flags (`--normal-skip-n`, `--max-pc-per-game`, `--normal-t-min`, `--normal-t-max`, `--overwrite`).
2. Complete test output (`cargo test -p bench --bin modefork --no-default-features` and `fixed20` hash).
3. Smoke run diagnostics (`positions`, `pc_positions`, `pc_follow_hits`, `normal_t_median_s`, `stack_sp_median/max`, `forced_miss == 0`).
````

---

### W5 — Phase-2B Prep: `waitfork` Binary with Leak-Free 1-Step $V(s')$ Wake Policy (`bench/src/bin/waitfork/`)

````markdown
# BRIEF W5: Phase-2B Prep — `waitfork` Binary with 1-Step V(s') Wake Policy (`bench/src/bin/waitfork/`)

## Goal
Build a standalone, zero-conflict Rust binary `bench/src/bin/waitfork/` (`main.rs` + `wake_policy.rs`) for Phase-2B wait-vs-lock training data generation and `--agree` reproducibility measurement:
1. Implement a **hidden-bag-leak-free 1-step $V(s')$ wake policy** (`WakeVPolicy`) that uses a trained Phase-1 v3 `VNet` (`eval_state`) to choose the best immediate counter-move in the reachable set `R` whenever a waiting piece is woken — eliminating the random-wake poison labels and blind-`cands[0]` underestimation of waits.
2. Implement `waitfork` (following `modefork.rs`'s CRN `redraw_now`, leaf-bootstrapped `V(s_T)` evaluation, soft `cand_wdl`, Boltzmann `policy`, atomic v2 `.azd` shards, and `--agree` statistics) targeting high-leverage Normal positions to compare plain `Lock` vs `Wait(p, δ)`.

CRITICAL CONSTRAINTS:
- **Create ONLY new files under `bench/src/bin/waitfork/`** (`bench/src/bin/waitfork/main.rs` and `bench/src/bin/waitfork/wake_policy.rs`). Cargo automatically discovers `src/bin/<name>/main.rs` — do NOT modify ANY existing file (`bench/src/lib.rs`, `bench/Cargo.toml`, `core/`, `modefork.rs`, etc.).
- **Zero hidden-bag leak**: `WakeVPolicy` MUST NEVER read `v.me.bag` or `v.opp.bag`!
- Keep tests CPU-light (fast smoke tests with `own1`, `rollout_nodes = 500`, `horizon_ms = 2000`).

## Files to Read (relative to `ai-v3/`)
- `bench/src/bin/modefork.rs` (reference for `redraw_now`, `cap_bot_nodes`, `target_arrays`, `ShardSink`, `pearson`/`spearman`/`--agree`)
- `bench/src/waitcand.rs` (`deadlines`, `rise_at_lock`, `dies_at`, `wait_safe`, `add_turn_waits`, `wake_feat`, `reachable`, `restrict_to_r`, `add_wake_waits`, `action_of`, `stall_rules`)
- `bench/src/lib.rs` (`Switch::candidates`, `Switch::wake_candidates`, `Switch::play_wake_candidate`, `Switch::encode_tools`, `forecast_net_cached`, `make_switch`)
- `core/src/game.rs` (`Action`, `WaitPlan`, `WakeInfo`, `MatchState`, `Bag::from_seen`, `Bag::hide_future`, `apply_move_at`, `Incoming`, `match_start`, `match_run`)
- `core/src/encode.rs` (`CandInfo`, `CandMode`, `WaitKind`, `Tools`, `encode_state`, `encode_cand`, `STATE`, `CAND`)
- `core/src/vnet.rs` (`VNet`, `Scratch`, `wdl_probs`, `random_v3_bytes`)
- `core/src/renfeat.rs` (`ren_feat_player`)
- `core/src/azdata.rs` (`Record`, `FLAG_LABEL_VALID`, `FLAG_HAS_CAND_WDL`, `FLAG_OPP_SIDE`, `FLAG_CENSORED_20S`, `FLAG_CENSORED_30S`, `POLICY_MASK`, `write_file`)

## Exact Design

### 1. `bench/src/bin/waitfork/wake_policy.rs`
1. Struct:
   ```rust
   #[derive(Clone)]
   pub struct WakeVPolicy {
       pub net: Option<Arc<VNet>>,
       pub lambda: f32,
       pub max_eval: usize, // default 8
   }
   ```
2. Helper `visible_seed(v: &View) -> u64`:
   - Deterministic hash of ONLY public/visible state (`v.now`, both boards' rows, `current`, `hold`, `queue`, `seen.len()`, `pending`, `incoming`, `b2b`, `ren`, `pieces`). NEVER touches `.bag`.
3. Helper `simulate_one_step_lock(me_visible: &PlayerState, opp: &PlayerState, mv: &Move, lt: u32) -> Option<(PlayerState, PlayerState)>`:
   - Uses `me_visible` whose `.bag` has ALREADY been replaced by `Bag::from_seen(&v.me.seen, 0)` + `bag.hide_future(seed)`.
   - Fast exact death check first: if `bench::waitcand::dies_at(me_visible, mv, lt)` -> return `None`.
   - Clone `me_after = me_visible.clone()`, `opp_after = opp.clone()`.
   - Run `let (info, _) = v3core::game::apply_move_at(&mut me_after, mv, lt, mv.time_ms);`
   - If `!me_after.alive` -> return `None`.
   - Confirm `me_after.incoming` packets with `confirm_at <= lt` into `me_after.pending`.
   - Cancel `me_after.pending` then `me_after.incoming` (earliest confirm first) with `info.attack`; let `sent` be leftover attack.
   - If `sent > 0`, push `Incoming { lines: sent, confirm_at: lt.saturating_add(v3core::rules::rules().garbage_grace_ms) }` onto `opp_after.incoming`.
   - If `info.lines > 0`:
     - `let ell = v3core::rules::rules().line_clear_ms;`
     - `me_after.clear_end = Some(lt.saturating_add(ell));`
     - `me_after.ready_at = lt.saturating_add(ell);`
   - Else (`info.lines == 0`):
     - `me_after.clear_end = None;`
     - `me_after.ready_at = lt;`
     - If `me_after.pending > 0`:
       - Choose deterministic garbage hole: top garbage row hole from `me_after.gmask` if any, else col 0 (matching `bench/src/cands.rs::replay_line_waited`).
       - `let n = me_after.pending.min(40) as usize;`
       - Update `me_after.gmask` and call `me_after.board.rise(&vec![hole; n])`; set `me_after.pending = 0`.
       - If `!alive` or `v3core::movegen::spawn(&me_after.board, me_after.current).is_none()` -> return `None`.
   - Return `Some((me_after, opp_after))`.
4. `pub fn choose_wake_action(&self, sw: &mut Switch, v: &View, w: &WakeInfo, scratch: &mut Scratch) -> (Action, usize)`:
   - `let cands = sw.wake_candidates(v, w);`
   - If `cands.is_empty()` -> return `(Action::Wait(w.plan.clone()), 0)`.
   - If `self.net.is_none()` -> return `(sw.play_wake_candidate(v, &cands[0]), 0)`.
   - Collect plain locking candidate indices (`cands[i].1.plan.is_none()`), deduplicated by `(v3core::movegen::place_key(&c.0.pl), c.0.hold)`, always prioritizing index `0` (first plain move) and `w.plan.mv` if present, up to `self.max_eval`.
   - If `plain_idxs.len() <= 1`: play `cands[plain_idxs.first().copied().unwrap_or(0)]` directly.
   - Precompute ONCE per wake:
     - `let opp_ren = v3core::renfeat::ren_feat_player(v.opp);`
     - `let mut me_vis = v.me.clone();`
     - `let mut bag = v3core::game::Bag::from_seen(&v.me.seen, 0); bag.hide_future(visible_seed(v)); me_vis.bag = bag;`
   - Score every `i` in `plain_idxs`:
     - `let lt = v.now.saturating_add(cands[i].1.time_ms.max(1));`
     - Call `simulate_one_step_lock(&me_vis, v.opp, &cands[i].0, lt)`.
     - If `None` -> mark `dying = true`, `score = f32::NEG_INFINITY`.
     - If `Some((me_after, opp_after))`:
       - Build `v_after = View { me: &me_after, opp: &opp_after, now: lt }`.
       - `fc_net = bench::switch::forecast_net_cached(&v_after, 2500)` (reuses `OppFc` cache with ZERO extra search because `OppFc::key` ignores `opp.incoming` and recomputes net cancels in O(1)!).
       - Compute `fc_lines`, `fc_early` exactly as in `Switch::encode_tools_with_pc`.
       - Compute `me_ren = v3core::renfeat::ren_feat_player(&me_after)` (only 1 side!).
       - Compute `pc = bench::pc::plan_now(&me_after, lt)`.
       - Build `Tools` with `ren_filled: true`, `ren_vis: [me_ren.vis_len as f32, opp_ren.vis_len as f32]`, `ren_exp: [me_ren.exp_len, opp_ren.exp_len]`, `opp_burst: opp_ren.exp_attack`, `pc_ok`, `pc_pieces`, and post-move `mode`/`stacked`/`well1` matching `cands[i].1.mode` (Normal/Pc/Abort -> 0; StartStack -> 1, stacked 1; Stack -> 1, stacked `sp+1`; Fire/Ren -> 2).
       - `encode_state(&me_after, &opp_after, lt, &tools, &mut st_buf)` -> `so = net.eval_state(&st_buf, scratch)` -> `p = wdl_probs(&so.v_wdl)` -> `score = p[0] - self.lambda * p[2]`.
   - Select the best surviving candidate (strict `>` keeps deterministic earlier tie-break; if all die, pick `plain_idxs[0]`).
   - Return `(sw.play_wake_candidate(v, &cands[best]), best)`.

### 2. `bench/src/bin/waitfork/main.rs`
1. CLI:
   `waitfork <games> <threads> <seed0> <out_dir> [options]`
   Options:
   - `--me <spec>` (default env `ME` or `own30#theta=runs/tune5/theta_snap_0850.json;ren=20`)
   - `--opp <spec>` (default `mix`: same 40/20/25/15 mix as `modefork`)
   - `--vnet <path.az>` (optional; used for BOTH `WakeVPolicy` AND horizon leaf evaluation `V(s_T)`!)
   - `--k <u32>` (default `4`), `--horizon-ms <u32>` (default `12000`), `--rollout-nodes <usize>` (default `6000`)
   - `--max-per-game <usize>` (default `3`), `--max-waits <usize>` (default `3`), `--max-wake-eval <usize>` (default `8`)
   - `--lambda <f32>` (default `3.0`), `--tau <f32>` (default `0.15`)
   - `--agree` (flag), `--shard-games <usize>` (default `50`), `--allow-bare-env` (flag), `--overwrite` (flag), `--any-normal` (flag: disable high-leverage filter, useful for smoke tests)
2. **Production env guard**: same 5-var check as `modefork` unless `--allow-bare-env`.
3. **High-leverage Normal sampling** (whole-game stratified target times in `[5_000, 150_000]`, min spacing 12 decisions):
   - Sample when `mode == Mode::Normal && t_dec >= target && spacing_ok` AND (`a.any_normal` OR `me.total_incoming() > 0 || opp.clear_end.is_some() || opp.board.height_max() >= 10 || fc_lines >= 2.0`).
   - Build candidate list WITH waits enabled (`V3_VNET_WAIT=1`, `let cands = sw.candidates(&v);`).
   - Select forked options:
     - `opt 0`: first plain `Normal` candidate (`mode == CandMode::Normal && plan.is_none()`).
     - Wait options (`plan.is_some()`): pick up to `a.max_waits` distinct waits (deduplicated by `(mv.pl, mv.hold, plan.t_b, plan.lt)`), prioritizing waits on `opt 0`'s placement first, preferring diverse `WaitKind` order `[BeforeConfirm, BeforeOppClear, Max, BeforeCap]`.
     - If zero wait candidates exist for this position, skip without consuming a sample slot!
4. **Rollout bot (`WaitForkBot`)**:
   - Wraps `(Switch, WakeVPolicy, Scratch, forced_dec, forced_cand, wakes_counter)`.
   - On `choose_action(v)`: if `sw.n == forced_dec` and not yet fired, mark fired and return `Some(sw.play_wake_candidate(v, &forced_cand))` (works uniformly for BOTH `Action::Lock` and `Action::Wait`, incrementing `sw.n` exactly once!). Otherwise delegate to `sw.choose_action(v)`.
   - On `on_wake(v, w)`: increment `wakes_counter` and call `self.wake_policy.choose_wake_action(&mut self.sw, v, w, &mut self.scratch).0`.
   - Run `redraw_now(&mut st, chance)` BEFORE the forced action so Lock and all Wait branches share identical hidden future bags & garbage holes!
   - Leaf-evaluate survivors at `t + horizon_ms` with `VNet::eval_state` (fallback `(0, 1, 0)` without `--vnet`).
5. **Targets, Shards, and `--agree`**:
   - Compute soft `cand_wdl` and Boltzmann `policy` over the forked candidates ONLY (`-1.0` for all non-forked candidates).
   - Attach main-game timeline labels (`labels_from_timeline_at`), set `FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL` (+ `FLAG_OPP_SIDE` when `side == 1`, plus censor flags).
   - Write atomic `.azd` v2 shards (`.tmp` + rename, skip existing unless `--overwrite`).
   - Print summary including `positions`, `records`, `total_wakes`, `wait_better_pct`, `leaf_eval_pct`, `core_s_per_pos`.
   - Under `--agree`: compute Pearson `r` and Spearman `rho` over `(S(wait) - S(lock))` advantage deltas across pass 0 vs pass 1, plus `top1_agree_pct` and `top1_margin05_agree_pct`.

## Tests That Must Pass
Add unit tests in `bench/src/bin/waitfork/` (`cargo test -p bench --bin waitfork --no-default-features`):
1. **`wake_policy_zero_hidden_bag_leak`**:
   - Build a midgame `View` and a valid `WakeInfo` (via `stall_routes` + `make_waits`, same setup as `chooser.rs::wake_action_passes_real_wake_feat`).
   - Run `WakeVPolicy::choose_wake_action` with `random_v3_bytes(7)` on `(me, opp)`, then redraw `me.bag` and `opp.bag` with completely different seeds and run again: assert the chosen `(Action, usize)` is **bit-identical**!
2. **`wake_policy_avoids_dying_move`**:
   - Construct a high board with incoming/pending garbage where at least one move in `R` dies (`dies_at == true`) and at least one move in `R` survives; assert `WakeVPolicy` picks a surviving move!
3. **`smoke_waitfork_writes_valid_azd_v2_and_wakes`**:
   - Run 2 games with `own1`, `random_v3_bytes(1)`, `k = 2`, `horizon_ms = 2000`, `rollout_nodes = 500`, `max_per_game = 2`, `agree = true`, `allow_bare_env = true`, `any_normal = true`:
     - Assert `positions > 0`, `records == positions`, `leaf_rate > 0.0`, `total_wakes > 0` (at least one wait was actually woken and handled by `WakeVPolicy`!).
     - Assert `.azd` v2 header/flags (`FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL`), masked policy/cand_wdl sums, and byte-identical shards on deterministic re-run.
4. Confirm `cargo run --release -p v3core --example fixed20` hash is STILL `f83d975e9f8678d9`.

## What to Write in `results.md`
1. Design summary of `wake_policy.rs` and `main.rs` (including how hidden-bag leak is prevented and how `OppFc` cache is reused).
2. Test results (`cargo test -p bench --bin waitfork --no-default-features` and `fixed20` hash).
3. Smoke run metrics (`positions`, `total_wakes`, `wait_better_pct`, `leaf_eval_pct`, `core_s_per_pos`).
````

---

## C1 — CLAUDE 実行計画（08:05–10:15：空き GPU 事前アーキテクチャ探索＋統合＋12:00 までの接続）

**担当：CLAUDE**（重 CPU は一切使わず、`actor` 20 スレッド稼働の裏で GPU と軽 CPU 検証のみ実行）。

### タイムライン（08:05–12:00）
1. **08:05–08:15**：
   - DeepSeek へ **W1・W2・W3・W4** の 4 本を同時投入（Python 2 本 + Rust 2 本のみ。W5 は W3/W4 の片方が終わった ~08:50 に投入し、`actor` へのコンパイル干渉を抑える）。
   - **GPU 実験 0（BEFORE 計測＋初回の固定 `died20` 観測、`data/az_p1_main/shard_0000.azd` のみ、~3 分）**：
     ```bash
     py -3.11 train/az_train.py --data data/az_p1_main/shard_0000.azd \
       --out models/az/exp0_before.az --variant conv2d --hs 128 --dropout 0.2 \
       --epochs 8 --batch 512 --lr 5e-4 --weight-decay 1e-2 \
       --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 \
       --val-mod 10 --seed 0 --device cuda \
       2>&1 | tee logs/exp0_before.log
     ```
     ここで `s/epoch`（`actor` 稼働下の現行ローダ速度）と固定 `died20` での初回 `val_died20_auc` / `val_v_ce` を記録。
2. **08:45–09:15**：
   - **W1・W2 を最優先統合**し、`py -3.11 train/test_az_pipeline.py`・`py -3.11 train/test_az_eval.py` を通す。
   - **W3・W4 を統合**し、`cargo test -p bench --lib --no-default-features`・`cargo test -p bench --bin modefork --no-default-features`・`cargo run --release -p v3core --example fixed20`（ハッシュ `f83d975e9f8678d9`）を確認し、**W5 を投入**。
   - **AFTER スループット確認**：完了済みシャード（この時点で 3 シャード ≒ 600 試合・~730 MB）に対し W1 の `--cache-states-mb 1500 --prefetch 1` で `s/epoch`（5〜10 倍高速化）を確認。
3. **09:15–10:15（空き GPU アーキテクチャ＆正則化探索：完了済み 3〜5 シャード = 600〜1,000 試合）**：
   - 現行 `AzNet` v3 形式（[vnet.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/vnet.rs#L265-L283)）はバイナリ変更なしで任意 `channels`/`strides`/`pool`/`hs` に対応している。W1 高速化後は 1 本 ~20–40 秒で回るため、**同一の固定シャード集合**（開始時点で完了済みの `shard_0000..shard_000K.azd` を明示列挙して途中で増えないようにする）で以下を比較：
     - **A1（現行 conv2d）**：`--variant conv2d --channels 16,24,16 --strides 2,1,1 --pool 4,5 --hs 128`
     - **A2（1 層目フル解像度：10→5 列エイリアシング解消）**：`--variant conv2d --channels 16,24,16 --strides 1,2,1 --pool 4,5 --hs 128`
     - **A3（フル解像度＋高圧縮プール：`state` 線形層 113k→72k 削減）**：`--variant conv2d --channels 16,24,16 --strides 1,2,1 --pool 2,5 --hs 128`
     - **A4（厚い 2D トランク＋コンパクト head）**：`--variant conv2d --channels 24,32,24 --strides 1,2,1 --pool 2,5 --hs 96`
     - **A5（小容量ベース）**：`--variant conv2d --channels 12,16,12 --strides 2,1,1 --pool 4,5 --hs 64`
     - **A6（conv1d 対照）**：`--variant conv1d --c1 24 --c2 24 --hs 128`
   - 共通条件：`--dropout 0.2 --epochs 10 --batch 512 --lr 5e-4 --weight-decay 1e-2 --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 --val-mod 10 --seed 0 --device cuda --cache-states-mb 1500 --prefetch 1`。
   - **上位 2 アーキテクチャ**で軽量正則化比較：`--dropout 0.1` vs `0.2` vs `0.3`、`--weight-decay 1e-3` vs `1e-2`、`--aux-weight 0.5` vs `1.0`。
   - 各上位候補に **`py -3.11 train/az_eval.py --state-only`**（修正済み標準 Brier・G5 判定・`tte_est` 別 AUC・敗戦内 `died20` AUC）と **`target/release/azcheck speed <net.az> 32`**（目標 `eval_state <= 0.5 ms`, `eval 32 cands <= 3 ms`）を実行。
   - ~09:50–10:15 に **W5 (`waitfork`) を統合**・単体テスト＋リリースビルド（`modefork` / `waitfork` / `azcheck`）。
4. **10:15–10:45（Step C：確定済み上位 2〜3 構成を 7〜8 シャードで確認）** → **10:50 `actor` ハード停止** →
5. **10:50–11:05（Step D）**：
   - `actor` 停止直後に `swfixed`（本番ハッシュ不変の最終確認、20T で ~15 秒）を実行。
   - 全 ~9 シャード（~1,800 試合）で最良構成・最良ハイパラの最終ネット `models/az/v1_best.az` を学習（W1 高速化により ~1–2 分）→ W2 `az_eval.py --state-only` で **Gate G5 判定** → `azcheck check` & `azcheck speed`。
6. **11:05–11:50（Step E：Gate G6、重 CPU 20T 単独）**：
   - W4 修正済みの `modefork --agree`（全試合サンプリング・機会的 PC＋多手 PC 継続・`--normal-skip-n 6`・待ち除去済み）を 40 試合で実行（残り時間で `k=8` または `--vnet` なし対照、余裕があれば `waitfork --agree` 10 試合パイロットも可）。
7. **11:50–12:00**：Check 3 集計報告（G5 全表・アーキテクチャ比較表・G6 再現性表・Phase-2A/2B 準備完了確認）。

### Claude へのチェックポイント条件
- W1〜W5 の統合はいずれも本番 `Switch`（`V3_VNET` 未設定時）を無変更に保つこと（`fixed20` は都度確認、`swfixed` は 10:50 の `actor` 停止直後に 1 回確認）。
- 09:15–10:15 の GPU 探索で、`strides=1,2,1` や `pool=2,5` が明確に勝った場合、10:15 の Step C と 10:50 の Step D にはその最良構成をそのまま採用してよい（10:15 前に簡易メモを `reviews/neon-2026-12-18-night/log.md` へ残すこと）。
