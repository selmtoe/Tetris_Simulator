`died20` バグ修正（commit `4ddecd5`）、`seed0 = 200000` への重複回避、および `V3_CAND_EQ=1` / `V3_CAND_STACK_NODES=6000` / `V3_CAND_ABORT_NODES=6000` / `--opp-prod` / `--opp-attack` の保持はいずれも妥当であり追認します。3 点の決定は以下の通りです。

---

### (a) パイロットの扱い → **`data/az_p1_main` のみで学習（パイロットは完全除外）**
- `data/az/r1_v5`（200 試合）は全体の約 8% に過ぎない一方、stride 4 のためレコード比では ~13–15% を占め、`died20` 偽陰性率 ~95% が `v_aux`・共有 trunk・`val_died20_auc` を汚染します。
- パイロット専用マスクを [az_data.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_data.py) / [az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py) に追加する手間・バグリスクに見合わず、除外すれば `game_id`（`0..199`）衝突も解消して train/val 統計がクリーンになります。
- **追加確認（止めずに 1 回）**：`data/az_p1_main/shard_0000.azd` 完了時に、`result == -1`（非打ち切り）での `died20 == 1` 比率が 10–25% 程度あり、`result >= 0` では 0 件であることを確認してください。

---

### (b) 学習計画と G5 基準の修正
1. **リハーサル所見の解釈**
   - epoch 2 過学習は「180 試合（強相関 36k 件）に対して [az_model.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_model.py#L96) の `self.state: Linear(880, 128)`（11.3 万 params）が無 Dropout・弱 `weight_decay=1e-4` だったこと」と「`died20` がほぼ全ゼロで最強の盤面危険度教師が欠落していたこと」の合算です。
   - `val_q_score_std = 0.0004` は `--q-weight 0.0` で `dq_wdl` が初期値（`std=0.01`）のままなので正常です。
2. **ハイパラ・軽量パッチの変更（`actor` 実行中の空き時間で実施）**
   - **正則化**：`--weight-decay 1e-2`、`--lr 5e-4`、`--batch 512`（ラベル平滑化は確率校正を壊すため**使わない**）。
   - **軽量 `--dropout` パッチ（任意ではなく推奨、5 分）**：[az_model.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_model.py#L41-L43)（`dropout=0.0` 既定）の `eval_state` の `hs` 後と `cand_out` の `h`, `j` 後に `if self.dropout > 0.0: x = F.dropout(x, p=self.dropout, training=self.training)` を入れ、[az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L444) に `--dropout`（既定 `0.0`）を追加。推論時・`.az` バイナリ・Rust [vnet.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/vnet.rs) への影響はゼロ。学習時は `--dropout 0.2` を指定。
   - **エポック数**：Step C 比較は **`--epochs 8`**（`--eval-every 1` で最良 epoch 自動保存）、Step D 最終は **`--epochs 10`**（Step C で epoch 7–8 が最良なら `12`）。`--aux-weight 0.5` は `l_aux` が 3 項合計のため維持。
   - **Step C の 3 比較構成を変更**：Phase 1 ネットは `modefork --vnet` の `eval_state` のみ使うため、`V+Q` より過学習切り分けを優先し、① `conv2d (hs=128)`、② `conv1d (hs=128)`、③ `conv2d 小容量 (hs=64, channels=12,16,12)` の 3 本（いずれも V-only、`--q-weight 0.0`）を比較。
3. **Gate G5 基準の改訂（平均 210 秒・SelfPlay 40% の長試合実態に合わせる）**
   - 210 秒試合の大半は決着 40 秒超前の中立盤面であり、全時刻平均 `val_loss_auc` のベイズ上限は低くなります。一方、15 秒葉評価に直結するのは修正済み `died20` です。G5 を以下の **3 条件** に改訂します：
     1. **`val_v_ce <= val_const_ce - 0.05`** かつ **`val_v_brier <= val_const_brier - 0.03`**（val の定数事前分布比で明確な校正改善）
     2. **`val_died20_auc >= 0.80`**（20 秒死亡予測：最重要）
     3. **`val_loss_auc >= 0.65`**（目標 `>= 0.70`。`0.65–0.72` でも条件 1・2 を満たせば G6 `modefork --agree` に進む）

---

### (c) 2,400 試合収集と 12:00 までのタイムテーブル → **07:42 開始の 2,400 試合をそのまま継続**
- 再起動不要。20 スレッド + `encode_tools` 修正 + stride 8 なら 200 試合/シャード ≈ 11–15 分見込みで、**10:05–10:40 頃に 2,400 試合完走**（遅れても **10:50 ハード停止** で 2,000–2,200 試合が確保可能）。
- **10:15 前に 2,400 試合が終わった場合のみ**、同一コマンド・`seed0 = 200000` のまま試合数を `3000` にして自動再開（10:50 ハード停止）。

| 時刻 | 作業 | リソース |
|---|---|---|
| **07:42 – 10:50** | `actor` 2,400 試合継続（10:15 前に完了なら 3,000 へ延長、**10:50 ハード停止**）。`shard_0000.azd` 完了時に速度・サイズ（`<= 280 MB`, `<= 16 分`）と `died20` 正例率を確認 | 重 CPU (20T) |
| **08:00 – 08:20** | [az_model.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_model.py) / [az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py) に `--dropout` 追加＋既存テスト確認 | 軽 CPU |
| **10:15 – 10:45** | **【GPU 並列】** Step C：完了済みシャードで 3 構成比較（各 8 epoch、~5 分×3） | GPU（`actor` 並列） |
| **10:50 – 11:05** | `actor` 完全停止確認 → Step D：全完了シャードで最良構成 `models/az/v1_best.az` 学習（10 epoch）＋ G5 確認 ＋ `azcheck check/speed` | GPU → 軽 CPU |
| **11:05 – 11:50** | Step E（Gate G6）：`modefork --agree`（20T 単独、40 試合、`k=4` → 残り時間で `k=8` または `--vnet` なし対照） | 重 CPU 単独 (20T) |
| **11:50 – 12:00** | Check 3 集計・報告 | 軽 CPU |

---

### 正確な実行コマンド・フラグ

#### 1) `shard_0000.azd` の `died20`  sanity check（収集を止めずに実行）
```bash
py -3.11 -c "import numpy as np, sys; sys.path.insert(0,'train'); import az_data; ds=az_data.open_dataset(['data/az_p1_main/shard_0000.azd'], valid_only=True); m=(ds.flags & az_data.FLAG_CENSORED_20S)==0; d20=ds.aux[m,0]; r=ds.result[m]; print('n',len(r),'loss_n',int((r==-1).sum()),'loss_d20_pos',int((d20[r==-1]>0.5).sum()),'loss_d20_rate',float((d20[r==-1]>0.5).mean()),'nonloss_d20_pos',int((d20[r>=0]>0.5).sum()))"
```

#### 2) 10:15 前に 2,400 試合が終わった場合の延長コマンド（10:50 ハード停止）
```bash
source runs/long1/env.sh
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
target/release/actor 3000 20 200000 data/az_p1_main \
  --me "$ME" --opp-prod pool:prod --opp-attack pool:atk --shard-games 200 \
  --normal-stride 8 --stack-stride 2 --ren-stride 3 --opp-stride 6 \
  --cands 8 --ban-prob 0.30 --ban-min-ms 0 --ban-max-ms 20000 \
  --force-prob 0.0 --force-wait-prob 0.0 \
  2>&1 | tee -a logs/actor_p1_main.log
```

#### 3) Step C（10:15–10:45、GPU 並列・`data/az_p1_main` のみ）
```bash
# 1) conv2d 標準 (hs=128)
py -3.11 train/az_train.py --data data/az_p1_main \
  --out models/az/v1_conv2d_h128.az --save-ckpt models/az/v1_conv2d_h128.pt \
  --variant conv2d --hs 128 --dropout 0.2 \
  --epochs 8 --batch 512 --lr 5e-4 --weight-decay 1e-2 \
  --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 \
  --val-mod 10 --seed 0 --device cuda \
  2>&1 | tee logs/train_v1_conv2d_h128.log

# 2) conv1d 標準 (hs=128)
py -3.11 train/az_train.py --data data/az_p1_main \
  --out models/az/v1_conv1d_h128.az --save-ckpt models/az/v1_conv1d_h128.pt \
  --variant conv1d --hs 128 --dropout 0.2 \
  --epochs 8 --batch 512 --lr 5e-4 --weight-decay 1e-2 \
  --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 \
  --val-mod 10 --seed 0 --device cuda \
  2>&1 | tee logs/train_v1_conv1d_h128.log

# 3) conv2d 小容量 (hs=64, channels=12,16,12)
py -3.11 train/az_train.py --data data/az_p1_main \
  --out models/az/v1_conv2d_h64.az --save-ckpt models/az/v1_conv2d_h64.pt \
  --variant conv2d --channels 12,16,12 --strides 2,1,1 --pool 4,5 --hs 64 --dropout 0.2 \
  --epochs 8 --batch 512 --lr 5e-4 --weight-decay 1e-2 \
  --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 \
  --val-mod 10 --seed 0 --device cuda \
  2>&1 | tee logs/train_v1_conv2d_h64.log
```

#### 4) Step D（10:50–11:05、`actor` 完全停止後に全完了シャードで最終学習）
*`<BEST_ARCH_FLAGS>` は Step C で `val_v_ce` 最小（接戦なら `val_died20_auc` 最大）の構成の `--variant/--channels/--strides/--pool/--hs` フラグ。*
```bash
py -3.11 train/az_data.py data/az_p1_main 2>&1 | tee logs/dataset_p1_summary.log

py -3.11 train/az_train.py --data data/az_p1_main \
  --out models/az/v1_best.az --save-ckpt models/az/v1_best.pt \
  <BEST_ARCH_FLAGS> --dropout 0.2 \
  --epochs 10 --batch 512 --lr 5e-4 --weight-decay 1e-2 \
  --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 \
  --val-mod 10 --seed 0 --device cuda \
  2>&1 | tee logs/train_v1_best.log

target/release/azcheck check models/az/v1_best.az models/az/v1_best.io
target/release/azcheck speed models/az/v1_best.az 32
```

#### 5) Step E（11:05–11:50、Gate G6 `modefork --agree`、CPU 単独 20 スレッド）
```bash
source runs/long1/env.sh
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
target/release/modefork 40 20 900000 data/modefork_agree_k4 \
  --me "$ME" --opp mix --vnet models/az/v1_best.az \
  --k 4 --horizon-ms 15000 --rollout-nodes 6000 --max-per-game 4 \
  --kinds both --lambda 3.0 --tau 0.15 --agree \
  2>&1 | tee logs/modefork_agree_k4.log
```
*残り時間で 2 本目：`pearson_r < 0.70` なら `--k 8`（`data/modefork_agree_k8`）、両方 `>= 0.70` なら `--vnet` なし対照（`data/modefork_agree_k4_novnet`）を同じ 40 試合・`seed0 = 900000` で実行。*
