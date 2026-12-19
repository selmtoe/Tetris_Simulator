### 結論（Verdict）

**Check 12 の事前分岐基準のうち「分岐 2（推論の敗戦重視化が有効）」が明確に成立した。**
一方、**分岐 1（`mode_stack` の 1 手フォーク累積バイアスが主因）は完全に棄却**された。

* **Arm C（`SCOPE=mode, LAMBDA=10.0, EPS=0.15, MAX_DLOSS=0.0`）** が未学習の共通シード（`SEED0=3300000`, 30k, 各 100 対）で分岐 2 の両基準を大差で通過：
  * 対 `pool:switch`：**`45 → 19` 敗（`-26` 敗、勝敗 `44/11/45 → 77/4/19`、`b=33, c=7`、片側 McNemar `p = 2.11e-5` `PASS_STRONG`）**、REN 関連敗戦 **`15 → 9`（`-6`）**、`starts/g 1.85 → 1.72`
  * 対 `pool:prod`：**`9 → 9` 敗（`+0`、勝敗 `76/15/9 → 82/9/9`、`b=3, c=3` `PASS_TIE_OR_TREND`）**、REN 関連敗戦 **`1 → 1`（`+0`）**、REN 中死亡 **`0 → 0`**、`starts/g 2.02 → 1.79`
* **6 時間の R2 本収集やコード改修（DeepSeek BRIEF）はまだ行わない。** まず既存モデル `models/az/p2a/r1/v2a_stage2.az`（凍結バイナリ `run/abortfork-6f533d56cc3a.exe`）で、**Check 11 で失敗した残る 3 相手（`pool:openren, pool:atk, pool:pc`）を含む 5 相手 30k スイートを完了させ、同時に `SCOPE=mode`（Arm C）と `SCOPE=mode_stack`（Arm E）を同条件（`LAMBDA=10.0, EPS=0.15, MAX_DLOSS=0.0`）で直接比較する**（計 1,100 試合、約 80–90 分）。

---

### 1. Check 13 診断で確定した事実（Check 12 の 3 仮説の完全決着）

#### (A) Check 11 悪化の真因は「`λ=3.0, max_dloss=0.04` による片道 `N→SS` 暴走」（仮説 2 が確定、仮説 1 は棄却）
* **Arm A（`mode_start`, `λ=3.0, md=0.04`）** が Check 11 の悪化を単独で再現：
  * `pool:prod` で **`N→SS = 203, SS→N = 0`** と完全に片道暴走し、`starts/g 2.02 → 3.13`、敗戦 `9 → 13`（`+4`）、**REN 関連敗戦 `1 → 10`（`+9`, `p=0.0117` FAIL）**、`mode_end=2` 敗戦 `0 → 3`。
  * `pool:switch` でも **`N→SS = 193, SS→N = 1`** で `starts/g 1.85 → 3.04`、**REN 関連敗戦 `15 → 29`（`+14`, `p=0.0013` FAIL）**。
  * Check 11 で全 5 相手に起きた `mode_end=2` 激増（18→89）の正体は、`mode_stack` 単体ではなく「`λ=3.0, md=0.04` で無謀な中盤 `N→SS` を量産した土台を `Fi→St` がさらに遅延させた複合効果」だった。
* **Arm B（`mode_stack`, `λ=3.0, md=0.04`）** は `mode_stack` 単体の無害性・有効性を実証：
  * `pool:switch`：**`45 → 33` 敗（`-12`, `p_one=0.0326` `PASS_STRONG`）**、REN 関連敗戦 `15 → 10`（`-5`）、0–30 s 敗戦 `13 → 3`、`mode_end=2` は `1 → 4` に留まった。
  * `pool:prod`：**`9 → 8` 敗（`-1`）**、REN 関連敗戦 `1 → 1`（`+0`）、**`mode_end=2` 敗戦 `0 → 0`**。

