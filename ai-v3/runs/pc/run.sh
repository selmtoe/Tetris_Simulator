# V3_PC=1 (follow a timely perfect clear in Normal mode) on 9a4f40f, vs runs/tslot/fix-* (ac3ec4c, same code with PC off)
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
until grep -q "base 7400000 done" runs/tslot/progress.log; do sleep 60; done
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4 V3_STARTLOG=1 V3_PC=1
for s in 7000000 7400000; do
  run/abortfork-9a4f40fa0933.exe "$ME" "$OPP" 400 $s 0 22 2 0 runs/pc/r.csv runs/pc/pc-$s.csv 2> runs/pc/pc-$s.log
  echo "$(date) pc $s done" >> runs/pc/progress.log
done
