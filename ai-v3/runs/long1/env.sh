# production REN AI environment (simulator settings) for native runs; source it
export V3_REUSE=1 V3_TIMECAP=600000 V3_REND=0.5 V3_HOLEFLOOR=1 V3_DEFICIT=150 V3_FLAT=1 V3_MAXH=20 V3_WELLS=0,1,2,3,4,5,6 V3_WCHOOSE=1 V3_XF=1 V3_RETRIG=1 V3_TRIG_GAP=0 V3_CANDTHR=99 V3_CAND_INC=999 V3_CAND_GAP=0 V3_CAND_MIN=0 V3_PRED=models/oracle_pred_r1.txt V3_PRED_THR=2 V3_PRED_THR_RE=6 V3_RE_WIN=40 V3_PRED_THR_LATE=4 V3_WELLHOLE=1
export V3_PLAN=1 V3_PLANW="fc_scale=0.501;knee=12;cap=20;w_overcap=-76;hcx_unk=-2;step_risk=-1;fire_hcx=-1599;fire_unk=-92;fire_hollow=-1014;fire_danger=-25;vuln_ms=860;min_hf=4"
TH="#theta=runs/tune5/theta_snap_0850.json;ren=20"
ME="own30$TH"; OPP="own30$TH;pc=0"
