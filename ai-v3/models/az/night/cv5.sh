#!/bin/bash
# cv5.sh <tag> "<flags>" <shards...>: 5-fold CV with az_train/az_eval (W6a/W6b), summary json
cd "/c/Users/hirom/Documents/tetris ai/ai-v3"; tag=$1; flags=$2; shift 2
for f in 0 1 2 3 4; do
  py -3.11 train/az_train.py --data "$@" --out models/az/night/cv_${tag}_f$f.az $flags --epochs 10 --batch 512 --lr 5e-4 --weight-decay 1e-2 --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 --val-mod 5 --val-fold $f --seed 0 --device cuda --cache-states-mb 1500 --prefetch 1 > logs/cv_${tag}_f$f.log 2>&1 || echo "TRAIN FAIL $tag f$f"
  py -3.11 train/az_eval.py --model models/az/night/cv_${tag}_f$f.az --data "$@" --val-mod 5 --val-fold $f --state-only --device cuda --out logs/cv_${tag}_f$f.json > logs/cv_${tag}_f$f.eval.txt 2>&1 || echo "EVAL FAIL $tag f$f"
done
py -3.11 train/az_eval.py --summary-json logs/cv_${tag}_f{0,1,2,3,4}.json > logs/cv_${tag}_summary.txt 2>&1
echo "== $tag ($flags)"; cat logs/cv_${tag}_summary.txt | head -40
