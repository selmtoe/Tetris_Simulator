cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
E=run/abortfork-5a54e9eb5890.exe; O=runs/long1
for thr in 3.05 4.11; do
echo "$(date) P2c valA veto $thr" >> $O/progress.log
V3_SVETO=models/sveto_s1.txt V3_SVETO_THR=$thr $E "$ME" "$OPP" 400 7000000 0 22 2 0 $O/v-rows.csv $O/vA-s1-$thr.csv 2> $O/vA-s1-$thr.log
done
echo "$(date) P2c done" >> $O/progress.log
