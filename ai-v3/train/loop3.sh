#!/usr/bin/env bash
# Self-play -> train -> compare loop for the own search + NN value term.
# usage: train/loop.sh <first_gen> <last_gen> <games_per_gen> <threads>
# gen k plays with model gen k-1 (gen 0 data = data/s2_own10fix.csv made by plain own10),
# trains models/L<k>.mlp on the last 3 generations, then compares
# own10@L<k> vs own10@L<k-1> (or plain own10 for k=1) over 32 games and logs to runs/loop.log.
set -u
cd "$(dirname "$0")/.."
SELF=${SELF:-run/selfplay-845dca38681e.exe}
BENCH=${BENCH:-run/bench-845dca38681e.exe}
SCALE=${SCALE:-30}
GAMMA=${GAMMA:-0.95}
HIDDEN=${HIDDEN:-32,16}
P=${PREFIX:-L}
W=${WSPEC:-}
first=$1; last=$2; games=$3; th=$4
mkdir -p runs data models
model_of() { if [ "$1" -le 0 ]; then echo ""; else echo "@models/$P$1.mlp*$SCALE"; fi; }
data_of() { if [ "$1" -le 0 ]; then echo data/s2_own10fix.csv; else echo data/$P$1.csv; fi; }
for k in $(seq "$first" "$last"); do
  prev=$((k - 1))
  if [ "$k" -ge 2 ]; then
    spec="own10$(model_of $prev)$W"
    echo "$(date +%H:%M) gen $k: self-play $games games with $spec" >> runs/loop.log
    "$SELF" "$spec" "$spec" "$games" "$th" $((400000 + k * 1000)) data/$P$prev.tmp.csv > runs/loop_self_$k.out 2>&1
    awk -F, 'NF==56' data/$P$prev.tmp.csv > data/$P$prev.csv && rm -f data/$P$prev.tmp.csv
  fi
  files=""
  # all accumulated data from DATA_FROM onwards (more data helped: T1)
  for j in $(seq ${DATA_FROM:-4} $((k - 1))); do [ -f "$(data_of $j)" ] && files="$files $(data_of $j)"; done
  [ "$k" -eq 1 ] && files="data/s2_own10fix.csv data/s1_own10.csv"
  if [ -f models/$P$k.mlp ]; then echo "models/$P$k.mlp exists, not overwriting" >> runs/loop.log; exit 1; fi
  py -3.11 train/train.py --data $files --out models/$P$k.mlp --epochs 8 --gamma "$GAMMA" --hidden "$HIDDEN" > runs/loop_train_$k.out 2>&1
  echo "$(date +%H:%M) gen $k: trained on$files: $(grep 'epoch 7' runs/loop_train_$k.out)" >> runs/loop.log
  res=$("$BENCH" "own10$(model_of $k)$W" "own10$(model_of $prev)$W" 32 "$th" $((800000 + k * 1000)) 2>&1 | tail -1)
  echo "$(date +%H:%M) gen $k: $res" >> runs/loop.log
done
