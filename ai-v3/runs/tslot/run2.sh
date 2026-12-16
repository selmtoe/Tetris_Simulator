# the baseline on 7400000 too (tslot base differs from slog base in 1 game of 400, so slog's 7400000 set is not exact)
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
until grep -q "fix 7400000 done" runs/tslot/progress.log; do sleep 60; done
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4 V3_STARTLOG=1
run/abortfork-a093aaad87b2.exe "$ME" "$OPP" 400 7400000 0 22 2 0 runs/tslot/r.csv runs/tslot/base-7400000.csv 2> runs/tslot/base-7400000.log
echo "$(date) base 7400000 done" >> runs/tslot/progress.log
