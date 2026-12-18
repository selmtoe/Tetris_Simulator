### (1) 今夜の目標に対する最終判定

**判定：条件付き達成（Phase-1 完了・GO ／ Phase-2A 大量収集はターゲット改修まで NO-GO）**

- **達成した点**：04:00 時点の「学習不能な壊れた基盤」から、本番を一切壊さず（`swfixed 20/20` 一致）に、ENCODE v5・Dueling V/Q v3・GPU/mmap 学習・`Tools`/`V3_SURV=2` 整合済み `VNetChooser`・`actor`・`modefork`・paired-seed [gate.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate.sh) を全統合した。5-fold CV で最良構造 **A7 (`16,24,24,16`, `s=1,2,1,1`, `p=2,5`, `hs=128`, dropout `0.2`, `d20-weight 3.0`)** を選定し、1,800 試合（201,688 レコード）で学習した `v1_best.az` は `azcheck 7.2e-7`・`eval_state 0.21 ms` で **Gate G5 PASS**（`wdl_ce -0.1105` vs constant / `-0.0346` vs heuristic、敗戦内 `died20 AUC 0.8755` vs `0.7671`、`tte 0–20s` は `AUC_L 0.87–0.97`）。
- **未達の点（次サイクルへ持ち越し）**：
  1. `V(s)` は学習 1,600 試合止まりで `loss_auc >= 0.70` 未達。特に **`tte 20–40s`（CE `0.9752 > cCE 0.9595`）・`40–80s`（CE `1.0646 > cCE 0.9847`, `AUC_L 0.5306`）** で定数事前分布より CE が悪化（過信・過学習）。
  2. **Gate G6（`modefork --agree`）未通過**かつコストが `52.1 core-s/pos/pass`（`stack_step` は `67.4s`）と想定の 5–10 倍重い。

---

### (2) Phase-2A の可否とターゲット／設定の修正方針

**結論：現行設定のまま Phase-2A の大量収集へ進むのは NO-GO。先にターゲット品質とロールアウトコストを修正し、`--agree` 再合格を条件に開始する。**（`logs/modefork_agree_k8.log` は現時点で未出力）

#### 原因診断（G5・G6 とコードからの特定）
1. **葉評価ノイズ（最大要因）**：`modefork` の **93.8%** が 15 s で決着せず `V(s_T)`（[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L708-L722)）に落ちるが、葉の大半は `tte >= 20s` 帯であり、現 `v1_best.az` はそこが過信・低信号（`AUC_L 0.53–0.60`）。さらに `S = pW - 3*pL` が `pL` 誤差を 3 倍増幅し、4 標本中 1 回の偶発死亡で `S` が一撃 `~ -0.6〜-0.75` 跳ねる。
   - `normal_start`（`r=0.71` / `rho=0.44` / `margin05_agree=56.1%`）：即死する危険な少数外れ値が Pearson `r` だけを引き上げ、安全な中盤では 15 s 葉ノイズで符号が反転している。
   - `stack_step`（`top1=87.2%`, `margin05=73/78 (93.6%)` なのに `r=0.33`, `rho=0.27`）：差が小さいのではなく**逆**。`sp=2..6` 等の安全な大多数の局面で `Stack` 1 強（ベースレートだけで `top1` 一致 ~87%）である一方、本当に学びたい **`Fire`/`Abort` 境界の局面別順位が葉ノイズ＋`Stack` 枝の 1 手後即発火に埋もれている**。
   - `pc`（12 局面, `r=-0.22`, `rho=-0.53`, `margin05_agree=16.7%`）：1–2 s の PC 完了後、残り 13–14 s で盤面が完全分岐して CRN が切れる。PC の真の期待値差（±1–2%）は `K=4`×15 s ロールアウト誤差（±10–15%）より 1 桁小さく、この方式では分離不能。
2. **隠れ CPU ボトルネック**：[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L362-L388) の `cap_bot_nodes` は探索ノードを 6,000 に絞るが、ロールアウト内で **`V3_PRED` の `opp_forecast`（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1231-L1239) / [L3063-L3069](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L3063-L3069)、Normal 毎手 60k ノード）** と **`V3_SURV=2` の `surv_fork`（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L1141-L1171)、Stack 毎手 2 本のサブ対局）** が無制限に走っているため、本番 30k（`0.24 core-s/game-s`）より重い `0.23–0.37 core-s/game-s` を消費している。

