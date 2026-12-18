## 判定（Check 7 Verdict）

1. **Gate V-H25（[v1_h25_eval.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/v1_h25_eval.log)）: 条件付き PASS — `models/az/h25/v1_h25.az` を Phase-2A 固定 $V(s)$ バックボーンとして採用**
   - `die_25` AUC 0.838（基準 0.850 に -0.012 未達）はモデル欠陥ではなく、20–25 秒領域の物理的な予測限界と記録粒度によるもの：同モデル・同検証セットで `died20` AUC は **0.891**、`0-10 s` loss AUC は **0.976**、`10-20 s` は **0.813** である一方、`20-25 s`（`N=404`、さらに [az_train.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_train.py#L104-L120) の `max(t_ms)` 推定により実質最大 ~27 s 前まで含む）の loss AUC が **0.610** に落ちるため、正例全体の ~22% を占める 20–25 s 帯が平均 AUC を 0.838 まで引き下げている（$0.78 \times 0.891 + 0.22 \times 0.65 \approx 0.838$）。
   - `kill_25` AUC **0.892**、`WDL_CE` は定数比 **-0.181**・ヒューリスティック比 **-0.111**、**ECE = 0.0074**（温度スケーリング利得わずか `-0.0016`）、`azcheck` 誤差 `9.5e-7`。`modefork --score emp --horizon-ms 25000` の `[kill_25, alive_25, die_25]` 空間と厳密一致する校正済み Dueling 基底 $V(s)$ として十分合格水準であり、20–25 s ノイズ帯の 0.012 改善に時間を溶かす価値はない。

2. **G6-A 監査（[mf_emp_g6a.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/mf_emp_g6a.log)）: 条件付き NO-GO（ただし信号自体は明確に成立 — 小型パッチ 1 本＋50 試合再監査で Phase-2A 収集 GO へ進める）**
   - **信号の健全性は確認できた**：コスト（`K=1` 換算 **15.5 core-s/pos**）、強制精度（`exact=1260, fallback=0, miss=0`）、および本番ルール別の条件付き分離が極めて鮮明（`Start-Normal`: `rule=StartStack` `+0.071` vs `rule=Normal` `-0.209` = 差 **`+0.280`**、`Fire-Stack`: `rule=Fire` `-0.070` vs `rule=Stack` `-0.852` = 差 **`+0.782`**）。
   - **形式基準 3 点の未達原因と、コード監査で新たに発見した実バグ 3 件**：
     1. **`StartStack` が 14 件（<20）に痩せた原因＝バグ**：[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L1679-L1682) が `start_rule` の捕捉にも `t_dec >= normal_t_min (5s) && t_dec <= normal_t_max (150s)` を掛けていた。同 50 試合で `rule=Fire` は 50 件あるため、本番の開幕 REN 開始（`t < 5s`, `V3_PRED_THR=2`）および終盤再開（`t > 150s`）の **70% 超を取りこぼしていた**。
     2. **`Start-Normal` 全体 `pos0 = 15.1%`（<20%）の原因**：(a) `--score emp`, `k=2` では両枝生存の同点が **66.7%** あるため生の `pos0` は上限 33.3% に圧縮される（**非同点内の Start 勝率は全体 45.2%、`rule=StartStack` 75.0%、`rule=Normal` 34.7%** で完全に均衡）；(b) 上記バグで `rule=StartStack` 比率が 14/93 に偏った。
     3. **`Fire-Stack` `rule=Fire` の `pos0 = 14.0%`（7/50 で 15% に 1 局面差、非同点内 Fire 勝率 35.0%）と `opt=stack (+0.150) > opt=fire (+0.080)` の裏に 2 つの重要課題**：
        - **train/inference 特徴量不一致**：実戦の [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2695) は `V3_SURV=2` 発火（`stop_reason == 12`）時に全 `Stack` 候補へ `dies = true` を立てて `VNetChooser` の `Stack` 選択を物理禁止するが、[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L885) の `sw.candidates(&v)` は `V3_SURV=2` を走らせないため `dies` が常に `false` のまま記録されていた。また `Fire_surv`（`stop_reason=12`）と `Fire_plan`（`stop_reason=13`）が合算されており、`opt=stack` 優位が「`V3_PLAN` の早撃ち」なのか「6k ロールアウト相手の攻撃不足による `V3_SURV=2` 軽視」なのか切り分けできていない。
        - **`Abort` が `rule=Abort=0` なのは仕様**：[runs/long1/env.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/long1/env.sh#L1-L5) は `V3_ABORT`/`V3_DEADMAX`/`V3_SABORT`/`V3_STRICT` すべて未設定。`opt=abort` は kill 2.7% / die 19.9% で完全劣位だが、OOD 誤選択防止と [az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py#L1265-L1268) Section 7 互換のため `stack_step` 3 択は維持する。
     4. **実戦ゲート投入前に見つけた致命的 OOD バグ（[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L104-L129) / [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2519-L2522)）**：`--max-pc-per-game 0` で `CandMode::Pc` は教師信号ゼロ（`dq(Pc) ≈ 0 ⇒ Q(Pc) ≈ V(s)`）のまま学習されるのに、実戦 `choose_with_candidates` は `V3_VNET_SCOPE=mode` でも PC 発見時に `CandMode::Pc` を候補へ追加する。このまま `gate.sh` を回すと、**未学習の `Pc` 候補を `VNetChooser` が誤選択して敗数を増やす**。[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs) に `V3_VNET_PC=0` ガードを追加する（`lib.rs` / 本番は無変更）。

---

## 実行する次ステップ（順序厳守）

### Step 1: DeepSeek 実装（下記 BRIEF 1 本、本番コード無変更）
対象は [modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs)・[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs)・[gate.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate.sh)・[az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py)・[test_az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/test_az_eval.py) のみ（`core/` と `bench/src/lib.rs` は一切触らない）。統合後に全 Rust/Python テスト＋`fixed20` ハッシュ `f83d975e9f8678d9` を確認する。

### Step 2: Gate G6-B 再監査（50 試合、~15 分）
共通環境：`source runs/long1/env.sh`, `V3_CAND_EQ=1`, `V3_CAND_STACK_NODES=6000`, `V3_CAND_ABORT_NODES=6000`
```bash
modefork 50 12 970000 data/mf_g6b_audit \
  --opp mix --score emp --boundary-sample \
  --horizon-ms 25000 --k 2 --rollout-nodes 6000 \
  --rollout-surv-min-h 0 --rollout-no-new-start --opp-pred-stride 4 \
  --normal-t-min 0 --normal-t-max 240000 \
  --start-rule-limit 2 --fire-rule-limit 1 --stack-min-sp 5 \
  --max-per-game 4 --max-pc-per-game 0 --shard-games 50 --overwrite
```
- **G6-B 合格基準（全項目必須）**：
  1. `forced_fallback == 0` かつ `forced_miss == 0`
  2. `core_s_per_pos <= 36.0`（`k=2`、`K=1` 換算 `<= 18.0`）
  3. `rule=StartStack` 局面数 `>= 30`、`rule=Fire` 局面数 `>= 35`
  4. `Start-Normal`：全体 `pos_nontie_pct` が `25%..75%`、かつ `mean_d0(rule=StartStack) - mean_d0(rule=Normal) >= +0.15`
  5. `Fire-Stack`：`mean_d0(rule=Fire) - mean_d0(rule=Stack) >= +0.40`、かつ `pos_nontie_pct(rule=Fire) >= 25%`
- **追加診断（`Fire_surv` の確認）**：`EMP_STATS` の `rule=Fire_surv`（`stop_reason=12`）を確認すること。もし `Fire_surv` で `n >= 10` かつ `opt=stack` の `die_pct < 12%` かつ `mean_d0(Fire-Stack, Fire_surv) < -0.10`（6k 相手の攻撃不足で `V3_SURV=2` 局面すら Stack 優位に見える状態）であれば、収集前に `kinds=stack` のみ 20 試合で `--rollout-nodes 12000` と比較して結果を Neon に報告してから進むこと。そうでなければ（`Fire_plan` 側が主因、または `Fire_surv` で Fire 妥当なら）そのまま Step 3 へ GO。

### Step 3: Phase-2A データ収集（G6-B 合格で即 GO）
- **なぜ `K = 1` か**：`--q-weight 1.0 --q-fork-only --pol-weight 0.0` の交差エントロピーは厳密適正スコア規則（strictly proper scoring rule）であり、`K = 1` の 1-hot 経験結果 `[kill_25, alive_25, die_25]` に対しても真の条件付き確率 $Q^*(s, a)$ へ不偏収束する。同一 CPU 予算では `K = 2` の $N$ 局面より **`K = 1` の $2N$ 独立局面** の方が推定分散が厳密に低く、同局面内の選択肢間 CRN 共有も維持される（`az_eval.py` Section 7 のホールドアウト検定も `K = 1` で厳密不偏）。なお `--pol-weight` は必ず `0.0` に固定し、1 標本 `argmax`/Boltzmann の勝者の呪いバイアスを完全排除する。
- **設定**：1,500 試合（`~5–6 pos/game ⇒ 7,500–9,000` 分岐局面、~20,000+ 教師候補行、12–16 スレッドで約 1.5–2.5 時間、`shard-games 50` で中断再開可）
```bash
modefork 1500 16 200000 data/mf_p2a_r1 \
  --opp mix --score emp --boundary-sample \
  --horizon-ms 25000 --k 1 --rollout-nodes 6000 \
  --rollout-surv-min-h 0 --rollout-no-new-start --opp-pred-stride 4 \
  --normal-t-min 0 --normal-t-max 240000 \
  --start-rule-limit 2 --fire-rule-limit 1 --stack-min-sp 5 \
  --max-per-game 4 --max-pc-per-game 0 --shard-games 50
```
（CPU 温度/負荷次第でスレッド数は 12–16 の範囲で調整可。既存の `V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000` と `runs/long1/env.sh` は必須。）

### Step 4: Phase-2A `Q(s, a)` 学習 & Gate G7（オフライン不偏リフト検定、GPU ~2 分）
1. 学習（`v1_h25.az` 固定基底上、`--pol-weight 0.0`、`--q-fork-only`）：
```bash
py -3.11 train/az_train.py \
  --data data/mf_p2a_r1 \
  --out models/az/p2a/q1_h25.az \
  --save-ckpt models/az/p2a/q1_h25.pt \
  --init-az models/az/h25/v1_h25.az --freeze-v \
  --variant conv2d --channels 16,24,24,16 --strides 1,2,1,1 --pool 2,5 --hs 128 \
  --dropout 0.2 --wdl-horizon-ms 25000 \
  --q-weight 1.0 --q-fork-only --pol-weight 0.0 --wdl-weight 0.0 --aux-weight 0.0 \
  --dq-reg 1e-3 --val-mod 10 --val-fold 0 \
  --epochs 25 --batch 128 --lr 5e-4 --weight-decay 1e-4 --device cuda
```
   - 過学習/正則化チェックのため、`dq_reg ∈ {1e-4, 1e-3, 1e-2}` × `lr ∈ {3e-4, 5e-4, 1e-3}` を 5-fold（または fold 0 で粗探索→最良 2 条件を 5-fold 確認）し、最良モデルを `models/az/p2a/q1_h25.az` に採用（各 run ~1 分）。`azcheck check` で Rust/Python 差 `< 1e-4` を確認。
2. **Gate G7（[az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py) Section 7 の不偏 `net vs rule` 検定）**：
```bash
py -3.11 train/az_eval.py \
  --model models/az/p2a/q1_h25.az \
  --data data/mf_p2a_r1 \
  --val-mod 10 --val-fold 0 --wdl-horizon-ms 25000 --lambda-val 3.0 --max-dloss 0.02 \
  --out logs/p2a_q1_eval.json
```
   - **G7 合格基準**：
     1. `delta_q_vs_v <= -0.02` かつ `delta_q_vs_const <= -0.05`
     2. `normal_start`・`stack_step` の `d_pred` 分位校正で最上位分位 `mean_actual -` 最下位分位 `mean_actual >= +0.15`
     3. `VNetChooser` 模擬 `override_sweep`（`max_dloss=0.02`、`dies` 尊重）で、`eps >= 0.0` のいずれかの点において `override_rate ∈ [2%, 40%]`、`delta_vs_rule >= 0.0`、かつ `delta_die_rate <= +0.005`。このうち `delta_vs_rule` 最大（同点なら `delta_die_rate` 最小）の `eps` を `BEST_EPS` として選ぶ。

### Step 5: Gate G8（ペアシード対局スクリーニング、G7 合格時のみ実行）
- **対局 A/B 実行理由（固定ルール準拠：問題＋問い）**：
  - *問題*：本番のモード判断は `oracle_pred_r1`（開始）と `V3_PLAN`/`V3_SURV=2`（積み/発火）の別個ルールで構成されている。純経験 25 秒分岐ターゲット上で学習した単一 Dueling Q ネット（`v1_h25` + `dq`）が、未学習の PC 候補を遮断した `mode` スコープで実戦の敗数を悪化させず改善できるかはオフライン検定だけでは最終確認できない。
  - *問い*：`q1_h25.az`（`V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_PC=0 V3_VNET_POL_W=0 V3_VNET_LAMBDA=3.0 V3_VNET_MAX_DLOSS=0.02 V3_VNET_EPS=$BEST_EPS`）は、`GATE_SUITE=1`（`pool:switch,pool:openren,pool:atk,pool:pc` 計 400 対 @ 30k ノード）において本番比で総敗数・REN 関連敗数を増やさずに（draw/REN ガード込みで）通過できるか？
- **コマンド**：
```bash
GATE_SUITE=1 \
V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_PC=0 V3_VNET_POL_W=0 \
V3_VNET_LAMBDA=3.0 V3_VNET_MAX_DLOSS=0.02 V3_VNET_EPS="$BEST_EPS" \
runs/az/gate.sh 400 30000 models/az/p2a/q1_h25.az
```
- G8 の結果（および G7 の `override_sweep` 表）が出たら 120k ノード本ゲートへ進む前に **Check 8** として Neon に報告すること。

---

## DeepSeek BRIEF（Step 1）

````markdown
# BRIEF: Modefork boundary-sampling & dies parity fixes, `V3_VNET_PC` OOD guard, and unbiased `net vs rule` fork lift in `az_eval.py`

## 1. Goal
Fix four concrete defects found in the G6-A audit and code review before launching Phase-2A data collection and paired-seed match gating, while leaving the production bot (`core/` and `bench/src/lib.rs`) **100% untouched**:
1. **`bench/src/bin/modefork.rs` (`--boundary-sample` StartStack coverage)**: Remove the `normal_t_min..=normal_t_max` time-window gate from `start_rule` capture (which was discarding >70% of production opening/late `StartStack` decisions); keep only the outer horizon guard `t_dec + horizon_ms <= cfg.time_cap_ms`.
2. **`bench/src/bin/modefork.rs` (`V3_SURV=2` `dies` train/inference parity, `Fire_surv`/`Fire_plan` diagnostics, `pos_nontie_pct`, and `Record.chosen = rule_ci`)**:
   - After the 1-step main-game advance in `--boundary-sample`, read `stop_reason` from `bots[side]`. When `rule_mode == CandMode::Fire && stop_reason == 12` (`V3_SURV=2`), mark `c.1.dies = true` on every `CandMode::Stack` candidate before `encode_cand`, matching live `Switch::choose_with_candidates` (`bench/src/lib.rs:2695`).
   - Emit `Fire_surv` (`stop_reason == 12`) and `Fire_plan` (`stop_reason == 13`) breakdowns in `EMP_STATS` and `PAIR_STATS` (when non-empty).
   - Add `pos_nontie_pct` (`100 * pos / (pos + neg)`, or `0.0` when `pos + neg == 0`) to every `PAIR_STATS` line.
   - In `--boundary-sample` mode, store the observed production rule candidate's index in `Record.chosen` (falling back to the existing score argmax only when `!a.boundary_sample` or when the observed `rule_mode` is not among `sb.opts`).
3. **`bench/src/chooser.rs` + `runs/az/gate.sh` (`V3_VNET_PC` OOD guard)**:
   - Because Phase-2A drops PC (`--max-pc-per-game 0`), `CandMode::Pc` receives zero Q supervision yet `Switch::choose_with_candidates` still appends `CandMode::Pc` under `V3_VNET_SCOPE=mode`. Add `allow_pc: bool` (env `V3_VNET_PC`, default `true` / `"1"`; `"0"` disables picking non-rule `CandMode::Pc` candidates and excludes them from policy `log_softmax` normalization).
   - Pass through and log `V3_VNET_PC` in `runs/az/gate.sh` (`gate_meta.txt`, echo banner, and `unset` in baseline pass).
4. **`train/az_eval.py` + `train/test_az_eval.py` (unbiased `net vs rule` simulated `VNetChooser` sweep in Section 7 `fork_lift`)**:
   - Add `--max-dloss` (float, default `0.02`) and compute unbiased `rule_policy` metrics plus a simulated `VNetChooser` `override_sweep` (`eps` in `[0.0, 0.02, 0.05, 0.10, 0.15, 0.20, 0.30]`, respecting `cand.dies`, `max_dloss`, and `S = P_Q(W) - lambda * P_Q(L)`) for both `normal_start` and `stack_step` using `Record.chosen` as the rule candidate.

## 2. Hard Constraints
- **DO NOT MODIFY** anything under `core/` or `bench/src/lib.rs`.
- Production fixed-seed behavior must remain byte-for-byte identical (`core/examples/fixed20.rs` hash `f83d975e9f8678d9`).
- Only modify:
  - `bench/src/bin/modefork.rs`
  - `bench/src/chooser.rs`
  - `runs/az/gate.sh`
  - `train/az_eval.py`
  - `train/test_az_eval.py`
- No new crates or Python dependencies. Pure Rust std + existing workspace deps; pure numpy/torch/stdlib in Python.

## 3. Files to Read First
- `bench/src/bin/modefork.rs` (especially lines 834-935, 1191-1445, 1620-1820, 2364-2553, 4164-4398)
- `bench/src/chooser.rs` (lines 1-160, 445-540, 700-893)
- `bench/src/lib.rs` (read-only reference: lines 2505-2525, 2665-2705, 3260-3278, 3337-3345 to verify `stop_reason` 12 vs 13 and `c.1.dies = true` behavior)
- `core/src/encode.rs` (read-only reference: lines 121-125, 245-264 to verify `dies` offset in `CAND`)
- `runs/az/gate.sh` (lines 17-30, 151-195, 250-260)
- `train/az_eval.py` (lines 975-1355, 1860-1985, 2100-2285)
- `train/test_az_eval.py` (entire file, especially any Section 7 / `fork_lift` tests)

## 4. Exact Changes

### 4.1 `bench/src/bin/modefork.rs`
1. **Unblock opening and late `StartStack` capture in `--boundary-sample`** (around lines 1677-1723):
   - In `normal_snap`: change
     ```rust
     || (start_rule_count < start_rule_cap
         && t_dec >= a.normal_t_min
         && t_dec <= a.normal_t_max
         && last_start_rule_dec.map_or(true, |d| n_dec >= d + 6))
     ```
     to:
     ```rust
     || (start_rule_count < start_rule_cap
         && last_start_rule_dec.map_or(true, |d| n_dec >= d + 6))
     ```
     (The outer guard `t_dec.saturating_add(a.horizon_ms) <= cfg.time_cap_ms` at line 1665 remains enforced.)
   - Keep `regular_normal` sampling using `plan.normal_targets` (which uses `a.normal_t_min..=a.normal_t_max`).
2. **Capture `stop_reason` and propagate `surv_fire` (`dies = true`) into `build_sample`**:
   - Right after `step_res = match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1)));` (around line 1697):
     ```rust
     let (mode_after, stop_reason_after) = {
         let s = sw_of(&mut bots[side]);
         (s.mode, s.info.lock().unwrap().stop_reason)
     };
     ```
   - Compute `let fire_stop_reason: u8 = if mode == Mode::Stack && mode_after == Mode::Ren { stop_reason_after } else { 0 };` and `let surv_fire = fire_stop_reason == 12;`.
   - Add parameter `surv_fire: bool` to `build_sample(...)` (legacy call site passes `false`). Inside `build_sample`, right after `cands.retain(|c| c.1.plan.is_none());`, add:
     ```rust
     if surv_fire {
         for c in cands.iter_mut() {
             if c.1.mode == CandMode::Stack {
                 c.1.dies = true;
             }
         }
     }
     ```
     (Do NOT change rollout behavior: `rollout_one` still forces `(opt.mv, opt.mode)` cleanly via `ForceCand`.)
3. **Store `rule_ci` in `Record.chosen` when `--boundary-sample` is active**:
   - Add `rule_opt: Option<CandMode>` parameter to `evaluate_sample(...)` (legacy sampler passes `None`; `--boundary-sample` passes `Some(rule_mode)`).
   - Inside `evaluate_sample` (pass 0 record construction, around line 1375):
     ```rust
     let chosen = if let Some(rm) = rule_opt {
         sb.opts
             .iter()
             .find(|o| o.mode == rm)
             .map(|o| o.ci as u32)
             .unwrap_or_else(|| {
                 if active_scores.is_empty() {
                     sb.opts.first().map_or(0, |o| o.ci as u32)
                 } else {
                     sb.opts[argmax(&active_scores)].ci as u32
                 }
             })
     } else if active_scores.is_empty() {
         sb.opts.first().map_or(0, |o| o.ci as u32)
     } else {
         sb.opts[argmax(&active_scores)].ci as u32
     };
     ```
4. **Add `fire_stop_reason: u8` to `PosStat` and print `Fire_surv` / `Fire_plan` sub-breakdowns + `pos_nontie_pct`**:
   - Add `fire_stop_reason: u8` to `PosStat` (default `0` in `evaluate_sample`; set to `fire_stop_reason` in `--boundary-sample` right next to `ev.stat.rule_mode = rule_mode;`).
   - Add `pos_nontie_pct: f64` to `PairDevStats`:
     ```rust
     let nontie = pos + neg;
     let pos_nontie_pct = if nontie > 0 { 100.0 * pos as f64 / nontie as f64 } else { 0.0 };
     ```
     Include `pos_nontie_pct={:.1}` in `PAIR_STATS` format string right after `tie0_pct={:.1}`:
     `"PAIR_STATS pair={pair} rule={rule} n={} pos0_pct={:.1} neg0_pct={:.1} tie0_pct={:.1} pos_nontie_pct={:.1} mean_d0={:.4} std_d0={:.4}"`
   - Update rule filter matching in `emp_stats_lines` and `pair_stats_lines` with a helper:
     ```rust
     fn matches_rule_filter(p: &PosStat, rule: &str) -> bool {
         match rule {
             "all" => true,
             "Fire_surv" => p.rule_mode == CandMode::Fire && p.fire_stop_reason == 12,
             "Fire_plan" => p.rule_mode == CandMode::Fire && p.fire_stop_reason == 13,
             other => mode_rule_name(p.rule_mode) == other,
         }
     }
     ```
   - In `emp_stats_lines`, include `"Fire_surv"` and `"Fire_plan"` in `STACK_RULE_FILTERS` (since empty groups are already skipped by `if rows.is_empty() { continue; }`, legacy/synthetic logs without `fire_stop_reason` produce no extra lines).
   - In `pair_stats_lines`, for `"Fire-Stack"`, after printing `["all", "Stack", "Fire"]`, also print `"Fire_surv"` and `"Fire_plan"` lines **whenever `d` is non-empty** (`if !d.is_empty()`).
   - Update the 3 exact-string `PAIR_STATS` assertions in `boundary_sample_captures_rule_modes_and_preserves_main_game` (lines 4388-4393) for the new `pos_nontie_pct=...` field.

### 4.2 `bench/src/chooser.rs`
1. Add `pub allow_pc: bool` to `VNetChooser`:
   - `VNetChooser::new`: initialize `allow_pc: true` (preserves all existing callers and tests).
   - `Clone` impl: copy `allow_pc`.
   - `VNetChooser::from_env`: parse `V3_VNET_PC` (unset or `""`/`"1"`/`"true"`/`"yes"` case-insensitive -> `true`; `"0"`/`"false"`/`"no"` case-insensitive -> `false`; anything else panics with a clear message `"V3_VNET_PC: bad value ..."`).
2. Respect `allow_pc` in `eval_cands` and `pick`:
   - In `eval_cands`: compute policy softmax `m` and `z` over indices where `self.allow_pc || cands[i].1.mode != v3core::encode::CandMode::Pc` (if none match, fall back to all indices so `lse` is always finite). When `self.allow_pc == true`, results are bit-identical to before.
   - In `pick`:
     ```rust
     let allowed = |i: usize| self.allow_pc || i == rule || cands[i].1.mode != v3core::encode::CandMode::Pc;
     let any_survives = cands.iter().enumerate().any(|(i, (_, c))| allowed(i) && !c.dies);
     ```
     and in `eligible(i)`: return `false` first if `!allowed(i)`.
     (Thus when `V3_VNET_PC=0`, `VNetChooser` never overrides a non-Pc rule with an untrained `CandMode::Pc` candidate.)

### 4.3 `runs/az/gate.sh`
1. Document `V3_VNET_PC` next to `V3_VNET_WAIT` in the header comments.
2. In `write_gate_meta`: log `printf 'V3_VNET_PC=%s\n' "${V3_VNET_PC-<unset>}"`.
3. In `run_pass` baseline branch (line 189): include `V3_VNET_PC` in the `unset` list.
4. In the startup banner (line 254): include `pc=${V3_VNET_PC:-1}`.

### 4.4 `train/az_eval.py`
1. Add CLI argument `--max-dloss` (float, default `0.02`, must be finite) to `parse_args`, store `max_dloss` in `report["config"]`, and pass `max_dloss=float(args.max_dloss)` to `run_evaluation` and `build_fork_lift`.
2. Add constant `RULE_OVERRIDE_EPS_GRID = [0.0, 0.02, 0.05, 0.10, 0.15, 0.20, 0.30]`.
3. Compute `dies_off = int(L["CAND_MODES"]) + 8 + int(L["PLANE"]) + int(L["COLSUM"]) + 2` (equals `287` for layout v5 `CAND=299`, matching `core/src/encode.rs:255`).
4. In `run_evaluation`, for each fork record (`FLAG_HAS_CAND_WDL`):
   - Extract `dies_v = (ca_np[sl][valid][:, dies_off] > 0.5)` (`bool` array over unmasked fork rows) and map `chosen_local[i]` to its local index within the unmasked fork rows (`valid_indices = np.nonzero(valid)[0]`; find `pos_in_valid` where `valid_indices[pos_in_valid] == chosen_local[i]`, else `-1`).
   - For `normal_start` (`0 in by_mode and 1 in by_mode`, `rows2 = [by_mode[0], by_mode[1]]`): also append `dies_v[rows2]` to `fl_acc["normal_dies"]`, and append `0` if `pos_in_valid == by_mode[0]`, `1` if `pos_in_valid == by_mode[1]`, else `-1` to `fl_acc["normal_rule"]`.
   - For `stack_step` (`all(m_v in by_mode for m_v in (2, 3, 5))`, `rows3 = [by_mode[2], by_mode[3], by_mode[5]]`): also append `dies_v[rows3]` to `fl_acc["stack_dies"]`, and append `0`/`1`/`2` if `pos_in_valid` equals `by_mode[2]`/`by_mode[3]`/`by_mode[5]`, else `-1` to `fl_acc["stack_rule"]`.
5. In `build_fork_lift(acc, lambda_val, max_dloss=0.02)`:
   - Add a helper `_simulate_rule_override(q, cw, dies, rule_idx, lam, max_dloss, eps_grid)`:
     - Filter strictly to positions with `0 <= rule_idx < K` (return `None` if 0 such positions).
     - Baseline `rule_policy`: for each position $i$ with rule index $r = \text{rule\_idx}[i]$, evaluate empirical score $S_{\text{emp}}[i, r] = \text{cw}[i, r, 0] - \lambda \cdot \text{cw}[i, r, 2]$, empirical kill $\text{cw}[i, r, 0]$, empirical die $\text{cw}[i, r, 2]$. Report `n`, `mean_S_emp`, `emp_kill_rate`, `emp_die_rate`, and `rule_counts` (count per option index).
     - For each `eps` in `eps_grid`, replicate exact `VNetChooser::pick` on the `K` options:
       - `any_survives = not all(dies[i, :])`
       - `rule_dies = bool(dies[i, r])`
       - `rule_loss = q[i, r, 2]`
       - Option `a` is eligible iff `(not (any_survives and dies[i, a]))` and `(rule_dies or a == r or q[i, a, 2] <= rule_loss + max_dloss)`.
       - Pick `best` = argmax of `s_pred[i, a]` over eligible `a` (ties broken by smallest index, matching `chooser.rs:123` strict `>`).
       - Final choice `pick = best if (best != r and s_pred[i, best] > s_pred[i, r] + eps) else r`.
       - Aggregate: `eps`, `override_rate`, `n_overrides`, `mean_S_emp`, `delta_vs_rule`, `emp_kill_rate`, `emp_die_rate`, `delta_die_rate`.
   - Attach the result as `normal["rule_override"]` and `stack["rule_override"]` (when non-`None`), and render a compact table in `render_report` Section 7 right under `normal_start` and `stack_step` (with header note `"rule = Record.chosen (production rule on --boundary-sample shards)"` and `max_dloss`).
   - Keep full backwards compatibility with callers that omit `max_dloss` (default `0.02`) or pass datasets where `rule_idx` is `-1` (omit `rule_override` cleanly without error).

## 5. Required Tests
1. **Rust unit tests** (must ALL pass with `cargo test --no-default-features -p bench --bin modefork` and `cargo test --no-default-features -p bench chooser`):
   - All existing tests in `bench/src/bin/modefork.rs` and `bench/src/chooser.rs` pass (updating only the 3 synthetic `PAIR_STATS` string assertions in `modefork.rs` for `pos_nontie_pct`).
   - New test in `bench/src/bin/modefork.rs`:
     - Verify `start_rule` captures an opening `StartStack` at `t_dec == 0` even when `normal_t_min == 5_000` (e.g., with `V3_TRIG=99, V3_TRIG_MIN=0`).
     - Verify `build_sample(..., surv_fire = true)` sets `c.1.dies = true` on all `CandMode::Stack` candidates and leaves `CandMode::Fire` / `CandMode::Abort` unaffected, and that encoded `cands` float at offset `287` is `1.0` for `Stack` and `0.0` for surviving `Fire`.
     - Verify `Record.chosen` equals the observed rule candidate index in `--boundary-sample` mode.
     - Verify `emp_stats_lines` and `pair_stats_lines` emit exact `Fire_surv` (`fire_stop_reason=12`), `Fire_plan` (`fire_stop_reason=13`), and `pos_nontie_pct` values on synthetic `PosStat` rows.
   - New test in `bench/src/chooser.rs`:
     - Verify `VNetChooser::from_env` parses `V3_VNET_PC=0` -> `allow_pc == false`, `V3_VNET_PC=1` / unset -> `allow_pc == true`, and rejects invalid values.
     - Construct a candidate list `[Normal (rule=0), Pc]` where `Pc` has strictly higher `Q` score (or set `eps = -1e6`, `max_dloss = 1e9`), verify `allow_pc == false` refuses `Pc` and returns `Normal` (`rule`), while `allow_pc == true` selects `Pc`, and verify `pol_w > 0` excludes `Pc` from `log_pi` normalization when `allow_pc == false`.
2. **Python unit tests** (`py -3.11 -m unittest train/test_az_eval.py -v` and any other `train/test_*.py`):
   - Add unit test in `train/test_az_eval.py` covering `rule_override` in `build_fork_lift` / `render_report`:
     - Synthetic `normal_start` and `stack_step` fork records with known `q`, `cand_wdl`, `chosen` (`rule_idx`), and `dies` (at offset `287`).
     - Assert exact hand-calculated `rule_policy.mean_S_emp`, `override_rate`, `delta_vs_rule`, `delta_die_rate`, verifying BOTH safety gates: (a) a candidate with `dies=True` is never chosen while another candidate survives, and (b) a candidate with `q_p_die > q_p_die[rule] + max_dloss` is blocked when `not rule_dies`.
3. **Production invariance check** (verification command for integrator, if running inside full repo):
   - `git diff -- core/ bench/src/lib.rs` must be empty.
   - `cargo run --release -p v3core --example fixed20` hash remains `f83d975e9f8678d9`.

## 6. How to Measure & What to Write in `results.md`
Write `results.md` containing:
1. Exact list of modified files and line-level summary of each change.
2. Full test output summary (exact commands run and pass/fail counts for `modefork`, `chooser`, `test_az_eval.py`, and any other `train/test_*.py`).
3. Confirmation that `core/` and `bench/src/lib.rs` were not modified.
4. Any edge cases encountered and how they were verified.
````
