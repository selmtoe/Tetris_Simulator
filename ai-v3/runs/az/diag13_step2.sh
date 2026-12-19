cd "$(dirname "$0")/../.."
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
