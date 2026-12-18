#!/bin/bash
# archsweep.sh <tag> <shard files...>: Neon check-2c C1 architecture set A1-A6 on a fixed shard list (GPU)
cd "/c/Users/hirom/Documents/tetris ai/ai-v3"; tag=$1; shift
COMMON="--dropout 0.2 --epochs 10 --batch 512 --lr 5e-4 --weight-decay 1e-2 --wdl-weight 1.0 --aux-weight 0.5 --q-weight 0.0 --pol-weight 0.0 --val-mod 10 --seed 0 --device cuda ${EXTRA}"
declare -A A
A[A1]="--variant conv2d --channels 16,24,16 --strides 2,1,1 --pool 4,5 --hs 128"
A[A2]="--variant conv2d --channels 16,24,16 --strides 1,2,1 --pool 4,5 --hs 128"
A[A3]="--variant conv2d --channels 16,24,16 --strides 1,2,1 --pool 2,5 --hs 128"
A[A4]="--variant conv2d --channels 24,32,24 --strides 1,2,1 --pool 2,5 --hs 96"
A[A5]="--variant conv2d --channels 12,16,12 --strides 2,1,1 --pool 4,5 --hs 64"
A[A6]="--variant conv1d --c1 24 --c2 24 --hs 128"
for a in ${ARCHS:-A1 A2 A3 A4 A5 A6}; do
  out=models/az/night/${tag}_$a
  py -3.11 train/az_train.py --data "$@" --out $out.az ${A[$a]} $COMMON > logs/${tag}_$a.log 2>&1
  best=$(grep "^best epoch" logs/${tag}_$a.log | tail -1)
  ep=$(echo "$best" | awk '{print $3}')
  line=$(grep "^val epoch $ep:" logs/${tag}_$a.log | tail -1)
  params=$(grep -o "params [0-9]*" logs/${tag}_$a.log | head -1)
  echo "$tag $a $params $line"
done
