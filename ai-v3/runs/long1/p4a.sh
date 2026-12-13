# paired start data S2: A = start the stack at this candidate, B = skip it (same redraw), to the end (cap 150 s)
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4 V3_AF_MODE=start V3_CANDX=0 V3_AF_EVEN=1 V3_AF_PAIR=1 V3_AF_CAP=150000
E=$(ls run/abortfork-*.exe | grep "$1"); O=runs/long1
echo "$(date) P4a paired start data ($E)" >> $O/progress.log
$E "$ME" "$OPP" 1500 5000100 2 16 3 6 $O/s2-rows.csv $O/s2-games.csv 2> $O/s2.log
echo "$(date) P4a done" >> $O/progress.log
