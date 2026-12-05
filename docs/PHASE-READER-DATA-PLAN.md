# 区間読み取りモデル（phase_reader）の精度を上げる計画（2026-11-30 メモ、まだ着手しない）

目標: 1 手ごとに読んだ盤面まるごとの正しさ。今は「前の手とつながる」84.5%、正解と完全一致はおよそ 73%。95% 以上を目指す（理想は 100%）。

## 今あるもの
- 前に学習したデータ: `scratch/phase-data/`（23 本・約 41 万手・12 GB）、検証用 `scratch/phase-val/`（Z9Hj6ud7rzk）、`scratch/phase-val2/`（W4Sqy2O93fQ）。消さない。
- 作り方: `extensions/ppt-board-estimator/train/`（README.md、`pipeline.sh` → `build_phase_data.py` → `train_reader.py` → `export_reader.py`）。
- 正解はエンジンの組み立て結果（各手の消す前の盤面）なので、組み立ての間違いがそのまま正解の間違いになる。

## データの集め方
- PC が空いている時間（GPU を使う作業が無いとき。`GPU-HOLD` と解析ジョブを確認）に、少しずつ自動で集める。
- 対象: PPT Lab で解析済み（ready）の動画のうち、品質警告の無い試合だけ。さらに次は除く。
  - 火力のつじつまが試合途中で合わない試合（`playerstats.attack_entry` の bad）
  - 動画の不具合として除外している試合
  - 各試合の最後の数手（0.8 秒の終わり際を含む）
- 動画は手元にあればそれを使う（`scratch/labsite/media/` の 19 本）。無いものは 360p を R: に取って、作り終えたら消す。
  YouTube から続けて多く取ると一時的に止められるので、1 本ずつ間をあける（Cookie＋deno、yt-dlp は最新に）。
- 解析済みの動画は 73 本（そのうち学習済み 23 本、検証用 2 本）。残り約 45 本で、今の 2〜3 倍のデータになる見込み。

## 生のデータを見て直すアプリ（NEXT モデルのときと同じ考え方）
- 前の作り方は認識モデルの出力と正解しか残さず、動画を消していたので、あとから画像を見て直せない。
  → 新しく集めるときは、各手の盤面の画像（区間の数コマ、JPEG）も一緒に残す。
- アプリでやること:
  - 盤面の画像と正解の盤面を並べて表示し、マスをクリックして正解を直せる。
  - 「モデルの答えと正解が食い違う手」「つながらない手」から順に見られる（全部は見きれないので、怪しいものから）。
  - 直した内容は別のファイルに保存し、元のデータは書き換えない。
- 直したデータで学習し直し、学習に使っていない動画で「完全一致の割合」を測る。

## 置き場所
- 新しいデータは `dataset-phase/`（git に入れない。消さない）。

## 2026-12-05 v5（データ 23 本 → 45 本）

- 新しく 22 本（`dataset-phase/`、各手の真ん中・最後のコマの盤面画像つき）を集めた。FqBsASdGhfU は YouTube から削除済みで取れなかった。
- 学習は v4 と同じ（`train_reader_v4.py`、10 epoch、72.6 万手）。`models-reader/reader_v5.pt` → `phase_reader_v5.onnx`（v4 は上書きしていない）。
- 学習に使っていない 2 本で、盤面まるごと一致（乱れなし / 乱れあり）:

| 動画 | コマ数 | v4 | v5 |
|---|---|---|---|
| Z9Hj6ud7rzk | 6 | 95.15 / 92.73 | 95.63 / 93.78 |
| Z9Hj6ud7rzk | 3（本番どおり） | 93.82 / 90.86 | 94.53 / 92.19 |
| W4Sqy2O93fQ | 6 | 95.73 / 93.29 | 96.19 / 94.33 |
| W4Sqy2O93fQ | 3（本番どおり） | 94.24 / 91.44 | 95.00 / 92.84 |

- どの条件でも v5 が上。本番どおり 3 コマ・乱れありでは外れが約 15% 減る。
- 正解（エンジンの組み立て）にはせり上がりの抜けなどの誤りがある（1vn5 で CNN と 30 マス以上食い違う手が約 8%）。次はモデルで怪しい正解を見つけて直す/除外し、学習と評価の両方をきれいにする。

### 2026-12-05 エンジンに入れた比較（802 試合、v92i exe、追加機能の環境変数なし、TR_PHASE_READER_WEIGHT=1）

| モデル | 時間 | 両者同じ手 | 火力が合わない試合 | 警告 |
|---|---|---|---|---|
| v4 (`labhalf-rd-v4-b`) | 9,403 秒 | — | 5 | 3 |
| v5 (`labhalf-rd-v5-b`) | 7,299 秒 | 1,443/1,604 人分 | 6（r8NZ #4 が新たに壊れる） | 2 |

