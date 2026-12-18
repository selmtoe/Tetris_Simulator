#!/usr/bin/env bash
# Phase-2A training pipeline for the AZ chooser:
#   modefork shards -> Stage 1 frozen-V fork-head warmup -> optional Stage 2 unfrozen joint
#   fine-tune (Phase-1 + fork mix) -> azcheck -> az_eval -> ready-to-run screening gate command.
#
# usage:
#   runs/az/train_phase2a.sh --init-az <v1_best.az> --fork-data <dir_or_glob> --out-dir <dir> [options]
#   runs/az/train_phase2a.sh <v1_best.az> <fork_data> <out_dir> [options]
#
# required:
#   --init-az <v1_best.az>      Phase-1 state value model (.az)
#   --fork-data <dir_or_glob>   Phase-2A modefork shards (.azd files, directory or glob)
#   --out-dir <dir>             output directory for .az/.io/.pt/logs/eval JSON
#
# optional:
#   --p1-data <dir_or_glob>     Phase-1 shards for optional Stage 2 unfrozen joint fine-tune
#                               (if omitted, only Stage 1 frozen-V training is run)
#   --arch-flags "<flags>"      architecture flags for az_train.py
#                               (default: "--variant conv2d --channels 16,24,16 --strides 1,2,1 --pool 2,5 --hs 128")
#   --stage1-epochs 12          Stage-1 epochs
#   --stage1-lr 1e-3            Stage-1 learning rate
#   --stage1-batch 128          Stage-1 batch size
#   --stage2-epochs 4           Stage-2 epochs
#   --stage2-lr 1e-4            Stage-2 learning rate
#   --stage2-batch 256          Stage-2 batch size
#   --fork-batch-frac 0.5       Stage-2 fraction of each batch drawn from fork records
#   --pol-weight 0.5            policy loss weight
#   --q-weight 1.0              Q loss weight
#   --dq-reg 1e-4               dq regularization weight
#   --dropout 0.1               training-only dropout
#   --wdl-horizon-ms 0          near-horizon WDL target horizon in ms (0 = legacy full-game; default 0)
#   --lambda-val 3.0            lambda for the fork/lift score S = p0 - lambda*p2 in az_eval (default 3.0)
#   --max-dloss 0.02            max Q loss-rate increase for the simulated VNetChooser override (default 0.02)
#   --run-ablate-plane          also run az_eval --ablate-plane all diagnostics on Stage-1/2 fork evals
#   --val-mod 5                 validation split: game_id % val_mod == 0
#   --seed 0                    random seed
#   --device auto               auto|cuda|cpu (use cpu for light/test runs)
#   --dry-run                   print the exact commands without executing them
#   -h, --help                  show this help
#
# Relative input/output paths are resolved from the workspace root (the directory containing train/
# and runs/). Stage 1 trains only the fork/candidate head on pure fork data with the trunk/state/V
# heads frozen; Stage 2 (when --p1-data is given) gently unfreezes the whole net and mixes Phase-1
# trajectory records with fork records via --fork-batch-frac. Exit code: 0 success, 1 runtime or
# Gate-G5 regression failure, 2 usage/input error.
set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"

