# P6e: combos aimed at REN-related deaths. val A 400, own30, a1.
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt
E=run/abortfork-38b7ee82427f.exe; O=runs/long1
run() { n=$1; shift; echo "$(date) P6e $n" >> $O/progress.log; env "$@" $E "$ME" "$OPP" 400 7000000 0 22 2 0 $O/v-rows.csv $O/vA-$n.csv 2> $O/vA-$n.log; }
run re4-ab0   V3_ABORT_THR=0   V3_PRED_THR_RE=4
run re3-ab0   V3_ABORT_THR=0   V3_PRED_THR_RE=3
run ab0-gap15 V3_ABORT_THR=0   V3_TRIG_GAP=15
run re3       V3_ABORT_THR=0.4 V3_PRED_THR_RE=3
echo "$(date) P6e done" >> $O/progress.log
