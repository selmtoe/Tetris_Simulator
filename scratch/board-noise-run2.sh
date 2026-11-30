#!/bin/bash
cd "/c/Users/hirom/Documents/tetris ai"
HOLD="/c/Users/hirom/Documents/AI-Agent-Workspace/dsh-tetris/GPU-HOLD"
echo "tetris-ai: board-noise strong + reader v3 training (claude)" > "$HOLD"
E=scratch/end3/build/v87p-board-noise.exe
PR="$(pwd -W)/extensions/ppt-board-estimator/models/phase_reader_v2.onnx"
EM="$(pwd -W)/models-event/event_v2.onnx"
for n in 5 10; do
  for v in old new; do
    L=bn-$v-n$n
    ARGS=(--env TR_BOARD_NOISE=$n --env TR_BOARD_NOISE_SEED=7)
    if [ $v = new ]; then ARGS+=(--env "TR_PHASE_READER_MODEL=$PR" --env TR_PHASE_READER_WEIGHT=1 --env "TR_EVENT_MODEL=$EM" --env TR_EVENT_MODEL_WEIGHT=2 --env TR_EVENT_MODEL_GATE=6); fi
    py -3.11 tools/regress.py run --label $L --skip-build --exe $E --no-deploy --suites main56 "${ARGS[@]}" > scratch/regress/$L.out 2>&1
    echo "$L rc $? $(date +%H:%M:%S)"
  done
done
cd extensions/ppt-board-estimator/train
PYTHONIOENCODING=utf-8 py -3.11 train_reader_v3.py --eval ../models/phase_reader_v2.onnx ../../../scratch/phase-val/Z9Hj6ud7rzk.npz > ../../../models-reader/eval_v2.log 2>&1
echo "eval v2 rc $? $(date +%H:%M:%S)"
PYTHONIOENCODING=utf-8 py -3.11 train_reader_v3.py ../../../models-reader/reader_v3.pt ../../../scratch/phase-data/*.npz --val ../../../scratch/phase-val/Z9Hj6ud7rzk.npz > ../../../models-reader/train_v3.log 2>&1
echo "train v3 rc $? $(date +%H:%M:%S)"
rm -f "$HOLD"
echo done
