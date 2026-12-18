#!/bin/bash
# Neon check 7, step 3: Phase-2A fork data collection (1,500 games, K=1). Resumable (shards of 50 games).
cd "$(dirname "$0")/../.."
source runs/long1/env.sh; unset V3_VNET V3_VNET_SCOPE
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
date; ./run/modefork-49750f1f8fad.exe 1500 16 2000000 data/mf_p2a_r1 --opp mix --score emp --boundary-sample --horizon-ms 25000 --k 1 --rollout-nodes 6000 --rollout-surv-min-h 0 --rollout-no-new-start --opp-pred-stride 4 --normal-t-min 0 --normal-t-max 240000 --start-rule-limit 2 --fire-rule-limit 1 --stack-min-sp 5 --max-per-game 4 --max-pc-per-game 0 --shard-games 50 >> logs/mf_p2a_r1.log 2>&1; echo rc $?; date
