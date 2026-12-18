#!/bin/bash
# Neon check 6, step 2b-1: opponent V3_PRED stride 1 vs 4 safety check (20 games each, k=2, emp score).
cd "$(dirname "$0")/../.."
source runs/long1/env.sh; unset V3_VNET V3_VNET_SCOPE
export V3_CAND_EQ=1 V3_CAND_STACK_NODES=6000 V3_CAND_ABORT_NODES=6000
ME="own30#theta=runs/tune5/theta_snap_0850.json;ren=20"
B=./run/modefork-69985eef569d.exe
C="--me $ME --opp mix --score emp --k 2 --horizon-ms 25000 --rollout-nodes 6000 --rollout-pred-stride 1 --rollout-surv-min-h 0 --rollout-no-new-start --boundary-sample --max-per-game 4 --max-pc-per-game 0 --overwrite --shard-games 20"
for s in 1 4; do date; $B 20 16 950000 data/mf_emp_s$s $C --opp-pred-stride $s > logs/mf_emp_s$s.log 2>&1; echo "s$s rc $?"; done; date
