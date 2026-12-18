## Check 2d 決定（09:25–12:00：アーキテクチャ選定・空きリソース活用・Gate G6）

### まずデータ診断（Check 2d の数字が示している本当の姿）

C1（600 試合 / val 60 試合）と `s3_A2` の `az_eval` セクション 5–6 を分解すると、**見かけの「差が小さい（`<= 0.01`）」「heuristic と `-0.021` 差」「20s 超 `AUC_L ~ 0.60`」の本当の原因**がはっきり見えます。

1. **val 60 試合の 75% が「構造的に盤面予測の天井が低い行」に占められている**
   - `by_clock_t` 合計 `7,259` 件のうち、決着試合（`by_tte_decided` 合計）は `4,918` 件 → **引き分け試合だけで `2,341` 件（32.2%!!）**を占めています（試合比 ~8% なのに 600 秒完走のためレコード比で 4 倍に膨張。val 60 試合中のわずか 5〜6 試合が評価指標の 1/3 を支配し、train の ~20% とのズレだけで `val_v_ce` が ±0.03 以上ブレます）。
   - 決着試合の中でも `80s+` が **`3,079` 件（42.4%）**。80 秒先は ~200 手（~30 袋）後であり、SelfPlay 40% では現在の盤面と 2 分後の勝敗はほぼ無相関（ベイズ上限が低い）です。
   - 対照的に、実際に勝負が決まり `modefork` 葉評価が最も効く **`0–20s` は `840` 件（全体の 11.6%）**しかありません。
2. **`0–20s` の戦術・致死読みではネットがヒューリスティックを圧勝している**
   - `0–10s`: `WDL_CE = 0.4368`（定数比 **`-0.4204`**）、`AUC_L = 0.9460` / `AUC_W = 0.9404`
   - `10–20s`: `WDL_CE = 0.5233`（定数比 **`-0.2710`**）、`AUC_L = 0.9161` / `AUC_W = 0.9047`、**`died20 AUC = 0.9144` vs ヒューリスティック `0.7564`（`+0.1580`!!）**
   - 敗戦試合内 `died20 AUC`：`0.8292` vs ヒューリスティック `0.7573`（`+0.0719`）。相手識別ショートカットではなく、盤面形状から本物の致死危険を読めています。
