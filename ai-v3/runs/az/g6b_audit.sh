#!/bin/bash
# Neon check 7, step 2: G6-B 50-game re-audit.
cd "$(dirname "$0")/../.."
source runs/long1/env.sh; unset V3_VNET V3_VNET_SCOPE
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
date; ./run/modefork-49750f1f8fad.exe 50 12 970000 data/mf_g6b_audit --opp mix --score emp --boundary-sample --horizon-ms 25000 --k 2 --rollout-nodes 6000 --rollout-surv-min-h 0 --rollout-no-new-start --opp-pred-stride 4 --normal-t-min 0 --normal-t-max 240000 --start-rule-limit 2 --fire-rule-limit 1 --stack-min-sp 5 --max-per-game 4 --max-pc-per-game 0 --shard-games 50 --overwrite > logs/mf_g6b_audit.log 2>&1; echo rc $?; date