#### 先に直すこと（How）と次サイクルの推奨設定
1. **葉評価の改善**：
   - まず `V(s)` を **5,000–8,000 試合**まで増やして再学習（`tte 20–80s` の過学習解消）。
   - `az_eval` の温度スケーリング診断（[az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py#L722-L763) の `optimal_T`）を使い、`modefork` の葉 `v_wdl` ロジットに **`--leaf-temp T`** を導入し過信を抑える（加えて、相手視点との**対称葉評価** `0.5*(V(me,opp) + swap(V(opp,me)))` も分散削減に効くため検証対象）。
2. **`modefork` の対象・サンプリング・診断を絞る**：
   - **PC は Phase-2A から除外**（`--max-pc-per-game 0`）。PC は別タスク（条件付き短期評価または専用大量対局）に分離。
   - `stack_step` は明白な低段（`sp=2..4` かつ安全）を間引き、**高段・危険・発火近傍（`sp >= 5` / `height >= 10` / `inc+pend >= 3`）**を厚くサンプルする。
   - `--agree` 出力に **`Fire-Stack` / `Abort-Stack` 個別 `rho` と各選択肢の top1 割合**を追加し、クラス偏りと真の相関を分離確認する。
3. **ロールアウト高速化**（本番 `env.sh` には触れず `modefork` 実行時／ロールアウト限定）：
   - `V3_SURV_SAMPLES=1`・`V3_SURV_ME_NODES=1500`・`V3_SURV_NODES=500`・`V3_OSIM_SPEC="1#..."` 等で `surv_fork` / `opp_forecast` を軽量化し、**`core_s_per_pos <= 25s`（`K=8`, 1 pass）**へ落とす。
4. **Phase-2A 開始時の推奨設定と G6 再合格条件**：
   - 推奨設定：**`--kinds both --max-pc-per-game 0 --k 8 --horizon-ms 12000..15000 --rollout-nodes 4000..6000 --tau 0.15`**（`--leaf-temp` 付き、ロールアウト軽量化あり）。
   - G6 再合格基準：**`normal_start` で `spearman_rho >= 0.60` かつ `margin05_agree >= 75%`**、**`stack_step` で `Fire-Stack` / `Abort-Stack` 個別に `spearman_rho >= 0.55`**、**`core_s_per_pos_pass <= 25s`**。
   - ※ 進行中の `k=8`（20 試合）が完了して上記相関基準を既に超えていれば `V(s)` 増強と高速化のみ先行、未達なら上記の葉温度・対称評価・境界サンプリング改修を入れて再測定する。

---

### (3) 次のサイクルで最も重要な 3 ステップ

1. **`actor` データ増強（1,800 → 6,000 試合目安）と `V(s)` v2 再学習（G5 `tte 20–80s` 過信解消）**
   - 既存 9 shards に追加収集して A7 で `v2_best.az` を学習し、`tte 20–80s` で `WDL_CE <= cCE`・全体 `loss_auc >= 0.70` と `optimal_T` を確認する。
2. **`modefork` 改修（葉温度 `--leaf-temp`／対称葉評価検証・`stack_step` 境界サンプリング・PC 除外・ロールアウト軽量化・詳細 `--agree`）＋ G6 再検証**
   - 100 試合相当の `--agree` で `K=8`, `H=12s vs 15s` を比較し、上記 G6 再合格基準（相関・コスト両方）を満たすことを確認する。
3. **Phase-2A 学習と本番ゲート検証（`V3_VNET_SCOPE=mode` のみ置換）**
   - G6 通過設定で **10,000–20,000 分岐局面**を収集し、`az_train.py --init-az v2_best.az --freeze-v --q-fork-only --pol-fork-only` で学習。`V3_VNET_SCOPE=mode V3_VNET_WAIT=0` で [gate.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate.sh)（`GATE_SUITE=1`、まず 30k でスクリーニング→有望なら 120k 本評価）に掛け、本番ルールに対する敗数減少を実証する。
