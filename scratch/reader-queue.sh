#!/bin/bash
# v3 の学習が終わるのを待ち、v3 の書き出し → ミニテスト（v2 / v3、強さ 0 と 5）→ v4 学習 → v4 書き出し → ミニテスト。
cd "/c/Users/hirom/Documents/tetris ai"
HOLD="/c/Users/hirom/Documents/AI-Agent-Workspace/dsh-tetris/GPU-HOLD"
Q="C:/Users/hirom/AppData/Local/Temp/claude/4109b00c0f2e22cc/224e8ba7-6297-4ab4-bee5-277f6ba9a976/tasks/bgnr61c4f.output"
until grep -q "^done" "$Q"; do sleep 20; done
echo "tetris-ai: reader v3/v4 mini benchmarks + v4 training (claude)" > "$HOLD"
T=extensions/ppt-board-estimator/train
R="$(pwd -W)/models-reader"
EM="$(pwd -W)/models-event/event_v2.onnx"
E=scratch/end3/build/v88-reader-pos.exe
(cd $T && PYTHONIOENCODING=utf-8 py -3.11 export_reader.py ../../../models-reader/reader_v3.pt ../../../models-reader/phase_reader_v3.onnx)
(cd $T && PYTHONIOENCODING=utf-8 py -3.11 train_reader_v3.py --eval ../../../models-reader/reader_v3.pt ../../../scratch/phase-val/Z9Hj6ud7rzk.npz) > models-reader/eval_v3.log 2>&1
echo "v3 exported/evaluated $(date +%H:%M:%S)"
mini() {  # label reader-onnx noise
  local ARGS=(TR_BOARD_NOISE=$3 TR_BOARD_NOISE_SEED=7 TR_EVENT_MODEL=$EM TR_EVENT_MODEL_WEIGHT=2 TR_EVENT_MODEL_GATE=6)
  [ -n "$2" ] && ARGS+=(TR_PHASE_READER_MODEL=$2 TR_PHASE_READER_WEIGHT=1)
  PYTHONIOENCODING=utf-8 py -3.11 tools/board-noise/mini_bench.py $1 $E "${ARGS[@]}"
}
mini none-n0 "" 0
mini none-n5 "" 5
mini v2-n0 "$(pwd -W)/extensions/ppt-board-estimator/models/phase_reader_v2.onnx" 0
mini v2-n5 "$(pwd -W)/extensions/ppt-board-estimator/models/phase_reader_v2.onnx" 5
mini v3-n0 "$R/phase_reader_v3.onnx" 0
mini v3-n5 "$R/phase_reader_v3.onnx" 5
echo "mini v2/v3 done $(date +%H:%M:%S)"
(cd $T && PYTHONIOENCODING=utf-8 py -3.11 train_reader_v4.py ../../../models-reader/reader_v4.pt ../../../scratch/phase-data/*.npz --val ../../../scratch/phase-val/Z9Hj6ud7rzk.npz) > models-reader/train_v4.log 2>&1
echo "train v4 rc $? $(date +%H:%M:%S)"
(cd $T && PYTHONIOENCODING=utf-8 py -3.11 export_reader_v4.py ../../../models-reader/reader_v4.pt ../../../models-reader/phase_reader_v4.onnx)
(cd $T && PYTHONIOENCODING=utf-8 py -3.11 train_reader_v4.py --eval ../../../models-reader/reader_v4.pt ../../../scratch/phase-val/Z9Hj6ud7rzk.npz) > models-reader/eval_v4.log 2>&1
mini v4-n0 "$R/phase_reader_v4.onnx" 0
mini v4-n5 "$R/phase_reader_v4.onnx" 5
rm -f "$HOLD"
echo done