3. **一方、`20–80s` は「ランキング信号はあるのに過信で CE を損している」**
   - `20–40s` は `AUC_L = 0.6295 / AUC_W = 0.6068` と有意な順位付けがあるのに `WDL_CE = 0.8710 > cCE 0.8624`、`40–80s` も `0.9102 > 0.8706` と定数事前分布に負けています。
   - 原因は ① 540 試合（相関の強い長試合）の暗記によるロジット過信（全 14 本中 13 本が ep 7 で過学習開始）、② [az_model.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_model.py#L99-L101) の `self.state` が **1 層 MLP（`880 -> 128` に全パラメータの 72% 集中、BN なし、AvgPool2d のみ、`me`/`opp` 非共有）**という構造ボトルネックの可能性、の 2 点です。
4. **副次的発見（重要）**：
   - **`--val-mod 10`（偶数）は `modefork`/`waitfork`（`side = g % 2`）で `side == 0` しか val に入れない**ため、今後の分割は必ず**奇数**（5-fold CV は `--val-mod 5`、Step D 最終は `--val-mod 9`）を使います。
   - **やってはいけない施策**：`1 / game_len` 等の試合長逆重み付けは未来の試合長（引き分け＝長、早期敗戦＝短）に依存するため、ベイズ則により `P_V(draw)` の校正を約 4 倍歪めます（**不採用**）。また `ENCODE_VERSION=6` への特徴追加（相手履歴など）は稼働中の `actor` シャードと非互換になる上、相手識別成分は候補差 $Q(s,a_1)-Q(s,a_2)$ で相殺されるため**今夜は不採用**です。

---

## (1) Step D の最終アーキテクチャ＋ハイパラの決め方（5-fold CV＋V3 vs V4 実験ゲート）

**60 試合の単一 val では選ばず、今すぐ（09:25–09:55）完了済みの `shard_0000..0003`（800 試合）で 5-fold CV（out-of-fold 800 試合 = 13.3 倍の検証サイズ）を回して確定します。**

W1 の高速化（`state_only` + RAM キャッシュ）により 800 試合の 1 fold は ~15–20 秒、5-fold CV でも 1 構成 **~1.5–2 分**で完了します。空き GPU を使って **v3 内の改善（4 層 Conv2d・折り畳み可能 BatchNorm・Weight EMA）** と **v4 候補（2 層残差 State MLP・Siamese 盤面エンコーダ `[e_me, e_opp, e_me - e_opp]` + CoordConv-y + Max+Avg Pool）** を同一 5 fold で直接対決させます。

### 比較対象（`train/arch_probe.py`、800 試合 5-fold CV、`game_id % 5 == f`）
共通：`--epochs 10 --batch 512 --lr 5e-4 --weight-decay 1e-2 --dropout 0.2 --aux-weight 0.5`（各 fold 終了時に全 out-of-fold 予測を集計し、`wdl_ce` / `wdl_brier` / `loss_auc` / `died20_auc` / `within_loss_died20_auc` / **`0–20s` WDL_CE & AUC** / **`20–40s` WDL_CE & AUC** / `a30_r` / `r60_r` + 同一 5-fold ヒューリスティック差分を出力）。

1. **`V3_A2`**：`conv2d (16,24,16) s=(1,2,1) pool=(4,5) hs=128`（156k params）
2. **`V3_A3`**：`conv2d (16,24,16) s=(1,2,1) pool=(2,5) hs=128`（105k params）
3. **`V3_A7_deep4`**（**v3 互換**）：`conv2d (16,24,24,16) s=(1,2,1,1) pool=(2,5) hs=128`（~110k params。4 層化で受容野が 10 列全幅に到達）
4. **`V3_A3_BN_EMA`**（**v3 互換**：BN は `export()` で Conv/Linear へ完全代数折り畳み、Rust 変更ゼロ・推論コストゼロ！）：`V3_A3` + `BN` + `EMA(0.995)`
5. **`V3_A6_conv1d`**（**v3 互換**）：`conv1d c1=24 c2=24 hs=128`（127k params）
6. **`DIAG_scalar_mlp2`**（診断専用）：`colsum + side_scalars + tools + global` のみ（24×10 盤面なし）の 2 層 MLP（`300 -> 128 -> 128`）。盤面 Conv が実際にどれだけ上乗せしているかを確定する対照。
7. **`V4_mlp2_plain`**（v4 候補 A）：`V3_A3` trunk + BN + EMA + **2 層残差 State MLP**（`in_s -> 128 -> 128` + skip）。1 層 `state` ボトルネック単独の効果を分離。
8. **`V4_siamese`**（v4 候補 B）：
   - Trunk 入力 5ch：`[plane, colsum(3), row_y/23]`（CoordConv-y、`.azd` 変更なし）
   - 4 層 Conv2d `(16,24,24,16) s=(1,2,1,1)` + BN + ReLU → **AvgPool + MaxPool `(2,5)` 結合**（尖った高さ・穴を潰さない）
   - **Siamese Side Encoder**（`me` と `opp` で重み完全共有！）：`[trunk(side), side_scalars(88)] -> Linear(-> 96) + BN + ReLU` → `e_me, e_opp`
   - **相互作用 State 層**：`[e_me, e_opp, e_me - e_opp, tools(62), global(2)]`（352 次元）→ `Linear(352 -> 128) + BN + ReLU` → `v_wdl, v_aux`
   - 総パラメータ ~105k（`A2` より軽量かつ Rust 推論も同等以上）。

### 09:55 V3 vs V4 判定ゲート（客観基準）
- **V4 採用条件（Check 2e 発動）**：`V4_mlp2_plain` または `V4_siamese` が **最良 V3 構成** に対し **5 fold 中 4 fold 以上で勝ち**、かつ 5-fold 平均で以下のいずれかを満たす場合のみ V4 実装（W8）へ進む：
  - 全体 `wdl_ce <= best_v3 - 0.008`、**または**
  - `0–20s wdl_ce <= best_v3 - 0.015`、**または**
  - `within-loss died20 AUC >= best_v3 + 0.010`。
  - この条件を満たしたら **09:55–10:00 に短い Check 2e で Neon へ報告**してください（勝った V4 構成専用の Rust/Python W8 BRIEF を即返し、10:40 までに統合します）。
- **V3 継続条件（既定パス）**：上記未満なら **現行 `FILE_VERSION=3` を確定**（凍結済み `modefork`/`waitfork` バイナリ無変更！）。10:10–10:45 に W6a/W6b 統合後の実パイプラインで完了済みシャード（`shard_0000..0004` = 1,000 試合、5-fold CV）を使い、上位 2 つの V3 構成 × ハイパラ（`--bn`, `--ema-decay 0.995`, `--dropout 0.1/0.2`, `--d20-weight 1.0/3.0`, `--epochs 10/12`）を最終選定して Step D に進みます。
- **Step D 最終分割と暫定ベースライン**：
  - 分割は **`--val-mod 9 --val-fold 0`**（奇数で `side` 偏りなし、1,600 試合なら train ~1,422 / val ~178 試合 ≒ 2.1 万件で C1 の 3 倍安定。同一モデル `models/az/v1_best.az` をそのまま G5・G6 両方に使用）。
  - 暫定既定（5-fold CV で上回る構成があればそちらを採用）：最良 V3 構成（`A3` or `A7_deep4`）+ `--bn`（5-fold で勝てば）+ `--ema-decay 0.995`（5-fold で勝てば）+ `--dropout 0.1` + `--weight-decay 1e-2` + `--lr 5e-4` + `--batch 512` + `--epochs 10`。

---

## (2) 09:25–10:50 の作業配分（すべて Python/bash のみ・Rust コンパイル負荷ゼロ・完全非重複）

### 採否と担当一覧

| ID | 内容 | 担当 | 変更ファイル（完全非重複） | 目的 |
|---|---|---|---|---|
| **W6a** | `az_model.py` / `az_train.py` 強化：`--val-fold`、**v3 折り畳み可能 `--bn`**、`--ema-decay`（早期 warmup 付）、`--d20-weight / --a30-weight / --r60-weight`＋サブ損失ログ | **DeepSeek** | `train/az_model.py`, `train/az_train.py`, `train/test_az_pipeline.py` | 5-fold CV 正式対応＋v3 互換のまま表現力・校正・安定性を底上げ |
| **W6b** | `az_eval.py` 強化：`--val-fold`、6A に **TTE 帯別ヒューリスティック WDL_CE/AUC**、読取専用 **温度校正診断（`temp_diag`）**、Phase-2 **fork 種別内訳（`normal_start/stack_step/pc/wait_fork`）**、`--summary-json` 多 fold 集計 | **DeepSeek** | `train/az_eval.py`, `train/test_az_eval.py` | 20–80s 過信の定量診断＋5-fold 比較＋Phase-2 評価完備 |
| **W7** | Phase-2A 実戦準備：`runs/az/gate.sh` に `V3_VNET_SCOPE/WAIT/POL_W/MAX_DLOSS` ログ出力、`runs/az/train_phase2a.sh`（2 段階学習スクリプト）、`train/test_phase2_e2e.py`（Phase-2A 全接続 CPU スモーク試験） | **DeepSeek** | `runs/az/gate.sh`, `runs/az/train_phase2a.sh`, `train/test_phase2_e2e.py` | Phase-2A の全継ぎ目（modefork→学習→az_eval→azcheck→gate）を事前検証 |
| **C2-probe** | `train/arch_probe.py`（独立スクリプト）で `shard_0000..0003`（800 試合）の **5-fold CV（8 構成：V3 各種＋BN/EMA＋scalar 診断＋V4 2 案）** ＋ `azcheck speed`（`s3_A1..A6`） | **CLAUDE** | `train/arch_probe.py`（新規・独立） | 09:25–09:55 の空き GPU で「最良アーキテクチャ」を科学的に確定 |
| **C2-confirm** | W6a/W6b/W7 統合後（10:10–10:45）、V3 継続時は `shard_0000..0004`（1,000 試合）で上位 2 構成×ハイパラを W6a/W6b 正式 5-fold CV で最終確認（V4 勝利時は 09:55 Check 2e → W8） | **CLAUDE** | ログ・統合のみ | Step D 投入構成の最終ロック |

> **本番保護**：W6a・W6b・W7・`arch_probe.py` は Rust コード（`core/`, `bench/`）を一切触らないため、`actor` へのコンパイル干渉ゼロ、本番ボット不変（`fixed20` 不変、`swfixed` は 10:50 の `actor` 停止直後に確認）。

---

### DeepSeek BRIEFs（完全自給・英語・各 20–40 分・Python/bash のみ・ファイル完全分離）

#### BRIEF W6a — K-Fold `--val-fold`, v3-Foldable `--bn`, Weight `--ema-decay`, and Per-Aux Loss Weights

````markdown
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
````

---

#### BRIEF W6b — `az_eval.py`: `--val-fold`, Per-TTE Heuristic Comparison, Temperature Calibration Diagnostic, Fork Kind Breakdown, and `--summary-json`

````markdown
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
````

---

#### BRIEF W7 — Phase-2A Readiness: `gate.sh` Chooser-Flag Logging, `train_phase2a.sh`, and End-to-End Python Integration Test

````markdown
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
````

---

### Claude 実行コマンド一覧（09:25–12:00）

#### 1) 09:25–09:55：空き GPU 5-fold アーキテクチャ探索＋既存モデル速度計測（`actor` 稼働裏）
1. まず W6a・W6b・W7 を DeepSeek に同時投入（すべて Python/bash のみ）。
2. 既学習 `s3_A1..A6` の推論速度を計測（所要 ~2 秒、重 CPU 不使用）：
   ```bash
   for f in models/az/s3_A*.az; do echo "=== $f ==="; target/release/azcheck speed "$f" 32; done 2>&1 | tee logs/c1_speed.log
   ```
3. 独立スクリプト `train/arch_probe.py` を作成して実行（`shard_0000..0003.azd` = 800 試合固定、`state_only` + RAM キャッシュ、5-fold CV `game_id % 5 == fold`、各 10 epoch、`--batch 512 --lr 5e-4 --weight-decay 1e-2 --dropout 0.2 --aux-weight 0.5 --seed 0`）：
   - 比較する 8 構成：`V3_A2`, `V3_A3`, `V3_A7_deep4 (16,24,24,16 s=1,2,1,1 p=2,5)`, `V3_A3_BN_EMA (BN + EMA 0.995)`, `V3_A6_conv1d`, `DIAG_scalar_mlp2`, `V4_mlp2_plain`, `V4_siamese`。
   - 出力表（5 fold 平均 ± SE、および対 `V3_A3` の fold 勝敗数 `x/5`）：
     `wdl_ce`, `wdl_brier`, `loss_auc`, `died20_auc`, `within_loss_died20_auc`, `tte_0_20s_ce`, `tte_0_20s_auc_l`, `tte_20_40s_ce`, `tte_20_40s_auc_l`, `a30_r`, `r60_r`, `params`, および同一 5-fold ヒューリスティック値。
   - **09:55 判定**：`V4_mlp2_plain` または `V4_siamese` が上記 V4 採用条件（`>= 4/5 folds` 勝利かつ `wdl_ce <= best_v3 - 0.008` または `0–20s ce <= best_v3 - 0.015` または `within_loss_died20_auc >= best_v3 + 0.010`）を満たしたら **Check 2e として Neon へ即報告**。満たさなければ **V3 確定**として下記 2) へ進む。