usage() {
    cat <<'EOF'
Phase-2A AZ training pipeline (modefork -> frozen-V head warmup -> optional joint fine-tune)

usage:
  runs/az/train_phase2a.sh --init-az <v1_best.az> --fork-data <dir_or_glob> --out-dir <dir> [options]
  runs/az/train_phase2a.sh <v1_best.az> <fork_data> <out_dir> [options]

required:
  --init-az <v1_best.az>      Phase-1 state value model (.az)
  --fork-data <dir_or_glob>   Phase-2A modefork shards (.azd files, directory or glob)
  --out-dir <dir>             output directory for .az/.io/.pt/logs/eval JSON

optional:
  --p1-data <dir_or_glob>     Phase-1 shards for optional Stage 2 unfrozen joint fine-tune
                              (if omitted, only Stage 1 frozen-V training is run)
  --arch-flags "<flags>"      architecture flags for az_train.py
                              (default: "--variant conv2d --channels 16,24,16 --strides 1,2,1 --pool 2,5 --hs 128")
  --stage1-epochs 12          Stage-1 epochs
  --stage1-lr 1e-3            Stage-1 learning rate
  --stage1-batch 128          Stage-1 batch size
  --stage2-epochs 4           Stage-2 epochs
  --stage2-lr 1e-4            Stage-2 learning rate
  --stage2-batch 256          Stage-2 batch size
  --fork-batch-frac 0.5       Stage-2 fraction of each batch drawn from fork records
  --pol-weight 0.5            policy loss weight
  --q-weight 1.0              Q loss weight
  --dq-reg 1e-4               dq regularization weight
  --dropout 0.1               training-only dropout
  --wdl-horizon-ms 0          near-horizon WDL target horizon in ms (0 = legacy full-game; default 0)
  --lambda-val 3.0            lambda for the fork/lift score S = p0 - lambda*p2 in az_eval (default 3.0)
  --max-dloss 0.02            max Q loss-rate increase for the simulated VNetChooser override (default 0.02)
  --run-ablate-plane          also run az_eval --ablate-plane all diagnostics on Stage-1/2 fork evals
  --val-mod 5                 validation split: game_id % val_mod == 0
  --seed 0                    random seed
  --device auto               auto|cuda|cpu (use cpu for light/test runs)
  --dry-run                   print the exact commands without executing them
  -h, --help                  show this help

Stage 1: az_train.py --freeze-v --q-fork-only --pol-fork-only on fork data, exports v2a_stage1.az
and v2a_stage1.pt, then runs azcheck check and az_eval on the fork validation split.
Stage 2 (only with --p1-data): az_train.py --init-ckpt v2a_stage1.pt --q-fork-only --pol-fork-only
--fork-batch-frac <frac> on [p1, fork], exports v2a_stage2.az, runs azcheck check, evaluates fork
data and Phase-1 data (--state-only) and checks that Gate G5 does not regress.
--wdl-horizon-ms > 0 adds --wdl-horizon-ms to the Stage-2 train, Stage-1 eval, Stage-2 fork eval
and Stage-2 Phase-1 eval commands. --lambda-val/--max-dloss are passed to both fork az_eval calls
and echoed in the gate command. --run-ablate-plane adds az_eval --ablate-plane all diagnostics
(eval_stage1_fork_ablate_plane.json / eval_stage2_fork_ablate_plane.json) and prints a delta line.
Finally prints the exact Phase-2A screening gate command with V3_VNET_SCOPE=mode; V3_VNET_POL_W is 0
when --pol-weight is numerically zero, otherwise 0.1.
EOF
}

die() {
    echo "train_phase2a: $*" >&2
    exit 2
}

fail() {
    echo "train_phase2a: $*" >&2
    exit 1
}

DRY_RUN=0
INIT_AZ=""
FORK_DATA=""
OUT_DIR=""
P1_DATA=""
ARCH_FLAGS="--variant conv2d --channels 16,24,16 --strides 1,2,1 --pool 2,5 --hs 128"
STAGE1_EPOCHS=12
STAGE1_LR=1e-3
STAGE1_BATCH=128
STAGE2_EPOCHS=4
STAGE2_LR=1e-4
STAGE2_BATCH=256
FORK_BATCH_FRAC=0.5
POL_WEIGHT=0.5
Q_WEIGHT=1.0
DQ_REG=1e-4
DROPOUT=0.1
WDL_HORIZON_MS=0
LAMBDA_VAL=3.0
MAX_DLOSS=0.02
RUN_ABLATE_PLANE=0
VAL_MOD=5
SEED=0
DEVICE=auto
POS=()

