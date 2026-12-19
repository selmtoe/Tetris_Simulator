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
