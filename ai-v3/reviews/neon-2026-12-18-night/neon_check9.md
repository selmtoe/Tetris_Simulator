## Check 9 判定（Neon）

### 1. オフライン Gate G2A 判定：**PASS（GO → Phase-2A 選抜対局へ進む）**

[p2a_r1_train.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/p2a_r1_train.log) と [mf_p2a_r1.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/mf_p2a_r1.log)（1,500試合 / 8,606局面 / `forced_fallback=0`, `forced_miss=0`）、および [p2a_r1_eval_stage1_dloss0.02.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/p2a_r1_eval_stage1_dloss0.02.log) を検証した結果、Check 8 で設定した全基準を通過した。

1. **`delta_q_vs_v < -0.005`（PASS）**
   - Stage 1: `q_ce=0.5665` vs `v_only_ce=0.8013`（**`-0.2348`**、`vs_const=-0.2440`）
   - Stage 2: `q_ce=0.5609` vs `v_only_ce=0.7801`（**`-0.2191`**、`vs_const=-0.2495`）
   - 700試合プレビュー（[p2a_preview700.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/p2a_preview700.log)）からのデータ量スケーリングも健全（Stage 1 で `fork_top1 0.7062 → 0.7309`、`rule_Normal` 内の `StartStack AUC_K 0.6965 → 0.7856`、`stack_step rule_override +0.0238 → +0.0378`）。

2. **`normal_start`（および `stack_step`）キャリブレーション単調性（PASS）**
   - Stage 2 `normal_start`（`n=427`）10分位: bin 0 (`-0.651`) → bin 4 (`+0.279`) まで完全単調、上位 bin 6–9 は `+0.651, +0.857, +0.857, +0.714`（K=1 の bin 内 SE ≈ 0.19 の範囲内）。5分位まとめは `-0.384 → +0.012 → +0.221 → +0.754 → +0.786` で完全単調、`threshold_sweep` の `mean_d_emp_taken` も `+0.454 → +0.648` で完全単調。
   - `by_rule` で本番ルール層内でも有意な識別（Stage 2: `rule_Normal r=+0.2452, StartStack AUC_K=0.8069 / AUC_D=0.8031`、`rule_StartStack r=+0.1789`）があり、単なるルール模倣ではない。
   - `stack_step` の `Fire-Stack` 5分位も完全単調（Stage 2: `-1.133 → -1.067 → -0.522 → -0.256 → -0.011`）。

3. **`rule_override delta_vs_rule >= 0`（PASS）**
   - Stage 2（`max_dloss=0.08`）は全 `eps` (`0.00..0.30`) で `normal_start` が **`+0.0023..+0.0117` かつ `delta_die_rate=+0.0000`**、`stack_step` が **`+0.0067..+0.0400` かつ `delta_die_rate=-0.0067..-0.0044`**（死亡率低下）。
   - Stage 1 も `max_dloss=0.02` では `normal_start +0.0023..+0.0117` (`delta_die_rate=+0.0000`)、`stack_step +0.0133..+0.0444` (`delta_die_rate=-0.0089..-0.0067`)。

4. **`--ablate-plane all` キル基準（PASS、ただし1点留保あり）**
   - Stage 2 で 24×10 盤面プレーンをゼロ化すると `q_ce` が `+0.1250`（`stack_step` で `+0.1710`）悪化。分布シフトの影響を受けない順位指標（AUC）でも **`Fire AUC_K -0.2172`** (`0.9651 → 0.7479`)、**`Stack AUC_K -0.0832`**、**`Stack AUC_D -0.0505`**、**`StartStack AUC_D -0.0494`**（`rule_Normal` 内で **`-0.0997`**）と大きく低下し、`normal_start rule_override` (`eps=0.00`) も `+0.0117 → +0.0023` に崩れる。2D盤面を使わないキル基準には該当しない。
   - **留保（正直な弱点）**: `StartStack AUC_K` だけは `-0.0172`（Stage 1 では `-0.0082`）と低下が小さい。開始時のキル予測は依然 `colsum + Tools` への依存が強いため、将来の Phase 2B 設計に向けて Step 0 で `me`/`opp`/`cand` 個別 ablation（GPU 約7秒）を追加確認する。

5. **Stage 2 の Phase-1 Gate G5 非退行（PASS）**
   - `eval_stage2_p1.json` (`n=21,292`): `wdl_ce=0.3158` (`vs_const -0.1551`, `vs_heur -0.0828`), `loss_auc=0.8801`, `win_auc=0.9023`, `died20_auc=0.9275`。

