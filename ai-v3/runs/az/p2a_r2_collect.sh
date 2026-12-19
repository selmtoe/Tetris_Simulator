#!/bin/bash
# Neon check 11: R2 multi-opponent fork collection. usage: p2a_r2_collect.sh <games> <seed0> <out_dir> <log>
cd "$(dirname "$0")/../.."
source runs/long1/env.sh; unset V3_VNET V3_VNET_SCOPE
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
date; ./run/modefork-6f533d56cc3a.exe "$1" 16 "$2" "$3" --me "own30#theta=runs/tune5/theta_snap_0850.json;ren=20" --opp mix --score emp --k 1 --horizon-ms 25000 --rollout-nodes 6000 --rollout-pred-stride 4 --opp-pred-stride 4 --rollout-surv-min-h 0 --rollout-no-new-start --normal-skip-n 6 --max-pc-per-game 0 --boundary-sample --max-per-game 6 --start-rule-limit 2 --fire-rule-limit 2 --max-per-stack 1 --early-start-prob 0.25 --normal-t-min 5000 --late-normal-min-t 30000 --normal-t-max 240000 --stack-min-sp 5 --rand-stack-sp --shard-games 50 >> "$4" 2>&1; echo rc $?; date
