cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
E=run/abortfork-5a54e9eb5890.exe; O=runs/long1
for thr in 0.4 0; do
echo "$(date) P3c valA a12 $thr" >> $O/progress.log
V3_ABORT=models/abort_a12.txt V3_ABORT_THR=$thr $E "$ME" "$OPP" 400 7000000 0 12 2 0 $O/v-rows.csv $O/vA-a12-$thr.csv 2> $O/vA-a12-$thr.log
done
echo "$(date) P3c done" >> $O/progress.log