---

### 2. 採用モデル：**`models/az/p2a/r1/v2a_stage2.az`（Stage 2）**

Stage 1 と比較して Stage 2 を第一採用とする根拠（[eval_stage1_fork.json](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/az/p2a/r1/eval_stage1_fork.json) vs [eval_stage2_fork.json](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/az/p2a/r1/eval_stage2_fork.json)）：
- 候補評価の主要指標が軒並み改善：`q_ce 0.5665 → 0.5609`、`stack_step q_soft_ce 0.5492 → 0.5370`、`fork_top1 0.7309 → 0.7469`（`normal_start 0.5527 → 0.5878`）、`normal_start net_argmax 0.0609 → 0.0726`。
- `normal_start` の死亡リスク抑制が本質的に高い：Stage 1 は `max_dloss=0.08` で `delta_die_rate=+0.0047`（+2死）を出したのに対し、Stage 2 は `max_dloss=0.08` のまま全 `eps` で `delta_die_rate=+0.0000` かつ `+0.0117` の lift を達成。
- 2D 盤面依存の健全性：Stage 1 は `ablate-plane all` で `normal_start rule_override` がむしろ上がってしまった（`0.0000 → +0.0070`）が、Stage 2 は `+0.0117 → +0.0023` と正しく低下しており、共有 Conv2D トランクの微調整が `cand.after` 盤面読解に効いている。
- 唯一の弱みである `StartStack AUC_D` 低下（`0.8006 → 0.7646`）は `V3_VNET_MAX_DLOSS` と `V3_VNET_EPS` の安全側設定で抑え込む。

---

### 3. 実対局に向けた重要リスク2点とパラメータ決定

コードと統計を確認した結果、対局前に必ず対処すべき点が2つある。

