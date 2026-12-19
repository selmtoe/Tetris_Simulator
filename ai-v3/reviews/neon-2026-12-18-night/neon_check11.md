### 判定（Verdict）

* **Step A（`EPS=1e6`, 40 対 vs `pool:switch`）**：**PASS**（39/40 局完全一致、1 局のみ >245 s で分岐）。Check 10 の `pool:switch` -79 敗は実装リークや探索量ズレではなく、ネットのモード判断による実効果であることを確認した。
* **Step B（`GATE_SUITE=1`, 4 相手 × 200 対 = 800 対 @ 30k）**：**NO-GO / 全 4 相手 FAIL**（stop rule 発火・Step C 120k 中止は正当）。`v2a_stage2.az`（R1）は **棄却**し、**原因 4 点をすべて潰した multi-opponent Phase-2A R2** に進む。

---

### 失敗の 4 つの根本原因（`pool:switch` 過学習**だけではない**）

[p2a_r1_s2_30k_suite/summary.txt](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/p2a_r1_s2_30k_suite/summary.txt)、[mf_p2a_r1.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/mf_p2a_r1.log)、[p2a_r1_eval_stage2_dloss0.04.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/p2a_r1_eval_stage2_dloss0.04.log)、[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs)、[lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs) を突合すると、原因は明確に **4 層**に分かれる。`--opp mix` だけ変えても残る 3 層で再び落ちるため、R2 の前に 4 点すべてを手当する。

1. **単一相手過学習（`--opp pool:switch` 100%）**
   * `mf_p2a_r1` は REN 組み相手（`pool:switch`）しか見ていない。結果、REN 相手には強く（`pool:switch` 188→109 敗 = -79、`pool:openren` 85→59 敗 = -26）、連続火力で押してくる非 REN 相手には壊滅した（`pool:atk` 8→22、`pool:pc` 25→37、`pool:prod` 11→28）。
