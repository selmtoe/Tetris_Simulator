#!/usr/bin/env bash
# AZ gate (AZ-PREP-TASKS P5-2): play candidate vs production on fresh seeds with the native bench binary `abortfork`.
#
# usage: runs/az/gate.sh [games=400] [nodes=120000] [weights]
#   games    number of games (side alternates, abortfork)
#   nodes    node budget per move, a multiple of 1000 (120000 = the gate setting, 30000 for quick checks)
#   weights  VNet weights file (default: $V3_VNET); without one the candidate runs with the rule chooser only
# env: THREADS (default: nproc), SEED (seed0 override), OUT_DIR, GATE_ME / GATE_OPP (bot spec overrides),
#      V3_VNET_LAMBDA / V3_VNET_EPS (passed through to the chooser)
# Pass rule (decided 2026-12-17): fewer losses than production (draws do not count against it; the chooser's score
# is P(win) - 3 P(loss), a draw is 0). Also look at the draw rate and REN starts per game, so a net that dodges
# into draws or stops starting REN is caught. Run it again with GATE_OPP=pool:openren and GATE_OPP=pool:pc
# (evaluation-only opponents; PC opponents are never in the training mix).
#
# The simulator/production environment is sourced from runs/long1/env.sh. The candidate is the switch built from
# $ME (with V3_VNET), the production opponent is $OPP (the same ownK spec with pc=0). Results are parsed from
# abortfork's games.csv:
#   col 3 result (+1 win / 0 draw / -1 loss), col 5 mode at the end (2 = during REN),
#   col 6 REN starts, col 9 match time_ms, col 11 last REN end time_ms.
# A loss is "post-REN" when last REN end > 0 and time_ms - last_ren_end_ms <= 20000.
set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
ORIG_PWD="$PWD"

if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
    sed -n '2,24p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit 0
fi

GAMES="${1:-${GAMES:-400}}"
NODES="${2:-${NODES:-120000}}"
WEIGHTS="${3:-${V3_VNET:-}}"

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
. runs/long1/env.sh

ME="${GATE_ME:-own${K}${TH}}"
OPP="${GATE_OPP:-own${K}${TH};pc=0}"

if [ -n "$WEIGHTS" ]; then
    if [ ! -f "$WEIGHTS" ]; then echo "gate: weights file not found: $WEIGHTS" >&2; exit 2; fi
    case "$WEIGHTS" in
        /*|[A-Za-z]:[\\/]*) ;;
        *) WEIGHTS="$ORIG_PWD/$WEIGHTS" ;;
    esac
    if command -v cygpath >/dev/null 2>&1; then WEIGHTS="$(cygpath -m "$WEIGHTS")"; fi
    export V3_VNET="$WEIGHTS"
else
    unset V3_VNET
    echo "gate: no weights given (V3_VNET unset) - candidate uses the rule chooser only" >&2
fi

THREADS="${THREADS:-$(nproc 2>/dev/null || echo 4)}"
if [ -n "${SEED:-}" ]; then
    SEED0="$SEED"
else
    # fresh seeds every gate run: seconds + pid, never the same twice
    SEED0=$(( ( $(date +%s) % 100000000 ) * 100 + ($$ % 100) ))
fi
case "$SEED0" in ''|*[!0-9]*) echo "gate: SEED must be a non-negative integer: $SEED0" >&2; exit 2 ;; esac

BIN="$ROOT/target/release/abortfork.exe"
[ -x "$BIN" ] || BIN="$ROOT/target/release/abortfork"
if [ ! -x "$BIN" ]; then
    echo "gate: abortfork binary not found; building (cargo build --release -p bench --bin abortfork --no-default-features)" >&2
    CARGO="${CARGO:-cargo}"
    if ! command -v "$CARGO" >/dev/null 2>&1 && [ -x "$USERPROFILE/.cargo/bin/cargo.exe" ]; then CARGO="$USERPROFILE/.cargo/bin/cargo.exe"; fi
    "$CARGO" build --release -p bench --bin abortfork --no-default-features >&2 || { echo "gate: build failed" >&2; exit 1; }
    BIN="$ROOT/target/release/abortfork.exe"
    [ -x "$BIN" ] || BIN="$ROOT/target/release/abortfork"
fi

STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${OUT_DIR:-$ROOT/runs/az/out/gate_${STAMP}_$$}"
mkdir -p "$OUT" || exit 1
ROWS="$OUT/rows.csv"
GAMES_CSV="$OUT/games.csv"
LOG="$OUT/abortfork.log"

echo "gate: games=$GAMES nodes=$NODES seed0=$SEED0 threads=$THREADS"
echo "gate: candidate  $ME  (V3_VNET=${V3_VNET:-<none>} lambda=${V3_VNET_LAMBDA:-3} eps=${V3_VNET_EPS:-0})"
echo "gate: production $OPP"
echo "gate: output $OUT"

# abortfork <me> <opp> <seeds> <seed0> <K> <threads> <stride> <max_per_stack> <rows.csv> <games.csv>
# K=0 / max_per_stack=0: plain match bench (no fork rows); the switch is the candidate side (alternating).
"$BIN" "$ME" "$OPP" "$GAMES" "$SEED0" 0 "$THREADS" 1 0 "$ROWS" "$GAMES_CSV" > "$LOG" 2>&1
ST=$?
if [ "$ST" -ne 0 ]; then
    echo "gate: abortfork failed (exit $ST); tail of $LOG:" >&2
    tail -n 20 "$LOG" >&2
    exit "$ST"
fi
if [ ! -s "$GAMES_CSV" ]; then
    echo "gate: no games were played; tail of $LOG:" >&2
    tail -n 20 "$LOG" >&2
    exit 1
fi

awk -F, -v want="$GAMES" '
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
}' "$GAMES_CSV" > "$OUT/summary.txt"
ST=$?
cat "$OUT/summary.txt"
if [ "$ST" -ne 0 ]; then exit "$ST"; fi
echo "gate: rows   $ROWS"
echo "gate: games  $GAMES_CSV"
echo "gate: log    $LOG"
