# P6a loss-first: stricter stack starts. val A 400 seeds, own30, a1 0.4. Base (thr 2) = vA base from P2c.
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
O=runs/long1
for thr in 99 4 3; do
echo "$(date) P6a valA pred_thr $thr" >> $O/progress.log
V3_PRED_THR=$thr run/abortfork-fbb5c47113ba.exe "$ME" "$OPP" 400 7000000 0 22 2 0 $O/v-rows.csv $O/vA-pthr-$thr.csv 2> $O/vA-pthr-$thr.log
done
echo "$(date) P6a done" >> $O/progress.log