#### (B) なぜ Arm C（`λ=10.0, ε=0.15, md=0.0`）は `switch` で `-26` 敗しつつ `prod` で悪化ゼロだったか
1. **`max_dloss=0.0` ＋ `λ=10.0` が `normal_start` の危険な `N→SS` を約 90% 遮断し、防御的 `SS→N` を解放した**：
   * `prod` で `N→SS: 203 → 14`、`SS→N: 0 → 12`、`switch` で `N→SS: 193 → 23`、`SS→N: 1 → 5`。
   * これはオフライン評価 [eval_r1s2_on_r2audit_l3_d0.04.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/eval_r1s2_on_r2audit_l3_d0.04.log)（`normal_start` @ `0.15`: `N→SS=8, SS→N=1, delta_vs_rule=-0.0175, delta_die=+0.0044`）から [eval_r1s2_on_r2audit_l10_d0.00.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/eval_r1s2_on_r2audit_l10_d0.00.log)（`N→SS=1, SS→N=6, delta_vs_rule=+0.0044, delta_die=+0.0000`）への反転と完全一致。
2. **Conv2d ネットが相手盤面を読み分け、相手種別タグなしで `Fi→St` 頻度を 5 倍自動適応させている**：
   * 未見 `r2_audit` 上の [eval_r1s2_on_r2audit_l10_d0.00.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/eval_r1s2_on_r2audit_l10_d0.00.log) で、ネット予測の `P_D(Fire) - P_D(Stack)` は対 `ren` で **`0.2347 - 0.0785 = +0.156`**（実測 `0.2432 - 0.1081`）なのに対し、対 `nonren` では **`0.0225 - 0.0131 = +0.009`** と **17 倍の差**がある。
   * 結果、`λ=10.0` 下では対 `ren` でのみ「早撃ち発火はカウンター REN で死ぬ」という生存項 `λ·ΔP_D` が強く効き、実戦 `Fi→St` が `pool:switch` では **366 回/100 局**（Arm B の 172 回から倍増し、16–19 REN まで積んで 20–25 s で決め切ることで `>30 s` 敗戦も `32 → 13` に激減）、一方 `pool:prod` では **74 回/100 局（約 1/5）** に自然抑制された。
   * また `stack_step` の `30s+` 帯（未見 `r2_audit`, `n=57`）でも `AUC_D` は `Stack 1.000 / Fire 0.995 / Abort 0.975` と極めて高く、R1 で `30s+` `stack_step` がほぼゼロ（val `n=2`）だったにもかかわらず Conv2d が中終盤の土台評価へ綺麗に汎化している。
   * なお `nonren stack_step` の `die=0.0%`（[diag13_step1.out](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/diag13_step1.out)）は `ge30`（`n=13`）でも同じであり、そもそも `prod`/`atk` に対して REN 土台構築中は 25 s 死亡がほぼ起きない（実戦 base も `0–30 s` 敗戦が `prod 0/100`・`atk 0/200`）という構造的事実だった一方、`nonren normal_start rule=Normal` では `StartStack` の死亡が `lt30 12.5%` / `ge30 7.1%` と明確に出ており、6k ロールアウトの致命的欠陥は否定された。

#### (C) 残る未確認点（次ステップで一気に確定させる 2 点）
1. **残る 3 相手（`pool:openren`, `pool:atk`, `pool:pc`）への汎化**：Check 11 で `atk (+14)`・`pc (+12)`・`openren (REN-L +7)` が崩れたが、`λ=10.0, ε=0.15, md=0.0` でこれらも悪化ゼロ＋大幅改善に転じるか未実測。
2. **`SCOPE=mode`（Arm C） vs `SCOPE=mode_stack`（Arm E）の同条件比較**：
   * Step 2 では `Arm D`（`mode_start`, `λ=10.0, md=0.0`）単独が `switch` で **`45→45`・REN-L `15→18`（`+3` FAIL）**、一方 `prod` で **`9→7`・REN-L `1→0`** だった。また [p2a_r1_eval_stage2_l10_d0.00.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/logs/p2a_r1_eval_stage2_l10_d0.00.log) でも `normal_start` の `30s+` 帯は `SS→N=14` で `delta_vs_rule = -0.0263` とわずかにマイナス。
   * 実際 `prod` の生ログ（[armC_mode_l10/prod_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/diag_r1_30k/armC_mode_l10/prod_games.csv) vs [armB_stack_l3/prod_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/diag_r1_30k/armB_stack_l3/prod_games.csv) vs [armD_start_l10/prod_games.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/az/out/diag_r1_30k/armD_start_l10/prod_games.csv)）を突合すると、Arm C の新規敗戦 3 局のうち 2 局（`3300020`, `3300089`）は Arm B・Arm D 単体では負けていない相互作用由来だった。
   * したがって、同一の `LAMBDA=10.0, EPS=0.15, MAX_DLOSS=0.0` で **`mode`（Arm C）と `mode_stack`（Arm E）を全 5 相手で並べて比較**すれば、**「このまま R1 を 120k 本確認へ進められるか」「`mode` と `mode_stack` のどちらが強く安全か」「R2 が必要なら `normal_start` と `stack_step` のどちらを改善すべきか」**が 1 回で確定する。