1. **【必須修正】`V3_VNET_PC=0` を必ず指定する**
   - [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2539-L2543)（`choose_with_candidates`）は `Mode::Normal` で `pc::plan_now` が成立すると `CandMode::Pc` 候補を追加し、[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L69-L79) は `V3_VNET_PC` 未指定時にデフォルト **`1`（許可）** となる。
   - [train_phase2a.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/train_phase2a.sh#L680) が出力した gate コマンドにも `V3_VNET_PC=0` が抜けているが、`mf_p2a_r1` は **`pc_positions=0` で `CandMode::Pc` を1件も学習していない完全な OOD** である。そのまま回すと未知候補を誤爆しうるため、必ず **`V3_VNET_PC=0`** を付ける。

2. **【最重要リスク】`Fire_plan → Stack` の多手先延ばし罠（1-step deviation vs 実戦）**
   - `mf_p2a_r1` の `rule=Fire_plan` (`n=1,451`) では `opt=stack`（kill 39.1%, die 3.4%, mean_S +0.290）が `opt=fire`（kill 32.0%, die 6.5%, mean_S +0.125）を大きく上回り、ネットは `stack_step` の 98% で `Stack` を最上位に置く。
   - ただし `modefork` の `opt=stack` は「**1手だけ Stack に遅らせ、次手以降は本番 `V3_PLAN` が発火する**」ロールアウトであり、実戦で毎手 `VNetChooser` が介入すると状況が変わる。さらに [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2645) では `V3_PLAN=1` 下で `V3_MAXH=20`（`reason==2`）が無効化されており、`fire_now` を上書きし続けた場合の最終ストッパーは `V3_SURV=2`（`reason==12`, `dies=true`）と `max_pieces=60` のみになる。
   - Stage 2 の `Fire-Stack` 5分位を見ると、最危険上位20%（bin 4）の平均予測差は `S_pred(Fire) - S_pred(Stack) = -0.0917`（＝ `Stack` が `+0.092` 優勢）。
     - **`EPS=0.00` は不採用**：bin 4 まで上書きして `Fire_plan` の **93%（139/150）** を止め続け、`V3_SURV=2` 崖まで先延ばししてトップアウトする危険が高い。
     - **`EPS=0.15` を第一設定とする**：`0.092 < 0.15` のため危険度が bin 4 に入れば本番 `V3_PLAN` の発火を通し、明確な早撃ち（`Fire_plan` の約54%、`81/450`）だけを平均1〜2手遅らせる（`modefork` の1手遅らせ前提に最も整合）。オフライン lift も `stack_step +0.0356`（ピークの約9割、`delta_die -0.0067`）、`normal_start +0.0070`（`delta_die 0.0000`）を保つ。
     - **`EPS=0.10` は条件付き第二設定**：オフライン lift ピーク（`normal_start +0.0117`, `stack_step +0.0400`）だが `Fire_plan` 上書き率 71%。Step 1 (`EPS=0.15`) が `PASS_TIE_OR_TREND` かつ Stack 中死亡の悪化がない場合にのみ試す。

3. **`V3_VNET_MAX_DLOSS` の決め方（Step 0 の GPU 5秒確認で確定）**
   - Stage 1 では `0.08 → 0.02` が `normal_start` の死亡増加をゼロ化（`+0.0047 → 0.0000`）し `delta_vs_rule` も改善した（`stack_step` は `P_Q(die|Stack) < P_Q(die|Fire)` のため `0.02` でも一切ブロックされず完全同一）。
   - Stage 2 はまだ `max_dloss=0.02 / 0.04` の評価ログが無いため、対局直前に GPU 5秒で `az_eval.py` を回し、次の確定ルールで `MAX_DLOSS` を1つに決める：
     - `max_dloss=0.02` で `normal_start` (`eps=0.15`) が `delta_vs_rule >= +0.005` かつ `n_overrides >= 12` かつ `delta_die_rate <= 0` → **`0.02`**
     - 満たさない場合、`max_dloss=0.04` で同条件を満たす → **`0.04`**
     - どちらも満たさない → **`0.08`**（`+0.0070`, `n_overrides=21`, `delta_die_rate=0.0000` 確認済み）

---

### 4. 次の実行手順・コマンド・合格基準

新規 DeepSeek コード作業は不要（既存の `VNetChooser` / `gate.sh` で完結。本番ボットは一切変更しない）。以下の順で実行する。

#### Step 0：GPU 軽量事前確認（計約15秒・CPU負荷ほぼゼロ）
```bash
# 1) Stage 2 の MAX_DLOSS 確定用（0.02 / 0.04）
py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data data/mf_p2a_r1 \
  --val-mod 10 --device cuda --lambda-val 3.0 --max-dloss 0.02 --wdl-horizon-ms 25000 \
  --out models/az/p2a/r1/eval_stage2_dloss0.02.json > logs/p2a_r1_eval_stage2_dloss0.02.log 2>&1

py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data data/mf_p2a_r1 \
  --val-mod 10 --device cuda --lambda-val 3.0 --max-dloss 0.04 --wdl-horizon-ms 25000 \
  --out models/az/p2a/r1/eval_stage2_dloss0.04.json > logs/p2a_r1_eval_stage2_dloss0.04.log 2>&1

# 2) Phase-2B 設計向けの盤面別 ablation 診断（me / opp / cand）
for plane in me opp cand; do
  py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data data/mf_p2a_r1 \
    --val-mod 10 --device cuda --lambda-val 3.0 --max-dloss 0.08 --wdl-horizon-ms 25000 \
    --ablate-plane "$plane" --out "models/az/p2a/r1/eval_stage2_ablate_${plane}.json" \
    > "logs/p2a_r1_eval_stage2_ablate_${plane}.log" 2>&1
done
```

#### Step 1：重量CPU Run 1 — Phase-2A 選抜対局 #1（400 pairs @ 30k, `EPS=0.15`, 所要 ~25–35分）
- **対局実施理由（固定ルール：問題＋問い）**：
  - **問題**：オフライン G2A は通過したが、`modefork` は1手介入（1-step deviation）評価であり、実戦の毎手介入時に `Fire_plan → Stack` の多手先延ばしによる Stack 中トップアウトや、学習分布外の序盤 `t<5s` 誤介入が起きないかは実対局でしか検証できない。
  - **問い**：`v2a_stage2.az`（`V3_VNET_SCOPE=mode`, `V3_VNET_PC=0`, `V3_VNET_EPS=0.15`, `V3_VNET_MAX_DLOSS=<Step0確定値>`）は、`pool:switch` 相手の 30k ノード同シード対局 400試合で、本番 Switch に対して負け数（総負け・REN関連負け・Stack中トップアウト）を増やさずに改善できるか？
- **実行コマンド**（`SEED=3100000` は学習シード `200000` / `2000000` と非重複の**選抜専用シード**；本確認 120k / `GATE_SUITE=1` では必ず別の新規シードを使う）：
```bash
SEED=3100000 THREADS=16 OUT_DIR=runs/az/out/p2a_r1_s2_30k_e015 \
V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_POL_W=0 V3_VNET_PC=0 \
V3_VNET_LAMBDA=3.0 V3_VNET_EPS=0.15 V3_VNET_MAX_DLOSS=<Step0確定値> \
runs/az/gate.sh 400 30000 "models/az/p2a/r1/v2a_stage2.az" pool:switch \
> logs/gate_p2a_r1_s2_30k_e015.log 2>&1
```
- **追加集計（必須・[gate_stats.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate_stats.py#L77-L83) 補完）**：`gate_stats.py` の `is_ren_loss` は `mode_end == 1`（Stack 中死亡）を REN 負けに含めないため、`base_games.csv` と `cand_games.csv` から以下を1表で出して Check 10 に添付すること：
  - 負け試合（`result == -1`）の `mode_end` 別件数（`0=Normal`, `1=Stack`, `2=Ren`, `3=Done`）
  - 全試合平均の `starts`, `aborts`, `max_ren`, `time_ms`

- **Step 1 合格基準（負け数のみ判定・固定ルール準拠）**：
  - ハード条件：`cand L <= base L`、`cand REN_L <= base REN_L`、`draw_rate delta <= +0.08`、`REN starts ratio >= 0.50`（[gate.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/gate.sh) / `gate_stats.py` の `PASS_*`）
  - 追加安全診断：`cand` の `mode_end == 1`（Stack中死亡）増加が `<= +2` 試合

#### Step 2：条件付き重量CPU Run 2（実行条件あり）
- **Step 1 が `PASS_STRONG`（`cand L < base L` かつ片側 McNemar `p < 0.05`、全ハード条件通過）**：
  → **Step 2 は実行せず即座に Check 10 報告**（120k + `GATE_SUITE=1` の本確認へ進む）。
- **Step 1 が `PASS_TIE_OR_TREND`（`cand L <= base L`、全ハード条件通過、`p >= 0.05`）かつ `mode_end == 1` 増加 `<= +2`**：
  → 同一選抜シード `SEED=3100000` で **`V3_VNET_EPS=0.10`**（オフライン lift ピーク）を1本だけ実行し、`EPS=0.15` と直接ペア比較して Check 10 に両方報告する：
  - **問い**：`EPS=0.15 → 0.10` で介入率を上げたとき、Stack 中トップアウトを増やさずに負け数削減幅（`b - c`）が拡大するか？
```bash
SEED=3100000 THREADS=16 OUT_DIR=runs/az/out/p2a_r1_s2_30k_e010 \
V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_POL_W=0 V3_VNET_PC=0 \
V3_VNET_LAMBDA=3.0 V3_VNET_EPS=0.10 V3_VNET_MAX_DLOSS=<Step0確定値> \
runs/az/gate.sh 400 30000 "models/az/p2a/r1/v2a_stage2.az" pool:switch \
> logs/gate_p2a_r1_s2_30k_e010.log 2>&1
```
- **Step 1 が `FAIL`（`cand L > base L`、`cand REN_L > base REN_L`、ガード違反、または `mode_end == 1` 増加 `>= +3`）**：
  → **Step 2 は実行せず、`V3_STACK_CLEARPEN=10` もまだ起動せず、即座に Check 10 報告**。`mode_end` 内訳と `starts`/`aborts`/`max_ren` から敗因（Stack 先延ばし vs Normal 開始誤爆 vs 序盤 OOD）を切り分けた上で、次手（`Normal`/`Stack` 分離検証か、`V3_STACK_CLEARPEN=10` 衛生 A/B か、Phase 2B への切替か）を Check 10 で決定する。

### 5. Check 10 で報告してほしい項目
1. Step 0 の `eval_stage2_dloss{0.02,0.04}` の `rule_override` 表、決定した `MAX_DLOSS`、および `--ablate-plane {me,opp,cand}` の主要指標（`q_ce`, `StartStack AUC_K/D`, `Stack AUC_K/D`, `Fire AUC_K/D`）。
2. Step 1（および実行した場合は Step 2）の `summary.txt` 全文、`gate_meta.txt`、および `mode_end` 別負け内訳＋平均 `starts`/`aborts`/`max_ren`/`time_ms`。
