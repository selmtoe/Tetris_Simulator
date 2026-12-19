### 結論（Verdict）

* **Track A（Phase-2A R1 `Arm C` 120k 確認ゲート・独立 4 相手 × 200 対 = 800 対、`SEED0=3400000`）**：Check 14 で定めた **全 4 合格基準を圧倒的に PASS**（[gate15_r1_120k_summary.txt](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/gate15_r1_120k_summary.txt)）。
  * **4 相手総合（800 対）**：総敗数 **`115 → 67`（`-48` 敗 = `-41.7%`、`b=86, c=38`、片側 McNemar `p_one = 9.726e-6 < 0.01`）**、REN 関連敗数 **`55 → 36`（`-19`、`-34.5%`）**、Stack 中死亡 `mode_end==1` は **`0 → 0`**（800 対でゼロ）。
  * **全 4 独立相手すべてで総敗数・REN 関連敗数の両方が改善（悪化 0 相手）**：
    * 対 `pool:switch`（200 対）：**`PASS_STRONG`**、`66 → 34`（`-32`、`p_one = 0.000314`）、`RENL 26 → 14`（`-12`、`p_one = 0.0365`）
    * 対 **`pool:strong`（120k 等予算非 REN 強敵、200 対）**：**`PASS_STRONG`**、`19 → 11`（`-8`、`p_one = 0.03841`）、`RENL 8 → 6`（`-2`）
    * 対 `pool:atk`（200 対）：`PASS_TIE_OR_TREND`、`9 → 7`（`-2`）、`RENL 4 → 3`（`-1`）
    * 対 **`pool:pc`（学習未見 OOD 相手、200 対）**：`PASS_TIE_OR_TREND`、`21 → 15`（`-6`、`p_one = 0.1051`）、`RENL 17 → 13`（`-4`）
  * **非 REN 3 相手合算（`strong + atk + pc`, 600 対）だけでも統計的有意な敗数削減**：**`49 → 33`（`-16` = `-32.7%`、`b=28, c=12`、`p_one = 0.008295`、`p_two = 0.01659`）**、`RENL 29 → 22`（`-7`）、`me2 10 → 9`。
* **Track B（Job N6、コミット `a451c8936761`）**：**統合・本番不変性を完全確認済み**（`cargo test --release --workspace` 165/165 PASS、Python テスト全 PASS、`fixed20` ハッシュ `f83d975e9f8678d9`、`swfixed` `env.sh` 下 20/20 一致、`pool:openren` が `env.sh` 下で `pool:switch` と明確に分離・`firstREN 5.6s / renClr 7.1s`、凍結バイナリ 4 本生成済み；[results.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-night-N6/results.md)）。
* **Check 14 PASS 分岐に基づく次ステップ（新規 DeepSeek コード作業なし・重量 CPU ジョブは厳密に直列 1 本ずつ）**：
  1. **【Run 1・先行短時間：~15–20 分 CPU + ~10 秒 GPU】** 凍結 `run/modefork-a451c8936761.exe` を使い、N6 新機能（`--opp-weights` + `Arm C` オンポリシー DAgger `--policy-vnet` / `--policy-rollout` + `--max-per-stack 2`）による **Phase-2A R2 80 試合監査（`G6-R2b`）** と GPU `az_eval.py` 診断を実行する。
  2. **【Run 2・Run 1 完了後に直列実行：~3–4 時間 CPU】** 凍結 `run/abortfork-a451c8936761.exe` を使い、N6 で新規利用可能になった **等予算 120k REN ミラー `pool:switch120` と修正済み早期発火 `pool:openren` の 120k 最終裏取り（各 200 対 = 400 対、`SEED0=3400000`）** を実行し、全 6 独立相手・1,200 対の 120k 検証を完結させる。

---

### 1. Track A 120k 確認ゲート判定表（Check 14 基準との照合）

