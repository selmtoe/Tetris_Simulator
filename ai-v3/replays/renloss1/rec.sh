cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
export ME OPP
awk '{print $1, $2}' replays/renloss1/list.txt | xargs -P 4 -L 1 sh -c 'run/gamerec-b9e9d97514dd.exe "$ME" "$OPP" 600 $0 $1 replays/renloss1/g-$0.json 2>> replays/renloss1/rec.log'