#### 2) 09:55–10:45：W6a・W6b・W7 統合＋V3 ハイパラ最終確認（5-fold CV on 1,000 試合）
```bash
# W6a / W6b / W7 統合後の単体テスト
py -3.11 train/test_az_pipeline.py
py -3.11 train/test_az_eval.py
py -3.11 train/test_phase2_e2e.py
cargo run --release -p v3core --example fixed20  # f83d975e9f8678d9 不変確認

# V3 継続時：完了済みシャード（例: shard_0000..0004 = 1,000 試合）を明示列挙し、
# arch_probe の上位 2 構成 × {bn/ema, dropout 0.1/0.2, d20-weight 1.0/3.0} を 5-fold CV で最終確定
SHARDS="data/az_p1_main/shard_0000.azd data/az_p1_main/shard_0001.azd data/az_p1_main/shard_0002.azd data/az_p1_main/shard_0003.azd data/az_p1_main/shard_0004.azd"
for f in 0 1 2 3 4; do
  py -3.11 train/az_train.py --data $SHARDS \
    --out models/az/cv_cand_f${f}.az --save-ckpt models/az/cv_cand_f${f}.pt \
    <CAND_FLAGS> --epochs 10 --batch 512 --lr 5e-4 --weight-decay 1e-2 \
    --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 \
    --val-mod 5 --val-fold $f --seed 0 --device cuda --cache-states-mb 1500 --prefetch 1
  py -3.11 train/az_eval.py --model models/az/cv_cand_f${f}.az --data $SHARDS \
    --val-mod 5 --val-fold $f --state-only --device cuda --out logs/cv_cand_f${f}.json
done
py -3.11 train/az_eval.py --summary-json logs/cv_cand_f0.json logs/cv_cand_f1.json logs/cv_cand_f2.json logs/cv_cand_f3.json logs/cv_cand_f4.json
```
*(さらに、`s3_A2` で `az_eval` W6b を 1 回だけ再実行し、`20–80s` の `optimal_T` と `hCE` をログへ記録しておくと比較基準が明確になります。)*

