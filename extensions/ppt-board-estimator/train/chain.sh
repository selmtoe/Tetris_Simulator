#!/usr/bin/env bash
# GPU の仕事を1つずつ: 画素データ作成の終了待ち → 検証用の画素つき抽出 → 画素つき版の学習 → 追加の学習データ作成
cd "$(dirname "$0")"
D="C:/Users/hirom/Documents/tetris ai/scratch"
while ! grep -q "== done" pixel_pipeline.log; do sleep 30; done
echo "== e2e pix $(date +%T)"
PYTHONUTF8=1 py -3.11 extract_e2e_pix.py R:/est/harness/video.mp4 R:/est/truth400.json "$D/e2e400pix" > e2e_pix.log 2>&1
echo "== train pixel $(date +%T)"
PYTHONUTF8=1 py -3.11 -u train_pixel.py reader_pix.pt "$D"/pixel-data/*.npz --val "$D/pixel-val/Z9Hj6ud7rzk.npz" --epochs 8 --init reader.pt > train_pix.log 2>&1
echo "== more phase data $(date +%T)"
PYTHONUTF8=1 bash pipeline.sh 0Akye6ouJbw XoaWLJowuCQ O1rC0XcFy64 qNc6SS1aEXY fKjXe6O-Ur8 4xcAmo-s-Tg _ySYKkraHOM 10ell5aAJuo aMzIjR_5vMQ bExpa2eFlOw YUMAUsgN66s rOBqlS_bgmo _TXAJq53mWU FQi9j7_ZJF8 gQaiqsMEPv0 8prdkz1wQX0 > more_data.log 2>&1
echo "== val video 2 $(date +%T)"
mkdir -p "$D/phase-val2" && OUT_OVERRIDE=1 PYTHONUTF8=1 bash pipeline_val.sh W4Sqy2O93fQ > val2.log 2>&1
echo "== chain done $(date +%T)"
