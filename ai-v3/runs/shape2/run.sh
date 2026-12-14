# shape2 overnight: SPSA on normal-play theta with the REN switch on (176 seeds/iter, ~18 min/iter, lower noise than shape1),
# then val A 400 with the final theta vs the re6 baseline (runs/long1/vA-re6.csv).
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
python runs/shape2/spsa.py 24 176
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
L=$(ls runs/shape2/theta_it*.json | tail -1); X=$(cat runs/shape2/extra_it$(basename $L .json | sed s/theta_it//).txt)
echo "$(date) shape2 valA with $L $X" >> runs/shape2/spsa.log
run/abortfork-38b7ee82427f.exe "own30#theta=$L;ren=20$X" "$OPP" 400 7000000 0 22 2 0 runs/shape2/v-rows.csv runs/shape2/vA-shape.csv 2> runs/shape2/vA-shape.log
python runs/long1/bench.py runs/shape2/vA-shape.csv runs/long1/vA-re6.csv >> runs/shape2/spsa.log 2>&1
echo "$(date) overnight done" >> runs/shape2/spsa.log
