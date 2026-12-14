# rewin1: re-stack threshold 6 only within N pieces after the previous REN/stack ended (V3_RE_WIN), val A 400
# compare with runs/long1/vA-re6.csv (6 for every later stack) and vA-a1-0.4.csv (2 everywhere); then resume shape2
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
E=run/abortfork-00b1733570ee.exe; O=runs/rewin1
for w in 20 40 80; do
  rm -f $O/vA-w$w.csv; echo "$(date) rewin1 w$w" >> $O/progress.log
  V3_RE_WIN=$w $E "$ME" "$OPP" 400 7000000 0 22 2 0 $O/r.csv $O/vA-w$w.csv 2> $O/vA-w$w.log
done
echo "$(date) rewin1 done" >> $O/progress.log
# resume shape2 (state.json keeps finished iterations) and its val A
python runs/shape2/spsa.py 24 176
L=$(ls runs/shape2/theta_it*.json | tail -1); X=$(cat runs/shape2/extra_it$(basename $L .json | sed s/theta_it//).txt)
echo "$(date) shape2 valA with $L $X" >> runs/shape2/spsa.log
run/abortfork-38b7ee82427f.exe "own30#theta=$L;ren=20$X" "$OPP" 400 7000000 0 22 2 0 runs/shape2/v-rows.csv runs/shape2/vA-shape.csv 2> runs/shape2/vA-shape.log
python runs/long1/bench.py runs/shape2/vA-shape.csv runs/long1/vA-re6.csv >> runs/shape2/spsa.log 2>&1
echo "$(date) overnight done" >> runs/shape2/spsa.log