---

### 2. 次のアクション（コード変更なし・30k 全 5 相手完了＋`mode` vs `mode_stack` 比較）

#### 対局 A/B の根拠（固定ルール：問題＋問い）
* **問題（Problem）**：`v2a_stage2.az` の `LAMBDA=10.0, EPS=0.15, MAX_DLOSS=0.0`（Arm C：`SCOPE=mode`）は 30k の `pool:switch` で `-26` 敗・`pool:prod` で `±0` 敗と Check 11 の悪化を解消したが、(1) Check 11 で失敗した `pool:openren`, `pool:atk`, `pool:pc` での挙動が未検証であり、(2) 同設定で `NormalStart` 上書きを切った `SCOPE=mode_stack`（Arm E）が `SCOPE=mode` より安全・強力か未検証である（Step 2 の `Arm D` は `switch` で REN 敗戦 `+3` だった）。
* **問い（Question）**：
  1. `v2a_stage2.az`（`LAMBDA=10.0, EPS=0.15, MAX_DLOSS=0.0`）は `pool:openren, pool:atk, pool:pc` でも敗戦・REN 関連敗戦を悪化させず、全 5 相手（計 500 対）の 30k ゲート基準を通過できるか？
  2. 全 5 相手において、`SCOPE=mode`（Arm C）と `SCOPE=mode_stack`（Arm E）のどちらが総合敗数・非 REN 敗数・REN 関連敗数のすべてで優れるか？

#### 実行設計とコマンド（計 1,100 新規試合、約 80–95 分 wall @ 16 スレッド）
* 既存の `runs/az/out/diag_r1_30k/base/{switch,prod}_games.csv` と `armC_mode_l10/{switch,prod}_games.csv`（同一凍結バイナリ `run/abortfork-6f533d56cc3a.exe`、`SEED0=3300000`、各 100 対）をそのまま再利用し、不足分のみ実行する：
  1. `base`：`pool:openren`, `pool:atk`, `pool:pc`（各 100 試合 = 300 試合）
  2. `armC_mode_l10`（`SCOPE=mode, λ=10.0, ε=0.15, md=0.0`）：`pool:openren`, `pool:atk`, `pool:pc`（各 100 試合 = 300 試合）
  3. `armE_stack_l10`（`SCOPE=mode_stack, λ=10.0, ε=0.15, md=0.0`）：全 5 相手 `pool:switch, pool:openren, pool:atk, pool:pc, pool:prod`（各 100 試合 = 500 試合）
* `ai-v3/runs/az/diag14_suite30k.sh` として保存・実行し、末尾の Python 集計を `ai-v3/logs/diag14_suite30k_summary.txt` へ出力する：

