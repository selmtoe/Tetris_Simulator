# P6d: re-stacking threshold (V3_PRED_THR_RE) for stacks after the first. val A 400, own30, a1 0.4.
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
E=run/abortfork-38b7ee82427f.exe; O=runs/long1
for t in 99 6 4; do
echo "$(date) P6d valA thr_re $t" >> $O/progress.log
V3_PRED_THR_RE=$t $E "$ME" "$OPP" 400 7000000 0 22 2 0 $O/v-rows.csv $O/vA-re$t.csv 2> $O/vA-re$t.log
done
echo "$(date) P6d done" >> $O/progress.log
