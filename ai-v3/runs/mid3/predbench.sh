cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
T="#theta=runs/tune5/theta_snap_0850.json;ren=20"; E=run/oracle-ec31f8f534e8.exe
export V3_REUSE=1 V3_TIMECAP=600000 V3_OWIN=30000 V3_REND=0.5 V3_TRIG_GAP=10 V3_HOLEFLOOR=1 V3_DEFICIT=150 V3_FLAT=1 V3_MAXH=20 V3_WELLS=0,1,2,3,4,5,6 V3_WCHOOSE=1 V3_XF=1 V3_CANDTHR=10 V3_CAND_INC=4 V3_CAND_GAP=30 V3_CAND_MIN=20
# max_cands 0 = only the main game is played; its result is the "never" column of games.csv (here: what the trigger does)
arm() { name=$1; shift; env "$@" $E "own30$T" "own30$T;pc=0" 600 400 190000 12 22 0 data/predbench/$name-rows.csv data/predbench/$name.csv 2> runs/mid3/predbench-$name.log; }
arm never
arm pred2 V3_PRED=models/oracle_pred_r1.txt V3_PRED_THR=2
arm pred3 V3_PRED=models/oracle_pred_r1.txt V3_PRED_THR=3
arm rule V3_TRIG=2 V3_WELL=3 V3_OSIM_MAX=6 V3_TRIG_MIN=20
# data collection resumes
bash runs/mid3/oracle8c.sh
