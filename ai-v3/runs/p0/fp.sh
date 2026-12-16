# P0 fingerprint: 24 fixed games (production switch settings, own30) — compare the csv and log line by line
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
EXE=$1; TAG=$2
$EXE "$ME" "$OPP" 24 7100000 0 12 2 0 runs/p0/r-$TAG.csv runs/p0/$TAG.csv 2> runs/p0/$TAG.log
sort runs/p0/$TAG.csv > runs/p0/$TAG.sorted
echo "$(date) fp $TAG done" >> runs/p0/progress.log
