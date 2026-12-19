### 結論（Verdict）

**G6-R2 監査は FAIL → 2,000 試合の本収集（~5.7 時間）は NO-GO（保留）。**
また、**現時点で DeepSeek のコード改修（N6）はまだ出さない。**

理由は「bar (2) の `nonren` 比率 26.4% 不達」だけではない。Check 12 の事実訂正（R1 も既に `--opp mix` 40/20/25/15 だった）と G6-R2 ログ（[mf_p2a_r2_audit.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/mf_p2a_r2_audit.log)）を R1 ログ（[mf_p2a_r1.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/mf_p2a_r1.log)）および Check 11 スイート結果（[check11.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/reviews/neon-2026-12-18-night/check11.md)）と突合すると、**単純に相手比率を 50/50 にして 6 時間かけて R2 を集め直しても、Check 11 と同じ失敗を繰り返すリスクが極めて高い**ことが分かった。

まず既存モデル `models/az/p2a/r1/v2a_stage2.az` と N5 済みの凍結バイナリ（`run/abortfork-6f533d56cc3a.exe`、`OVERRIDES` 出力あり）および既存 `data/mf_p2a_r2_audit` を使い、**コード変更ゼロ・合計 ~15〜20 分の切り分け診断**を実行して真因を確定する。その上で次の Check 13 にて、R2 収集設計（必要なら N6 改修込み）と推論方針を一発で決める。

---

### 1. 事実整理と問題の本質（なぜ今 6 時間収集へ進まないか）

#### (A) bar (2) FAIL の直接原因（試合長によるポジション数バイアス）
- [modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L1623-L1634) の `opp_spec_for("mix", seed)` は**試合数比** 40/20/25/15（`ren` 55% / `nonren` 45%）。
- ところが `OPP_COUNTS` の**ポジション数**は `switch=235 (52.6%)`, `openren=94 (21.0%)`, `atk=82 (18.3%)`, `prod=36 (8.1%)`（`ren` 73.6% / `nonren` 26.4%）。1 試合あたり換算で `switch/openren` は **~7.3–7.8 局面/試合**、`atk` は **~4.1**、`prod` は **~2.25** と 3 倍以上の偏りが生じている。
- 原因は2つ：
  1. `pool:prod` / `pool:atk` 戦は約 42–56% が開幕 REN 一発（15–20 秒）で決着するため、`--early-start-prob 0.25` と `--normal-t-min 5000` の下で `normal_start` がほぼ取れず、`stack_step` も開幕 1 回分しか取れない。
  2. 一方 `switch` / `openren` 戦は平均 ~220 秒続き、`boundary_sample`（[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L1728-L1940)）の 4 上限（`normal_limit=3`, `start_rule_cap=2`, `stack_limit=3`, `fire_rule_cap=2`）が独立に全部埋まって最大 10 局面/試合まで回収される。

#### (B) より深刻な発見：R2 監査のラベル構造自体が R1 とほぼ同じで、Check 11 失敗の 3 候補要因が未分離
R1 が既に `--opp mix` だった事実に加え、R1 と G6-R2 の `PAIR_STATS` / `EMP_STATS` を並べて見ると次の通りほぼ一致している：

| スライス | R1 `mean_d0` | G6-R2 `mean_d0` | 注目点 |
|---|---:|---:|---|
| `Start-Normal` (`rule=Normal`) | -0.2966 | -0.3533 | ほぼ同水準（`rule=StartStack` は +0.5044 → +0.2658 に緩和） |
| `Fire-Stack` (`rule=Fire`) | **-0.1807** | **-0.1729** | **R1 と完全同水準で `Stack > Fire`** |
| うち `nonren` `rule=Fire` (n=42) | — | **-0.2143** | `stack` kill 73.8% / **die 0.0%** vs `fire` kill 52.4% / **die 0.0%** |
| `nonren` `stack_step` 全体 (n=70) | — | **die 0.0%** | `stack`/`fire` ともに 70 局面で **死亡 0 回** |
| `Fire_surv` (n=11) | -0.6531 | -0.6364 | `V3_SURV=2` 発火局面ですら `Stack > Fire` |

