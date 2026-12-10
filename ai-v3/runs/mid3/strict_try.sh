#!/bin/bash
# one game per seed, our side = every-piece pred2 switch; $1 = label, rest = extra env
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
lab=$1; shift
mkdir -p runs/mid3/strict
for sd in 190003 190005 190007 190011 190013 190017; do
  env V3_REUSE=1 V3_TIMECAP=600000 V3_OWIN=30000 V3_REND=0.5 V3_HOLEFLOOR=1 V3_DEFICIT=150 V3_FLAT=1 V3_MAXH=20 V3_WELLS=0,1,2,3,4,5,6 V3_WCHOOSE=1 V3_XF=1 \
    V3_RETRIG=1 V3_TRIG_GAP=0 V3_CANDTHR=99 V3_CAND_INC=999 V3_CAND_GAP=0 V3_CAND_MIN=0 V3_PRED=models/oracle_pred_r1.txt V3_PRED_THR=2 V3_RENLOG=1 V3_DUMP=1 "$@" \
    timeout 1200 target/release/gamerec.exe "own30#theta=runs/tune5/theta_snap_0850.json;ren=20" "own30#theta=runs/tune5/theta_snap_0850.json;ren=20;pc=0" 600 $sd 0 runs/mid3/strict/$lab-$sd.json 2> runs/mid3/strict/$lab-$sd.log
  r=$(grep -a "result" runs/mid3/strict/$lab-$sd.log | tail -1)
  echo "$lab $sd $r | $(grep -a RENLOG runs/mid3/strict/$lab-$sd.log | awk '{printf "%s/%s ", $8, $10}') | hollow-stops $(grep -ac 'STRICT STOP' runs/mid3/strict/$lab-$sd.log) fires $(grep -a 'STACK END' runs/mid3/strict/$lab-$sd.log | wc -l)"
done
