# phase 2a: start-candidate data with the abort model on (start now, K=4 futures, 90 s window)
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
E=run/abortfork-5a54e9eb5890.exe; O=runs/long1
echo "$(date) P2a start data" >> $O/progress.log
V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4 V3_AF_MODE=start V3_CANDX=0 $E "$ME" "$OPP" 1500 3000000 4 22 8 8 $O/s1-rows.csv $O/s1-games.csv 2> $O/s1.log
echo "$(date) P2a done" >> $O/progress.log
