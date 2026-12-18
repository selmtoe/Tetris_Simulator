#!/bin/bash
# Neon check 6, step 2b-2: 50-game G6-A audit (emp, k=2, opp-pred-stride 4).
cd "$(dirname "$0")/../.."
source runs/long1/env.sh; unset V3_VNET V3_VNET_SCOPE
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
ME="own30#theta=runs/tune5/theta_snap_0850.json;ren=20"
date; ./run/modefork-69985eef569d.exe 50 16 960000 data/mf_emp_g6a --me "$ME" --opp mix --score emp --k 2 --horizon-ms 25000 --rollout-nodes 6000 --rollout-pred-stride 1 --rollout-surv-min-h 0 --rollout-no-new-start --opp-pred-stride 4 --boundary-sample --max-per-game 4 --max-pc-per-game 0 --overwrite --shard-games 50 > logs/mf_emp_g6a.log 2>&1; echo rc $?; date