```bash
#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
source runs/long1/env.sh

BIN=./run/abortfork-6f533d56cc3a.exe
ME="own30$TH"
W="models/az/p2a/r1/v2a_stage2.az"
OUT="runs/az/out/diag_r1_30k"
SEED0=3300000
GAMES=100
THREADS=16

# 既存 switch / prod (100行) の存在確認（abortfork は既存ファイルへ追記するため再実行しない）
for f in "$OUT/base/switch_games.csv" "$OUT/base/prod_games.csv" \
         "$OUT/armC_mode_l10/switch_games.csv" "$OUT/armC_mode_l10/prod_games.csv"; do
  n=$(wc -l < "$f")
  if [ "$n" -ne "$GAMES" ]; then
    echo "ERROR: expected $GAMES lines in $f, got $n" >&2
    exit 1
  fi
done

mkdir -p "$OUT/armE_stack_l10"

# 1) Base pass (残り3相手のみ、V3_VNET* 全て unset)
for OPP in pool:openren pool:atk pool:pc; do
  SLUG="${OPP#pool:}"
  ( unset V3_VNET V3_VNET_SCOPE V3_VNET_WAIT V3_VNET_POL_W V3_VNET_MAX_DLOSS V3_VNET_LAMBDA V3_VNET_EPS V3_VNET_PC
    "$BIN" "$ME" "$OPP" "$GAMES" "$SEED0" 0 "$THREADS" 1 0 \
      "$OUT/base/${SLUG}_rows.csv" "$OUT/base/${SLUG}_games.csv" > "$OUT/base/${SLUG}.log" 2>&1 )
done

run_pair_eval() {
  local NAME="$1" SCOPE="$2" OPP="$3"
  local SLUG="${OPP#pool:}"
  ( export V3_VNET="$W" V3_VNET_SCOPE="$SCOPE" V3_VNET_LAMBDA=10.0 V3_VNET_EPS=0.15 \
           V3_VNET_MAX_DLOSS=0.0 V3_VNET_POL_W=0 V3_VNET_WAIT=0 V3_VNET_PC=0
    "$BIN" "$ME" "$OPP" "$GAMES" "$SEED0" 0 "$THREADS" 1 0 \
      "$OUT/$NAME/${SLUG}_rows.csv" "$OUT/$NAME/${SLUG}_games.csv" > "$OUT/$NAME/${SLUG}.log" 2>&1 )
  py -3.11 runs/az/gate_stats.py "$OUT/base/${SLUG}_games.csv" "$OUT/$NAME/${SLUG}_games.csv" \
    --json "$OUT/$NAME/${SLUG}_stats.json" > "$OUT/$NAME/${SLUG}_summary.txt" || true
}

# 2) Arm C (mode, lambda=10.0, eps=0.15, max_dloss=0.0): 残り3相手
for OPP in pool:openren pool:atk pool:pc; do
  run_pair_eval armC_mode_l10 mode "$OPP"
done

# 3) Arm E (mode_stack, lambda=10.0, eps=0.15, max_dloss=0.0): 全5相手
for OPP in pool:switch pool:openren pool:atk pool:pc pool:prod; do
  run_pair_eval armE_stack_l10 mode_stack "$OPP"
done

# 4) 5相手統合集計 + REN/NONREN 合算 + Arm C vs Arm E 直接ペア比較
py -3.11 - "$OUT" <<'PY' | tee logs/diag14_suite30k_summary.txt
import os, sys
sys.path.insert(0, "runs/az")
import gate_stats as gs

out = sys.argv[1]
opps = ["switch", "openren", "atk", "pc", "prod"]
groups = [("ALL5", opps), ("REN", ["switch", "openren"]), ("NONREN", ["atk", "pc", "prod"])]

def load(arm, opp):
    return gs.load_games(os.path.join(out, arm, f"{opp}_games.csv"))

def ov_line(arm, opp):
    p = os.path.join(out, arm, f"{opp}.log")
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

for arm in ["armC_mode_l10", "armE_stack_l10"]:
    print(f"================ {arm} vs base (SEED0=3300000, 100 pairs/opp) ================")
    all_pairs = {}
    for opp in opps:
        br = load("base", opp); cr = load(arm, opp)
        pairs = gs.pair_rows(br, cr)
        all_pairs[opp] = pairs
        ev = gs.evaluate(pairs)
        b, c, L, R = ev["base"], ev["cand"], ev["losses"], ev["ren_losses"]
        bme, ble, bgt, bst, bab, bts = breakdown(br)
        cme, cle, cgt, cst, cab, cts = breakdown(cr)
        print(f"[{opp:<7}] {ev['verdict']:<17} base={b['W']:2d}/{b['D']:2d}/{b['L']:2d} cand={c['W']:2d}/{c['D']:2d}/{c['L']:2d} "
              f"(dL={c['L']-b['L']:+3d} b={L['b']:2d} c={L['c']:2d} p_one={L['p_one_sided_improvement']:.4g} p_two={L['p_two_sided']:.4g}) "
              f"RENL={b['ren_losses']:2d}->{c['ren_losses']:2d}({c['ren_losses']-b['ren_losses']:+3d}) "
              f"st={bst:.2f}->{cst:.2f} ab={cab:.2f} t={bts:.0f}s->{cts:.0f}s")
        print(f"          loss_me0/1/2: base={bme[0]}/{bme[1]}/{bme[2]} cand={cme[0]}/{cme[1]}/{cme[2]} | "
              f"<=30s/>30s: base={ble}/{bgt} cand={cle}/{cgt}")
        print(f"          {ov_line(arm, opp)}")
        for r in ev["fail_reasons"]:
            print(f"          FAIL: {r}")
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

print("================ HEAD-TO-HEAD: armC_mode_l10 (base) vs armE_stack_l10 (cand) ================")
for gname, gopps in [("switch", ["switch"]), ("openren", ["openren"]), ("atk", ["atk"]), ("pc", ["pc"]), ("prod", ["prod"])] + groups:
    gp = []
    for opp in gopps:
        gp.extend(gs.pair_rows(load("armC_mode_l10", opp), load("armE_stack_l10", opp)))
    ev = gs.evaluate(gp)
    b, c, L, R = ev["base"], ev["cand"], ev["losses"], ev["ren_losses"]
    print(f"  H2H {gname:<7} (n={len(gp):3d}): L C={b['L']:3d} vs E={c['L']:3d} (E-C={c['L']-b['L']:+3d}, b={L['b']}, c={L['c']}, p_two={L['p_two_sided']:.4g}) | "
          f"RENL C={b['ren_losses']:2d} vs E={c['ren_losses']:2d} (E-C={c['ren_losses']-b['ren_losses']:+3d})")
PY
```

