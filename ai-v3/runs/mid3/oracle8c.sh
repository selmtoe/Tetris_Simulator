cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
T="#theta=runs/tune5/theta_snap_0850.json;ren=20"
export V3_REUSE=1 V3_TIMECAP=600000 V3_OWIN=30000 V3_OSTOP=1 V3_OKEEP=1 V3_OWELLS=3,4 V3_OWELLF=3 V3_OSHORT=30000 V3_OMARGIN=4 V3_OMAXL=1 V3_REND=0.5 V3_TRIG_GAP=10 V3_HOLEFLOOR=1 V3_DEFICIT=150 V3_FLAT=1 V3_MAXH=20 V3_WELLS=0,1,2,3,4,5,6 V3_WCHOOSE=1 V3_XF=1 V3_CANDTHR=10 V3_CAND_INC=4 V3_CAND_GAP=30 V3_CAND_MIN=20
run/oracle-036c94d3a7c1.exe "own30$T" "own30$T;pc=0" 600 3000 191000 12 22 30 data/oracle8/rows.csv data/oracle8/games.csv 2> runs/mid3/oracle8c.log
