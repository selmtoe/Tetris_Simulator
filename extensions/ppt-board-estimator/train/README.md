# 区間読み取りモデルの学習と検証

拡張機能（一時停止した時刻の盤面推定）の `models/phase_reader.onnx` を作る手順。どれも `py -3.11`（torch + CUDA）。

## 流れ

1. 学習データ: `pipeline.sh <動画ID...>`
   解析済みの試合（suspicious を除き、各試合の最後の 5 手を除く）について、動画を R: に取得し、
   `build_phase_data.py` で各手の区間（エンジンと同じ規則で後ろ 0.85 秒 / 0.80 秒を除く）から 6 フレームを取り、
   盤面 CNN の出力と正解盤面を `scratch/phase-data/<id>.npz` に保存して、動画を消す。
2. 学習: `train_reader.py reader.pt scratch/phase-data/*.npz --val scratch/phase-val/<検証動画>.npz`
3. ONNX: `export_reader.py reader.pt tools/video-recovery-runtime/models/phase_reader.onnx`（既存は上書きしない）
4. 通しの検証（学習に使っていない動画）:
   - `export_truth.py <batch> truth.json 200 11` で時刻と正解を選ぶ
   - `extract_e2e.py <video> truth.json <dir>` で各時刻の前後のフレームを読む
   - `BATCH=<batch> analyze_reader.py reader.pt <dir>` で正解率と「確実」の外れ数
5. JS 版との一致: `dump_js_inputs.py <dir> <harness>/e2e 400` と `analyze_reader.py` の `OUTJSON` を作り、
   `rangeserver.py` で `parity.html` を開く（拡張機能の estimator.js と同じ答えになるか）。

## 判定（estimator.js と analyze_reader.py）

- 読み取りの答えを機械的な規則で直す: 空の段より上にブロックは無い・満杯の段は残らない。
- 確実 = 1つ前の手の読み取りから「1つ置く→消す→せり上がり」で届く ＆ 一番迷ったマスの差 >= 1 ＆
  手の区切りから 0.04 秒以上離れている。

正解のせり上がりは画面より何手も遅れることがあるので、評価では「正解 + 下からのせり上がり（その段が10手先までの
正解に同じ順で現れる）」も正解とする。

画素つきの版（試作）: `pipeline_pixel.sh` → `build_pixel_data.py`（各マスの生画像 12x12 も保存）→ `train_pixel.py`。
