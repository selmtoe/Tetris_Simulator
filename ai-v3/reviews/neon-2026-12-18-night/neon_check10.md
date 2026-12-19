## Check 10 判定（Neon）

### 1. 総合判定：**Step 1 は `PASS_STRONG`（本物らしい大改善だが、`pool:switch` 特化過学習の疑いが極めて強い）。120k 本確認の前に「2つの軽量検証（計 35–45 分）」を挟み、通過時のみ 120k 本確認へ進む。**

`-79` 敗（`188 → 109`, `-19.75%`, 片側 McNemar `p = 1.24e-9`）、引き分け `37 → 0`、平均試合時間 `221.0 s → 102.9 s` という結果は異常に大きいため、コード（[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs)、[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs)、[pool.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/pool.rs)、[gate.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate.sh)、[encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs)）と全 400 試合の生ログ（[base_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/p2a_r1_s2_30k_e015/base_games.csv)・[cand_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/p2a_r1_s2_30k_e015/cand_games.csv)）を照合して真偽を切り分けた。

---

### 2. アーティファクト検証と「なぜ -79 敗も勝てたか」の正体

#### (a) 致命的なバグ／チートは確認されず、挙動自体は本物の戦略変化
1. **情報リーク・相手汚染なし**：[encode.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/encode.rs) / [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs) は `PlayerState::seen`（公開情報）のみ参照し `bag`（未来ツモ）を一切読まない。[pool.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/pool.rs#L117-L122) の `make_prod_switch` は `sw.chooser = None` を明示しており、実際 [base_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/p2a_r1_s2_30k_e015/base_games.csv) と [cand_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/p2a_r1_s2_30k_e015/cand_games.csv) で **25 試合以上（例：`3100015, 3100024, 3100025, 3100032, 3100035, 3100078, 3100089, 3100116, 3100117, 3100125, 3100159, 3100172, 3100177, 3100201, 3100308, 3100309, 3100341, 3100372, 3100385`）が `time_ms / sent_diff / max_ren` まで 1 ms 単位で完全一致**している。
2. **大改善の正体は 2 つの明確な戦術変化**（個別シード比較で裏付け済み）：
   - **① `Fire_plan → Stack` の上書きによる後撃ち高火力カウンター（0–30 s：`40W/48L → 106W/24L`）**
     - 本番 `V3_PLAN`（[env.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/long1/env.sh#L2) `knee=12`、元々非 REN の `own30;pc=0` 向け調整）は序盤 11–14 REN で早撃ちする。`cand` はそれを `V3_SURV=2` の安全柵まで 3–6 段積み増し（`max_ren` 平均 `12.87 → 14.52`）、先に発火して弾切れした `pool:switch` を 17–20 REN でカウンター撃破している（例：`3100000` 13→17 REN、`3100010` 14→17 REN、`3100020` 12→18 REN、`3100026` 13→19 REN、`3100392` 9→20 REN でいずれも負け→22–26 s 勝ちに反転）。
     - 心配していた Stack 中死亡（`mode_end == 1`）は `0 → 1` 試合のみで `V3_SURV=2` ガードが機能。一方、高く積む代償で REN 実行中死亡（`mode_end == 2`）は `5 → 31` に増えたが、REN 後 20 s 以内負けが `69 → 37` に減って総 REN 関連負けは `74 → 68`（`-6`）、通常時負けは `183 → 77`（`-106`）に激減した。
   - **② 中盤の `Normal → StartStack` 積極化（時間あたり 3.3 倍）＋崩れ土台の `Abort` 救済（`aborts 0.00 → 0.17`）**
     - 本番は `V3_PRED_THR_RE=6 / LATE=4` で 2 回目以降の開始が極端に渋く、膠着して 600 s 引き分け（37 試合）や長期戦敗北になっていた。`cand` は中盤も再構築を続け（引き分け `37 → 0`）、かつ崩れた初手（例：`3100050` の 1.85 s 0-REN 自爆）を `Abort` で立て直して勝ちに変えている（`3100050`: `0 REN 15.7s敗 → abort 1回→再積み 13 REN 19.15s勝`）。

#### (b) それでも 120k 本確認の前に必ず潰すべき 2 つの疑念
1. **【最優先の科学リスク】対 `pool:switch` 専用過学習の恐れ**
   - [mf_p2a_r1.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/mf_p2a_r1.log) のデータ（8,606 局面）は **100% 対 `pool:switch`** で収集した。
   - しかも Step 0 の盤面別 ablation（[p2a_r1_eval_stage2_ablate_opp.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/p2a_r1_eval_stage2_ablate_opp.log)）で、**`opp` 盤面ゼロ化が `me` より遥かに大きく効く**（`q_ce +0.0850`、`Stack AUC_K 0.7906 → 0.6930`）。
   - `pool:switch` は序盤に静かに 4 列 REN を積むため「17–19 段まで積み増して後撃ち」が刺さるが、**序盤から B2B / T-Spin で殴る `pool:atk`・`pool:prod` や 3 秒で 10 段送る `pool:pc`、初手即積み `pool:openren` に対して同じ戦術を取ると、積みすぎて返り討ち（負け増加）になる危険が高い**。ここで落ちるなら 120k に 3 時間溶かす前に 30k で発見すべき。
2. **【コード経路の念押し確認】`runs/long1/env.sh` 全 ON 下での `EPS=1e6` 非介入一致が未実測**
   - [chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L766-L865) の `eps=1e6` 単体テストは `V3_PLAN / V3_SURV / V3_PRED / V3_RETRIG` をすべて OFF にして実行している。
   - 実際 [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2525-L2539) を見ると、`rule_start == true` 時の `choose_with_candidates` は本番 [choose_impl_mode](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L3111-L3225) と異なり、初手（piece 0）での `V3_SURV=2` や `V3_PLAN fire_now` の即発火チェックを走らせず 1 手 `StartStack` を積む微小差がある（空き盤面初手では `p.hf=0` なので影響しないが、中盤の谷再スタートで起きうる）。3 分の対照実験（`EPS=1000000`, 40 pairs @ 30k）でコード差由来のバイアスが実質ゼロであることを実測しておく。

*(補足：Step 0 の `ablate cand` で `normal_start rule_override @0.15` が `+0.0070 → +0.0000`、`Fire predK` が `0.1100 → 0.0087` に崩れており、候補後盤面 2D 特徴が明確に効いている点は将来 Phase-2B に向けて良い確認材料。)*

---

### 3. 次の実行手順・コマンド・シード・合格基準

コード変更なし（本番ボット完全不変）。以下の **Step A → Step B →（条件付き）Step C** を順に実行し、途中の停止条件に掛かったら即座に Check 11 へ報告すること。

#### Step A：コード経路制御実験（`EPS=1e6`、40 pairs @ 30k、所要 ~3 分）
- **対局実施理由（問題＋問い）**：
  - **問題**：既存の `eps=1e6` テストは `V3_PLAN / V3_SURV / V3_PRED / V3_RETRIG` OFF であり、本番環境全 ON で `choose_with_candidates`（特に `rule_start` 時の初手処理差）が勝敗バイアスを生んでいないか未実測。
  - **問い**：`V3_VNET_EPS=1000000`（ネット上書き無効）を `SEED=3100000` 先頭 40 試合に掛けたとき、`base` と負け数・開始回数・序盤 0–30 s 試合が一致するか？
- **実行コマンド**：
```bash
SEED=3100000 THREADS=16 OUT_DIR=runs/az/out/p2a_r1_s2_30k_sanity_e1e6 \
V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_POL_W=0 V3_VNET_PC=0 \
V3_VNET_LAMBDA=3.0 V3_VNET_EPS=1000000 V3_VNET_MAX_DLOSS=0.04 \
runs/az/gate.sh 40 30000 "models/az/p2a/r1/v2a_stage2.az" pool:switch \
> logs/gate_p2a_r1_s2_30k_sanity_e1e6.log 2>&1
```
- **合格基準（Step B へ進む条件）**：
  - `|cand L - base L| <= 1`、`REN starts/game` 差 `<= 0.05`、かつ `base time_ms <= 30000` の全試合が `base` と完全一致（`result, time_ms, max_ren, sent_diff` すべて一致）。
  - **未達なら即停止して Check 11 報告**（`choose_with_candidates` の乖離修正が先決）。

---

#### Step B：30k 多相手汎化チェック（`pool:switch` 以外の 4 相手 × 各 200 対 = 計 800 対、新規シード `3200000`、所要 ~30–40 分）
- **対局実施理由（問題＋問い）**：
  - **問題**：`mf_p2a_r1` は 100% 対 `pool:switch` で収集されており、`ablate opp` でも相手盤面依存が最大のため、Step 1 の `-79` 敗が「対 4 列 REN ミラー専用の後撃ち過学習」である恐れが高い。
  - **問い**：`v2a_stage2.az`（同一設定 `EPS=0.15, MAX_DLOSS=0.04, PC=0`）は、学習に一切出ていない非 `switch` 4 相手（`pool:openren`, `pool:atk`, `pool:pc`, `pool:prod`）に対して 30k ノードでも負け数を増やさず戦えるか？
- **実行コマンド**：
```bash
SEED=3200000 THREADS=16 OUT_DIR=runs/az/out/p2a_r1_s2_30k_suite \
GATE_SUITE=1 GATE_SUITE_REPEAT=1 \
GATE_SUITE_OPPS="pool:openren,pool:atk,pool:pc,pool:prod" \
V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_POL_W=0 V3_VNET_PC=0 \
V3_VNET_LAMBDA=3.0 V3_VNET_EPS=0.15 V3_VNET_MAX_DLOSS=0.04 \
runs/az/gate.sh 200 30000 "models/az/p2a/r1/v2a_stage2.az" \
> logs/gate_p2a_r1_s2_30k_suite.log 2>&1
```
- **合格基準（Step C 120k 本確認へ自動進行する条件）**：
  1. **4 相手合算（800 対）**：`sum(cand L) <= sum(base L)` かつ `sum(cand REN_L) <= sum(base REN_L)`
  2. **各相手個別（200 対ずつ）**：いずれの相手でも明確な悪化がないこと — 具体的には全 4 相手で `cand L - base L <= +3`（かつ悪化方向片側 McNemar `p >= 0.10`）、`draw_rate delta <= +0.08`、`REN starts ratio >= 0.50`
  3. **Stack 死亡安全枠**：4 相手合算で `mode_end == 1`（Stack 中死亡）の増加が `<= +4` 試合
- **停止条件**：1 相手でも `cand L - base L >= +4`、または合算で `sum(cand L) > sum(base L)` / `sum(cand REN_L) > sum(base REN_L)` / `mode_end == 1` 増加 `>= +5` が起きたら **Step C は実行せず即座に Check 11 報告**（`pool:switch` 過学習と確定し、120k 時間を節約して多相手 `modefork` R2 へ進む）。

---

#### Step C（条件付き：Step A・B 両通過時のみ実行）：120k + `GATE_SUITE=1` 本確認（5 相手 × 各 200 対 = 計 1,000 対、新規シード `3300000`、所要 ~2.5–3.5 時間）
- **対局実施理由（問題＋問い）**：
  - **問題**：本番シミュレーター予算は 120k ノードであり、30k ノードでの改善が 120k 探索（特に 120k 通常積み強敵 `pool:strong` を含む総合相手プール）でも維持され、負け数を増やさないかを確認する必要がある。
  - **問い**：`v2a_stage2.az`（`SCOPE=mode, EPS=0.15, MAX_DLOSS=0.04, PC=0`）は、新規シード `3300000` の 120k ノード 5 相手スイート（`pool:switch, pool:openren, pool:atk, pool:pc, pool:strong` 各 200 対・計 1,000 対）で本番 Switch に対して負け数を統計的に有意に減らし、全相手で安全ガードを満たせるか？
  - *注：`pool:switch / openren / atk / pc` は [pool.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/pool.rs#L21) 上 30k 固定（`base`/`cand` とも同じ相手と戦うため比較自体は公平）。120k 強敵への耐性を測るため `pool:strong`（`own120;pc=0`）を必ず含める。*
- **実行コマンド**：
```bash
SEED=3300000 THREADS=16 OUT_DIR=runs/az/out/p2a_r1_s2_120k_suite \
GATE_SUITE=1 GATE_SUITE_REPEAT=1 \
GATE_SUITE_OPPS="pool:switch,pool:openren,pool:atk,pool:pc,pool:strong" \
V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_POL_W=0 V3_VNET_PC=0 \
V3_VNET_LAMBDA=3.0 V3_VNET_EPS=0.15 V3_VNET_MAX_DLOSS=0.04 \
runs/az/gate.sh 200 120000 "models/az/p2a/r1/v2a_stage2.az" \
> logs/gate_p2a_r1_s2_120k_suite.log 2>&1
```
- **120k 本確認の合格基準（Phase-2A R1 正式採用バー）**：
  1. **5 相手合算（1,000 対）**：`sum(cand L) < sum(base L)` かつ合算片側 McNemar `p < 0.01`、かつ `sum(cand REN_L) <= sum(base REN_L)`
  2. **対 `pool:switch`（200 対）**：`PASS_STRONG`（`cand L < base L` かつ片側 McNemar `p < 0.05`）
  3. **各相手個別（全 5 相手）**：全相手で `gate_stats.py` の `PASS_*`（`cand L <= base L`, `cand REN_L <= base REN_L`, `draw_rate delta <= +0.08`, `REN starts ratio >= 0.50`）を理想とし、仮に低敗率相手で `+1..+2` 敗の揺らぎが出た場合は Check 11 で個別再検（`cand L - base L >= +4` または悪化側 `p < 0.10` が 1 相手でもあれば不採用）
  4. **Stack 中死亡安全枠**：5 相手合算で `mode_end == 1` 増加 `<= +5` 試合

---

### 4. Check 11 で報告してほしい項目
1. **Step A（`EPS=1e6`）**：`summary.txt`、40 試合中の完全一致試合数、不一致があった場合はそのシードの `base` vs `cand` 行（特に `base time_ms <= 30000` の有無）。
2. **Step B（30k 4 相手スイート）**、および実行した場合は **Step C（120k 5 相手スイート）**：
   - 統合 `summary.txt` 全文と、全相手合算の `base L / cand L / b / c / 合算片側 McNemar p / base REN_L / cand REN_L`
   - 相手ごとの追加表：負け試合の `mode_end` 別件数（`Normal / Stack / Ren / Done`）、全試合平均の `starts / aborts / max_ren / time_ms`、および 0–30 s 帯の `games / W / L`（base vs cand）。
