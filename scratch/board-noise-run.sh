#!/bin/bash
cd "/c/Users/hirom/Documents/tetris ai"
HOLD="/c/Users/hirom/Documents/AI-Agent-Workspace/dsh-tetris/GPU-HOLD"
echo "tetris-ai: board-noise benchmark (claude)" > "$HOLD"
E=scratch/end3/build/v87p-board-noise.exe
PR="$(pwd -W)/extensions/ppt-board-estimator/models/phase_reader_v2.onnx"
EM="$(pwd -W)/models-event/event_v2.onnx"
for n in 0 1 2; do
  for v in old new; do
    L=bn-$v-n$n
    ARGS=(--env TR_BOARD_NOISE=$n --env TR_BOARD_NOISE_SEED=7)
    if [ $v = new ]; then ARGS+=(--env "TR_PHASE_READER_MODEL=$PR" --env TR_PHASE_READER_WEIGHT=1 --env "TR_EVENT_MODEL=$EM" --env TR_EVENT_MODEL_WEIGHT=2 --env TR_EVENT_MODEL_GATE=6); fi
    py -3.11 tools/regress.py run --label $L --skip-build --exe $E --no-deploy --suites main56 "${ARGS[@]}" > scratch/regress/$L.out 2>&1
    echo "$L rc $? $(date +%H:%M:%S)"
  done
done
rm -f "$HOLD"
echo done