while [ "$#" -gt 0 ]; do
    case "$1" in
        -h|--help)
            usage
            exit 0
            ;;
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        --init-az)
            [ "$#" -ge 2 ] || die "--init-az requires a value"
            INIT_AZ="$2"
            shift 2
            ;;
        --init-az=*)
            INIT_AZ="${1#*=}"
            shift
            ;;
        --fork-data)
            [ "$#" -ge 2 ] || die "--fork-data requires a value"
            FORK_DATA="$2"
            shift 2
            ;;
        --fork-data=*)
            FORK_DATA="${1#*=}"
            shift
            ;;
        --out-dir)
            [ "$#" -ge 2 ] || die "--out-dir requires a value"
            OUT_DIR="$2"
            shift 2
            ;;
        --out-dir=*)
            OUT_DIR="${1#*=}"
            shift
            ;;
        --p1-data)
            [ "$#" -ge 2 ] || die "--p1-data requires a value"
            P1_DATA="$2"
            shift 2
            ;;
        --p1-data=*)
            P1_DATA="${1#*=}"
            shift
            ;;
        --arch-flags)
            [ "$#" -ge 2 ] || die "--arch-flags requires a value"
            ARCH_FLAGS="$2"
            shift 2
            ;;
        --arch-flags=*)
            ARCH_FLAGS="${1#*=}"
            shift
            ;;
        --stage1-epochs)
            [ "$#" -ge 2 ] || die "--stage1-epochs requires a value"
            STAGE1_EPOCHS="$2"
            shift 2
            ;;
        --stage1-epochs=*)
            STAGE1_EPOCHS="${1#*=}"
            shift
            ;;
        --stage1-lr)
            [ "$#" -ge 2 ] || die "--stage1-lr requires a value"
            STAGE1_LR="$2"
            shift 2
            ;;
        --stage1-lr=*)
            STAGE1_LR="${1#*=}"
            shift
            ;;
        --stage1-batch)
            [ "$#" -ge 2 ] || die "--stage1-batch requires a value"
            STAGE1_BATCH="$2"
            shift 2
            ;;
        --stage1-batch=*)
            STAGE1_BATCH="${1#*=}"
            shift
            ;;
        --stage2-epochs)
            [ "$#" -ge 2 ] || die "--stage2-epochs requires a value"
            STAGE2_EPOCHS="$2"
            shift 2
            ;;
        --stage2-epochs=*)
            STAGE2_EPOCHS="${1#*=}"
            shift
            ;;
        --stage2-lr)
            [ "$#" -ge 2 ] || die "--stage2-lr requires a value"
            STAGE2_LR="$2"
            shift 2
            ;;
        --stage2-lr=*)
            STAGE2_LR="${1#*=}"
            shift
            ;;
        --stage2-batch)
            [ "$#" -ge 2 ] || die "--stage2-batch requires a value"
            STAGE2_BATCH="$2"
            shift 2
            ;;
        --stage2-batch=*)
            STAGE2_BATCH="${1#*=}"
            shift
            ;;
        --fork-batch-frac)
            [ "$#" -ge 2 ] || die "--fork-batch-frac requires a value"
            FORK_BATCH_FRAC="$2"
            shift 2
            ;;
        --fork-batch-frac=*)
            FORK_BATCH_FRAC="${1#*=}"
            shift
            ;;
        --pol-weight)
            [ "$#" -ge 2 ] || die "--pol-weight requires a value"
            POL_WEIGHT="$2"
            shift 2
            ;;
        --pol-weight=*)
            POL_WEIGHT="${1#*=}"
            shift
            ;;
        --q-weight)
            [ "$#" -ge 2 ] || die "--q-weight requires a value"
            Q_WEIGHT="$2"
            shift 2
            ;;
        --q-weight=*)
            Q_WEIGHT="${1#*=}"
            shift
            ;;
        --dq-reg)
            [ "$#" -ge 2 ] || die "--dq-reg requires a value"
            DQ_REG="$2"
            shift 2
            ;;
        --dq-reg=*)
            DQ_REG="${1#*=}"
            shift
            ;;
        --dropout)
            [ "$#" -ge 2 ] || die "--dropout requires a value"
            DROPOUT="$2"
            shift 2
            ;;
        --dropout=*)
            DROPOUT="${1#*=}"
            shift
            ;;
        --val-mod)
            [ "$#" -ge 2 ] || die "--val-mod requires a value"
            VAL_MOD="$2"
            shift 2
            ;;
        --val-mod=*)
            VAL_MOD="${1#*=}"
            shift
            ;;
        --seed)
            [ "$#" -ge 2 ] || die "--seed requires a value"
            SEED="$2"
            shift 2
            ;;
        --seed=*)
            SEED="${1#*=}"
            shift
            ;;
        --device)
            [ "$#" -ge 2 ] || die "--device requires a value"
            DEVICE="$2"
            shift 2
            ;;
        --device=*)
            DEVICE="${1#*=}"
            shift
            ;;
        --wdl-horizon-ms)
            [ "$#" -ge 2 ] || die "--wdl-horizon-ms requires a value"
            WDL_HORIZON_MS="$2"
            shift 2
            ;;
        --wdl-horizon-ms=*)
            WDL_HORIZON_MS="${1#*=}"
            shift
            ;;
        --lambda-val)
            [ "$#" -ge 2 ] || die "--lambda-val requires a value"
            LAMBDA_VAL="$2"
            shift 2
            ;;
        --lambda-val=*)
            LAMBDA_VAL="${1#*=}"
            shift
            ;;
        --max-dloss)
            [ "$#" -ge 2 ] || die "--max-dloss requires a value"
            MAX_DLOSS="$2"
            shift 2
            ;;
        --max-dloss=*)
            MAX_DLOSS="${1#*=}"
            shift
            ;;
        --run-ablate-plane)
            RUN_ABLATE_PLANE=1
            shift
            ;;
        --run-ablate-plane=*)
            case "${1#*=}" in
                1|true|yes|on) RUN_ABLATE_PLANE=1 ;;
                0|false|no|off) RUN_ABLATE_PLANE=0 ;;
                *) die "--run-ablate-plane expects 0/1 (got: ${1#*=})" ;;
            esac
            shift
            ;;
        --)
            shift
            while [ "$#" -gt 0 ]; do
                POS+=("$1")
                shift
            done
            ;;
        -*)
            die "unknown option: $1 (see --help)"
            ;;
        *)
            POS+=("$1")
            shift
            ;;
    esac
