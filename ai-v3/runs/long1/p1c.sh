cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
E=run/abortfork-8fa98f48482e.exe; O=runs/long1
echo "$(date) P1c base" >> $O/progress.log
$E "$ME" "$OPP" 400 7000000 0 22 2 0 $O/v-rows.csv $O/vA-base.csv 2> $O/vA-base.log
for thr in 0 0.4 -0.3; do
echo "$(date) P1c thr $thr" >> $O/progress.log
V3_ABORT=models/abort_a1.txt V3_ABORT_THR=$thr $E "$ME" "$OPP" 400 7000000 0 22 2 0 $O/v-rows.csv $O/vA-a1-$thr.csv 2> $O/vA-a1-$thr.log
done
echo "$(date) P1c done" >> $O/progress.log