#### 3) 10:50–11:05：Step D（`actor` ハード停止 → `swfixed` → 全 ~8 シャード最終学習＋Gate G5＋`azcheck`）
```bash
# 1) actor 完全停止確認後、本番 Switch 不変の最終検証（20T、~15 秒）
source runs/long1/env.sh
target/release/swfixed 20 2>&1 | tee logs/swfixed_post_w3.log

# 2) 最終データセット集計
py -3.11 train/az_data.py data/az_p1_main 2>&1 | tee logs/dataset_p1_final.log

# 3) 最終 Phase-1 ネット学習（<BEST_FLAGS> は 5-fold CV 最良構成・BN/EMA/dropout/d20-weight）
#    --val-mod 9 --val-fold 0（奇数：89% 学習 / ~178 試合検証）
py -3.11 train/az_train.py --data data/az_p1_main \
  --out models/az/v1_best.az --save-ckpt models/az/v1_best.pt \
  <BEST_FLAGS> --epochs 12 --batch 512 --lr 5e-4 --weight-decay 1e-2 \
  --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 \
  --val-mod 9 --val-fold 0 --seed 0 --device cuda --cache-states-mb 1500 --prefetch 1 \
  2>&1 | tee logs/train_v1_best.log

# 4) Rust/PyTorch 数値一致（<= 1e-5、BN 折り畳み込みで検証！）と推論速度
target/release/azcheck check models/az/v1_best.az models/az/v1_best.io
target/release/azcheck speed models/az/v1_best.az 32

# 5) Gate G5 正式判定（同一 --val-mod 9 --val-fold 0）
py -3.11 train/az_eval.py --model models/az/v1_best.az --data data/az_p1_main \
  --val-mod 9 --val-fold 0 --state-only --fail-on-g5 --device cuda \
  --out logs/eval_v1_best_g5.json \
  2>&1 | tee logs/eval_v1_best_g5.log
```