---

### 3. Check 14 での報告項目と事前定義の判断基準（Bars & Branches）

#### 報告項目
* `logs/diag14_suite30k_summary.txt` 全文（`armC_mode_l10`・`armE_stack_l10` の全 5 相手個別表、`OVERRIDES`、敗戦 `mode_end 0/1/2`・`<=30s/>30s`、`ALL5 / REN / NONREN` 合算、および `Arm C vs Arm E` 直接ペア比較）。

#### 30k 5 相手ゲート合格基準（120k 本確認への進出資格）
いずれかのアームが以下 4 条件をすべて満たせば **30k ゲート PASS**：
1. **5 相手総合（500 対）**：`candL_total < baseL_total` かつ片側 McNemar **`p_one < 0.01`**、かつ **`candRENL_total <= baseRENL_total`**。
2. **対 REN 2 相手合算（`switch + openren`, 200 対）**：`candL_ren < baseL_ren`（`p_one < 0.01`）かつ **`candRENL_ren <= baseRENL_ren`**。
3. **対非 REN 3 相手合算（`atk + pc + prod`, 300 対）**：**`candL_nonren <= baseL_nonren`** かつ **`candRENL_nonren <= baseRENL_nonren`**。
4. **個別安全枠（5 相手すべて、各 100 対）**：いずれの相手も `candL - baseL <= +2`・悪化側片側 McNemar `p >= 0.15`・`candRENL - baseRENL <= +2`・`d_draw <= +0.08`・`renRatio >= 0.50`、かつ 500 対合計の Stack 中死亡（`mode_end == 1`）増加 `<= +3`。

#### Check 14 での分岐基準
* **分岐 A（Arm C・Arm E の両方、または Arm C のみが 30k ゲート PASS）**：
  * 両方 PASS なら「総合敗数・非 REN 敗数・REN 関連敗数」の 3 軸で優位な方（同格なら不要な `N→SS` リスクを持たない `mode_stack` を優先）を **Phase-2A R1 正式候補**とし、次ステップで新規シード `SEED=3400000` の **120k 本確認スイート（`pool:switch, pool:openren, pool:atk, pool:pc, pool:strong`）** へ進む。
* **分岐 B（Arm E `mode_stack` のみ PASS、Arm C `mode` は `atk`/`pc`/`openren` で FAIL）**：
  * `mode_stack`（R1）は即 120k 本確認候補として採用し、並行／次段の R2 は `normal_start`（`30s+`・`nonren` 均等配分）改善に焦点を絞って設計する。
* **分岐 C（Arm C・Arm E ともに `atk` または `pc` で敗戦増・REN 敗戦増により FAIL）**：
  * 120k 本確認へは進まず、失敗局の `OVERRIDES` と `games.csv` から `Fi→St` の非 REN 対抗弱点を特定し、**相手別収集（`--opp pool:switch / openren / prod / atk` 明示配分で `nonren` 45–55% 確保；PC 相手は学習に絶対含めない）** による R2 収集（必要なら N6 改修込み）へ移行する。

*(今回はコード変更不要のため DeepSeek BRIEF は発行しない。)*