- 読み取りの正しさは上がったが、エンジンの火力のつじつまは良くならなかった。r8NZ #4 は版ごとに直ったり壊れたりする試合。
- 時間差は、v4 の実行中にほかの作業が重なったためで、モデルの差とは言えない。
- 802 試合を毎回回すのはやめ、版によって結果が変わる試合だけを集めた短いテスト（focus）を作る。

### 正解の自動除外（autofix.py）
- v5 が強く疑う手（学習で使う正解でも点数 40 以上）は、学習と評価から外す。新しい 22 本で 2,629 手（0.8%）。
- 「v5 のほうがゴミ段が多ければ v5 の盤面に置き換える」も試したが、画像で 3 手見比べると、ライン消去の途中で v5 がゴミ段を多く数える手（gGD3BESXbDY #10554）があったので、置き換えはやめた。置き換えはレビューアプリで人が行う。

## 2026-12-05 v6（v5 と同じ 45 本、autofix の除外を反映）

- `TR_READER_FIXES=1`（fixes.json の exclude を学習から外す）で v5 と同じ学習。`models-reader/reader_v6.pt` → `phase_reader_v6.onnx`。
- 盤面まるごと一致（乱れなし / 乱れあり）。「全部」は全手、「除外後」は怪しい正解を外した手だけで採点:

| 動画 | コマ数 | v5 全部 | v6 全部 | v5 除外後 | v6 除外後 |
|---|---|---|---|---|---|
| Z9Hj6ud7rzk | 6 | 95.63 / 93.78 | 96.22 / 94.43 | 96.44 / 94.59 | 97.03 / 95.43 |
| Z9Hj6ud7rzk | 3 | 94.53 / 92.19 | 95.10 / 93.11 | 95.34 / 93.08 | 95.90 / 93.84 |
| W4Sqy2O93fQ | 6 | 96.19 / 94.33 | 96.64 / 95.05 | 96.86 / 95.04 | 97.30 / 95.84 |
| W4Sqy2O93fQ | 3 | 95.00 / 92.84 | 95.36 / 93.50 | 95.65 / 93.51 | 96.02 / 94.17 |

- どの条件でも v6 が上（+0.4〜0.9 点）。怪しい正解を学習から外すだけで効いた。

### focus テストの確認（rd-v5-b と同じ exe・環境、`focus-rd-v5-check3`）
- 120 試合、1,421 秒（802 試合は約 2 時間）。240 人分のうち 239 人分が 802 試合の結果と同じ、火力が合わない試合も同じ 6 試合。
- 違った 1 人分は、映像不良で毎回結果が揺れる試合（映像原因として除外済みのもの）。focus は 802 試合の代わりに使える。
- 1 回目（check2）は、v6 学習が RAM を 13.8 GB 使っていてエンジンが 1 試合も始められず失敗。GPU を使う作業は同時に 1 つ、を RAM についても守る。

### v6 をエンジンに入れた比較（focus 120 試合、`focus-rd-v6`、rd-v5-b と同じ exe・環境でモデルだけ v6）
- 1,378 秒。火力が合わない試合 6 → 5（r8NZ #4 が直った、新しく壊れた試合なし）。
- 手が変わった 23 試合（映像不良で揺れる試合を除く）は、すべて「版によって手が変わる・壊れる」で選ばれた試合。どの版でも変わらない試合から無作為に選んだ見張り 30 試合は 1 つも変わらなかった。
- v6 は不安定な試合だけを動かし、安定した試合は壊していない。本番に入れる候補（入れるかは本人が決める）。

### 2026-12-05 本番に導入（本人の指示）
- 本番は v81 exe（読み取りなし）だった。focus 120 試合の火力が合わない試合: v81 8 / v92i（読み取りなし）4 / v92i＋v6 5。v92i＋v6 は v81 より 21% 速い。
- 導入: `bin/TetrisVideoRecovery_stream.exe` を v92i-hold-lowmem（3407823d16a9）に入れ替え（v81 は frozen/engines/d841732db6c1_* に保存済み）、`video-recovery-runtime/models/phase_reader_v6.onnx` を追加、`tools/run-ppt-stream-analysis.ps1` がこのファイルがあれば `TR_PHASE_READER_MODEL`/`TR_PHASE_READER_WEIGHT=1` を渡す。
- 試験クリップを本番と同じラッパーで解析し、v6 の読み込みと試合の完了を確認。
- 残り: zebCVQwyhdk #16 は v6 を入れると火力が合わなくなる（読み取りなしの v92i では正常）。原因はまだ調べていない。
- 戻すとき: models/phase_reader_v6.onnx を消せば読み取りなし、exe は frozen/engines/d841732db6c1_tetrace-v1.0-ppt-v81.exe を bin に戻す。

## v7 (no active/HOLD inputs), 2026-12-05

- Trained with `TR_READER_NO_PIECES=1` on the same data as v6. Filtered held-out accuracy is slightly
  below v6 (e.g. W4Sqy2O93fQ 6 frames 0.9693 vs 0.9730).
