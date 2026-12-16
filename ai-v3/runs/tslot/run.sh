# tslot: cceval T-slot simulation keeps the solid stand-in rows (ac3ec4c) vs the commit before it (a093aaa), val A
# seeds 7000000 (400 games); baseline slog/base-7000000 = 297-76-27 (e7ac2a5). Then 7400000 for the fix if needed.
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4 V3_STARTLOG=1
run/abortfork-a093aaad87b2.exe "$ME" "$OPP" 400 7000000 0 22 2 0 runs/tslot/r.csv runs/tslot/base-7000000.csv 2> runs/tslot/base-7000000.log
echo "$(date) base 7000000 done" >> runs/tslot/progress.log
run/abortfork-ac3ec4c8fbf3.exe "$ME" "$OPP" 400 7000000 0 22 2 0 runs/tslot/r.csv runs/tslot/fix-7000000.csv 2> runs/tslot/fix-7000000.log
echo "$(date) fix 7000000 done" >> runs/tslot/progress.log
run/abortfork-ac3ec4c8fbf3.exe "$ME" "$OPP" 400 7400000 0 22 2 0 runs/tslot/r.csv runs/tslot/fix-7400000.csv 2> runs/tslot/fix-7400000.log
echo "$(date) fix 7400000 done" >> runs/tslot/progress.log