2. **`modefork --boundary-sample` の序盤偏重サンプリング（83.9% が 0–30 s、`stack_step` のほぼ 100% が 1 本目の開幕土台）**
   * [p2a_r1_eval_stage2_dloss0.04.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/p2a_r1_eval_stage2_dloss0.04.log#L80-L85) の通り、`0-30s` が **722/861 件（83.9%）**、`30s+` は計 139 件のみ。現行 [modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L1665-L1735) は 1 本目の開幕土台（`t < 16 s`）だけで `start_rule`・`regular_stack`・`fire_rule` の枠をすべて消費してしまい、**2 本目以降（お邪魔あり・中盤戦）の `Stack` / `Fire` がほぼゼロ**だった。
   * 実際、Step B の非 REN 3 相手の負け増加の **86–94% が `>30 s`** で起きている（`pool:atk` +12/+14、`pool:pc` +11/+12、`pool:prod` +16/+17）。中盤で本番の再開始抑制（`V3_PRED_THR_RE=6`, `V3_PRED_THR_LATE=4`）を毎手 5% 弱の確率で踏み抜き、`starts/game` が `pool:prod` で `1.91 → 3.52`（最大 20 回/試合）へ膨張した。
3. **閉ループでの `Fire -> Stack` 連続上書きと `surv_fire -> Abort`（相手過学習だけでは説明できない現象）**
   * 学習相手そのものである `pool:switch` でも **`mode_end == 2`（REN 中の死亡）が 5 → 31（6.2 倍）**、5 相手合計 1,200 対で **18 → 89（4.9 倍）** に激増した（`openren` 3→21、`prod` 1→12、`pc` 6→18、`atk` 3→7）。
   * `mf_p2a_r1` は 1 本目開幕 vs `pool:switch` の 1 手逸脱（1 手だけ積んで次手は本番が即発火）のため `stack%=98%, fire%=2%` を学習し、実戦では `V3_PLAN` の発火を連続上書きして `V3_SURV=2` ギリギリまで積み上げ、REN 中死亡を量産した。
   * さらに本番では全 1,200 局で **0 回**だった `aborts` が全相手で `0.12–0.17`/局へ発生（`pool:prod` では 28 敗中 10 敗に abort あり）。`V3_SURV=2` が `Stack` に `dies=true` を付けた局面で、OOD の中盤盤面に対して `Fire -> Abort` を上書きしているため。
4. **「負け数のみ」評価と推論パラメータ（`lambda=3.0`, `max_dloss=0.04`）の目的関数ミスマッチ**
   * 「引き分けは悪化でない、負け数のみで判定」の下で、25 s 後に生存したときの残余敗率を $L_{\text{cont}}$ とすると、負け数を増やさない損益分岐 $\lambda_{\text{eff}} = (1 - L_{\text{cont}})/L_{\text{cont}}$ は `pool:switch`（$L \approx 45\%$）で ~1.2、`pool:pc`（12.5%）で ~7、**`pool:prod`/`pool:atk`（4–5.5%）では ~17–24** になる。
   * `lambda=3.0, max_dloss=0.04` は「+3.5% の死亡増と引き換えに +20% のキル増」を毎回受け入れるため、`pool:prod` の引き分け 35 局を「+14 勝 / **+17 敗**」に変換し、`StartStack -> Normal` や `Stack -> Fire` の**防御側の上書きを実質封印**していた。
   * 重要：`--pol-weight 0` の Q 学習は `lambda` と独立に `(P_kill_25, P_alive_25, P_die_25)` を学ぶため、**推論・オフライン評価の `lambda`（6–10）と `max_dloss`（`0.0` 中心）は再学習なしで厳密に最適化できる**。

一方で、`pool:switch` -79 敗・`pool:openren` -26 敗・平面アブレーション（`opp` 除去で `q_ce +0.085`）は、**Phase-2A（モード判断置換）に大きな伸び代があり、ネットが盤面を実際に読んでいることの強い実証**である。R1 への追加チューニングには CPU を使わず、直ちに **N5 コード改修 → G6-R2 監査 → multi-opponent R2 収集・学習**へ進む。

---

### 次の手順（正確な順序・設定・合格基準）

#### Step 0：DeepSeek ジョブ N5（コード改修、本番無変更）
末尾の英語 BRIEF（N5）を DeepSeek に投入し、統合・ビルド・全 Rust/Python テスト・本番不変検証（`fixed20` ハッシュ `f83d975e9f8678d9`、`swfixed` 20/20 一致）を通す。主な変更は 4 点のみ（個別ケースのハック禁止）：
1. [modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs) + [azdata.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/azdata.rs)：`--boundary-sample` の時間/スタック周期層化（`--max-per-stack`、`--early-start-prob`、`--late-normal-min-t`、`--rand-stack-sp`）、`Record.flags` 上位 3 bit（bits 12..14）への相手種別タグ付与（v2 フォーマット後方互換）、`CLOCK_STATS` / `OPP_EMP_STATS` / `OPP_PAIR_STATS` 出力。
2. [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs) + [chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs)：診断用サブスコープ `V3_VNET_SCOPE=mode_start`（NormalStart のみ）と `mode_stack`（StackStep のみ）の追加。
3. [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs) + [abortfork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/abortfork.rs)：`VNetChooser` の遷移別上書き回数（`N->SS`, `SS->N`, `St->Fi`, `Fi->St`, `St->Ab`, `Fi->Ab` 等）を `BranchInfo::ov` に集計し、上書き総数 > 0 のときのみ stderr 末尾へ 1 行出力（`games.csv` 形式・本番出力は完全無変更）。
4. [az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py)：セクション 7 の `rule_override` に遷移別上書き回数、相手群別（`ren` = `switch+openren` vs `nonren` = `prod+atk`）、および時刻帯別（`0-30s` vs `30s+`）の内訳を追加。

---

#### Step 1：データ収集設計（G6-R2 小規模監査 → R2 本収集）

* **対戦相手ミックス（`--opp mix`、学習に PC 相手は一切含めない固定ルール厳守）**：
  * `pool:switch` **40%** / `pool:prod` **20%** / `pool:atk` **25%** / `pool:openren` **15%**（REN 系 55% : 非 REN 連続火力系 45%。[actor.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/actor.rs#L31-L34) の `data/az_p1_main` と完全一致させ、Stage 2 共同学習での分布ズレをゼロにする）。
* **共通環境・`modefork` 設定**：
  ```bash
  source runs/long1/env.sh
  export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
  ```
  共通引数：
  `--me "own30#theta=runs/tune5/theta_snap_0850.json;ren=20" --opp mix --score emp --k 1 --horizon-ms 25000 --rollout-nodes 6000 --rollout-pred-stride 4 --opp-pred-stride 4 --rollout-surv-min-h 0 --rollout-no-new-start --normal-skip-n 6 --max-pc-per-game 0 --boundary-sample --max-per-game 6 --start-rule-limit 2 --fire-rule-limit 2 --max-per-stack 1 --early-start-prob 0.25 --normal-t-min 5000 --late-normal-min-t 30000 --normal-t-max 240000 --stack-min-sp 5 --rand-stack-sp --shard-games 50`
* **Step 1a：G6-R2 監査（80 試合、約 15–20 分 wall @ 16 スレッド）**
  * シード：`seed0 = 2090000`、出力：`data/mf_p2a_r2_audit`、ログ：`logs/mf_p2a_r2_audit.log`
  * **G6-R2 合格基準（1 つでも FAIL なら本収集に進まず Neon に報告）**：
    1. `forced_fallback == 0` かつ `forced_miss == 0`。
    2. 相手比率：`opp=nonren` 局面が **30%–60%**、`opp=ren` 局面が **40%–70%**。
    3. 中終盤カバレッジ：全体 `t >= 30 s` が **>= 30%**、`stack_step` の `t >= 30 s` が **>= 20%**、`normal_start` の `rule=StartStack` のうち `t >= 5 s` が **>= 35%**。
    4. 信号健全性：`opp=nonren` の `normal_start (rule=Normal)` で `die_pct(start_stack) > die_pct(normal)`（非 REN 相手が無謀な REN 開始を罰していること）；全体で `mean_d(rule=StartStack) > mean_d(rule=Normal)` かつ `mean_d(rule=Fire) > mean_d(rule=Stack)`。
    5. 計算コスト：`core_s_per_pos <= 25.0`、かつ本収集の推定 wall 時間が <= 8 h。
* **Step 1b：R2 本収集（G6-R2 全項目 PASS 後に実行）**
  * シード：`seed0 = 2100000`（`az_p1_main` 200000 / `mf_p2a_r1` 2000000 / Gate 3100000・3200000 と完全非重複）。
  * 試合数：G6-R2 の実測 `wall_s / game <= 12.0 s` なら **2,000 試合**、`> 12.0 s` なら **1,600 試合**（約 5.5–7.0 h wall、推定 8,500–11,000 局面、`--shard-games 50` で原子シャード保存）。
  * 出力：`data/mf_p2a_r2`、ログ：`logs/mf_p2a_r2.log`。

---

#### Step 2：学習とオフライン検証（G2A-R2）— **ここで Check 12 を Neon に報告**

* **R1 データは混ぜない**（100% `pool:switch`・84% 序盤の偏りが再混入するため）。`data/mf_p2a_r2`（と Stage 2 の `data/az_p1_main`）のみで学習する。
* 学習コマンド（`models/az/p2a/r2`、ログ `logs/p2a_r2_train.log`）：
  ```bash
  runs/az/train_phase2a.sh \
    --init-az models/az/h25/v1_h25.az \
    --fork-data data/mf_p2a_r2 \
    --p1-data data/az_p1_main \
    --out-dir models/az/p2a/r2 \
    --arch-flags "--variant conv2d --channels 16,24,24,16 --strides 1,2,1,1 --pool 2,5 --hs 128" \
    --pol-weight 0 --q-weight 1.0 --wdl-horizon-ms 25000 \
    --lambda-val 6.0 --max-dloss 0.0 --dropout 0.2 --dq-reg 1e-3 \
    --val-mod 10 --run-ablate-plane --device cuda
  ```
* 追加のオフライングリッド評価（各 ~2 秒 GPU、CPU 対戦ゼロ）：
  * `v2a_stage1.az` と `v2a_stage2.az` それぞれについて `train/az_eval.py --data data/mf_p2a_r2 --val-mod 10 --wdl-horizon-ms 25000 --device cuda` を
    `--lambda-val` ∈ `{6.0, 8.0, 10.0}` × `--max-dloss` ∈ `{0.0, 0.01}` の 6 通りで実行し、さらに選択候補で `--ablate-plane me/opp/cand` を取得する。
* **オフラインゲート G2A-R2 合格基準（Gate 対戦前の必須条件）**：
  1. `azcheck` 一致（`max_diff < 1e-4`）、Stage 2 の P1 Gate G5 = `PASS`。
  2. `delta_q_vs_v < -0.05`（全体）かつ **`opp=ren` / `opp=nonren` 両方で負**。
  3. `--ablate-plane all` で `q_ce` が **+0.02 以上悪化**（2D 盤面を実際に使っていること）。
  4. `normal_start` の `d_pred` vs `d_emp` 分位校正が単調（最上位群 − 最下位群 >= +0.4）。
  5. **負け数重視 `rule_override` 基準**（採用する `(model, lambda, max_dloss, eps)` で同時達成）：
     * 全体 `normal_start`・`stack_step` ともに `delta_die_rate <= 0.000` かつ少なくとも一方が `delta_vs_rule >= +0.005`（他方は `>= 0.000`）。
     * **`opp=nonren`（`prod+atk`）**：`normal_start`・`stack_step` ともに **`delta_die_rate <= 0.000`**。
     * **`30s+` 時刻帯**：`normal_start`・`stack_step` ともに **`delta_die_rate <= 0.000`**。
     * 遷移バランス：`stack_step` の `Fi->St` が `rule=Fire` の 50% 未満、`Fi->Ab + St->Ab` が 2% 未満（または Abort 上書き群の実測 `delta_die_rate <= 0`）。
* **Step 2 完了時点で（Gate 対戦を回す前に）Check 12 として Neon に報告すること**。Neon がオフラインの相手別・時刻別・遷移別表を見て `(model, scope, lambda, max_dloss, eps)` を最終決定する。

---

#### Step 3：R2 ゲート計画と合格基準（Check 12 の承認後に実行）

* **対戦実施の根拠（問題＋問い）**：
  * 問題：R1（`pool:switch` 単体・序盤偏重・`lambda=3.0, max_dloss=0.04`）は REN 相手 2 種で敗数を大幅削減した一方、非 REN 3 相手で敗数 +43・全相手で `mode_end=2` 死亡 4.9 倍を招いた。
  * 問い：multi-opponent 層化データ（`mf_p2a_r2`）＋負け数重視パラメータ（`max_dloss=0.0`, `lambda=6..10`）により、非 REN 相手（未学習の `pool:pc` を含む）と REN 関連敗数を悪化させずに、対 REN 相手および総合敗数を有意に減らせるか？
* **Gate 1（一次選抜：最初から 5 相手同時 @ 30k — `pool:switch` 単体選抜は行わない）**：
  * コマンド（Check 12 で確定した `MODEL`/`SCOPE`/`LAMBDA`/`MAX_DLOSS`/`EPS` を代入）：
    ```bash
    SEED=3300000 THREADS=16 GATE_SUITE=1 GATE_SUITE_REPEAT=1 \
    GATE_SUITE_OPPS="pool:switch,pool:openren,pool:atk,pool:pc,pool:prod" \
    V3_VNET_SCOPE=$SCOPE V3_VNET_WAIT=0 V3_VNET_POL_W=0 V3_VNET_PC=0 \
    V3_VNET_LAMBDA=$LAMBDA V3_VNET_MAX_DLOSS=$MAX_DLOSS V3_VNET_EPS=$EPS \
    OUT_DIR=runs/az/out/p2a_r2_30k_suite \
    runs/az/gate.sh 200 30000 "$MODEL"
    ```
    （計 1,000 対。各相手の `cand.log` 末尾 `OVERRIDES ...` も報告する）。
  * **Gate 1 合格基準**：
    1. **個別相手の非悪化**：5 相手すべてで `candL <= baseL + 2`（かついずれの相手も有意悪化 `p_two < 0.15` なし）。
    2. **非 REN 3 相手合計（`atk + pc + prod`, 600 対）**：**`candL_nonren <= baseL_nonren`** かつ **`candRENL_nonren <= baseRENL_nonren`**。
    3. **5 相手総合（1,000 対）**：`candL_total < baseL_total`（McNemar 片側 `p < 0.01`）かつ `candRENL_total <= baseRENL_total`、かつ全相手合計の `mode_end == 2` 敗数が `<= 1.5 × baseline`。
    4. **ガード**：全相手で `d_draw <= +0.08`、`renRatio >= 0.50`、非 REN 3 相手で `starts/game <= 1.35 × baseline`。
    5. Gate 1 通過後、`EPS=1e6` 40 対サニティチェック（`SEED=3300000`, `pool:switch`）で >= 39/40 一致を確認。
  * **切り分けルール（Gate 1 で `scope=mode` が `mode_end=2` または `Stack` 由来のみ悪化した場合）**：新設した `V3_VNET_SCOPE=mode_start` と `mode_stack` を 100 対/相手で比較し、`mode_start` 単独で合格するか・`StackStep` には DAgger R3 が必要かを即座に確定する。
* **Gate 2（最終採用確認 @ 120k、Gate 1 通過＋Neon 承認後）**：
  * 新規シード `SEED=3400000`、5 相手 × **400 対 = 2,000 対** @ `NODES=120000`。
  * **合格基準（ユーザー固定ルール厳守）**：5 相手すべてで `gate_stats.py` PASS（`candL <= baseL` かつ `candRENL <= baseRENL`、`d_draw <= +0.08`、`renRatio >= 0.50`）、かつ `pool:switch` と 2,000 対合計で `PASS_STRONG`（McNemar 片側 `p < 0.05`）。

---

### DeepSeek BRIEF（Job N5）

````markdown
# Job N5: Phase-2A R2 Stratified Multi-Opponent Sampling, Mode Sub-Scopes, Override Telemetry & Stratified Offline Eval

## Goal
Prepare the ai-v3 AlphaZero Phase-2A pipeline for Round 2 multi-opponent, full-game training and diagnostics without changing a single move of the production bot (`V3_VNET` unset). Specifically:
1. Fix `modefork --boundary-sample` so it no longer saturates ~84% of samples in `0-30 s` / Stack #1; tag every `.azd` record with its opponent type in unused `Record.flags` bits (`12..14`), and print clock-stratified and opponent-group-stratified empirical/pair stats.
2. Add two clean diagnostic scopes `V3_VNET_SCOPE=mode_start` and `V3_VNET_SCOPE=mode_stack` alongside existing `all|mode|normal`.
3. Add per-transition override counters (`BranchInfo::ov`) in `Switch::choose_with_candidates` and print a single stderr summary line in `abortfork` ONLY when overrides occurred (`total > 0`).
4. Extend `train/az_eval.py` section 7 (`fork_lift` / `rule_override`) to report per-transition override counts and stratified breakdowns by opponent group (`ren` vs `nonren`) and match clock (`0-30s` vs `30s+`).

**Hard constraint:** Production behavior MUST stay bit-identical when `V3_VNET` is unset (`core/examples/fixed20.rs` hash `f83d975e9f8678d9`; `swfixed` 20/20 identical; `abortfork` `games.csv` format unchanged and stderr unchanged when `V3_VNET` is unset). No hand-written situational rules or per-case hacks.

## Files to Read First
- `core/src/azdata.rs` (lines 1-90: flag constants and v2 record format)
- `bench/src/bin/modefork.rs` (lines 110-410: `Args`, `parse_args`, `GameSamplePlan`; lines 1130-1410: `PosStat`, `evaluate_sample`; lines 1560-1860: `opp_spec_for`, `run_game`; lines 2240-2600: `run_full`, `emp_stats_lines`, `pair_stats_lines`)
- `bench/src/lib.rs` (lines 200-270: `CandScope`, `ModeChooser`; lines 340-370: `BranchInfo`; lines 1270-1330: `Switch::candidates`; lines 2425-2890: `Switch::choose_with_candidates`)
- `bench/src/chooser.rs` (lines 1-190: `VNetChooser`, `ModeChooser` impl; lines 400-750: `CandScope` tests)
- `bench/src/bin/abortfork.rs` (full file, ~228 lines)
- `train/az_eval.py` (lines 50-80: flag constants; lines 990-1560: `_simulate_rule_override`, `build_fork_lift`, `run_evaluation`; lines 2000-2260: `render_report` section 7)

## Exact Changes Required

### 1. `core/src/azdata.rs`: Backwards-compatible opponent tag bits in `Record.flags`
Add constants using unused bits `12..14` of `Record.flags` (keeping `FORMAT_VERSION = 2` unchanged so all existing `.azd` files and `az_data.py`/`az_train.py` stay 100% compatible):
```rust
/// Opponent identity tag stored in Record.flags bits 12..14 (0 = unknown/legacy).
pub const FLAG_OPP_SHIFT: u32 = 12;
pub const FLAG_OPP_MASK: u32 = 0b111 << FLAG_OPP_SHIFT;
pub const OPP_TAG_UNKNOWN: u32 = 0;
pub const OPP_TAG_SWITCH: u32 = 1;
pub const OPP_TAG_PROD: u32 = 2;
pub const OPP_TAG_ATK: u32 = 3;
pub const OPP_TAG_OPENREN: u32 = 4;

pub fn opp_tag_from_spec(spec: &str) -> u32 {
    match spec.trim() {
        "pool:switch" => OPP_TAG_SWITCH,
        "pool:prod" => OPP_TAG_PROD,
        "pool:atk" => OPP_TAG_ATK,
        "pool:openren" => OPP_TAG_OPENREN,
        _ => OPP_TAG_UNKNOWN,
    }
}

pub fn opp_tag_flag(tag: u32) -> u32 {
    (tag & 0b111) << FLAG_OPP_SHIFT
}
```
Do not modify `encode_file`, `FORMAT_VERSION`, or any existing flag bit `0..8`.

### 2. `bench/src/bin/modefork.rs`: Full-game stratified `--boundary-sample`, opponent tagging & stratified stats
#### 2a. New CLI options (all with legacy defaults so all existing callers and tests stay unchanged)
Add to `Args` and `parse_args`:
- `--max-per-stack <usize>` (default `0` = legacy unlimited per stack cycle): in `--boundary-sample`, allow at most `max_per_stack` `regular_stack` (`rule=Stack`) samples AND at most `max_per_stack` `fire_rule` (`rule=Fire|Abort`) samples per stack cycle.
- `--early-start-prob <f32>` (default `1.0` = legacy always; validate finite and in `[0.0, 1.0]`): in `--boundary-sample`, for `rule_mode == CandMode::StartStack` when `t_dec < a.normal_t_min`, only accept the sample if a deterministic per-game draw `allow_early_start` is true (`let allow_early_start = a.early_start_prob >= 1.0 || (a.early_start_prob > 0.0 && Rng::new(seed ^ 0xEA51_57A7_0000_0001).chance(a.early_start_prob as f64));`). When skipped, do NOT increment `start_rule_count` (preserving the quota for mid/late `t_dec >= normal_t_min` re-starts).
- `--late-normal-min-t <u32>` (default `0` = legacy behavior): pass to `GameSamplePlan::new(seed, normal_limit, t_min, t_max, late_normal_min_t)`. When `late_normal_min_t > t_min` and `normal_limit >= 2`:
  - `early_n = normal_limit / 2` (so for `normal_limit = 3`, `early_n = 1`, `late_n = 2`; for `normal_limit = 2`, `early_n = 1`, `late_n = 1`).
  - Draw `early_n` stratified targets across `[t_min, late_normal_min_t.min(t_max)]` and `late_n` stratified targets across `[late_normal_min_t.min(t_max), t_max]`. Sort ascending.
  - When `late_normal_min_t <= t_min` (including default `0`), preserve the EXACT existing `GameSamplePlan::new` behavior.
- `--rand-stack-sp` (bool flag, default `false` = legacy): in `--boundary-sample`, maintain a per-game `Rng::new(seed ^ 0x57AC_5900_0000_0001)` and draw a per-stack `cur_sp_target = a.stack_min_sp + stack_sp_rng.below(5)` whenever entering a new stack cycle (`cur_starts` changes). When `rand_stack_sp` is true, trigger `regular_stack` on `sp >= cur_sp_target || me_h >= 14 || me_inc >= 4` (instead of `sp >= a.stack_min_sp || hf >= 5 || me_h >= 12 || me_inc >= 4`).

#### 2b. Per-stack cycle tracking in `--boundary-sample`
In `run_game` (`--boundary-sample` branch):
- Read `cur_starts: u32 = sw_of(&mut bots[side]).info.lock().unwrap().starts;` before the step.
- Track `(reg_stack_seq, reg_stack_in_seq)` and `(fire_stack_seq, fire_stack_in_seq)`: whenever `cur_starts != reg_stack_seq`, reset `reg_stack_seq = cur_starts; reg_stack_in_seq = 0;` (same for fire). Also reset `cur_sp_target` when `cur_starts` changes.
- Let `reg_stack_ok = regular_stack_count < stack_limit && (a.max_per_stack == 0 || reg_stack_in_seq < a.max_per_stack);`
- Let `fire_rule_ok = fire_rule_count < fire_rule_cap && (a.max_per_stack == 0 || fire_stack_in_seq < a.max_per_stack);`
- Use `reg_stack_ok || fire_rule_ok` inside `stack_snap` AND gate `take` on `fire_rule_ok` (for `Fire|Abort`, incrementing `fire_stack_in_seq += 1` when taken) and `reg_stack_ok` (for `Stack`, incrementing `reg_stack_in_seq += 1` when taken).
- Also in `normal_snap`, do not prematurely disable `start_rule` snap when `allow_early_start` is false and `t_dec < a.normal_t_min` only if `t_dec < a.normal_t_min`: you may skip `start_rule` snap when `!allow_early_start && t_dec < a.normal_t_min` to avoid unneeded clones!

#### 2c. Opponent tagging and stratified stats
- In `run_game`, compute `let opp_tag = azdata::opp_tag_from_spec(&opp_spec);` and pass `opp_tag` into `evaluate_sample` (or set on `ev.stat.opp_tag` and OR `azdata::opp_tag_flag(opp_tag)` into every `rec.flags` emitted by `run_game`).
- Add `opp_tag: u32` to `PosStat`.
- In `run_full`, right after `print_pair_stats(&log)`, print:
  1. `CLOCK_STATS` lines summarizing counts and percentages of `t < 30_000` vs `t >= 30_000` for `all`, `normal_start`, `stack_step`, plus `StartStack` `<5s` vs `>=5s`:
     - `CLOCK_STATS kind=all total=<N> lt30=<n1> ge30=<n2> ge30_pct=<p:.1>`
     - `CLOCK_STATS kind=normal_start total=<N> lt30=<n1> ge30=<n2> ge30_pct=<p:.1> start_rule_lt5=<a1> start_rule_ge5=<a2>`
     - `CLOCK_STATS kind=stack_step total=<N> lt30=<n1> ge30=<n2> ge30_pct=<p:.1>`
  2. Opponent-group stats (`opp_group=ren` for `OPP_TAG_SWITCH | OPP_TAG_OPENREN`, `opp_group=nonren` for `OPP_TAG_PROD | OPP_TAG_ATK`): for each non-empty group, print `OPP_EMP_STATS opp_group=<ren|nonren> ...` and `OPP_PAIR_STATS opp_group=<ren|nonren> ...` reusing the exact helper logic of `emp_stats_lines` / `pair_stats_lines` on the filtered slice, plus a summary line `OPP_COUNTS switch=<n> prod=<n> atk=<n> openren=<n> unknown=<n> ren_pct=<p:.1> nonren_pct=<p:.1>`.

### 3. `bench/src/lib.rs`, `bench/src/chooser.rs`, `bench/src/bin/abortfork.rs`: Mode sub-scopes & override counters
#### 3a. `CandScope::ModeStart` and `CandScope::ModeStack`
- In `bench/src/lib.rs`:
  - Extend `pub enum CandScope { All, Mode, ModeStart, ModeStack, Normal }`.
  - Extend `CandScope::parse`: accept `"mode_start"` -> `CandScope::ModeStart`, `"mode_stack"` -> `CandScope::ModeStack` (case-insensitive, trimmed). Update error message to `"V3_VNET_SCOPE: expected all|mode|mode_start|mode_stack|normal, got ..."`.
  - Add `pub fn is_mode_like(self) -> bool { matches!(self, CandScope::Mode | CandScope::ModeStart | CandScope::ModeStack) }`.
  - In `Switch::candidates` and `Switch::choose_with_candidates`, replace every `scope == CandScope::Mode` check with `scope.is_mode_like()` so `ModeStart` and `ModeStack` construct the exact same minimal mode candidate lists as `Mode`.
- In `bench/src/chooser.rs`:
  - Update `VNetChooser::wants_candidates_in(&self, mode: Mode, _n: u32) -> bool`:
    - `CandScope::All => true`
    - `CandScope::Mode => matches!(mode, Mode::Normal | Mode::Stack)`
    - `CandScope::ModeStart => mode == Mode::Normal`
    - `CandScope::ModeStack => mode == Mode::Stack`
    - `CandScope::Normal => matches!(mode, Mode::Normal | Mode::Done)`
  - Update `Spy::wants_candidates_in` in `chooser.rs` tests to match.

#### 3b. Override telemetry (`BranchInfo::ov` + `abortfork.rs` stderr summary)
- In `bench/src/lib.rs`:
  - Add `pub ov: [[u32; 7]; 7]` to `BranchInfo` (derived `Default` initializes to all zeros).
  - In `Switch::choose_with_candidates`, right after `idx` is chosen (before `apply_candidate`), when `forced.is_none() && idx != rule && rule < out.len() && idx < out.len()`:
    ```rust
    let rm = out[rule].1.mode as usize;
    let cm = chosen_mode as usize;
    if rm < 7 && cm < 7 {
        self.info.lock().unwrap().ov[rm][cm] += 1;
    }
    ```
  - Note: when `V3_VNET` is unset (`sw.chooser.is_none()`), `choose_with_candidates` is NEVER called, so `ov` remains all zero with zero runtime overhead.
- In `bench/src/bin/abortfork.rs`:
  - Add `let ov_tot = Arc::new(Mutex::new([[0u64; 7]; 7]));` and accumulate `info.ov[r][c] as u64` after each game finishes.
  - After all worker threads join, compute `total: u64 = sum of ov_tot`. ONLY if `total > 0`, print one line to stderr:
    ```rust
    eprintln!(
        "OVERRIDES total={total} N->SS={} SS->N={} St->Fi={} Fi->St={} St->Ab={} Fi->Ab={} Ab->St={} Ab->Fi={} other={}",
        ov[0][1], ov[1][0], ov[2][3], ov[3][2], ov[2][5], ov[3][5], ov[5][2], ov[5][3], other
    );
    ```
    where `other = total - (sum of the 8 named transitions)` (mode indices: `0=Normal, 1=StartStack, 2=Stack, 3=Fire, 4=Ren, 5=Abort, 6=Pc`).
  - Do NOT change `games.csv`, `rows.csv`, or stderr when `total == 0` (production baseline runs remain byte-identical).

### 4. `train/az_eval.py`: Stratified `fork_lift` / `rule_override` diagnostics
- Add constants matching `core/src/azdata.rs`:
  ```python
  FLAG_OPP_SHIFT = 12
  FLAG_OPP_MASK = 0b111 << FLAG_OPP_SHIFT
  OPP_TAG_SWITCH, OPP_TAG_PROD, OPP_TAG_ATK, OPP_TAG_OPENREN = 1, 2, 3, 4
  ```
- In `_simulate_rule_override(q, cw, dies, rule_idx, lam, max_dloss, eps_grid, opt_names=None)`:
  - Keep existing signature backwards-compatible (`opt_names=None` default; when `opt_names` is given, e.g. `("N", "SS")` for `normal_start` and `("St", "Fi", "Ab")` for `stack_step`, compute a dict `transitions` mapping `f"{opt_names[r]}->{opt_names[b]}"` to count for all `(r != b)` taken overrides at each `eps`).
  - Include `transitions` in each sweep row dict, and append a compact transition string (e.g., `N->SS=12 SS->N=4` or `St->Fi=5 Fi->St=20 Fi->Ab=1`) to each sweep line in `_render_rule_override_lines`.
- In `run_evaluation`:
  - Also collect parallel metadata arrays inside `fl_acc` for every appended `normal_start` and `stack_step` fork position: `normal_opp` (`(flags[i] >> 12) & 7`), `normal_t_ms` (`t_ms_all[idx[i]]`), `stack_opp`, `stack_t_ms`. (Pass `t_ms_all = _meta(ds, "t_ms")` inside `run_evaluation`.)
- In `build_fork_lift`:
  - Keep ALL existing JSON keys and values unchanged.
  - Inside both `out["normal_start"]` and `out["stack_step"]`, add:
    1. `"by_clock"`: dict with keys `"0-30s"` (`t_ms < 30000`) and `"30s+"` (`t_ms >= 30000`), each containing `n`, `per_action`, and `rule_override` (if `n > 0`).
    2. `"by_opp_group"` (only populated when at least one position has `opp_tag != 0`): dict with keys `"ren"` (`opp_tag in {1, 4}`) and `"nonren"` (`opp_tag in {2, 3}`), each containing `n`, `per_action`, and `rule_override` (if `n > 0`).
- In `render_report` (section 7):
  - Render compact stratified tables for `by_clock` and (when present) `by_opp_group` under `normal_start` and `stack_step`, showing `n`, `per_action`, and `rule_override` at the standard `RULE_OVERRIDE_EPS_GRID` (with transition counts).

## Tests That Must Pass
1. **Production invariance (MANDATORY)**:
   - `cargo test --workspace --no-default-features` — ALL existing and new Rust tests pass.
   - `cargo run --release -p v3core --example fixed20` -> hash MUST equal `f83d975e9f8678d9`.
   - `cargo run --release -p bench --bin swfixed --no-default-features` -> MUST pass / match baseline 20/20.
2. **New Rust unit tests**:
   - In `core/src/azdata.rs`: round-trip test verifying `opp_tag_from_spec` / `opp_tag_flag` preserve all existing flags `0..8` and decode cleanly after `encode_file`.
   - In `bench/src/bin/modefork.rs`:
     - Unit test for `GameSamplePlan::new` with `late_normal_min_t > t_min` (`normal_limit = 3` yields 1 target in `[t_min, late_normal_min_t]` and 2 targets in `[late_normal_min_t, t_max]`; `late_normal_min_t = 0` matches legacy).
     - Integration test of `--boundary-sample --opp mix --max-per-stack 1 --early-start-prob 0.5 --late-normal-min-t 30000 --rand-stack-sp` on a small number of games (e.g., 4-6 games with `--allow-bare-env` or minimal env) verifying: `forced_fallback == 0`, `forced_miss == 0`, records carry non-zero `FLAG_OPP_MASK` tags matching `opp_spec`, at most 1 regular stack sample per stack cycle, and `CLOCK_STATS` / `OPP_COUNTS` / `OPP_EMP_STATS` format cleanly.
     - Existing `modefork` tests MUST continue to pass with default arguments.
   - In `bench/src/chooser.rs`:
     - Unit test for `CandScope::parse("mode_start")` and `CandScope::parse("mode_stack")`, verifying `ModeStart` only calls `choose_candidate` in `Mode::Normal` (skips `Mode::Stack`, `Mode::Ren`, `Mode::Done`) and `ModeStack` only calls `choose_candidate` in `Mode::Stack` (skips `Mode::Normal`, `Mode::Ren`, `Mode::Done`), and both match production bit-for-bit at `V3_VNET_EPS=1000000`.
     - Unit test verifying `BranchInfo::ov` stays all-zero at `EPS=1e6` (no overrides) and increments the exact `[rule_mode][chosen_mode]` slot when `EPS=-1e6` forces an override.
3. **Python tests**:
   - Run all existing tests under `train/` (e.g., `py -3.11 -m pytest` or `py -3.11 -m unittest` on `train/test_*.py`).
   - Add unit tests for `az_eval.py`:
     - Synthetic `.azd` v2 records with mixed `opp_tag` (`switch=1`, `prod=2`, `atk=3`, `openren=4`) and mixed `t_ms` (`10000`, `50000`) verifying `fork_lift["normal_start"]["by_opp_group"]["ren"/"nonren"]`, `by_clock["0-30s"/"30s+"]`, and `rule_override["override_sweep"][*]["transitions"]` counts match hand-computed expectations, AND legacy records with `opp_tag == 0` still work without error.

## Measurement & What to Write in `results.md`
Write `results.md` containing:
1. Exact list of modified files and summary of each change.
2. Exact command and output of:
   - `cargo test --workspace --no-default-features`
   - `cargo run --release -p v3core --example fixed20` (confirming hash `f83d975e9f8678d9`)
   - `swfixed` production check
   - Python test suite (`train/test_*.py`)
3. A small smoke run output of `modefork` (e.g., 8 games, `--opp mix --boundary-sample --max-per-stack 1 --early-start-prob 0.25 --late-normal-min-t 30000 --rand-stack-sp --rollout-nodes 1000 --horizon-ms 10000 --allow-bare-env`) showing `CLOCK_STATS`, `OPP_COUNTS`, `OPP_EMP_STATS`, and `az_eval.py` section 7 output on those shards demonstrating the new `by_opp_group`, `by_clock`, and `transitions` tables.
4. Any edge cases or caveats observed.
````
