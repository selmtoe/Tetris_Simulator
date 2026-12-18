#!/usr/bin/env bash
# AZ paired-seed gate: compare candidate (V3_VNET) against baseline on the EXACT SAME seeds with `abortfork`.
#
# usage: runs/az/gate.sh [games=400] [nodes=120000] [weights] [opp=pool:switch]
#   games    number of paired games per pass (baseline pass and candidate pass use the same seeds/sides)
#   nodes    node budget per move, a multiple of 1000 (120000 = the gate setting, 30000 for quick checks)
#   weights  candidate V3_VNET weights (.az); default $V3_VNET (required unless GATE_BASE_ONLY=1)
#   opp      baseline/candidate opponent bot spec (default: $GATE_OPP or pool:switch)
#            supported pool specs: pool:switch (default), pool:openren, pool:atk, pool:pc, pool:prod
#
# Paired-seed design: both passes run abortfork with the same SEED0 (fresh random once per gate run unless $SEED
# is set) and the same game count, so every (seed, side) game is paired. Pass 1 = baseline (V3_VNET unset, or
# GATE_BASE_VNET=<prev.az> for round-over-round comparison); pass 2 = candidate (V3_VNET=$WEIGHTS).
# Statistics are computed by runs/az/gate_stats.py (exact paired McNemar; losses only, draw/REN guards) and
# written to $OUT/summary.txt. Exit code: 0 PASS_*, 1 FAIL, 2 input/usage error.
#
# env:
#   THREADS (default: nproc), SEED (seed0 override), OUT_DIR,
#   GATE_ME, GATE_OPP (bot spec overrides), GATE_BASE_VNET (baseline weights .az; default unset = rule chooser),
#   GATE_BASE_ONLY=1 (run only the baseline pass; no candidate weights needed),
#   V3_VNET_LAMBDA / V3_VNET_EPS / V3_VNET_SCOPE / V3_VNET_WAIT / V3_VNET_POL_W / V3_VNET_MAX_DLOSS / V3_VNET_PC
#     (passed through to the chooser unchanged; defaults lambda=3 eps=0 scope=all wait=0 pol_w=0 max_dloss=0.02
#      pc=1; unset defensively for the baseline pass),
#   $OUT/gate_meta.txt records ME/GATE_OPP/WEIGHTS/BASE_VNET/SEED0/GAMES/NODES and all V3_VNET_* env values,
#   GATE_MAX_DRAW_DELTA / GATE_MIN_REN_RATIO (gate_stats guards; defaults 0.08 / 0.50),
#   GATE_BIN (override the abortfork binary path; mainly for tests),
#   GATE_SUITE=1: run the paired evaluation on pool:switch, pool:openren, pool:atk, pool:pc and print a combined
#                 summary table. GAMES is split evenly by default (remainder to the first opponents); set
#                 GATE_SUITE_REPEAT=1 to run GAMES games per opponent instead. GATE_SUITE_OPPS overrides the list.
#
# Pass rule (fixed by the user): judge strength by LOSSES only; draws are not worse; guard against draw-dodging
# and REN-abandonment.
#   FAIL if candidate loses more (total or REN-related), draw rate rises more than max_draw_delta, or REN starts
#   drop below min_ren_ratio of baseline (when baseline starts/game > 0.1).
#   PASS_STRONG if not FAIL, fewer losses, and exact one-sided McNemar p < 0.05.
#   PASS_TIE_OR_TREND if not FAIL and candidate losses <= baseline losses (notes the sample size needed for p<0.05).
#
# The simulator/production environment is sourced from runs/long1/env.sh. abortfork games.csv columns:
#   seed,side,result,sent_diff,mode_end,starts,aborts,max_ren,time_ms,div,last_ren_end_ms,last_ren_len,vetoes
#   result (+1 win / 0 draw / -1 loss), mode_end (2 = during REN), starts (REN starts), time_ms,
#   last_ren_end_ms (last REN end). A loss is REN-related when mode_end == 2, or last_ren_end_ms > 0 and
#   time_ms - last_ren_end_ms <= 20000.
set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
ORIG_PWD="$PWD"

if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
    sed -n '2,42p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit 0
fi

GAMES="${1:-${GAMES:-400}}"
NODES="${2:-${NODES:-120000}}"
WEIGHTS="${3:-${V3_VNET:-}}"
GATE_OPP="${4:-${GATE_OPP:-pool:switch}}"
BASE_ONLY="${GATE_BASE_ONLY:-0}"
SUITE="${GATE_SUITE:-0}"

