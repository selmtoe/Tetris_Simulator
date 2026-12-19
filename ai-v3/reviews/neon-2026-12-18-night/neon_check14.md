### 結論（Verdict）

**Check 13 の 30k ゲート基準および「分岐 A」を明確に通過した（`pool:openren == pool:switch` の重複を完全に除外した独立 4 相手・400 対でも全 4 条件＋全 4 相手個別 `gate_stats` を完全 PASS）。**

* **Phase-2A R1 正式候補に `Arm C`（[v2a_stage2.az](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/az/p2a/r1/v2a_stage2.az), `V3_VNET_SCOPE=mode, LAMBDA=10.0, EPS=0.15, MAX_DLOSS=0.0, POL_W=0, WAIT=0, PC=0`）を採択する。**
  * 重複除去後（独立 4 相手：`switch, atk, pc, prod`、計 400 対、`SEED0=3300000`）：
    * **総合敗数**：**`74 → 42`（`-32` 敗 = `-43.2%`、`b=48, c=16`、正確片側 McNemar `p_one ≈ 3.87e-5 < 0.01`）**
    * **総合 REN 関連敗数**：**`28 → 17`（`-11`）**、Stack 中死亡 `mode_end==1`：**`0 → 0`**
    * **全 4 独立相手で個別 `gate_stats.py` PASS（悪化 0 相手・敗戦増 +0）**：`switch` `45→19 (-26, p_one=2.11e-5)`、`atk` `10→4 (-6, p_one=0.0352)`、未学習 `pc` `10→10 (±0, RENL 7→6)`、`prod` `9→9 (±0, RENL 1→1)`。
  * **Arm C vs Arm E（重複除去 400 対）**：Check 13 で定めた 3 軸すべてで **Arm C が優位**（総合敗数 **`42` vs `45`（-3）**、非 REN 敗数 **`23` vs `27`（-4）**、総合 REN 関連敗数 **`17` vs `18`（-1）**）。重複込み ALL5 の `RENL 26 vs 24` は `switch` の `-3` が 2 回数えられた見かけの逆転だった。
* **次ステップ（2 本立て・ローカル CPU 競合なし）**：
  1. **【最優先・ローカル CPU 実行】** 既存の凍結バイナリ `run/abortfork-6f533d56cc3a.exe` を使い、重複する `pool:openren` を除外した **独立 4 相手（`pool:switch, pool:strong, pool:atk, pool:pc` 各 200 対 = 800 対、新規シード `SEED=3400000`）の 120k 本番予算確認スイート** を即時実行する（途中撤退ガード付き）。
  2. **【並行・リモート DeepSeek ジョブ N6】** ローカル CPU を使わない DeepSeek ワーカーで以下 3 点の根本修正を先行開発する（**120k 対局完了後にのみ**統合・ビルド・テストすること）：(a) `runs/long1/env.sh` 下でも `pool:openren` が `pool:switch` と分離する `Switch::enforce_target`（本番完全無変更）＋120k ミラー評価用 `pool:switch120`、(b) `modefork` の `--opp-weights`（`pool:pc` 学習禁止を強制）、(c) 次段 Phase-2A R2（DAgger / 閉ループ方策反復）用 `--policy-vnet` / `--policy-rollout`。

---

### 1. Check 13 ゲート基準・分岐判定の精査（重複除去後）