#### 4) 11:05–11:50：Step E（Gate G6：`modefork --agree` W4 新フラグ完備＋対照実験＋任意 `waitfork` パイロット）

[bench/src/bin/modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L151-L194) の W4 フラグをすべて明示した正確なコマンドです（V3 継続時は凍結バイナリ `run/modefork-8b5606ee4880.exe` をそのまま使用；W8 で v4 を統合した場合のみ再ビルドした `target/release/modefork` を使用）。

```bash
# === G6 本番 1 本目（k=4、40 試合、20 スレッド単独、W4 全新フラグ明示）===
source runs/long1/env.sh
unset V3_VNET V3_VNET_SCOPE
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
MODEFORK_BIN="run/modefork-8b5606ee4880.exe"

"$MODEFORK_BIN" 40 20 900000 data/modefork_agree_k4 \
  --me "$ME" --opp mix --vnet models/az/v1_best.az \
  --k 4 --horizon-ms 15000 --rollout-nodes 6000 --max-per-game 4 \
  --kinds both --lambda 3.0 --tau 0.15 \
  --normal-skip-n 6 --max-pc-per-game 1 \
  --normal-t-min 5000 --normal-t-max 150000 \
  --shard-games 40 --agree --overwrite \
  2>&1 | tee logs/modefork_agree_k4.log
```

*1 本目の `AGREE` 結果（`normal_start`・`stack_step` の `pearson_r`）に応じた 2 本目（同条件・同シード `900000`）：*

```bash
# ケース A: normal_start または stack_step の pearson_r < 0.70 -> k=8 で再計測
"$MODEFORK_BIN" 40 20 900000 data/modefork_agree_k8 \
  --me "$ME" --opp mix --vnet models/az/v1_best.az \
  --k 8 --horizon-ms 15000 --rollout-nodes 6000 --max-per-game 4 \
  --kinds both --lambda 3.0 --tau 0.15 \
  --normal-skip-n 6 --max-pc-per-game 1 \
  --normal-t-min 5000 --normal-t-max 150000 \
  --shard-games 40 --agree --overwrite \
  2>&1 | tee logs/modefork_agree_k8.log

# ケース B: 両方 pearson_r >= 0.70 -> --vnet なし対照（葉評価 V(s_T) の寄与を実測）
"$MODEFORK_BIN" 40 20 900000 data/modefork_agree_k4_novnet \
  --me "$ME" --opp mix \
  --k 4 --horizon-ms 15000 --rollout-nodes 6000 --max-per-game 4 \
  --kinds both --lambda 3.0 --tau 0.15 \
  --normal-skip-n 6 --max-pc-per-game 1 \
  --normal-t-min 5000 --normal-t-max 150000 \
  --shard-games 40 --agree --overwrite \
  2>&1 | tee logs/modefork_agree_k4_novnet.log
```