| Check 14 合格基準 | 要求値 | 実測値（[gate15_r1_120k_summary.txt](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/gate15_r1_120k_summary.txt) / 各 `stats.json`） | 判定 |
|---|---|---|---|
| **1. 4 相手総合（800 対）** | `candL < baseL`, `p_one < 0.01`, `candRENL <= baseRENL` | **`L 115→67 (-48)`**, `b=86, c=38`, **`p_one = 9.726e-6`**, **`RENL 55→36 (-19)`**, `W 597→663 (+66)`, `D 88→70 (-18)` | **PASS** |
| **2. 対 `pool:switch`（200 対）** | `gate_stats` `PASS_STRONG` (`p_one<0.05`, `RENL<=base`, `d_draw<=+0.08`, `renRatio>=0.50`) | **`PASS_STRONG`**: **`L 66→34 (-32)`**, `p_one=0.000314`, **`RENL 26→14 (-12)`** (`p_one=0.0365`), `d_draw=-0.050`, `renRatio=0.897` ([switch/stats.json](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/p2a_r1_armC_120k/switch/stats.json)) | **PASS** |
| **3. 対非 REN 3 相手合算（`strong+atk+pc`, 600 対）** | `candL <= baseL`, `candRENL <= baseRENL` | **`L 49→33 (-16)`**, `b=28, c=12`, **`p_one=0.008295`**, **`RENL 29→22 (-7)`**, `W 486→510 (+24)` | **PASS** |
| **4. 個別安全枠（全 4 相手、各 200 対）** | `d_draw<=+0.08`, `renRatio>=0.50`, `dL<=+2` (`p_worse>=0.15`), `dRENL<=+2`, 総 `me1` 増 `<=+3` | 全 4 相手で `dL < 0`（`-32 / -8 / -2 / -6`）・`dRENL < 0`（`-12 / -2 / -1 / -4`）・`d_draw <= -0.005`・`renRatio >= 0.897`・`p_worse = 1.0`・総 `me1: 0 → 0` | **PASS** |