#### (A) `pool:openren == pool:switch` 重複の根本原因の確認
[pool.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/pool.rs#L120-L138) と [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L2713-L2714) / [lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L3258-L3259) で原因が 2 重に確定した：
1. [env.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/long1/env.sh#L1) 下で `V3_PRED` が空盤面初手（`n=0`）を `+5.07 >= 2.0` と判定するため、`pool:switch` も `pool:openren`（`at=Some(0)`）と同じく初手から積みを開始する。
2. `V3_PLAN=1` 下では `reason = if plan_on { if reason == 3 || reason == 12 { reason } else { 0 } } else { reason }` により `reason == 1`（`p.hf >= self.target`）が無視されるため、`make_openren` の `target = 8` が完全に無効化されていた。

したがって [diag14_suite30k_summary.txt](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/diag14_suite30k_summary.txt) は **`openren` を除外した独立 4 相手・400 対**で厳密に再判定する（重複込み 500 対の結果も全基準を通過している）。

#### (B) Check 13 ゲート 4 条件の判定表（独立 4 相手・400 対、`SEED0=3300000`）

| 基準 | Arm C (`mode, λ=10, ε=0.15, md=0.0`) | Arm E (`mode_stack, λ=10, ε=0.15, md=0.0`) | 判定 |
|---|---|---|---|
| **1. 総合（400 対）** `L減, p_one<0.01, RENL<=base` | `L 74→42 (-32)`, `b=48, c=16`, **`p_one ≈ 3.87e-5`**, `RENL 28→17 (-11)` (`W 278→329, D 48→29`) | `L 74→45 (-29)`, `b=49, c=20`, `p_one ≈ 3.1e-4`, `RENL 28→18 (-10)` (`W 278→323, D 48→32`) | 両者 PASS（**Arm C 優位**） |
| **2. 対 REN（`switch`, 100 対）** `L減, p_one<0.01, RENL<=base` | `L 45→19 (-26)`, `b=33, c=7`, **`p_one=2.11e-5`**, `RENL 15→9 (-6)` | `L 45→18 (-27)`, `b=36, c=9`, `p_one=3.29e-5`, `RENL 15→6 (-9)` | 両者 PASS |
| **3. 対非 REN（`atk+pc+prod`, 300 対）** `L<=base, RENL<=base` | **`L 29→23 (-6)`**, `b=15, c=9`, **`RENL 13→8 (-5)`**, `me2 5→5` | `L 29→27 (-2)`, `b=13, c=11`, `RENL 13→12 (-1)`, `me2 5→7` | 両者 PASS（**Arm C 大きく優位**） |
| **4. 個別安全枠（各 100 対）** `dL<=+2, dRENL<=+2, me1増<=+3` | `switch -26` (`PASS_STRONG`), `atk -6` (`PASS_STRONG`, `p_one=0.035`), `pc ±0` (`PASS`), `prod ±0` (`PASS`), `me1 0→0` | `switch -27` (`PASS_STRONG`), `atk -5` (`PASS`), `pc +2L/+2RENL` (**`gate_stats FAIL`**), `prod +1L/+1RENL` (**`gate_stats FAIL`**), `me1 0→0` | Arm C **完全 PASS** / Arm E 緩和枠辛勝 |

#### (C) Arm C が Arm E を上回った理由（生ログ突合の確認）
[armC_mode_l10/pc_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/diag_r1_30k/armC_mode_l10/pc_games.csv) vs [armE_stack_l10/pc_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/diag_r1_30k/armE_stack_l10/pc_games.csv)、[prod_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/diag_r1_30k/armC_mode_l10/prod_games.csv)、[atk_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/diag_r1_30k/armC_mode_l10/atk_games.csv) を突合すると、`λ=10.0, max_dloss=0.0` 下の `normal_start` 上書き（`N→SS` / `SS→N`）は暴走せずに機能し、Arm E が落とした終盤の REN 関連敗戦（`pc`: `3300019, 3300053, 3300091`、`prod`: `3300015`）および `atk` 敗戦（`3300029`）を実際に救済している。よって Check 13 分岐 A の規則通り **Arm C を Phase-2A R1 正式候補**として 120k 本確認へ進める。

---

### 2. 次のアクション（Track A：120k 本確認スイート ／ Track B：DeepSeek N6）

#### Track A（ローカル CPU 重量ジョブ・コード変更なし）：Phase-2A R1（Arm C）120k 本確認スイート
* **対局 A/B の根拠（固定ルール：問題＋問い）**
  * **問題（Problem）**：`Arm C`（[v2a_stage2.az](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/az/p2a/r1/v2a_stage2.az), `SCOPE=mode, LAMBDA=10.0, EPS=0.15, MAX_DLOSS=0.0, PC=0`）は 30k ノードの独立 4 相手 400 対で敗数を `74 → 42 (-32, p_one ≈ 3.87e-5)` と大幅に減らし全相手で悪化ゼロだったが、(1) 本番シミュレーター予算である **120k ノード**（`ME=own120$TH`）でも `V3_PLAN` との相互作用・改善幅・安全性が保たれるか未検証であり、(2) 同予算の 120k 通常積み強敵（`pool:strong` = `own120;pc=0`）に対する耐性が未実測である。
  * **問い（Question）**：新規シード `SEED=3400000`・120k ノードにおいて、`Arm C` は重複する `pool:openren` を除いた独立 4 相手（`pool:switch`, `pool:strong`, `pool:atk`, `pool:pc`、各 200 対 = 計 800 対）に対し、本番 Switch と比べて総合敗数および対 `pool:switch` 敗数を有意に削減し、非 REN 3 相手（`strong + atk + pc`、600 対）と REN 関連敗数を悪化させずに 120k 確認ゲートを通過できるか？
* **設計上の注意**
  * `pool:openren` は凍結バイナリでは `pool:switch` と 100% 重複するため本スイートに含めない（CPU ~1.5 h の浪費と集計汚染を防止）。
  * `pool:prod`（30k）の代わりに、120k と同予算の強敵 **`pool:strong`（`own120;pc=0`）** を評価する（`pool:switch120` と修正済み `pool:openren` は Job N6 で追加し、本 120k 確認の通過後に Check 15 で検証する）。
  * **安全／無益の早期撤退ルール**：`pool:switch` → `pool:strong` → `pool:atk` → `pool:pc` の順で回し、`pool:switch` で悪化／非改善、または `pool:strong` で明確な悪化が出た場合は残り相手を回さず即停止して Check 15 へ報告する（総所要は完走時 ~5–6 h @ 16 threads）。

以下を `ai-v3/runs/az/gate15_r1_120k.sh` として保存・実行し、結果を集約 `ai-v3/logs/gate15_r1_120k_summary.txt` に出力すること：

```bash
#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

BIN=./run/abortfork-6f533d56cc3a.exe
W="models/az/p2a/r1/v2a_stage2.az"
OUT="runs/az/out/p2a_r1_armC_120k"
SEED0=3400000
GAMES=200
NODES=120000
THREADS=16

mkdir -p "$OUT"
OPPS=("pool:switch" "pool:strong" "pool:atk" "pool:pc")
COMPLETED=()
STOP_REASON=""

for OPP in "${OPPS[@]}"; do
  SLUG="${OPP#pool:}"
  ODIR="$OUT/$SLUG"
  echo "=== [120k gate] opponent=$OPP games=$GAMES seed0=$SEED0 out=$ODIR ($(date '+%F %T')) ==="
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

  # Futility / safety early stop after switch or strong (does NOT stop early for PASS)
  if [ "$SLUG" = "switch" ] || [ "$SLUG" = "strong" ]; then
    STOP_MSG="$(py -3.11 - "$SLUG" "$ODIR/stats.json" <<'PY'
import json, sys
sys.path.insert(0, "runs/az")
import gate_stats as gs

slug, p = sys.argv[1], sys.argv[2]
with open(p) as f:
    st = json.load(f)
b, c = st["base"], st["cand"]
L = st["losses"]
dL = c["L"] - b["L"]
dR = c["ren_losses"] - b["ren_losses"]
d_draw = st["delta"]["draw_rate"]
ren_ratio = (c["ren_starts_per_game"] / b["ren_starts_per_game"]) if b["ren_starts_per_game"] > 0 else 1.0
p_worse = gs.binom_ge(L["b"] + L["c"], L["c"]) if L["c"] > L["b"] else 1.0

reasons = []
if slug == "switch":
    if dL >= 0: reasons.append(f"switch candL({c['L']}) >= baseL({b['L']})")
    if dR > 2: reasons.append(f"switch dRENL({dR:+d}) > +2")
    if d_draw > 0.08: reasons.append(f"switch d_draw({d_draw:+.4f}) > +0.08")
    if ren_ratio < 0.50: reasons.append(f"switch renRatio({ren_ratio:.3f}) < 0.50")
elif slug == "strong":
    if dL >= 5: reasons.append(f"strong dL({dL:+d}) >= +5")
    if dR >= 5: reasons.append(f"strong dRENL({dR:+d}) >= +5")
    if p_worse < 0.05: reasons.append(f"strong p_worse({p_worse:.4g}) < 0.05 (b={L['b']},c={L['c']})")
if reasons:
    print("; ".join(reasons))
PY
)"
    if [ -n "$STOP_MSG" ]; then
      STOP_REASON="$STOP_MSG"
      echo "EARLY STOP after $SLUG: $STOP_REASON" >&2
      break
    fi
  fi
done

py -3.11 - "$OUT" "$STOP_REASON" "${COMPLETED[@]}" <<'PY' | tee logs/gate15_r1_120k_summary.txt
import os, sys
sys.path.insert(0, "runs/az")
import gate_stats as gs

out, stop_reason = sys.argv[1], sys.argv[2]
opps = sys.argv[3:]

def ov_line(opp):
    p = os.path.join(out, opp, "cand.log")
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

print("================ Phase-2A R1 Arm C vs base @ 120k (SEED0=3400000, 200 pairs/opp) ================")
if stop_reason:
    print(f"EARLY_STOP: {stop_reason}")
all_pairs = {}
for opp in opps:
    br = gs.load_games(os.path.join(out, opp, "base_games.csv"))
    cr = gs.load_games(os.path.join(out, opp, "cand_games.csv"))
    pairs = gs.pair_rows(br, cr)
    all_pairs[opp] = pairs
    ev = gs.evaluate(pairs)
    b, c, L, R = ev["base"], ev["cand"], ev["losses"], ev["ren_losses"]
    bme, ble, bgt, bst, bab, bts = breakdown(br)
    cme, cle, cgt, cst, cab, cts = breakdown(cr)
    p_worse = gs.binom_ge(L["b"] + L["c"], L["c"]) if L["c"] > L["b"] else 1.0
    print(f"[{opp:<7}] {ev['verdict']:<17} base={b['W']:3d}/{b['D']:2d}/{b['L']:2d} cand={c['W']:3d}/{c['D']:2d}/{c['L']:2d} "
          f"(dL={c['L']-b['L']:+3d} b={L['b']:2d} c={L['c']:2d} p_one={L['p_one_sided_improvement']:.4g} p_two={L['p_two_sided']:.4g} p_worse={p_worse:.4g}) "
          f"RENL={b['ren_losses']:2d}->{c['ren_losses']:2d}({c['ren_losses']-b['ren_losses']:+3d}) "
          f"st={bst:.2f}->{cst:.2f} ab={cab:.2f} t={bts:.0f}s->{cts:.0f}s")
    print(f"          loss_me0/1/2: base={bme[0]}/{bme[1]}/{bme[2]} cand={cme[0]}/{cme[1]}/{cme[2]} | "
          f"<=30s/>30s: base={ble}/{bgt} cand={cle}/{cgt}")
    print(f"          {ov_line(opp)}")
    for r in ev["fail_reasons"]:
        print(f"          FAIL: {r}")

groups = [("ALL", opps)]
if "switch" in all_pairs:
    groups.append(("REN", ["switch"]))
nonren = [o for o in ("strong", "atk", "pc") if o in all_pairs]
if nonren:
    groups.append(("NONREN", nonren))

for gname, gopps in groups:
    gp = []
    for opp in gopps:
        gp.extend(all_pairs[opp])
    ev = gs.evaluate(gp)
    b, c, L, R = ev["base"], ev["cand"], ev["losses"], ev["ren_losses"]
    bme1 = sum(1 for r, _ in gp if r["result"] == -1 and r["mode_end"] == 1)
    cme1 = sum(1 for _, r in gp if r["result"] == -1 and r["mode_end"] == 1)
    bme2 = sum(1 for r, _ in gp if r["result"] == -1 and r["mode_end"] == 2)
    cme2 = sum(1 for _, r in gp if r["result"] == -1 and r["mode_end"] == 2)
    print(f"  AGG {gname:<6} (n={len(gp):3d}): L {b['L']:3d}->{c['L']:3d} ({c['L']-b['L']:+4d}, b={L['b']}, c={L['c']}, "
          f"p_one={L['p_one_sided_improvement']:.4g}, p_two={L['p_two_sided']:.4g}) | "
          f"RENL {b['ren_losses']:2d}->{c['ren_losses']:2d} ({c['ren_losses']-b['ren_losses']:+3d}) | "
          f"me1 {bme1}->{cme1} me2 {bme2}->{cme2} | W {b['W']}->{c['W']} D {b['D']}->{c['D']}")
PY
```

---

#### Track B（並行 DeepSeek ジョブ N6・ローカル CPU 非競合）
* Track A の 120k 対局を走らせている間に、下記 DeepSeek BRIEF（Job N6）を独立ワーカーへ投入してよい。
* **重要**：1 重 CPU ジョブ規則を厳守するため、N6 の統合・`cargo build --release`・`cargo test`・`fixed20`/`swfixed` 検証は **Track A の 120k 対局が終了してから** 実施し、Check 15 で Track A の結果とあわせて報告すること（凍結バイナリ `run/abortfork-6f533d56cc3a.exe` は上書き禁止）。

---

### 3. Check 15 での報告項目と判断基準（Bars & Branches）

#### 報告項目
1. `logs/gate15_r1_120k_summary.txt` 全文（途中停止した場合は `EARLY_STOP` 理由込み）と各相手の `gate_meta.txt`。
2. Job N6 を統合・検証できた場合は、新コミットハッシュ、`cargo test --release --workspace` 結果、`fixed20` ハッシュ（`f83d975e9f8678d9`）、`swfixed`（`runs/long1/env.sh` 読み込み下で 20/20 一致）、Python テスト結果、および「`runs/long1/env.sh` 下で `pool:openren` と `pool:switch` が明確に別挙動になること」の確認ログ。

#### 120k 確認ゲート合格基準（独立 4 相手 × 200 対 = 800 対、`SEED=3400000`）
以下 4 条件すべてを満たせば **Phase-2A R1 120k 確認 PASS**：
1. **4 相手総合（800 対）**：`candL_total < baseL_total` かつ片側 McNemar **`p_one < 0.01`**、かつ **`candRENL_total <= baseRENL_total`**。
2. **対 `pool:switch`（200 対）**：`gate_stats.py` **`PASS_STRONG`**（`candL < baseL`、`p_one < 0.05`、`candRENL <= baseRENL`、`d_draw <= +0.08`、`renRatio >= 0.50`）。
3. **対非 REN 3 相手合算（`strong + atk + pc`, 600 対）**：**`candL_nonren <= baseL_nonren`** かつ **`candRENL_nonren <= baseRENL_nonren`**。
4. **個別安全枠（全 4 相手、各 200 対）**：全相手で `d_draw <= +0.08`・`renRatio >= 0.50`、`candL - baseL <= +2`（悪化側片側 McNemar `p_worse >= 0.15`）、`candRENL - baseRENL <= +2`、かつ 800 対合計の Stack 中死亡（`mode_end == 1`）増加 `<= +3`。

#### Check 15 での分岐
* **120k 確認 PASS**：N6 統合バイナリで (1) 等予算 120k ミラー `pool:switch120` と修正済み高速発火 `pool:openren` の最終裏取り（各 200 対 @ 120k）を行い、同時に (2) `--opp-weights`（`nonren` 45–55%）＋`--policy-vnet` / `--policy-rollout`（Arm C 閉ループ DAgger）による **Phase-2A R2** の 80 試合監査（G6-R2b）へ進む。
* **120k 確認 FAIL（特に `strong` や `pc` 悪化、または 120k `switch` 効果消失）**：N6 統合済み `modefork` を使い、失敗相手・失敗局の `OVERRIDES` 診断をもとに R2 データ収集設計（相手配分・閉ループロールアウト・120k vs 30k 差）を Check 15 で確定する。

---

### DeepSeek BRIEF（Job N6）

````markdown
# Job N6: Fix `pool:openren` Under `env.sh`, Add `pool:switch120`, and Add `--opp-weights` + Optional On-Policy DAgger (`--policy-vnet`) to `modefork`

## Goal
Resolve four verified infrastructure gaps exposed in Check 12–14 without changing a single move of the production bot (`V3_VNET` unset, `fixed20`, `swfixed`):
1. **Make `pool:openren` genuinely distinct from `pool:switch` even when `runs/long1/env.sh` (`V3_PLAN=1`, `V3_PRED=...`) is sourced**: currently both bots open REN at decision 0 (`V3_PRED` scores the empty board `+5.07 >= 2`) and `V3_PLAN=1` ignores `Switch::target = 8`, making `pool:openren` 100% bit-identical to `pool:switch`. Fix this cleanly by adding `Switch::enforce_target: bool` (default `false`, set `true` ONLY in `pool::make_openren`) so `pool:openren` fires early at `p.hf >= 8` fuel rows under `V3_PLAN=1`, while production `Switch` stays 100% bit-identical.
2. **Add `pool:switch120`** (120k-node production `Switch` with `chooser = None`) to `bench/src/pool.rs` for equal-budget 120k mirror evaluation, without changing `pool::MEMBERS` or `pool:mix:<seed>`.
3. **Add configurable `--opp-weights <spec>` to `bench/src/bin/modefork.rs`** (e.g., `switch=20,openren=15,prod=35,atk=30`) so multi-opponent collections can achieve balanced 45–55% non-REN position share; explicitly REJECT `pc` / `pool:pc` in `--opp-weights` (fixed rule: opponent never PCs in learning). Add `OPP_TAG_STRONG = 5` to `core/src/azdata.rs` and include it in `nonren` in `train/az_eval.py`.
4. **Add optional on-policy / DAgger support (`--policy-vnet`, `--policy-scope`, `--policy-lambda`, `--policy-eps`, `--policy-max-dloss`, `--policy-game-prob`, `--policy-rollout`) to `bench/src/bin/modefork.rs`** so Phase-2A R2 can collect positions along a trained `VNetChooser`'s trajectory and optionally evaluate closed-loop rollouts under that chooser, while preserving exact production `rule_mode` labeling in `Record.chosen` via `BranchInfo::ov`.

**Hard constraint:** Production behavior MUST stay bit-identical when `V3_VNET` is unset (`core/examples/fixed20.rs` hash `f83d975e9f8678d9`; `swfixed` 20/20 identical with `runs/long1/env.sh` sourced). All new `modefork` flags MUST default to exact legacy behavior when omitted. No hand-written situational rules or per-case hacks.

## Files to Read First
- `bench/src/lib.rs` (lines 200-280: `CandScope`, `ModeChooser`; lines 560-650: `Switch` struct and `Switch::fork`; lines 2110-2175: `stack_step_begin`; lines 2700-2740 and 2845-2870: `choose_with_candidates`; lines 3245-3275: `choose_impl_mode`; lines 3510-3545: `make_switch`)
- `bench/src/pool.rs` (full file, ~257 lines)
- `bench/src/chooser.rs` (lines 1-190: `VNetChooser`)
- `core/src/azdata.rs` (lines 1-95: `OPP_TAG_*` and `opp_tag_from_spec`)
- `bench/src/bin/modefork.rs` (lines 105-415: `Args`, `parse_args`; lines 520-615: `RolloutSwitch`; lines 815-920: `ForceCand`; lines 1065-1195: `rollout_one`; lines 1620-1960: `opp_spec_for`, `run_game`; lines 2350-2650: `run_full`, `OPP_COUNTS` / `OPP_EMP_STATS`)
- `train/az_eval.py` (lines 50-90: `OPP_TAG_*`; search for `OPP_TAG_OPENREN` / `by_opp_group` to find opponent grouping)

## Exact Changes Required

### 1. `bench/src/lib.rs` & `bench/src/pool.rs`: Distinct `pool:openren` under `V3_PLAN=1` and new `pool:switch120`
1. In `bench/src/lib.rs`:
   - Add `pub enforce_target: bool` to `pub struct Switch`.
   - Initialize `enforce_target: false` in `make_switch`, and copy `enforce_target: self.enforce_target` in `Switch::fork`.
   - In `Switch::choose_with_candidates` (around line 2714) AND in `Switch::choose_impl_mode` (around line 3259), update the `plan_on` stop-reason filter from:
     ```rust
     reason = if plan_on { if reason == 3 || reason == 12 { reason } else { 0 } } else { reason };
     ```
     to:
     ```rust
     reason = if plan_on {
         if reason == 3 || reason == 12 || (self.enforce_target && reason == 1) { reason } else { 0 }
     } else {
         reason
     };
     ```
   - In `Switch::stack_step_begin` (around line 2120, right after computing `p = plan_floor(&me.board, 4, Some(well))`), add:
     ```rust
     if self.enforce_target && p.hf >= self.target { return None; }
     ```
   - Because `make_switch` sets `enforce_target: false`, NO existing `Switch` (including production, `swfixed`, `pool:switch`, `abortfork`, `modefork`) changes behavior by even one bit.
2. In `bench/src/pool.rs`:
   - Add `pub fn make_prod_switch_nodes(nodes_k: u32) -> crate::switch::Switch`:
     ```rust
     pub fn make_prod_switch_nodes(nodes_k: u32) -> crate::switch::Switch {
         let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
         let spec = format!("own{}", prod_body(nodes_k));
         let (mut sw, _info) = crate::switch::make_switch(&spec, 600, 99, None, max_h);
         sw.chooser = None;
         sw
     }
     pub fn make_prod_switch() -> crate::switch::Switch { make_prod_switch_nodes(30) }
     ```
   - In `make_openren()`: set `sw.enforce_target = true;` (keep `target = 8`, `at = Some(0)`, `sw.pred_thr = None`, `sw.skip_at.clear()`, `sw.chooser = None`). Update its doc comment to explain that `enforce_target = true` makes it fire early at `target = 8` fuel rows even under `V3_PLAN=1`, distinguishing it from `pool:switch`.
   - In `pool::make(tail: &str)`: add `"switch120" => Box::new(make_prod_switch_nodes(120)),` alongside `"switch"`. Keep `MEMBERS` completely unchanged so `pool:mix:<seed>` stays 100% deterministic and unchanged.

### 2. `core/src/azdata.rs` & `train/az_eval.py`: Add `OPP_TAG_STRONG = 5`
1. In `core/src/azdata.rs`:
   - Add `pub const OPP_TAG_STRONG: u32 = 5;`.
   - In `opp_tag_from_spec`, map `"pool:strong" => OPP_TAG_STRONG`.
2. In `train/az_eval.py`:
   - Add `OPP_TAG_STRONG = 5` alongside `OPP_TAG_SWITCH..OPP_TAG_OPENREN`.
   - Include `OPP_TAG_STRONG` in the `"nonren"` opponent group (`{OPP_TAG_PROD, OPP_TAG_ATK, OPP_TAG_STRONG}`). Keep `"ren"` as `{OPP_TAG_SWITCH, OPP_TAG_OPENREN}`.

### 3. `bench/src/bin/modefork.rs`: Configurable `--opp-weights` (forbidding `pc`) & Optional On-Policy DAgger (`--policy-vnet`)
#### 3a. `--opp-weights <spec>`
- Add `opp_weights: Option<Vec<(String, u32)>>` to `Args` (default `None`).
- Parse `--opp-weights <spec>` as comma-separated `name=weight` entries (whitespace-trimmed):
  - Allowed names (accept with or without `pool:` prefix, normalize to `"pool:<name>"`): `"switch"`, `"openren"`, `"prod"`, `"atk"`, `"strong"`.
  - **Explicitly reject `"pc"` / `"pool:pc"`** with a clear error message stating that PC opponents are forbidden in ai-v3 learning.
  - Reject unknown names, non-integer weights, zero total weight, or duplicate entries.
  - Ignore entries with weight `0` (as long as total weight > 0).
- Update `opp_spec_for(opp: &str, opp_weights: Option<&[(String, u32)]>, seed: u64) -> String`:
  - If `opp_weights` is `Some(ws)`: draw `let mut r = Rng::new(seed ^ 0x4d46_4d49_5800_0001).below(total as u64) as u32;` and pick the corresponding weighted opponent spec. (Ignore `opp` or require `--opp mix` when `--opp-weights` is passed; validate in `parse_args` that if `--opp-weights` is set and `--opp` is explicitly set to something other than `"mix"`, return an error — note default `a.opp` is `"pool:switch"`, so allow `--opp-weights` with default `--opp` OR `--opp mix`, and only reject if both `--opp <non-mix>` and `--opp-weights` were explicitly passed.)
  - If `opp_weights` is `None`: keep the EXACT existing `opp_spec_for` behavior (default `"pool:switch"`, `"mix"` -> 40/20/25/15).
- Update `OPP_COUNTS` / `OPP_EMP_STATS` / `OPP_PAIR_STATS` in `modefork.rs`:
  - Treat `OPP_TAG_STRONG` as part of `nonren` (`OPP_TAG_PROD | OPP_TAG_ATK | OPP_TAG_STRONG`).
  - Include `strong=<n>` in `OPP_COUNTS` when `strong > 0` (or always print `switch=.. prod=.. atk=.. openren=.. strong=.. unknown=..` — wait: keep existing `OPP_COUNTS` keys intact and append `strong=<n>` only if `strong > 0` or include `strong=` cleanly and update any unit test asserting `OPP_COUNTS` format).

#### 3b. Optional On-Policy / DAgger support (`--policy-vnet`)
Add to `Args` (all optional; when `--policy-vnet` is `None`, 100% legacy behavior):
- `--policy-vnet <path>` (`Option<PathBuf>`, default `None`): weights `.az` file for on-policy main games and/or rollouts.
- `--policy-scope <scope>` (`CandScope`, default `CandScope::Mode`): parsed with `CandScope::parse`.
- `--policy-lambda <f32>` (default `10.0`, validate finite).
- `--policy-eps <f32>` (default `0.15`, validate finite).
- `--policy-max-dloss <f32>` (default `0.0`, validate finite).
- `--policy-game-prob <f32>` (default `1.0`, validate finite in `[0.0, 1.0]`): per-game probability that the main game installs the policy `VNetChooser` on `bots[side]` (deterministic from `Rng::new(seed ^ 0xDA66_E200_0000_0001).chance(prob as f64)`).
- `--policy-rollout` (bool flag, default `false`): when set, rollouts ALSO use the policy `VNetChooser` after the forced decision `n > sb.dec` (closed-loop rollout evaluation). Validate in `parse_args`: if `--policy-rollout` is set without `--policy-vnet`, return an error.

Implementation details (keep clean and exact):
1. Helper `make_policy_chooser(net: &VNet, a: &Args) -> bench::chooser::VNetChooser`:
   ```rust
   fn make_policy_chooser(net: &VNet, a: &Args) -> bench::chooser::VNetChooser {
       let mut ch = bench::chooser::VNetChooser::new(net.clone(), a.policy_lambda, a.policy_eps);
       ch.scope = a.policy_scope;
       ch.max_dloss = a.policy_max_dloss;
       ch.pol_w = 0.0;
       ch.allow_pc = false;
       ch
   }
   ```
   Load `policy_net: Option<Arc<VNet>>` once in `run_full` via `VNet::load`, and pass `&policy_net` into `run_game` -> `evaluate_sample` -> `rollout_one`.
2. In `run_game`:
   - Compute `use_policy_main` from `policy_net.is_some()` and `a.policy_game_prob` (with `Rng::new(seed ^ 0xDA66_E200_0000_0001)`).
   - If `use_policy_main`, set `sw.chooser = Some(Box::new(make_policy_chooser(pnet, a)))` on `bots[side]` (otherwise `sw.chooser = None`, exact legacy behavior).
   - **Exact production `rule_mode` and `surv_fire` tracking in `--boundary-sample`**:
     - Right before executing `step_res = match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1)))`:
       save `let ov_before = sw_of(&mut bots[side]).info.lock().unwrap().ov;`.
     - Right after that step:
       read `(mode_after, stop_reason_after, stack_end_t_after, ov_after)` from `sw_of(&mut bots[side])`.
     - Check whether `ov_after` incremented over `ov_before` at any `(rm, cm)`:
       ```rust
       fn ov_rule_mode(before: &[[u32; 7]; 7], after: &[[u32; 7]; 7]) -> Option<CandMode> {
           for rm in 0..7 {
               for cm in 0..7 {
                   if after[rm][cm] > before[rm][cm] {
                       return match rm {
                           0 => Some(CandMode::Normal),
                           1 => Some(CandMode::StartStack),
                           2 => Some(CandMode::Stack),
                           3 => Some(CandMode::Fire),
                           4 => Some(CandMode::Ren),
                           5 => Some(CandMode::Abort),
                           6 => Some(CandMode::Pc),
                           _ => None,
                       };
                   }
               }
           }
           None
       }
       ```
     - In `--boundary-sample`:
       - For `mode == Mode::Normal`: `rule_mode = ov_rule_mode(&ov_before, &ov_after).unwrap_or(if mode_after == Mode::Stack { CandMode::StartStack } else { CandMode::Normal })`.
       - For `mode == Mode::Stack`: `rule_mode = ov_rule_mode(&ov_before, &ov_after).unwrap_or(match mode_after { Mode::Ren => CandMode::Fire, Mode::Normal | Mode::Done => CandMode::Abort, Mode::Stack => CandMode::Stack })`.
       - For `fire_stop_reason` / `surv_fire`:
         `let fire_stop_reason: u8 = if mode == Mode::Stack && (mode_after == Mode::Ren || rule_mode == CandMode::Fire) && stack_end_t_after == t_dec { stop_reason_after } else if mode == Mode::Stack && mode_after == Mode::Ren { stop_reason_after } else { 0 };`
         `let surv_fire = fire_stop_reason == 12;`
       - Notice: when `use_policy_main == false`, `ov` is always all-zero (`ov_rule_mode` returns `None`) and this reduces to the exact existing logic! When `use_policy_main == true`, even if `VNetChooser` overrides `Fire -> Stack` or `StartStack -> Normal`, `modefork` STILL detects the exact production rule boundary (`rule_mode == Fire` / `StartStack`) with ZERO extra searches and writes the true production rule index into `Record.chosen`!
   - Also print policy stats in the summary line when `policy_net.is_some()` (e.g., `policy_games=<n> policy_rollout=<0|1>`).
3. In `ForceCand` and `rollout_one`:
   - Add two fields to `ForceCand`:
     - `after_dec: Option<bench::chooser::VNetChooser>` (`None` unless `a.policy_rollout` and `policy_net.is_some()`)
     - `no_new_start: bool` (copied from `a.rollout_no_new_start`)
   - Implement `candidate_scope(&self) -> bench::switch::CandScope`:
     `self.after_dec.as_ref().map_or(bench::switch::CandScope::All, |c| c.candidate_scope())`
   - Implement `wants_candidates_in(&self, mode: Mode, n: u32) -> bool`:
     - If `n == self.dec`: `true`
     - Else if `n > self.dec && n <= self.dec.saturating_add(8) && self.pc_follow_left.load(Ordering::Relaxed) > 0`: `true`
     - Else if `n > self.dec`:
       match `&self.after_dec`:
       - `Some(ch)` => if `self.no_new_start && mode == Mode::Normal` { `false` } else { `ch.wants_candidates_in(mode, n)` }
       - `None` => `false`
     - Else: `false`
   - In `ForceCand::choose_candidate(v, tools, n, cands, rule)`:
     - Keep `n == self.dec` and `pc_follow_left > 0` logic unchanged.
     - For `n > self.dec` when `pc_follow_left == 0`: if `let Some(ch) = self.after_dec.as_mut()` { return `ch.choose_candidate(v, tools, n, cands, rule)`; } else `None`.
   - Clone `after_dec` and `no_new_start` in `ForceCand::box_clone`.
   - In `rollout_one`, construct `after_dec = if a.policy_rollout { policy_net.as_ref().map(|pn| make_policy_chooser(pn, a)) } else { None };` and pass it to `ForceCand`. Note: `bots[1 - sb.side]` (the opponent) NEVER gets a VNet chooser.

## Tests That Must Pass
1. **Production invariance (MANDATORY)**:
   - `cargo test --workspace --no-default-features` — ALL existing and new Rust tests pass.
   - `cargo run --release -p v3core --example fixed20` -> hash MUST equal `f83d975e9f8678d9`.
   - With `runs/long1/env.sh` sourced: `cargo run --release -p bench --bin swfixed --no-default-features` -> MUST match the existing production reference 20/20 (verify before and after your changes, or against git HEAD).
   - `cargo run --release -p bench --bin poolcheck --no-default-features` (both with and without `runs/long1/env.sh`) -> MUST pass (`openren first REN <= 15s`, easy PC ok).
2. **New Rust unit tests**:
   - In `bench/src/pool.rs`:
     - `openren_differs_from_switch_under_v3_plan`: with `V3_PLAN=1` (and zero/inline theta under `cfg_lock()`), verify on a `Mode::Stack` board that has `hf >= 8` fuel rows (e.g., 8 rows filled on sides `0..3` and `7..10`, empty 4-wide well `3..7`) that `pool:openren` (`enforce_target == true`, `target == 8`) immediately transitions to `Mode::Ren`, whereas `pool:switch` (`enforce_target == false`, `target == 99`) stays in `Mode::Stack` (or does NOT stop with `stop_reason == 1`)!
     - `pool_switch120_config_and_ignores_vnet`: verify `pool:switch120` is a `Switch` whose `normal` / `stack` / `renner` have `nodes == 120_000`, `enforce_target == false`, and `chooser.is_none()` even when `V3_VNET` is set.
   - In `core/src/azdata.rs`:
     - Verify `opp_tag_from_spec("pool:strong") == OPP_TAG_STRONG` round-trips cleanly through `encode_file` / `decode_file`.
   - In `bench/src/bin/modefork.rs`:
     - Unit test for `--opp-weights`: parses `"switch=20,openren=15,prod=35,atk=30"` and `"strong=50,switch=50"` cleanly, distributes across seeds matching weights, AND **rejects `"pc=10,switch=90"` and `"pool:pc=10"` with `Err`**.
     - Integration test for `--policy-vnet` + `--policy-rollout` using a temp random-weights `.az` file (`bench::chooser::random_weights_bytes(19)`) on 4 short games (`--boundary-sample --rollout-nodes 1000 --horizon-ms 8000 --k 1 --allow-bare-env --policy-eps -1000 --policy-game-prob 1.0 --policy-rollout`): verify `forced_fallback == 0`, `forced_miss == 0`, valid `.azd` records emitted, and `ov_rule_mode` preserves exact production rule mode when `VNetChooser` overrides.
3. **Python tests**:
   - All existing `train/test_*.py` tests pass (`py -3.11 -m unittest discover -s train -p "test_*.py"` or pytest).
   - Add test verifying `OPP_TAG_STRONG = 5` is grouped into `by_opp_group["nonren"]` in `train/az_eval.py`.

## Measurement & What to Write in `results.md`
Write `results.md` containing:
1. Exact list of modified files and summary of each change.
2. Exact command and output of:
   - `cargo test --workspace --no-default-features`
   - `cargo run --release -p v3core --example fixed20` (confirming hash `f83d975e9f8678d9`)
   - `swfixed` before/after comparison with `runs/long1/env.sh` sourced (confirming 20/20 bit-identical)
   - `poolcheck` output with `runs/long1/env.sh` sourced
   - Python test suite
3. A 4-game verification with `runs/long1/env.sh` sourced comparing `abortfork` against `pool:switch` vs `pool:openren` (same seeds) confirming their `games.csv` rows now genuinely differ (no longer identical md5!).
4. A small `modefork` smoke run (e.g. 8 games, `--opp-weights "switch=20,openren=15,prod=35,atk=30" --boundary-sample --rollout-nodes 1000 --horizon-ms 10000 --k 1 --allow-bare-env`, and a 4-game smoke with `--policy-vnet <rand.az> --policy-rollout`) showing `OPP_COUNTS`, `forced_fallback=0`, `forced_miss=0`.
````
