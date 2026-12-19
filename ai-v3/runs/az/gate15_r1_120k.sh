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
