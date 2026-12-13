# phase 3a: on-policy abort data (a1 active in the main game and downstream of both branches)
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
E=run/abortfork-5a54e9eb5890.exe; O=runs/long1
echo "$(date) P3a abort data r2" >> $O/progress.log
$E "$ME" "$OPP" 1500 4000000 2 22 2 8 $O/a2-rows.csv $O/a2-games.csv 2> $O/a2.log
echo "$(date) P3a done" >> $O/progress.log