- Focus suite, v92i exe + v7 vs v92i-hm9 (no reader): attack-bad 6 (new: r8NZlHTZ0-Q#4,
  zebCVQwyhdk#16), 47 matches changed, time +68%. v6 was attack-bad 5; no reader is 4.
- zebCVQwyhdk#16 is still broken, so the hypothesis-dependent piece input is not the whole cause:
  the reader score still prefers the wrong HOLD order even when both orders see the same reader board.
  Next: dump per-candidate reader scores for both orders at 32.9-34.5 s with v7.
- Conclusion for now: no reader is best; v7 is not deployed.

### zebCVQwyhdk#16 with v93 + v7 (2026-12-05)

- Ran zeb (both focus matches) with v93-rscore (v93 reader window + TR_READER_SCORE_DUMP; frozen
  243d05e6dd1e) with v7 and without the reader: every P1/P2 page and board is identical. zeb#16 is fixed.
- So zeb#16 needed both fixes: v7 (no hypothesis active/HOLD input; v93+v6 still broke it) and v93
  (only frames inside the trained window; v92i+v7 still broke it). With v92i, later passes fed the
  reader 8-19 frames spanning the whole phase, including frames after the lock and the line-clear
  flash, so it read a post-clear board and penalised the true line-clearing candidate's pre-clear fullBoard.
- TR_BEAM_HOLD is off in the focus env, so the beam never compares HOLD options here (all dumped
  candidates are op -1); the reader acts through placement choice inside the decoder's order.
- Focus run focus-v93-rd-v7 started to measure the combination.

### Correction: the reader does not make focus results worse (2026-12-05)

- focus-v92i-noreader (v92i exe, no reader, focus suite) vs v92i-hm9: attack-bad 6, new r8NZlHTZ0-Q#4 and
  zebCVQwyhdk#16, 24 matches changed. Same exe/env as the baseline, so these come from the focus suite
  itself (its segments were seeded from labhalf-rd-v5-b), not from the reader.
- Earlier "no reader = 4" was the full-run baseline, compared against focus runs. Same-condition numbers
  (focus suite, attack-bad): no reader 6, v7 (v92i) 6, v7 (v93) 6, v6 5.
- zeb#16 / r8NZ#4 break in focus mode with or without the reader; my standalone v93 runs matched
  (reader and no reader identical) because both were in focus mode.
- Rule: always compare a focus run with a focus control of the same exe, never with the full-run baseline.

### Second correction: why zeb#16 / r8NZ#4 "broke" (2026-12-06)

- The segments are NOT the cause: zeb#16 and r8NZ#4 segments in focus-v92i-noreader are byte-identical to
  labhalf-v92i-hm9 (only classification_runs items are stripped, which the engine does not use).
- The real difference is the env. labhalf-v92i-hm9 ran with 10 extra flags (FRAME_STATE_MODEL/VOTE,
  BEAM_HOLD(+UNCLEAR), QUEUE_HOLD_MODEL, SEED_LAST_BEFORE_ADVANCE, QUEUE_SLOT_RELIABILITY, CLEAR_GAP_REJECT,
  SHORT_PHASE_HEAD_*). Every focus run (and production, run-ppt-stream-analysis.ps1) runs without them.
  The log shows it too: order_temporal_vote samples=16 in hm9 vs samples=8 in focus.
- zeb#16 attack-bad by run: rd-v4-b True, rd-v5-b True (thin env), every focus run True; v89b-head45,
  v91b, v91j, v91j-hm, abl-nobh, abl-noqs2, v92i-hm9 False; abl-nofs (hm9 without frame-state) True.
  So zeb#16 is already broken in the thin/production env and needs the frame-state model to be right.
- r8NZ#4 flips with almost any change (rd-v4-b ok, rd-v5-b bad, v91j bad, v91j-hm ok, abl-nobh bad,
  focus-rd-v6 ok, focus v7/no reader bad): an unstable match, not a regression of one change.
- Nothing "broke": the focus runs were compared with a baseline that used a different env.
  Fix for the future: a focus control must use the same exe AND the same env; regress.py should refuse
  (or warn on) a baseline whose recorded env differs.

### Settings unified (2026-12-06)

- tools/engine-settings.json is the one place for result-changing settings; PPT Lab
  (run-ppt-stream-analysis.ps1) and tools/regress.py both read it. s1 = the v92i-hm9 flags, no reader.
- Partial labhalf-s1-v6 (stopped at 15/19 groups, 580 matches): fixable attack errors s1+v6 0,
  hm9 0, rd-v5-b 1 (r8NZ#4); 224 matches differ from hm9; time 5,575 s vs 6,319 s (within run-to-run noise).
- Production now runs 2 workers like regress.py (2026-11-12: 2 workers 402 s vs 3 workers 1,476-2,418 s on main56).
