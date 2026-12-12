cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
E=run/abortfork-8fa98f48482e.exe; O=runs/long1
echo "$(date) P1d valB base" >> $O/progress.log
$E "$ME" "$OPP" 800 8000000 0 22 2 0 $O/v-rows.csv $O/vB-base.csv 2> $O/vB-base.log
for thr in 0.4 0.2; do
echo "$(date) P1d valB thr $thr" >> $O/progress.log
V3_ABORT=models/abort_a1.txt V3_ABORT_THR=$thr $E "$ME" "$OPP" 800 8000000 0 22 2 0 $O/v-rows.csv $O/vB-a1-$thr.csv 2> $O/vB-a1-$thr.log
done
echo "$(date) P1d done" >> $O/progress.log
