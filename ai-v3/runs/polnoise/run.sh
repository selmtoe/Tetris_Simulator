# 50 positions x top-4 Normal moves x 8 redraws (same redraws for every candidate), 90 s after the moment
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
run/polnoise-c25d31d202c6.exe "$ME" "$OPP" 56 7300000 20 4 8 90000 runs/polnoise/p.csv 2> runs/polnoise/p.log
echo "$(date) polnoise done" >> runs/polnoise/progress.log