done

if [ "${#POS[@]}" -gt 0 ]; then
    if [ -z "$INIT_AZ" ] && [ -z "$FORK_DATA" ] && [ -z "$OUT_DIR" ] && [ "${#POS[@]}" -eq 3 ]; then
        INIT_AZ="${POS[0]}"
        FORK_DATA="${POS[1]}"
        OUT_DIR="${POS[2]}"
    else
        die "unexpected positional arguments: ${POS[*]} (use --help)"
    fi
fi

[ -n "$INIT_AZ" ] || die "--init-az is required (see --help)"
[ -n "$FORK_DATA" ] || die "--fork-data is required (see --help)"
[ -n "$OUT_DIR" ] || die "--out-dir is required (see --help)"

case "$WDL_HORIZON_MS" in
    ''|*[!0-9]*) die "--wdl-horizon-ms must be a non-negative integer (got: $WDL_HORIZON_MS)" ;;
esac
WDL_HORIZON_MS=$((10#$WDL_HORIZON_MS))
NUM_RE='^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?$'
awk -v v="$LAMBDA_VAL" -v re="$NUM_RE" 'BEGIN { exit !(v ~ re) }' \
    || die "--lambda-val must be a finite number (got: $LAMBDA_VAL)"
awk -v v="$MAX_DLOSS" -v re="$NUM_RE" 'BEGIN { exit !(v ~ re) }' \
    || die "--max-dloss must be a finite number (got: $MAX_DLOSS)"

HORIZON_ARGS=()
if [ "$WDL_HORIZON_MS" -gt 0 ]; then
    HORIZON_ARGS=(--wdl-horizon-ms "$WDL_HORIZON_MS")
fi
GATE_POL_W=0.1
if awk -v p="$POL_WEIGHT" -v re="$NUM_RE" 'BEGIN { exit !(p ~ re && (p + 0) == 0) }'; then
    GATE_POL_W=0
fi

cd "$ROOT" || fail "cannot cd to workspace root: $ROOT"

if [ -n "${PYTHON:-}" ]; then
    PY=()
    read -r -a PY <<< "$PYTHON"
else
    PY=(py -3.11)
fi

ARCH_ARR=()
if [ -n "$ARCH_FLAGS" ]; then
    read -r -a ARCH_ARR <<< "$ARCH_FLAGS"
fi

if [ "$DRY_RUN" != "1" ]; then
    [ -f "$INIT_AZ" ] || die "--init-az file not found: $INIT_AZ"
    if [ ! -e "$FORK_DATA" ] && ! compgen -G "$FORK_DATA" >/dev/null 2>&1; then
        die "--fork-data not found (need a file, directory or matching glob): $FORK_DATA"
    fi
    if [ -n "$P1_DATA" ]; then
        if [ ! -e "$P1_DATA" ] && ! compgen -G "$P1_DATA" >/dev/null 2>&1; then
            die "--p1-data not found (need a file, directory or matching glob): $P1_DATA"
        fi
    fi
    mkdir -p "$OUT_DIR" || fail "cannot create output directory: $OUT_DIR"
fi

# azcheck is optional: skip with a clean warning when it has not been built.
AZCHECK=""
if [ -x "target/release/azcheck.exe" ]; then
    AZCHECK="target/release/azcheck.exe"
elif [ -x "target/release/azcheck" ]; then
    AZCHECK="target/release/azcheck"
fi

run_cmd() {
    if [ "$DRY_RUN" = "1" ]; then
        printf '+'
        printf ' %s' "$@"
        printf '\n'
        return 0
    fi
    printf '+'
    printf ' %s' "$@"
    printf '\n'
    "$@"
}

run_step() {
    local desc="$1"
    shift
    if ! run_cmd "$@"; then
        fail "$desc failed"
    fi
}

run_azcheck() {
    local az="$1"
    local io="$2"
    if [ -n "$AZCHECK" ]; then
        run_step "azcheck check $az" "$AZCHECK" check "$az" "$io"
    elif [ "$DRY_RUN" = "1" ]; then
        printf '+ azcheck check %s %s  # (skipped if target/release/azcheck[.exe] is not built)\n' "$az" "$io"
    else
        echo "train_phase2a: warning: azcheck not built (target/release/azcheck[.exe] missing); skipping check of $az" >&2
    fi
}

# check_g5_report <report.json> <label>: verify Gate G5 still passes (non-regression guard for Stage 2 P1).
check_g5_report() {
    local report="$1"
    local label="$2"
    if [ ! -f "$report" ]; then
        echo "train_phase2a: warning: missing eval report $report; cannot check Gate G5 ($label)" >&2
        return 1
    fi
    "${PY[@]}" - "$report" "$label" <<'PYEOF'
import json
import sys

path, label = sys.argv[1], sys.argv[2]
with open(path, "r") as f:
    rep = json.load(f)
g5 = rep.get("g5", {}) or {}
so = (rep.get("state", {}) or {}).get("overall", {}) or {}
ok = bool(g5.get("pass"))
print(f"G5[{label}]: {'PASS' if ok else 'FAIL'}  wdl_ce={so.get('wdl_ce')} "
      f"wdl_brier={so.get('wdl_brier')} loss_auc={so.get('roc_auc_loss')}")
if not ok:
    for key in ("ce_delta_ok", "brier_delta_ok", "died20_auc_ok", "loss_auc_ok", "loss_auc_target_ok"):
        print(f"  {key}={g5.get(key)}")
sys.exit(0 if ok else 1)
PYEOF
}

# print_ablate_delta <normal.json> <ablated.json> <label>: concise delta summary (ablated - normal).
print_ablate_delta() {
    local normal="$1"
    local ablated="$2"
    local label="$3"
    if [ ! -f "$normal" ] || [ ! -f "$ablated" ]; then
        echo "train_phase2a: warning: missing report for ablate-plane delta ($label): $normal / $ablated" >&2
        return 0
    fi
    "${PY[@]}" - "$normal" "$ablated" "$label" <<'PYEOF'
import json
import sys

normal_path, ablated_path, label = sys.argv[1], sys.argv[2], sys.argv[3]
with open(normal_path, "r") as f:
    a = json.load(f)
with open(ablated_path, "r") as f:
    b = json.load(f)


def g(rep, *keys):
    cur = rep
    for k in keys:
        if not isinstance(cur, dict):
            return None
        cur = cur.get(k)
    return cur


def f(v):
    if v is None or isinstance(v, bool):
        return "n/a"
    if isinstance(v, (int, float)):
        return f"{float(v):+.4f}"
    return str(v)


def part(name, keypath):
    va = g(a, *keypath)
    vb = g(b, *keypath)
    d = None
    if (isinstance(va, (int, float)) and isinstance(vb, (int, float))
            and not isinstance(va, bool) and not isinstance(vb, bool)):
        d = float(vb) - float(va)
    return f"{name} normal={f(va)} ablated={f(vb)} delta={f(d)}"


parts = [
    part("q_ce", ("fork_lift", "q_ce")),
    part("delta_q_vs_v", ("fork_lift", "delta_q_vs_v")),
    part("StartStack.roc_auc_kill", ("fork_lift", "normal_start", "per_action", "StartStack", "roc_auc_kill")),
    part("StartStack.roc_auc_die", ("fork_lift", "normal_start", "per_action", "StartStack", "roc_auc_die")),
]
print(f"ablate_plane delta[{label}] (ablated - normal): " + " | ".join(parts))
PYEOF
}

echo "train_phase2a: root=$ROOT dry_run=$DRY_RUN"
echo "train_phase2a: init_az=$INIT_AZ fork_data=$FORK_DATA out_dir=$OUT_DIR p1_data=${P1_DATA:-<none>}"
echo "train_phase2a: stage1 epochs=$STAGE1_EPOCHS lr=$STAGE1_LR batch=$STAGE1_BATCH | stage2 epochs=$STAGE2_EPOCHS lr=$STAGE2_LR batch=$STAGE2_BATCH fork_batch_frac=$FORK_BATCH_FRAC"
echo "train_phase2a: q_weight=$Q_WEIGHT pol_weight=$POL_WEIGHT dq_reg=$DQ_REG dropout=$DROPOUT val_mod=$VAL_MOD seed=$SEED device=$DEVICE"
echo "train_phase2a: wdl_horizon_ms=$WDL_HORIZON_MS lambda_val=$LAMBDA_VAL max_dloss=$MAX_DLOSS run_ablate_plane=$RUN_ABLATE_PLANE gate_pol_w=$GATE_POL_W"

# ---------------------------------------------------------------- Stage 1: frozen-V fork-head warmup
echo
echo "== Stage 1: frozen-V candidate head training on pure fork data =="
run_step "Stage 1 training" \
    "${PY[@]}" train/az_train.py \
    --data "$FORK_DATA" \
    --init-az "$INIT_AZ" \
    --freeze-v --q-fork-only --pol-fork-only \
    --q-weight "$Q_WEIGHT" --pol-weight "$POL_WEIGHT" --dq-reg "$DQ_REG" \
    "${ARCH_ARR[@]}" \
    --dropout "$DROPOUT" \
    --epochs "$STAGE1_EPOCHS" --batch "$STAGE1_BATCH" --lr "$STAGE1_LR" \
    --weight-decay 1e-3 --val-mod "$VAL_MOD" --seed "$SEED" --device "$DEVICE" \
    --out "$OUT_DIR/v2a_stage1.az" --save-ckpt "$OUT_DIR/v2a_stage1.pt"

echo
echo "== Stage 1 verification: azcheck + az_eval on fork validation split =="
run_azcheck "$OUT_DIR/v2a_stage1.az" "$OUT_DIR/v2a_stage1.io"
run_step "Stage 1 evaluation" \
    "${PY[@]}" train/az_eval.py \
    --model "$OUT_DIR/v2a_stage1.az" \
    --data "$FORK_DATA" \
    --val-mod "$VAL_MOD" --device "$DEVICE" \
    --lambda-val "$LAMBDA_VAL" --max-dloss "$MAX_DLOSS" \
    "${HORIZON_ARGS[@]}" \
    --out "$OUT_DIR/eval_stage1_fork.json"
if [ "$RUN_ABLATE_PLANE" = "1" ]; then
    echo
    echo "== Stage 1 ablate-plane all diagnostic (24x10 board planes zeroed in net input only) =="
    run_step "Stage 1 ablate-plane evaluation" \
        "${PY[@]}" train/az_eval.py \
        --model "$OUT_DIR/v2a_stage1.az" \
        --data "$FORK_DATA" \
        --val-mod "$VAL_MOD" --device "$DEVICE" \
        --lambda-val "$LAMBDA_VAL" --max-dloss "$MAX_DLOSS" \
        "${HORIZON_ARGS[@]}" \
        --ablate-plane all \
        --out "$OUT_DIR/eval_stage1_fork_ablate_plane.json"
    if [ "$DRY_RUN" != "1" ]; then
        print_ablate_delta "$OUT_DIR/eval_stage1_fork.json" \
            "$OUT_DIR/eval_stage1_fork_ablate_plane.json" "stage1_fork"
    fi
fi

G5_STATUS=0
GATE_MODEL="$OUT_DIR/v2a_stage1.az"

# ---------------------------------------------------------------- Stage 2: optional unfrozen joint fine-tune
if [ -n "$P1_DATA" ]; then
    echo
    echo "== Stage 2: gentle unfrozen joint fine-tune (Phase-1 + fork mix, fork_batch_frac=$FORK_BATCH_FRAC) =="
    run_step "Stage 2 training" \
        "${PY[@]}" train/az_train.py \
        --data "$P1_DATA" "$FORK_DATA" \
        --init-ckpt "$OUT_DIR/v2a_stage1.pt" \
        --q-fork-only --pol-fork-only \
        --fork-batch-frac "$FORK_BATCH_FRAC" \
        --wdl-weight 1.0 --aux-weight 0.5 \
        --q-weight "$Q_WEIGHT" --pol-weight "$POL_WEIGHT" --dq-reg "$DQ_REG" \
        "${ARCH_ARR[@]}" \
        --dropout "$DROPOUT" \
        --epochs "$STAGE2_EPOCHS" --batch "$STAGE2_BATCH" --lr "$STAGE2_LR" \
        --weight-decay 1e-4 --val-mod "$VAL_MOD" --seed "$SEED" --device "$DEVICE" \
        "${HORIZON_ARGS[@]}" \
        --out "$OUT_DIR/v2a_stage2.az" --save-ckpt "$OUT_DIR/v2a_stage2.pt"

    echo
    echo "== Stage 2 verification: azcheck + az_eval (fork and Phase-1 state-only) =="
    run_azcheck "$OUT_DIR/v2a_stage2.az" "$OUT_DIR/v2a_stage2.io"
    run_step "Stage 2 fork evaluation" \
        "${PY[@]}" train/az_eval.py \
        --model "$OUT_DIR/v2a_stage2.az" \
        --data "$FORK_DATA" \
        --val-mod "$VAL_MOD" --device "$DEVICE" \
        --lambda-val "$LAMBDA_VAL" --max-dloss "$MAX_DLOSS" \
        "${HORIZON_ARGS[@]}" \
        --out "$OUT_DIR/eval_stage2_fork.json"
    if [ "$RUN_ABLATE_PLANE" = "1" ]; then
        echo
        echo "== Stage 2 ablate-plane all diagnostic (24x10 board planes zeroed in net input only) =="
        run_step "Stage 2 ablate-plane evaluation" \
            "${PY[@]}" train/az_eval.py \
            --model "$OUT_DIR/v2a_stage2.az" \
            --data "$FORK_DATA" \
            --val-mod "$VAL_MOD" --device "$DEVICE" \
            --lambda-val "$LAMBDA_VAL" --max-dloss "$MAX_DLOSS" \
            "${HORIZON_ARGS[@]}" \
            --ablate-plane all \
            --out "$OUT_DIR/eval_stage2_fork_ablate_plane.json"
        if [ "$DRY_RUN" != "1" ]; then
            print_ablate_delta "$OUT_DIR/eval_stage2_fork.json" \
                "$OUT_DIR/eval_stage2_fork_ablate_plane.json" "stage2_fork"
        fi
    fi
    run_step "Stage 2 Phase-1 evaluation" \
        "${PY[@]}" train/az_eval.py \
        --model "$OUT_DIR/v2a_stage2.az" \
        --data "$P1_DATA" \
        --val-mod "$VAL_MOD" --device "$DEVICE" --state-only \
        "${HORIZON_ARGS[@]}" \
        --out "$OUT_DIR/eval_stage2_p1.json"
    if [ "$DRY_RUN" != "1" ]; then
        if ! check_g5_report "$OUT_DIR/eval_stage2_p1.json" "stage2_p1"; then
            G5_STATUS=1
        fi
    fi
    GATE_MODEL="$OUT_DIR/v2a_stage2.az"
fi

echo
echo "== Phase-2A screening gate command (ready to run) =="
GATE_CMD="V3_VNET_SCOPE=mode V3_VNET_WAIT=0 V3_VNET_POL_W=$GATE_POL_W V3_VNET_MAX_DLOSS=$MAX_DLOSS V3_VNET_LAMBDA=$LAMBDA_VAL V3_VNET_EPS=0 runs/az/gate.sh 400 120000 \"$GATE_MODEL\" pool:switch"
echo "$GATE_CMD"

if [ "$DRY_RUN" = "1" ]; then
    echo "train_phase2a: dry-run complete; no commands were executed."
    exit 0
fi

echo "train_phase2a: done. outputs in $OUT_DIR"
if [ "$G5_STATUS" -ne 0 ]; then
    echo "train_phase2a: WARNING: Stage-2 Phase-1 Gate G5 regressed (see $OUT_DIR/eval_stage2_p1.json); do not gate yet" >&2
    exit 1
fi
exit 0