* **所見（なぜ 120k でさらに強く安定したか）**：
  * `<=30s / >30s` の両時間帯で敗戦が減少（`switch`: `17/49 → 8/26`、`strong`: `3/16 → 4/7`、`pc`: `11/10 → 7/8`）。
  * `OVERRIDES` は暴走せず盤面適応的に機能している（例：未見 `pool:pc` に対して `SS->N=18`, `St->Fi=28` と他相手より安全側介入が増えており、単調な `Fi->St` 固定ではない）。
  * N6 実装（[modefork.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/modefork.rs#L1720-L2145), [pool.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/pool.rs#L108-L152), [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2120-L2145), [azdata.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/azdata.rs#L42-L60), [az_eval.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/az_eval.py#L67-L73)）もコード確認済みで問題なし。なお `--policy-vnet` オンポリシー対局時に `VNetChooser` が `Fire→Stack` を上書きした場合、`ov_rule_mode` により `rule_mode == CandMode::Fire`（および `Record.chosen`）は正確に復元される一方、`fire_stop_reason` は `0` になる（`Fire_surv` は `dies=true` により上書きされないため正確、`Fire_plan` 集計のみ非上書き `Fire` の部分集合になる点だけ Check 16 読解時に留意する）。

---

### 2. 次のアクション（直列 2 ステップ・コード変更なし）

**1 重 CPU ジョブ規則を厳守し、必ず Run 1 完了後に Run 2 を開始すること。**

#### Run 1（先行・~15–20 分 CPU + ~10 秒 GPU）：Phase-2A R2 80 試合監査（`G6-R2b`）
* **設計要点（Check 12–14 の知見をすべて反映）**：
  1. **相手重み `--opp-weights "switch=25,openren=15,strong=25,atk=20,prod=15"`**：`pool:pc` は学習禁止規則に従い除外（0%）。`Arm C` オンポリシー下では `switch` の平均試合時間が短縮（`249s → 149s`）する点と、`pool:strong`（120k 本戦圧で中終盤の非 REN 危険局面を生成）の投入を見込み、ポジション数ベースで **`ren 45–50% / nonren 50–55%`** を狙う。
  2. **真の閉ループ DAgger（`--policy-vnet models/az/p2a/r1/v2a_stage2.az --policy-scope mode --policy-lambda 10.0 --policy-eps 0.15 --policy-max-dloss 0.0 --policy-game-prob 0.75 --policy-rollout`）**：
     * 本戦 75% を `Arm C` 軌道（`Fi→St` 多手先延ばし後の深い Stack 状態を含む）、25% を本番ルール軌道で収集。
     * `--policy-rollout` と `--rollout-no-new-start` の併用により、ロールアウト内の `Mode::Stack` を **`Arm C` 自身の閉ループ方策**で継続し、`Q^{\pi_1}(s,a)` の真の積みすぎリスクをラベル化する（`Mode::Normal` の不要な新規開始は `no_new_start` で抑止）。
  3. **`--max-per-stack 2`**：従来の `--max-per-stack 1` では `Arm C` が `Fire→Stack` を上書きして 6 手以上さらに積んだ先の**深い 2 回目の `Fire` 境界**を二度とサンプルできない。`--max-per-stack 2`（既設の間隔 `n_dec >= d + 6` / `sp >= s + 3` は維持）とすることで、多手 `Fi→St` 連鎖後の危険境界と単一サイクル非 REN 戦の `stack_step` の双方を回収する。
  4. **新規シード `2095000`**（R1 `2000000..`・旧監査 `2090000..`・将来 R2 本収集 `2100000..`・全ゲート `3100000+` と完全非重複）。

以下を `ai-v3/runs/az/audit16_r2b.sh` として保存・実行すること：

```bash
#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

source runs/long1/env.sh
unset V3_VNET V3_VNET_SCOPE V3_VNET_LAMBDA V3_VNET_EPS V3_VNET_MAX_DLOSS V3_VNET_POL_W V3_VNET_WAIT V3_VNET_PC
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000

OUT="data/mf_p2a_r2b_audit"
LOG="logs/mf_p2a_r2b_audit.log"
rm -rf "$OUT"
mkdir -p "$OUT" logs

echo "=== [G6-R2b audit] start $(date '+%F %T') ===" | tee "$LOG"
./run/modefork-a451c8936761.exe 80 16 2095000 "$OUT" \
  --me "own30#theta=runs/tune5/theta_snap_0850.json;ren=20" \
  --opp-weights "switch=25,openren=15,strong=25,atk=20,prod=15" \
  --policy-vnet "models/az/p2a/r1/v2a_stage2.az" \
  --policy-scope mode --policy-lambda 10.0 --policy-eps 0.15 --policy-max-dloss 0.0 \
  --policy-game-prob 0.75 --policy-rollout \
  --score emp --k 1 --horizon-ms 25000 --rollout-nodes 6000 \
  --rollout-pred-stride 4 --opp-pred-stride 4 --rollout-surv-min-h 0 --rollout-no-new-start \
  --normal-skip-n 6 --max-pc-per-game 0 --boundary-sample \
  --max-per-game 6 --start-rule-limit 2 --fire-rule-limit 2 --max-per-stack 2 \
  --early-start-prob 0.25 --normal-t-min 5000 --late-normal-min-t 30000 --normal-t-max 240000 \
  --stack-min-sp 5 --rand-stack-sp --shard-games 40 >> "$LOG" 2>&1
echo "=== [G6-R2b audit] modefork done rc=$? $(date '+%F %T') ===" | tee -a "$LOG"

# GPU offline eval of R1 Arm C on the new closed-loop DAgger audit set (~5s)
py -3.11 train/az_eval.py --model models/az/p2a/r1/v2a_stage2.az --data "$OUT" --all-records \
  --wdl-horizon-ms 25000 --lambda-val 10.0 --max-dloss 0.0 --device cuda \
  --out models/az/p2a/r1/eval_on_r2b_audit_l10_d0.00.json \
  > logs/eval_r1s2_on_r2b_audit_l10_d0.00.log 2>&1

# Opponent / clock / stack-depth cross-tab (~2s)
py -3.11 - "$OUT" <<'PY' | tee logs/audit16_r2b_crosstab.txt
import sys, numpy as np
from collections import defaultdict
sys.path.insert(0, "train")
import az_data

ds = az_data.open_dataset(sys.argv[1], valid_only=True)
N = len(ds)
b = ds.fetch_batch(np.arange(N, dtype=np.int64))
flags = ds.flags.astype(np.uint64)
tags = (flags >> 12) & 0x7
t_ms = ds.t_ms
state = b["state"]
cands = b["cands"]; cw = b["cand_wdl"]; owner = b["owner"]; chosen_row = b["chosen_row"]
opp_names = {1:"switch", 2:"prod", 3:"atk", 4:"openren", 5:"strong", 0:"unknown"}
mode_names = {0:"Normal", 1:"StartStack", 2:"Stack", 3:"Fire", 5:"Abort"}

per_opp = defaultdict(lambda: [0, 0])
cell = defaultdict(lambda: defaultdict(lambda: [0, 0.0, 0.0]))
sp_cell = defaultdict(lambda: defaultdict(lambda: [0, 0.0, 0.0]))

for i in range(N):
    tag = int(tags[i])
    grp = "ren" if tag in (1, 4) else "nonren"
    clk = "ge30" if t_ms[i] >= 30000 else "lt30"
    oname = opp_names.get(tag, str(tag))
    per_opp[oname][0] += 1
    per_opp[oname][1] += int(t_ms[i] >= 30000)
    sl = np.where(owner == i)[0]
    vm = cw[sl, 0] >= 0.0
    if not np.any(vm): continue
    rows = sl[vm]
    modes = np.argmax(cands[rows, :7], axis=1)
    kind = "normal_start" if (0 in modes and 1 in modes) else "stack_step"
    cr = int(chosen_row[i])
    rmode = int(np.argmax(cands[cr, :7])) if cr >= 0 else -1
    rname = mode_names.get(rmode, str(rmode))
    sp = int(round(float(state[i, 748]) * 20.0))
    spb = "sp>=12" if sp >= 12 else "sp<12"
    for r, m in zip(rows, modes):
        mname = mode_names.get(int(m), str(int(m)))
        for rk in ("all", rname):
            e = cell[(grp, clk, kind, rk)][mname]
            e[0] += 1; e[1] += float(cw[r, 0]); e[2] += float(cw[r, 2])
            if kind == "stack_step":
                se = sp_cell[(grp, spb, rk)][mname]
                se[0] += 1; se[1] += float(cw[r, 0]); se[2] += float(cw[r, 2])

print(f"TOTAL_RECORDS={N}")
print("PER_OPP:")
for k in ("switch", "openren", "strong", "atk", "prod", "unknown"):
    n, g = per_opp[k]
    print(f"  {k:<8} n={n:3d} ({(100*n/N if N else 0):5.1f}%)  ge30={g:3d} ({(100*g/n if n else 0):5.1f}%)")
print("CROSS_TAB (grp, clk, kind, rule):")
for key in sorted(cell):
    grp, clk, kind, rk = key
    if rk != "all" and not (kind == "stack_step" and rk == "Fire") and not (kind == "normal_start" and rk == "Normal"):
        continue
    parts = [f"{mn}:n={n},K={100*k/n:.1f}%,D={100*d/n:.1f}%" for mn, (n, k, d) in sorted(cell[key].items())]
    print(f"  {grp:<6} {clk:<4} {kind:<12} rule={rk:<6} | " + " ; ".join(parts))
print("STACK_DEPTH_TAB (grp, sp_bucket, rule):")
for key in sorted(sp_cell):
    grp, spb, rk = key
    if rk not in ("all", "Fire", "Stack"):
        continue
    parts = [f"{mn}:n={n},K={100*k/n:.1f}%,D={100*d/n:.1f}%" for mn, (n, k, d) in sorted(sp_cell[key].items())]
    print(f"  {grp:<6} {spb:<6} rule={rk:<5} | " + " ; ".join(parts))
ds.close()
PY
```

---

#### Run 2（Run 1 完了後に直列実行・~3–4 時間 CPU）：Phase-2A R1 `Arm C` 120k 最終裏取り（`pool:switch120` + 修正済み `pool:openren`）
* **対局 A/B の根拠（固定ルール：問題＋問い）**
  * **問題（Problem）**：Track A（[gate15_r1_120k_summary.txt](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/gate15_r1_120k_summary.txt)）で `Arm C` は 120k 独立 4 相手 800 対に完全勝利（`L 115→67, p_one=9.73e-6`）したが、N6 以前には検証できなかった重要 2 相手が残っている：(1) Track A の `pool:switch` は 30k ノード相手であり、**等予算 120k 同士の REN ミラー（`pool:switch120`）** での優位幅と安全性が未確認、(2) N6 で `enforce_target=true`（燃料 8 段早期発火）に修正された**本物の早期発火相手 `pool:openren`** に対し、`Arm C` の `Fi→St` 先延ばしが早撃ちラッシュに狩られないか未確認。
  * **問い（Question）**：凍結 N6 バイナリ `run/abortfork-a451c8936761.exe`・120k ノード・`SEED0=3400000`・各 200 対（計 400 対）において、`Arm C`（[v2a_stage2.az](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/az/p2a/r1/v2a_stage2.az), `SCOPE=mode, LAMBDA=10.0, EPS=0.15, MAX_DLOSS=0.0, POL_W=0, WAIT=0, PC=0`）は、等予算 `pool:switch120` および修正済み `pool:openren` の双方に対して総敗数・REN 関連敗数・Stack 中死亡を悪化させず優位を保てるか？
* **早期撤退ガード**：`pool:switch120` が重度悪化（`dL >= +6`、`dRENL >= +6`、`p_worse < 0.05`、`d_draw > +0.08`、または `renRatio < 0.50`）した場合のみ `openren` を省いて停止する（それ以外は両方完走させ、Track A の 4 相手と合わせた全 6 独立相手 1,200 対の統合表を出力する）。

以下を `ai-v3/runs/az/gate16_r1_120k_ext.sh` として保存し、**Run 1 完了後に**実行すること：

```bash
#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

BIN=./run/abortfork-a451c8936761.exe
W="models/az/p2a/r1/v2a_stage2.az"
OUT="runs/az/out/p2a_r1_armC_120k_ext"
PREV="runs/az/out/p2a_r1_armC_120k"
SEED0=3400000
GAMES=200
NODES=120000
THREADS=16

mkdir -p "$OUT" logs
OPPS=("pool:switch120" "pool:openren")
COMPLETED=()
STOP_REASON=""

for OPP in "${OPPS[@]}"; do
  SLUG="${OPP#pool:}"
  ODIR="$OUT/$SLUG"
  echo "=== [120k ext gate] opponent=$OPP games=$GAMES seed0=$SEED0 out=$ODIR ($(date '+%F %T')) ==="
  rc=0
  GATE_BIN="$BIN" SEED="$SEED0" THREADS="$THREADS" OUT_DIR="$ODIR" \
  V3_VNET_SCOPE=mode V3_VNET_LAMBDA=10.0 V3_VNET_EPS=0.15 \
  V3_VNET_MAX_DLOSS=0.0 V3_VNET_POL_W=0 V3_VNET_WAIT=0 V3_VNET_PC=0 \
  runs/az/gate.sh "$GAMES" "$NODES" "$W" "$OPP" > "$OUT/${SLUG}_gate.log" 2>&1 || rc=$?
  if [ "$rc" -ge 2 ]; then
    echo "ERROR: gate.sh failed with rc=$rc on $OPP (see $OUT/${SLUG}_gate.log)" >&2
    exit "$rc"
  fi
  COMPLETED+=("$SLUG")

  if [ "$SLUG" = "switch120" ]; then
    STOP_MSG="$(py -3.11 - "$ODIR/stats.json" <<'PY'
import json, sys
sys.path.insert(0, "runs/az")
import gate_stats as gs
with open(sys.argv[1]) as f: st = json.load(f)
b, c, L = st["base"], st["cand"], st["losses"]
dL = c["L"] - b["L"]
dR = c["ren_losses"] - b["ren_losses"]
d_draw = st["delta"]["draw_rate"]
ren_ratio = (c["ren_starts_per_game"] / b["ren_starts_per_game"]) if b["ren_starts_per_game"] > 0 else 1.0
p_worse = gs.binom_ge(L["b"] + L["c"], L["c"]) if L["c"] > L["b"] else 1.0
reasons = []
if dL >= 6: reasons.append(f"switch120 dL({dL:+d}) >= +6")
if dR >= 6: reasons.append(f"switch120 dRENL({dR:+d}) >= +6")
if p_worse < 0.05: reasons.append(f"switch120 p_worse({p_worse:.4g}) < 0.05 (b={L['b']},c={L['c']})")
if d_draw > 0.08: reasons.append(f"switch120 d_draw({d_draw:+.4f}) > +0.08")
if ren_ratio < 0.50: reasons.append(f"switch120 renRatio({ren_ratio:.3f}) < 0.50")
if reasons: print("; ".join(reasons))
PY
)"
    if [ -n "$STOP_MSG" ]; then
      STOP_REASON="$STOP_MSG"
      echo "EARLY STOP after switch120: $STOP_REASON" >&2
      break
    fi
  fi
done

py -3.11 - "$OUT" "$PREV" "$STOP_REASON" "${COMPLETED[@]}" <<'PY' | tee logs/gate16_r1_120k_ext_summary.txt
import hashlib, os, sys
sys.path.insert(0, "runs/az")
import gate_stats as gs

out, prev, stop_reason = sys.argv[1], sys.argv[2], sys.argv[3]
ext_opps = sys.argv[4:]

def ov_line(odir):
    p = os.path.join(odir, "cand.log")
    if not os.path.exists(p): return "OVERRIDES (no log)"
    with open(p, "r", errors="replace") as f:
        for line in reversed(f.readlines()):
            if line.startswith("OVERRIDES "):
                return line.strip()
    return "OVERRIDES total=0"

def breakdown(rows):
    ls = [r for r in rows if r["result"] == -1]
    me = [sum(1 for r in ls if r["mode_end"] == m) for m in (0, 1, 2)]
    le30 = sum(1 for r in ls if r["time_ms"] <= 30000)
    gt30 = sum(1 for r in ls if r["time_ms"] > 30000)
    st = sum(r["starts"] for r in rows) / len(rows)
    ab = sum(r["aborts"] for r in rows) / len(rows)
    ts = sum(r["time_ms"] for r in rows) / len(rows) / 1000.0
    return me, le30, gt30, st, ab, ts

def sorted_md5(path):
    with open(path, "r") as f:
        lines = sorted(line.strip() for line in f if line.strip())
    return hashlib.md5("\n".join(lines).encode()).hexdigest()

print("================ Phase-2A R1 Arm C vs base @ 120k EXT (SEED0=3400000, 200 pairs/opp, N6 bin) ================")
if stop_reason:
    print(f"EARLY_STOP: {stop_reason}")

all_pairs = {}
for opp in ext_opps:
    odir = os.path.join(out, opp)
    br = gs.load_games(os.path.join(odir, "base_games.csv"))
    cr = gs.load_games(os.path.join(odir, "cand_games.csv"))
    pairs = gs.pair_rows(br, cr)
    all_pairs[opp] = pairs
    ev = gs.evaluate(pairs)
    b, c, L = ev["base"], ev["cand"], ev["losses"]
    bme, ble, bgt, bst, bab, bts = breakdown(br)
    cme, cle, cgt, cst, cab, cts = breakdown(cr)
    p_worse = gs.binom_ge(L["b"] + L["c"], L["c"]) if L["c"] > L["b"] else 1.0
    print(f"[{opp:<9}] {ev['verdict']:<17} base={b['W']:3d}/{b['D']:2d}/{b['L']:2d} cand={c['W']:3d}/{c['D']:2d}/{c['L']:2d} "
          f"(dL={c['L']-b['L']:+3d} b={L['b']:2d} c={L['c']:2d} p_one={L['p_one_sided_improvement']:.4g} p_two={L['p_two_sided']:.4g} p_worse={p_worse:.4g}) "
          f"RENL={b['ren_losses']:2d}->{c['ren_losses']:2d}({c['ren_losses']-b['ren_losses']:+3d}) "
          f"st={bst:.2f}->{cst:.2f} ab={cab:.2f} t={bts:.0f}s->{cts:.0f}s")
    print(f"            loss_me0/1/2: base={bme[0]}/{bme[1]}/{bme[2]} cand={cme[0]}/{cme[1]}/{cme[2]} | "
          f"<=30s/>30s: base={ble}/{bgt} cand={cle}/{cgt}")
    print(f"            {ov_line(odir)}")
    for r in ev["fail_reasons"]:
        print(f"            FAIL: {r}")

if "openren" in all_pairs and os.path.exists(os.path.join(prev, "switch", "base_games.csv")):
    m_sw = sorted_md5(os.path.join(prev, "switch", "base_games.csv"))
    m_or = sorted_md5(os.path.join(out, "openren", "base_games.csv"))
    print(f"DEDUP_CHECK: switch_base_md5={m_sw} openren_base_md5={m_or} distinct={m_sw != m_or}")

# Load Track A (prev) pairs for unified 6-opponent 120k summary
for opp in ("switch", "strong", "atk", "pc"):
    p_b = os.path.join(prev, opp, "base_games.csv")
    p_c = os.path.join(prev, opp, "cand_games.csv")
    if os.path.exists(p_b) and os.path.exists(p_c):
        all_pairs[opp] = gs.pair_rows(gs.load_games(p_b), gs.load_games(p_c))

print("---- Combined 120k Aggregates (Track A 6f533d56 + Track B ext a451c893, SEED0=3400000) ----")
groups = [
    ("EXT2",   [o for o in ("switch120", "openren") if o in all_pairs]),
    ("EQ120K", [o for o in ("switch120", "strong") if o in all_pairs]),
    ("REN3",   [o for o in ("switch", "switch120", "openren") if o in all_pairs]),
    ("NONREN", [o for o in ("strong", "atk", "pc") if o in all_pairs]),
    ("ALL6",   [o for o in ("switch", "switch120", "openren", "strong", "atk", "pc") if o in all_pairs]),
]
for gname, gopps in groups:
    if not gopps: continue
    gp = []
    for o in gopps: gp.extend(all_pairs[o])
    ev = gs.evaluate(gp)
    b, c, L = ev["base"], ev["cand"], ev["losses"]
    bme1 = sum(1 for r, _ in gp if r["result"] == -1 and r["mode_end"] == 1)
    cme1 = sum(1 for _, r in gp if r["result"] == -1 and r["mode_end"] == 1)
    bme2 = sum(1 for r, _ in gp if r["result"] == -1 and r["mode_end"] == 2)
    cme2 = sum(1 for _, r in gp if r["result"] == -1 and r["mode_end"] == 2)
    print(f"  AGG {gname:<6} (n={len(gp):4d}): L {b['L']:3d}->{c['L']:3d} ({c['L']-b['L']:+4d}, b={L['b']}, c={L['c']}, "
          f"p_one={L['p_one_sided_improvement']:.4g}, p_two={L['p_two_sided']:.4g}) | "
          f"RENL {b['ren_losses']:2d}->{c['ren_losses']:2d} ({c['ren_losses']-b['ren_losses']:+3d}) | "
          f"me1 {bme1}->{cme1} me2 {bme2}->{cme2} | W {b['W']}->{c['W']} D {b['D']}->{c['D']}")
PY
```

---

### 3. Check 16 での報告項目と判断基準（Bars & Branches）

#### 報告項目
1. **Run 1（`G6-R2b` 監査）**：
   * `logs/mf_p2a_r2b_audit.log` の主要サマリー行（`modefork ... policy_games=... policy_rollout=... policy_mode_overrides=...`、`EMP_STATS`、`PAIR_STATS`、`CLOCK_STATS`、`OPP_COUNTS`、`OPP_EMP_STATS`、`OPP_PAIR_STATS`）。
   * `logs/audit16_r2b_crosstab.txt` 全文（`PER_OPP`・`CROSS_TAB`・`STACK_DEPTH_TAB`）。
   * `logs/eval_r1s2_on_r2b_audit_l10_d0.00.log` の `fork_lift` 全体・`by_clock`・`by_opp_group`・`rule_override`（`eps=0.00, +0.10, +0.15`）。
2. **Run 2（120k 裏取り）**：
   * `logs/gate16_r1_120k_ext_summary.txt` 全文（`DEDUP_CHECK` と 6 相手統合集計込み）および `switch120` / `openren` の `gate_meta.txt`。

#### 合格基準（Bars）
* **Run 1（`G6-R2b` 80 試合監査 → R2 本収集 GO 判定用、全 5 条件）**：
  1. **健全性**：`forced_fallback == 0`、`forced_miss == 0`、`OPP_COUNTS unknown == 0`、`policy_games` が `48..72`（80 戦 × 0.75）、`policy_rollout == 1`、`policy_mode_overrides > 0`、`az_eval.py` がエラーなく完走。
  2. **相手バランス**：`OPP_COUNTS` の **`nonren_pct` が `35.0%–65.0%`**（かつ `ren_pct` が `35.0%–65.0%`）、5 相手すべて `> 0`、かつ `strong` と `openren` が各 `>= 5%` 以上を占める。
  3. **中終盤・深い Stack 被覆**：`CLOCK_STATS kind=all ge30_pct >= 30.0%`、`stack_step ge30_pct >= 15.0%`、`stack_sp_max >= 18`。
  4. **閉ループ信号の健全性**：`Start-Normal` で `mean_d0(StartStack) > mean_d0(Normal)`、`Fire-Stack` で `mean_d0(Fire) > mean_d0(Stack)`、かつ `nonren` または `sp>=12` で非ゼロの死亡（`die_pct > 0%`）が観測されること。
  5. **速度**：`core_s_per_pos <= 14.0` かつ 80 試合の `wall_s <= 2400`（R2 本収集を ~5–6 h に収まる試合数へ正確に見積もれること）。
* **Run 2（120k 最終裏取り）**：
  * **`pool:switch120`（200 対）**：`gate_stats` **`PASS_STRONG`**（`candL < baseL`, `p_one < 0.05`, `candRENL <= baseRENL`, `d_draw <= +0.08`, `renRatio >= 0.50`）かつ `me1` 増 `<= +2`。
  * **`pool:openren`（200 対）**：`DEDUP_CHECK distinct=True`、`d_draw <= +0.08`、`renRatio >= 0.50`、`dL <= +2`（`p_worse >= 0.15`）、`dRENL <= +2`、`me1` 増 `<= +2`（望ましくは `candL <= baseL` かつ `candRENL <= baseRENL` で `gate_stats PASS`）。

#### Check 16 での分岐
* **分岐 A（Run 1 全 5 条件 PASS かつ Run 2 PASS）**：
  * **Phase-2A R1 `Arm C`（[v2a_stage2.az](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/az/p2a/r1/v2a_stage2.az)）を 6/6 独立相手・1,200 対検証済みの 120k 本番昇格候補として正式凍結**し、以降の R2 比較基準（`GATE_BASE_VNET`）に設定する。
  * 即座に `G6-R2b` 実測スループットから算出した試合数（目安 1,500–2,000 試合、~5–6 h）で **Phase-2A R2 閉ループ DAgger 本収集**（新規シード `2100000`）を開始する。
* **分岐 B（Run 2 PASS、Run 1 が相手比率または速度バーのみ未達）**：
  * コード変更なしで `--opp-weights` または `--max-per-stack` / 試合数を微調整し、必要なら 40–80 試合の再確認を挟んで R2 本収集へ進む。
* **分岐 C（Run 2 で `switch120` または修正済み `openren` に弱点が露呈）**：
  * 敗戦局・`OVERRIDES` と Run 1 の `eval_on_r2b_audit` / `STACK_DEPTH_TAB` を突合して真因（例：早期 `openren` に対する `Fi→St` 遅延過多、または 120k 等予算ミラー終盤の `N→SS` 誤爆）を特定し、R2 の相手配分・収集設計・必要に応じたモデル改善（アーキテクチャ／学習設計）を Check 16 で確定する。

*(今回はコード改修不要のため DeepSeek BRIEF は発行しない。)*
