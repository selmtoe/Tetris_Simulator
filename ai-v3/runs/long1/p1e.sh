# 120k-node check of a1 thr 0.4 (simulator budget), 300 seeds
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
ME="own120$TH"; OPP="own120$TH;pc=0"
E=run/abortfork-8fa98f48482e.exe; O=runs/long1
echo "$(date) P1e 120k base" >> $O/progress.log
$E "$ME" "$OPP" 300 9000000 0 22 2 0 $O/v-rows.csv $O/v120-base.csv 2> $O/v120-base.log
echo "$(date) P1e 120k a1 0.4" >> $O/progress.log
V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4 $E "$ME" "$OPP" 300 9000000 0 22 2 0 $O/v-rows.csv $O/v120-a1-0.4.csv 2> $O/v120-a1-0.4.log
echo "$(date) P1e done" >> $O/progress.log