*2 本目完了後、11:38 より前（残り 12 分以上）であれば Phase-2B 準備の初回実測として `waitfork --agree` 16 試合パイロットを実行：*

```bash
# === 任意ボーナス（11:38 以前のみ）：Phase-2B waitfork --agree 16 試合パイロット ===
source runs/long1/env.sh
unset V3_VNET V3_VNET_SCOPE
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
WAITFORK_BIN="run/waitfork-c5f5900d4971.exe"  # 凍結ファイル名が別なら target/release/waitfork

"$WAITFORK_BIN" 16 20 910000 data/waitfork_agree_k4 \
  --me "$ME" --opp mix --vnet models/az/v1_best.az \
  --k 4 --horizon-ms 12000 --rollout-nodes 6000 \
  --max-per-game 3 --max-waits 3 --max-wake-eval 8 \
  --lambda 3.0 --tau 0.15 --shard-games 16 --agree --overwrite \
  2>&1 | tee logs/waitfork_agree_k4.log
```

*(確認項目：`forced_miss == 0`、`normal_t_median_s` が中盤へ広がっていること、`stack_sp_median >= 4` / `stack_sp_max >= 6`、`pc_positions > 0`・`pc_follow_hits > 0`、`waitfork` の `total_wakes > 0` と `wait_better_pct`)*

---

## (3) タイムテーブル変更（09:25–12:00）

**`actor` の 10:50 ハード停止と 11:05–11:50 の Gate G6 枠は維持**しつつ、09:25–10:50 を「5-fold アーキテクチャ確定＋W6a/W6b/W7 統合＋（必要時のみ V4 分岐）」へ組み替えます。

| 時刻 | 作業 | リソース | 完了目印 / 分岐条件 |
|---|---|---|---|
| **09:25 – 10:50** | `actor` 継続（`shard_0004..0007`、**10:50 ハード停止**、計 ~8 シャード ≒ 1,600 試合） | 重 CPU (20T) | 無干渉で完走 |
| **09:25 – 09:55** | **DeepSeek W6a / W6b / W7 並列投入**（Python/bash のみ）＋ **Claude：`azcheck speed`＋`train/arch_probe.py`（800 試合 5-fold CV × 8 構成）** | GPU＋軽 CPU | 8 構成の 5-fold 比較表・`DIAG_scalar`・V3 vs V4 判定完了 |
| **09:55 – 10:10** | W6a・W6b・W7 統合＆単体テスト全通＋`fixed20` 確認。**V4 がゲート突破なら 09:55 に Check 2e 送信 → W8 投入** | 軽 CPU | Python 3 テスト群全通、`fixed20` 不変 |
| **10:10 – 10:45** | **【V3 継続時】** W6a/W6b で完了済み 5–6 シャード（1,000–1,200 試合）の正式 5-fold CV ハイパラ最終確認（`bn`/`ema`/`dropout`/`d20-weight`）<br>**【V4 突破時】** W8 完了・統合・`azcheck`・`modefork/waitfork` リビルド | GPU / 軽 CPU | Step D の最終構成とハイパラを完全ロック |
| **10:50 – 11:05** | `actor` 完全停止確認 → **`swfixed`**（本番不変確認）→ **Step D**：全 ~8 シャードで `models/az/v1_best.az` 学習（`--val-mod 9`）→ `azcheck check/speed` → **Gate G5（`--fail-on-g5`）** | 軽 CPU → GPU | `swfixed` 一致、`azcheck <= 1e-5`、G5 PASS |
| **11:05 – 11:50** | **Step E（Gate G6）**：W4 `modefork --agree`（40 試合 `k=4`）→ 結果に応じ `k=8` または `--vnet` なし対照 → 余力（11:38 前）があれば `waitfork --agree` 16 試合パイロット | 重 CPU 単独 (20T) | `forced_miss == 0`、`normal_start`・`stack_step` の `r >= 0.70` 条件確定 |
| **11:50 – 12:00** | **Check 3 最終報告**：5-fold アーキテクチャ表、G5 全表（TTE 別 Net vs Heur・`temp_diag`）、`azcheck speed`、G6 再現性表、Phase-2A/2B 準備完了報告 | 軽 CPU | 12:00 締め |