case "$GAMES" in ''|*[!0-9]*) echo "gate: games must be a positive integer: $GAMES" >&2; exit 2 ;; esac
case "$NODES" in ''|*[!0-9]*) echo "gate: nodes must be a positive integer: $NODES" >&2; exit 2 ;; esac
if [ "$GAMES" -lt 1 ]; then echo "gate: games must be >= 1" >&2; exit 2; fi
K=$((NODES / 1000))
if [ "$K" -lt 1 ] || [ $((K * 1000)) -ne "$NODES" ]; then
    echo "gate: nodes must be a positive multiple of 1000 (got $NODES)" >&2; exit 2
fi

cd "$ROOT" || exit 1
# simulator settings (V3_* env) and the theta / ownK spec pieces
if [ ! -f runs/long1/env.sh ]; then echo "gate: runs/long1/env.sh not found under $ROOT" >&2; exit 1; fi
# shellcheck disable=SC1091
. runs/long1/env.sh

ME="${GATE_ME:-own${K}${TH}}"

# Resolve a weights path relative to the caller's directory; return empty for empty input.
resolve_weights() {
    local w="$1"
    if [ -z "$w" ]; then return 0; fi
    if [ ! -f "$w" ]; then return 1; fi
    case "$w" in
        /*|[A-Za-z]:[\\/]*) ;;
        *) w="$ORIG_PWD/$w" ;;
    esac
    if command -v cygpath >/dev/null 2>&1; then w="$(cygpath -m "$w")"; fi
    printf '%s' "$w"
}

if [ -n "$WEIGHTS" ]; then
    if ! WEIGHTS="$(resolve_weights "$WEIGHTS")"; then
        echo "gate: weights file not found: $WEIGHTS" >&2; exit 2
    fi
fi
BASE_VNET="${GATE_BASE_VNET:-}"
if [ -n "$BASE_VNET" ]; then
    if ! BASE_VNET="$(resolve_weights "$BASE_VNET")"; then
        echo "gate: GATE_BASE_VNET file not found: $GATE_BASE_VNET" >&2; exit 2
    fi
fi
if [ "$BASE_ONLY" != "1" ] && [ -z "$WEIGHTS" ]; then
    echo "gate: candidate WEIGHTS is empty (set V3_VNET or pass weights as the 3rd argument; or GATE_BASE_ONLY=1)" >&2
    exit 2
fi

THREADS="${THREADS:-$(nproc 2>/dev/null || echo 4)}"
if [ -n "${SEED:-}" ]; then
    SEED0="$SEED"
else
    # fresh seed0 chosen ONCE and shared by both passes so every (seed, side) is paired
    SEED0=$(( ( $(date +%s) % 100000000 ) * 100 + ($$ % 100) ))
fi
case "$SEED0" in ''|*[!0-9]*) echo "gate: SEED must be a non-negative integer: $SEED0" >&2; exit 2 ;; esac

if [ -n "${GATE_BIN:-}" ]; then
    BIN="$GATE_BIN"
else
    BIN="$ROOT/target/release/abortfork.exe"
    [ -x "$BIN" ] || BIN="$ROOT/target/release/abortfork"
fi
if [ ! -x "$BIN" ]; then
    if [ -n "${GATE_BIN:-}" ]; then
        echo "gate: GATE_BIN is not executable: $GATE_BIN" >&2; exit 1
    fi
    echo "gate: abortfork binary not found; building (cargo build --release -p bench --bin abortfork --no-default-features)" >&2
    CARGO="${CARGO:-cargo}"
    if ! command -v "$CARGO" >/dev/null 2>&1 && [ -x "$USERPROFILE/.cargo/bin/cargo.exe" ]; then CARGO="$USERPROFILE/.cargo/bin/cargo.exe"; fi
    "$CARGO" build --release -p bench --bin abortfork --no-default-features >&2 || { echo "gate: build failed" >&2; exit 1; }
    BIN="$ROOT/target/release/abortfork.exe"
    [ -x "$BIN" ] || BIN="$ROOT/target/release/abortfork"
    if [ ! -x "$BIN" ]; then echo "gate: abortfork build did not produce $BIN" >&2; exit 1; fi
fi

# Python 3.11 for gate_stats.py (prefer `py -3.11`, then python3/python).
PY=()
if command -v py >/dev/null 2>&1; then
    PY=(py -3.11)
elif command -v python3 >/dev/null 2>&1; then
    PY=(python3)
elif command -v python >/dev/null 2>&1; then
    PY=(python)
else
    echo "gate: no python interpreter found for runs/az/gate_stats.py" >&2; exit 1
fi
if [ ! -f "$HERE/gate_stats.py" ]; then echo "gate: runs/az/gate_stats.py not found" >&2; exit 1; fi

STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${OUT_DIR:-$ROOT/runs/az/out/gate_${STAMP}_$$}"
mkdir -p "$OUT" || exit 1

# write_gate_meta <outdir>: record the exact candidate-pass environment for reproducibility.
# Always writes $OUT/gate_meta.txt; in GATE_SUITE mode a copy is also placed next to each pass.
write_gate_meta() {
    local odir="${1:-$OUT}"
    local meta="$OUT/gate_meta.txt"
    mkdir -p "$OUT" || return 1
    {
        printf 'ME=%s\n' "$ME"
        printf 'GATE_OPP=%s\n' "$GATE_OPP"
        printf 'WEIGHTS=%s\n' "$WEIGHTS"
        printf 'BASE_VNET=%s\n' "${BASE_VNET:-}"
        printf 'SEED0=%s\n' "$SEED0"
        printf 'GAMES=%s\n' "$GAMES"
        printf 'NODES=%s\n' "$NODES"
        printf 'V3_VNET=%s\n' "${V3_VNET-<unset>}"
        printf 'V3_VNET_SCOPE=%s\n' "${V3_VNET_SCOPE-<unset>}"
        printf 'V3_VNET_WAIT=%s\n' "${V3_VNET_WAIT-<unset>}"
        printf 'V3_VNET_POL_W=%s\n' "${V3_VNET_POL_W-<unset>}"
        printf 'V3_VNET_MAX_DLOSS=%s\n' "${V3_VNET_MAX_DLOSS-<unset>}"
        printf 'V3_VNET_PC=%s\n' "${V3_VNET_PC-<unset>}"
        printf 'V3_VNET_LAMBDA=%s\n' "${V3_VNET_LAMBDA-<unset>}"
        printf 'V3_VNET_EPS=%s\n' "${V3_VNET_EPS-<unset>}"
    } > "$meta" || return 1
    if [ "$odir" != "$OUT" ]; then
        cp "$meta" "$odir/gate_meta.txt" 2>/dev/null || true
    fi
    return 0
}

# run_pass <label> <games> <seed0> <vnet-or-empty> <opp> <outdir>
# Writes <outdir>/<label>_games.csv, <label>_rows.csv, <label>.log. Returns abortfork's exit code.
run_pass() {
    local label="$1" games="$2" seed0="$3" vnet="$4" opp="$5" odir="$6"
    mkdir -p "$odir" || return 1
    local rows="$odir/${label}_rows.csv" csv="$odir/${label}_games.csv" log="$odir/${label}.log"
    if [ -n "$vnet" ]; then
        write_gate_meta "$odir" || return 1
        ( export V3_VNET="$vnet"; "$BIN" "$ME" "$opp" "$games" "$seed0" 0 "$THREADS" 1 0 "$rows" "$csv" ) > "$log" 2>&1
    else
        ( unset V3_VNET V3_VNET_SCOPE V3_VNET_WAIT V3_VNET_POL_W V3_VNET_MAX_DLOSS V3_VNET_LAMBDA V3_VNET_EPS V3_VNET_PC; "$BIN" "$ME" "$opp" "$games" "$seed0" 0 "$THREADS" 1 0 "$rows" "$csv" ) > "$log" 2>&1
    fi
    local st=$?
    if [ "$st" -ne 0 ]; then
        echo "gate: $label pass (abortfork) failed (exit $st); tail of $log:" >&2
        tail -n 20 "$log" >&2
        return "$st"
    fi
    if [ ! -s "$csv" ]; then
        echo "gate: $label pass produced no games; tail of $log:" >&2
        tail -n 20 "$log" >&2
        return 1
    fi
    return 0
}

# single_summary <games.csv> <out.txt> <requested-games> : quick one-arm summary (GATE_BASE_ONLY=1)
single_summary() {
    awk -F, -v want="$3" '
    {
        n++; res = $3 + 0; st = $6 + 0; starts += st; if (st > 0) wstart++;
        if (res > 0) w++;
        else if (res < 0) {
            l++;
            if (($5 + 0) == 2) ren_during++;
            else if (($11 + 0) > 0 && (($9 + 0) - ($11 + 0)) <= 20000) post_ren++;
            else other++;
        } else d++;
        t_ms += ($9 + 0);
    }
    END {
        if (n == 0) { print "gate: no rows in games.csv"; exit 1 }
        ren = ren_during + post_ren;
        printf "games        %d (requested %d)\n", n, want;
        printf "W/D/L        %d / %d / %d\n", w, d, l;
        printf "win rate     %.1f%%   draw rate %.1f%%\n", 100.0 * w / n, 100.0 * d / n;
        printf "losses       %d total = REN-related %d (during REN %d, post-REN<=20s %d) + other %d\n", l, ren, ren_during, post_ren, other;
        printf "REN starts   %d total, %.2f per game (%d games with a start)\n", starts, starts / n, wstart;
        printf "avg time     %.1f s\n", (t_ms / n) / 1000.0;
    }' "$1" > "$2"
}

# run_pair <games> <opp> <outdir> <summary-name> : run paired baseline+candidate passes and gate_stats.
# Returns gate_stats exit code (0 PASS_*, 1 FAIL, 2 input error); writes <outdir>/summary.txt + stats.json.
run_pair() {
    local games="$1" opp="$2" odir="$3"
    mkdir -p "$odir" || return 2
    local base_csv="$odir/base_games.csv" cand_csv="$odir/cand_games.csv"
    echo "gate: paired pass baseline  games=$games seed0=$SEED0 V3_VNET=${BASE_VNET:-<unset>} opp=$opp" >&2
    run_pass base "$games" "$SEED0" "$BASE_VNET" "$opp" "$odir" || return 2
    echo "gate: paired pass candidate games=$games seed0=$SEED0 V3_VNET=$WEIGHTS opp=$opp" >&2
    run_pass cand "$games" "$SEED0" "$WEIGHTS" "$opp" "$odir" || return 2
    local args=()
    if [ -n "${GATE_MAX_DRAW_DELTA:-}" ]; then args+=(--max-draw-delta "$GATE_MAX_DRAW_DELTA"); fi
    if [ -n "${GATE_MIN_REN_RATIO:-}" ]; then args+=(--min-ren-ratio "$GATE_MIN_REN_RATIO"); fi
    local stats_err="$odir/gate_stats.err"
    "${PY[@]}" "$HERE/gate_stats.py" "$base_csv" "$cand_csv" "${args[@]}" --json "$odir/stats.json" \
        > "$odir/summary.txt" 2> "$stats_err"
    local st=$?
    cat "$odir/summary.txt"
    if [ -s "$stats_err" ]; then cat "$stats_err" >&2; fi
    return "$st"
}

echo "gate: games=$GAMES nodes=$NODES seed0=$SEED0 threads=$THREADS"
echo "gate: candidate  $ME  (V3_VNET=${WEIGHTS:-<none>} lambda=${V3_VNET_LAMBDA:-3} eps=${V3_VNET_EPS:-0} scope=${V3_VNET_SCOPE:-all} wait=${V3_VNET_WAIT:-0} pol_w=${V3_VNET_POL_W:-0} max_dloss=${V3_VNET_MAX_DLOSS:-0.02} pc=${V3_VNET_PC:-1})"
echo "gate: baseline   V3_VNET=${BASE_VNET:-<unset>}"
echo "gate: opponent   ${GATE_OPP}"
echo "gate: output     $OUT"

if [ "$SUITE" = "1" ]; then
    if [ "$BASE_ONLY" = "1" ]; then
        echo "gate: GATE_SUITE=1 with GATE_BASE_ONLY=1 is not supported; unset one of them" >&2; exit 2
    fi
    SUITE_OPPS="${GATE_SUITE_OPPS:-pool:switch,pool:openren,pool:atk,pool:pc}"
    IFS=',' read -r -a OPP_LIST <<< "$SUITE_OPPS"
    NOPP=${#OPP_LIST[@]}
    if [ "$NOPP" -lt 1 ]; then echo "gate: empty GATE_SUITE_OPPS" >&2; exit 2; fi
    PER_GAMES=()
    if [ "${GATE_SUITE_REPEAT:-0}" = "1" ]; then
        for ((i = 0; i < NOPP; i++)); do PER_GAMES+=("$GAMES"); done
        echo "gate: suite repeat: $GAMES games per opponent ($NOPP opponents)"
    else
        if [ "$GAMES" -lt "$NOPP" ]; then
            echo "gate: GAMES=$GAMES is smaller than the $NOPP suite opponents; use GATE_SUITE_REPEAT=1 or a larger GAMES" >&2
            exit 2
        fi
        base_n=$((GAMES / NOPP)); rem=$((GAMES % NOPP))
        for ((i = 0; i < NOPP; i++)); do
            g=$base_n; if [ "$i" -lt "$rem" ]; then g=$((g + 1)); fi
            PER_GAMES+=("$g")
        done
        echo "gate: suite split: $GAMES games split across $NOPP opponents"
    fi

    OVERALL=0
    SUCCESS_DIRS=()
    SUCCESS_OPPS=()
    for ((i = 0; i < NOPP; i++)); do
        opp="${OPP_LIST[$i]}"
        slug="$(printf '%s' "$opp" | tr -c 'A-Za-z0-9_.-' '_')"
        odir="$OUT/suite_${slug}"
        echo "gate: suite [$((i + 1))/$NOPP] opponent=$opp games=${PER_GAMES[$i]} -> $odir"
        run_pair "${PER_GAMES[$i]}" "$opp" "$odir"
        st=$?
        if [ "$st" -eq 0 ] || [ "$st" -eq 1 ]; then
            SUCCESS_DIRS+=("$odir"); SUCCESS_OPPS+=("$opp")
        fi
        if [ "$st" -gt "$OVERALL" ]; then OVERALL="$st"; fi
    done

    # Combined summary table from all per-opponent stats.json files.
    COMBINED="$OUT/summary.txt"
    "${PY[@]}" - "$COMBINED" "$OUT" "${SUCCESS_OPPS[@]}" <<'PYEOF'
import json, os, sys
out_path, out_dir = sys.argv[1], sys.argv[2]
opps = sys.argv[3:]
rows = []
for opp in opps:
    slug = "".join(c if (c.isalnum() or c in "_.-") else "_" for c in opp)
    p = os.path.join(out_dir, "suite_" + slug, "stats.json")
    if not os.path.exists(p):
        continue
    with open(p) as f:
        st = json.load(f)
    b, c = st["base"], st["cand"]
    ratio = (c["ren_starts_per_game"] / b["ren_starts_per_game"]) if b["ren_starts_per_game"] > 0 else float("nan")
    rows.append(dict(opp=opp, st=st, b=b, c=c, ratio=ratio))
lines = []
lines.append("=== AZ gate suite combined summary ===")
lines.append(f"opponents: {len(rows)}   paired games total: {sum(r['st']['n_pairs'] for r in rows)}")
header = (f"{'opponent':<16} {'games':>5} {'verdict':<18} {'base W/D/L':>13} {'cand W/D/L':>13} "
          f"{'baseL':>5} {'candL':>5} {'baseRENL':>8} {'candRENL':>8} {'d_draw':>7} {'renRatio':>8} "
          f"{'p_two':>8} {'p_one':>8}")
lines.append(header)
lines.append("-" * len(header))
for r in rows:
    st, b, c = r["st"], r["b"], r["c"]
    L = st["losses"]
    ratio_s = "-" if b["ren_starts_per_game"] <= 0 else f"{r['ratio']:.3f}"
    lines.append(
        f"{r['opp']:<16} {st['n_pairs']:>5d} {st['verdict']:<18} "
        f"{str(b['W']) + '/' + str(b['D']) + '/' + str(b['L']):>13} "
        f"{str(c['W']) + '/' + str(c['D']) + '/' + str(c['L']):>13} "
        f"{b['L']:>5d} {c['L']:>5d} {b['ren_losses']:>8d} {c['ren_losses']:>8d} "
        f"{st['delta']['draw_rate']:>+7.4f} {ratio_s:>8} "
        f"{L['p_two_sided']:>8.5f} {L['p_one_sided_improvement']:>8.5f}")
    for reason in st["fail_reasons"]:
        lines.append(f"    FAIL[{r['opp']}]: {reason}")
text = "\n".join(lines) + "\n"
with open(out_path, "w") as f:
    f.write(text)
sys.stdout.write(text)
PYEOF
    cat "$COMBINED" >/dev/null 2>&1 || true
    echo "gate: suite summaries under $OUT/suite_*/summary.txt"
    exit "$OVERALL"
fi

if [ "$BASE_ONLY" = "1" ]; then
    echo "gate: GATE_BASE_ONLY=1 -> running baseline pass only (V3_VNET=${BASE_VNET:-<unset>}, opp=$GATE_OPP)"
    mkdir -p "$OUT" || exit 1
    run_pass base "$GAMES" "$SEED0" "$BASE_VNET" "$GATE_OPP" "$OUT" || exit 1
    single_summary "$OUT/base_games.csv" "$OUT/summary.txt" "$GAMES"
    cat "$OUT/summary.txt"
    echo "gate: base games $OUT/base_games.csv"
    exit 0
fi

run_pair "$GAMES" "$GATE_OPP" "$OUT"
ST=$?
echo "gate: rows   $OUT/base_rows.csv $OUT/cand_rows.csv"
echo "gate: games  $OUT/base_games.csv $OUT/cand_games.csv"
echo "gate: log    $OUT/base.log $OUT/cand.log"
echo "gate: summary $OUT/summary.txt"
exit "$ST"