一方で Check 10/11 の実戦では、`v2a_stage2.az`（`SCOPE=mode, LAMBDA=3.0, EPS=0.15, MAX_DLOSS=0.04`）は次の挙動を示した：
1. **全 5 相手で「REN 中の死亡（`mode_end == 2`）」が約 5 倍に激増**（`switch` 5→31、`openren` 3→21、`prod` 1→12、`pc` 6→18、`atk` 3→7；計 **18 → 89**）。`openren` は総敗戦 -26 なのに REN 敗戦 29→36 で FAIL になった。
2. **`prod` / `pc` で引き分けが激減し、敗戦が増加**（`prod`: 154/35/11 → 168/4/28、draw -31 / loss +17、starts 1.91→3.52；`pc`: 143/32/25 → 160/3/37、draw -29 / loss +12、starts 1.81→3.10）。しかも `0–30 s` の敗戦はほぼ変わらず（`prod` 2→3、`atk` 0→2、`pc` 7→8）、悪化の大半は **`> 30 s` の中終盤**に集中した。

ここから、Check 11 失敗の真因候補は以下の 3 つに絞られる（かつ **どれが主因かで R2 と改修の設計が根本から変わる**）：
- **仮説 1（1 ステップ `Fire → Stack` フォークの累積バイアス）**：[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L1066-L1140) の `stack_step` は `rule=Fire` 局面で `opt=stack` を「**1 手だけ**積んで次手から本番 `V3_PLAN` が即発火する」条件で評価しているため、`Stack` が `Fire` を常に上回る（R1 val で `rule=Fire` 150 局面中 81 局面 = 54% を `Fire→Stack` へ上書き）。しかし実戦では毎手ネットが呼ばれるため `Fire→Stack→Stack→...` が連鎖し、`V3_SURV=2` ギリギリまで積みすぎて全相手で `mode_end=Ren` 死が 5 倍化した（`normal_start` には `--normal-skip-n 6` / `--rollout-no-new-start` があるのに、`stack_step` には相当するコミット窓がない）。
- **仮説 2（推論目的関数 `lambda=3.0, max_dloss=0.04` と「敗戦のみで評価・引き分けは悪化でない」ルールの不整合）**：[chooser.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/chooser.rs#L117-L143) で `max_dloss=0.04` を許すと、本番の試合敗戦率が 4–6% しかない `prod`/`atk` に対して、1 回の `N→SS` 上書きごとに最大 +4% の 25 秒死亡リスク増を許容して「安全な引き分け」を「勝ち or 敗戦」に変えてしまう（中終盤に何十手も `Normal` が続くため `starts/game` が 1.91→3.52 まで膨らむ）。
- **仮説 3（データ分布シフト：`t >= 30 s` と `nonren` の不足、および `rollout_nodes=6000` での `nonren` 弱体化）**：R1 は 84% が `t < 30 s` かつ `nonren` が少なく、`prod`/`atk` の中終盤の死亡リスクを過小評価している。また `nonren stack_step` で `die=0.0%` なのは「開幕 `t<30s` 偏り」か「6k ノードでの `prod`/`atk` 弱体化」かを確認する必要がある。

---

### 2. 次のアクション（コード変更なし・計 ~15〜20 分の切り分け診断）

以下の **Step 1（GPU オフライン評価 + 監査データ集計、~15 秒）** と **Step 2（30k ペア対局アブレーション 4 アーム + ベースライン、`pool:switch` と `pool:prod` の各 100 試合 = 計 1,000 試合、~15 分）** を実行し、Check 13 として報告すること。**6 時間収集はまだ開始しない。**

#### Step 1：オフライン診断（~15 秒、GPU）
既存 `v2a_stage2.az` を N5 で追加された `by_clock` / `by_opp_group` / `transitions` 付きで未見の `data/mf_p2a_r2_audit`（全 447 局面）と `data/mf_p2a_r1` 検証分割で評価し、加えて `data/mf_p2a_r2_audit` の `(opp_group × clock<30s/>=30s × kind)` クロス集計を出す。

```bash
cd ai-v3

# 1a) Check 11 推論設定 (lambda=3.0, max_dloss=0.04) で未見 R2 監査データを層別評価
py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data data/mf_p2a_r2_audit --all-records \
  --wdl-horizon-ms 25000 --lambda-val 3.0 --max-dloss 0.04 --device cuda \
  --out models/az/p2a/r1/eval_on_r2audit_l3_d0.04.json > logs/eval_r1s2_on_r2audit_l3_d0.04.log 2>&1

# 1b) 敗戦重視設定 (lambda=10.0, max_dloss=0.0) で未見 R2 監査データを層別評価
py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data data/mf_p2a_r2_audit --all-records \
  --wdl-horizon-ms 25000 --lambda-val 10.0 --max-dloss 0.0 --device cuda \
  --out models/az/p2a/r1/eval_on_r2audit_l10_d0.00.json > logs/eval_r1s2_on_r2audit_l10_d0.00.log 2>&1

# 1c) 敗戦重視設定 (lambda=10.0, max_dloss=0.0) で R1 検証分割を評価（Step 2 Arm C/D の eps 決定用）
py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data data/mf_p2a_r1 --val-mod 10 \
  --wdl-horizon-ms 25000 --lambda-val 10.0 --max-dloss 0.0 --device cuda \
  --out models/az/p2a/r1/eval_stage2_l10_d0.00.json > logs/p2a_r1_eval_stage2_l10_d0.00.log 2>&1

# 1d) data/mf_p2a_r2_audit の (opp_group x clock x kind) クロス集計（nonren stack_step die=0% の原因確認）
py -3.11 - <<'PY'
import sys, numpy as np
sys.path.insert(0, "train")
import az_data
ds = az_data.open_dataset("data/mf_p2a_r2_audit", valid_only=True)
N = len(ds)
b = ds.fetch_batch(np.arange(N, dtype=np.int64))
flags = ds.flags.astype(np.uint64)
tags = (flags >> 12) & 0x7
t_ms = ds.t_ms
cands = b["cands"]; cw = b["cand_wdl"]; owner = b["owner"]; chosen_row = b["chosen_row"]
opp_names = {1:"switch", 2:"prod", 3:"atk", 4:"openren", 0:"unknown"}
mode_names = {0:"Normal", 1:"StartStack", 2:"Stack", 3:"Fire", 5:"Abort"}
from collections import defaultdict
per_opp = defaultdict(lambda: [0, 0])  # [n, ge30]
cell = defaultdict(lambda: defaultdict(lambda: [0, 0.0, 0.0]))  # (grp,clk,kind,rule) -> mode -> [n, k, d]
for i in range(N):
    tag = int(tags[i]); grp = "ren" if tag in (1, 4) else "nonren"
    clk = "ge30" if t_ms[i] >= 30000 else "lt30"
    per_opp[opp_names.get(tag, str(tag))][0] += 1
    per_opp[opp_names.get(tag, str(tag))][1] += int(t_ms[i] >= 30000)
    sl = np.where(owner == i)[0]
    vm = cw[sl, 0] >= 0.0
    if not np.any(vm): continue
    rows = sl[vm]
    modes = np.argmax(cands[rows, :7], axis=1)
    kind = "normal_start" if (0 in modes and 1 in modes) else "stack_step"
    cr = int(chosen_row[i])
    rmode = int(np.argmax(cands[cr, :7])) if cr >= 0 else -1
    rname = mode_names.get(rmode, str(rmode))
    for r, m in zip(rows, modes):
        mname = mode_names.get(int(m), str(int(m)))
        for rk in ("all", rname):
            e = cell[(grp, clk, kind, rk)][mname]
            e[0] += 1; e[1] += float(cw[r, 0]); e[2] += float(cw[r, 2])
print("PER_OPP:")
for k in ("switch", "openren", "prod", "atk"):
    n, g = per_opp[k]
    print(f"  {k:<8} n={n:3d} ge30={g:3d} ({(100*g/n if n else 0):.1f}%)")
print("CROSS_TAB (grp, clk, kind, rule):")
for key in sorted(cell):
    grp, clk, kind, rk = key
    if rk != "all" and not (kind == "stack_step" and rk == "Fire") and not (kind == "normal_start" and rk == "Normal"):
        continue
    parts = []
    for mn, (n, k, d) in sorted(cell[key].items()):
        parts.append(f"{mn}:n={n},K={100*k/n:.1f}%,D={100*d/n:.1f}%")
    print(f"  {grp:<6} {clk:<4} {kind:<12} rule={rk:<6} | " + " ; ".join(parts))
ds.close()
PY
```

#### Step 2：30k ペア対局アブレーション（問題・質問の説明込み、~15 分）

- **問題（Problem）**：`v2a_stage2.az`（`SCOPE=mode, LAMBDA=3.0, EPS=0.15, MAX_DLOSS=0.04`）は `pool:switch` で敗戦 -79（188→109）と大幅改善した一方、`pool:prod`（11→28）・`pool:atk`（8→22）・`pool:pc`（25→37）で敗戦増、全 5 相手で `mode_end=Ren` 敗戦が 5 倍化した。また Check 11 は `OVERRIDES` 出力実装前のバイナリだったため、どの上書き（`N→SS` / `SS→N` / `Fi→St` / `St→Fi`）が利得と悪化を生んだか未観測。
- **質問（Question）**：
  1. `mode_start` 単独（Arm A）と `mode_stack` 単独（Arm B）に分離したとき、`pool:switch` の大勝と `pool:prod` の悪化・`mode_end=Ren` 敗戦激増はそれぞれどちらの責任か？（`OVERRIDES` 実数込み）
  2. 推論目的関数を「敗戦重視・死亡率悪化禁止」（`LAMBDA=10.0, MAX_DLOSS=0.0`）に変えた場合、フル `mode`（Arm C）および `mode_start` 単独（Arm D）で `pool:prod` の敗戦増が消え、`pool:switch` の改善は残るか？
- **設定**：`run/abortfork-6f533d56cc3a.exe`（凍結・`OVERRIDES` 対応）、30k ノード（`own30$TH`）、新規共通シード `SEED0=3300000`、各相手 100 ペア（`pool:switch`, `pool:prod`）、16 スレッド。ベースライン 1 回（200 試合）＋候補 4 アーム（各 200 試合）＝ **計 1,000 試合**。
- **Arm C / Arm D の `EPS` 決定規則（Step 1c の結果から機械的に決定）**：
  - デフォルト `EPS_L10=0.15`。
  - もし Step 1c（[p2a_r1_eval_stage2_l10_d0.00.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/p2a_r1_eval_stage2_l10_d0.00.log)）の `normal_start` `rule_override` で `eps=+0.15` の `n_overrides < 5` なら、`{0.10, 0.05, 0.00}` の中で `normal_start` の `n_overrides >= 5` となる最大の `eps` を `EPS_L10` に採用する（`0.00` でも `< 5` なら `0.00` を採用し事実を報告）。

```bash
cd ai-v3
source runs/long1/env.sh
BIN=./run/abortfork-6f533d56cc3a.exe
ME="own30$TH"
W="models/az/p2a/r1/v2a_stage2.az"
OUT="runs/az/out/diag_r1_30k"
SEED0=3300000
GAMES=100
THREADS=16
EPS_L10=0.15   # Step 1c の上記規則で必要時のみ 0.10 / 0.05 / 0.00 へ変更

mkdir -p "$OUT/base" "$OUT/armA_start_l3" "$OUT/armB_stack_l3" "$OUT/armC_mode_l10" "$OUT/armD_start_l10"

# Base pass (1回のみ、V3_VNET* 全て unset)
for OPP in pool:switch pool:prod; do
  SLUG="${OPP#pool:}"
  ( unset V3_VNET V3_VNET_SCOPE V3_VNET_WAIT V3_VNET_POL_W V3_VNET_MAX_DLOSS V3_VNET_LAMBDA V3_VNET_EPS V3_VNET_PC
    "$BIN" "$ME" "$OPP" "$GAMES" "$SEED0" 0 "$THREADS" 1 0 \
      "$OUT/base/${SLUG}_rows.csv" "$OUT/base/${SLUG}_games.csv" > "$OUT/base/${SLUG}.log" 2>&1 )
done

run_arm() {
  local NAME="$1" SCOPE="$2" LAM="$3" EPS="$4" MD="$5"
  for OPP in pool:switch pool:prod; do
    local SLUG="${OPP#pool:}"
    ( export V3_VNET="$W" V3_VNET_SCOPE="$SCOPE" V3_VNET_LAMBDA="$LAM" V3_VNET_EPS="$EPS" \
             V3_VNET_MAX_DLOSS="$MD" V3_VNET_POL_W=0 V3_VNET_WAIT=0 V3_VNET_PC=0
      "$BIN" "$ME" "$OPP" "$GAMES" "$SEED0" 0 "$THREADS" 1 0 \
        "$OUT/$NAME/${SLUG}_rows.csv" "$OUT/$NAME/${SLUG}_games.csv" > "$OUT/$NAME/${SLUG}.log" 2>&1 )
    py -3.11 runs/az/gate_stats.py "$OUT/base/${SLUG}_games.csv" "$OUT/$NAME/${SLUG}_games.csv" \
      --json "$OUT/$NAME/${SLUG}_stats.json" > "$OUT/$NAME/${SLUG}_summary.txt"
  done
}

run_arm armA_start_l3  mode_start  3.0  0.15       0.04
run_arm armB_stack_l3  mode_stack  3.0  0.15       0.04
run_arm armC_mode_l10  mode       10.0  "$EPS_L10" 0.0
run_arm armD_start_l10 mode_start 10.0  "$EPS_L10" 0.0
```

---

### 3. Check 13 での報告項目と判断基準（Bars）

Check 13 では以下を報告すること：
1. **Step 1**：
   - `1a` / `1b` の `by_clock`（`lt30` vs `ge30`）・`by_opp_group`（`ren` vs `nonren`）ごとの `per_action`（`predK/empK/AUC_K`, `predD/empD/AUC_D`）および `rule_override`（`eps=+0.15` と採用 `EPS_L10` の `delta_vs_rule`, `delta_die_rate`, `transitions=`）。
   - `1c` の `normal_start` / `stack_step` `rule_override` と採用した `EPS_L10`。
   - `1d` の `PER_OPP` と `CROSS_TAB` 全行。
2. **Step 2**：
   - `base` および 4 アーム × 2 相手（`pool:switch`, `pool:prod`）の：`W/D/L`, `baseL → candL`, `baseRENL → candRENL`, `p_one`, `starts/game`, `aborts/game`, `avg time_s`, 敗戦 `mode_end` 内訳（0/1/2）、`0–30 s` vs `> 30 s` の敗戦数、および各ログ末尾の `OVERRIDES ...` 行。

#### Check 13 での分岐基準（事前定義）
- **分岐 1（`mode_stack` の 1 手フォーク累積が主因と確定）**：Arm B（`mode_stack`）で `Fi→St` が大量発生し、`pool:prod` 敗戦増または両相手での `mode_end=2` 敗戦激増を再現、一方 Arm A（`mode_start`）は `mode_end=2` がほぼ増えない。
  → R2 収集前に **`modefork.rs` の `stack_step` コミット窓改修（`opt=stack` 時に数手 `plan.fire_now` を抑止し、連鎖積みの実リスクをラベル化）**、および `mode_start` 単独での早期ゲート検証へ進む。
- **分岐 2（推論の敗戦重視化が有効）**：Arm C または Arm D が **`pool:prod` で `candL <= baseL` かつ `candRENL <= baseRENL`** を満たし、同時に **`pool:switch` で `candL < baseL`（改善幅 ≥ 5 敗減、REN 敗戦増なし）**。
  → まずその設定を既存 `v2a_stage2.az` で 4 相手フルスイート（`openren/atk/pc/prod`）へ回し、実戦ゲート通過可否を確認した上で R2 を設計する。
- **分岐 3（`ge30` / `nonren` 分布シフト・6k ノード弱体化が主因）**：Step 1a で `ge30` または `nonren` の `AUC_D < 0.70` または `predD << empD` が顕著、かつ Step 1d で `nonren` の `ge30` `stack_step` 自体がほぼゼロ（または `ge30` でも `die=0%` で 6k ロールアウト非対称が濃厚）。
  → **相手別収集（`--opp pool:switch / openren / prod / atk` の明示配分、または `modefork` への `--opp-weights` + `stack_step` / `--opp-rollout-nodes` 改修の N6 BRIEF）** を Check 13 で確定し、80 試合監査（`nonren` 40–60%、`ge30` 確保）を通過させてから R2 本収集に入る。

*(今回はコード改修なしのため DeepSeek BRIEF は発行しない。)*
