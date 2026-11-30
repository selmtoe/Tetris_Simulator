# 組み立て（認識結果 → 手の並び）が弱い原因と、改善の実験（2026-11-30 夜）

画像認識（盤面 CNN・NEXT/HOLD モデル）の結果から手の並びを組み立てる側（論理キューの推定・ビームサーチ・修復）を調べた記録。
対象は「火力のつじつまが試合途中で合わず、置く順番の並べ替えでも直らない」試合を切り抜いた 33 本（`test-clips/attack-recheck/`）。

## 1. 原因の内訳（v84b でも直らなかった 21 試合）

| 原因 | 試合数 | 確かめ方 |
|---|---|---|
| ゲーム画面が止まった（取り込みの遅れ。背景は動いている） | 12 | 盤面だけを見た静止検出（`scratch/attack-recheck/boardfreeze.py`）＋目視 |
| 組み立ての問題 | 9 | 動画のコマ・1 コマごとの読み取り・組み立てた盤面を並べて目視 |

組み立ての問題 9 試合の中身:

| 試合 | 原因 |
|---|---|
| dPi7 第25 2P、1vn5 第37 2P、5qAcc 第1 2P、uRZn 第30 2P、J-up 第77 2P | （v85d で 5 試合とも直った）最初のミノをすぐ HOLD した。HOLD の読み取りは正しく安定しているのに、組み立てが「HOLD は空」のまま進み、そのミノを盤面に置いたことにした |
| NECYJ 第30 1P | 3 列幅の溝で REN を続ける場面。毎手のライン消去の演出で、読んだ盤面に「消える途中の段」が混ざり、置き場所を取り違えた |
| gGD3 第49 1P | 盤面が最上部まで積み上がった終盤で、NEXT の読み取り自体が乱れている（保留） |
| 4z5O 第2 2P | 1 手の見落とし。T を 2 回続けて置いたことになっていて、その間にラインを消さない手が 1 つあれば受けた段数が全部合う（8.18・8.51 秒に盤面が 4・12 マス食い違う） |
| 5qAcc 第25 1P | HOLD の入れ替え（S をしまって T を出す）を見落とし、T-spin ダブル（B2B で 5 段）を「1 段消し 2 回」と組み立てた。入れ替えの間 1.75 秒、HOLD 欄の読み取りが「不明」で、直前の T のまま固定されていた。盤面は 9 マス食い違っていた |

## 2. 組み立てが弱い理由（調べて分かったこと）

### 2.1 読み取りの信用度と、組み立てが選べる筋書きが合っていない
- きれいに解析できた 1,500 試合で、1 コマごとの読み取りと組み立て結果を比べた（`scratch/attack-recheck/reliability.py`、`stable.py`）。
  - NEXT: 99.6〜99.99% 一致。
  - HOLD（普通の状態）: 99.25% 一致。**0.5 秒以上安定している HOLD の読み取りが組み立てと食い違うのは 0.034%（約 7 万 9 千回中 27 回）**。
    しかもその 27 回のほとんどは試合開始 0.1〜0.2 秒＝「最初のミノをすぐ HOLD」の取りこぼし。
  - HOLD（HOLD を使った直後の灰色の表示）: 59% しか一致しない。I・T を「空」と読みがち。
- 論理キューの推定（`decodeLogicalQueuePhases`）は HOLD の読み取りを点数にして候補を選ぶが、
  **正しい筋書き（最初の見えないミノ＝HOLD に現れたミノ）がそもそも候補に入っていない**ので、点数をどう付けても選べない。
  → 改善は (1) 候補の作り方を広げる、(2) 点数を「読み取りが正しい確率」で決める、の順。

### 2.2 読んだ盤面が、手と手の間でつじつまが合っていない
- エンジンは 1 手の区間から 5 コマを読み、単純に平均している。
- 拡張機能の区間読み取りモデル（`extensions/ppt-board-estimator/models/phase_reader_v2.onnx`、23 本・41 万手で学習）と比べた
  （`scratch/attack-recheck/phase_ab.py`、`phase_ab2.py`）:
  - 「1 つ前の手の盤面から、ミノ 1 つ置く→消す→せり上がり」で届く手: **区間読み取りモデル 84.5%、今のエンジン 18.5%**（33 試合・42 人分・3,630 手）。
  - 解析が成功した試合で組み立てた盤面と比べると、ぴったり一致する手が 1.5〜2 倍（例: 34/39 対 18/39、201/274 対 101/274）。
    ただし外れるときは大きく外すことがあり、平均のずれではエンジンのほうが小さい試合もある。
  → 区間読み取りモデルの確率を、今の読み取りと一緒に「証拠」として使うのがよい（答えだけに置き換えない）。

## 3. 実験したエンジン（すべて `frozen/engines/` に凍結）

| 版 | 中身 | 結果 |
|---|---|---|
| v85 | 開始時の HOLD から最初のミノを決める（規則が広すぎた） | 33 本中 15 本で火力の矛盾が消えた（v84b は 11）。ただし基準 56 試合で一部の試合が 3〜7 秒→45〜190 秒に遅くなった（間違った筋書きで修復を繰り返した）→ 不採用 |
| v85b | 最初にミノが出た瞬間だけに限定 | 基準 56 試合 259 秒（遅くならない）、111/112 人分が v84b と同じ。第33試合 2P だけ悪化（見えている最初のミノを二重にした） |
| v85c | v85b に加え、読み始めが NEXT の動く前なら使わない（直したい試合まで外れるので不採用） | 未測定 |
| **v85d** | HOLD に入ったミノが読み始めの NEXT の先頭と同じなら使わない | **33 本中 15 本で火力の矛盾が消えた（v84b は 11）。基準 56 試合は 112/112 人分が v84b と同じ手、263 秒・1 試合ごとの合計 325 秒（v84b 367 秒）で遅くならない** |
| v86w1 | v85d の exe に区間読み取りモデルを重み 1 で足す（`TR_PHASE_READER_MODEL`・`TR_PHASE_READER_WEIGHT=1`。付けなければ v85d と同じ） | 33 本で火力が合わない箇所 117→90（−23%）、段数 347→298。直りきった試合の数は 15 のまま。基準 56 試合は警告・検証エラー 0、試合途中の火力の矛盾 0、86/112 人分が同じ（変わったのはほぼ最後の 1 手）。**速度は 1 試合ごとの合計 325→356 秒（約 10% 遅い）** |
| v86b | 区間読み取りモデルを 1 人分まとめて 1 回で計算する（v86 の遅れを減らす） | 3.1 を参照 |

### 3.1 研究室の配信 18 本＋基準 56 試合（802 試合）での比べ（`scratch/attack-recheck/labcmp.py`）

| 版 | 1 試合ごとの合計時間 | v84b と同じ手 | 試合途中の火力の矛盾 | 警告 | 一番遅くなった試合 |
|---|---|---|---|---|---|
| v84b | 5,996 秒 | — | 7 試合 | 2 | — |
| v85d | 5,818 秒（−3.0%） | 1,601/1,604 人分 | 6 試合（uRZn 第30 が直った、新たな矛盾 0） | 2 | +4.1 秒 |
| v86b（区間読み取りモデル・重み 1） | 6,234 秒（v85d より +7.1%） | v85d と同じ 1,285/1,604 人分 | 5 試合（r8NZ 第4 が直った、新たな矛盾 0） | 3 | +43.8 秒 |

- 実際にかかった時間（動画 19 本ぶんの合計、2 つ同時に解析）: v84b 4,034 秒、v85d 3,942 秒、v86b 4,122 秒（v85d より +4.6%）。
- v86b で増えた 180 秒のうち約 116 秒は 3 試合（J-up 第20・zFXx 第38 ほか）で、区間読み取りモデルの点数で最初の組み立てが崩れ、
  重い修復（ビーム 32→256）が走ったため。それ以外の試合ではほぼ +1.6% で、モデルを 1 人分まとめて計算する変更（v86b）は効いている。
- 次にやること: モデルの点数で最初の組み立てが崩れる 3 試合を調べ、重みを下げる・食い違いが大きい手だけ使う、などで修復が走らないようにする。

### 3.2 v86 で何が直り、何が残ったか（33 本、`scratch/attack-recheck/v86detail.py`）
- 火力が合わない箇所: v85d 117 → v86 90。減ったのは主に画面が止まる試合（2A8I 16→9、NECYJ 第14 8→2、qNc6 第39 7→3 など）。
- 最初に火力が合わなくなる時刻は、ほぼすべての試合で v85d と同じ。v86 は最初の間違いそのものは直せず、その後の崩れを早く立て直しているだけ。
- 残る原因は「読み方の点数」ではなく「候補に正しい筋書きが無い」こと:
  画面が止まって見えない手（12 試合）、HOLD の入れ替えの見落とし（5qAcc 第25）、1 手の見落とし（4z5O 第2）、
  REN のライン消去の演出（NECYJ 第30）、最上部まで積んだ盤面（gGD3 第49、版ごとに 7〜14 箇所でゆれる）。
- gGD3 第50 は v84b で 0 箇所、v85d・v86 で 12〜13 箇所。v85d の規則は働いていないので、解析のたびのゆれと考えられる（確認待ち）。

### 3.3 画面が止まる試合で何が起きているか（12 試合、2026-11-30 昼）
- 12 試合中 11 試合で、最初に火力が合わなくなるのは**画面の静止が明けた瞬間**（例: 18.4 秒から 1.1 秒止まり → 19.4 秒に矛盾）。
- 静止の間に置かれた手（2〜4 手）は、エンジンが静止明けの同じ時刻にまとめて置いている。盤面は静止明けの形に合わせているが、
  **消し方（T-spin・TETRIS・REN など）は見えないので、火力の出ない置き方を選んでいる**。
  - 例: 2A8I 第74 は相手が 6 段受けたのに、こちらはまとめて置いた 3 手で 2 段（TSS）しか送っていない。
    NECYJ 第27 は相手が 5 段なのに 1 段（2 段消し 1 回）、qNc6 第38 は相手が 1 段なのに 0。
- つまり**相手が受けたおじゃまの量**は、見えない手の消し方を決めるための、まだ使っていない手がかり。
  エンジンは 1P・2P を別々に組み立てていて、この手がかりを探索に使っていない。
- 直し方の案: 静止明けにまとめて置いた手の区間だけ、「静止前の盤面・静止明けの盤面・NEXT の並び」に加えて
  「相手が受けた段数」を満たす置き方を探し直す。候補が複数あるときは、学習した手の選び方（プレイヤーの置き方のモデル）で順位を付ける。

## 3.4 v87: 操作を当てるモデル（機械学習）で HOLD の入れ替えを見つける（2026-11-30 昼）
- モデル: `tools/event-model/`。1 コマごとの生の読み取り（HOLD 欄・NEXT 欄・不明の印）から、コマごとに「置いた」「HOLD を押した」の確率を出す
  （2 層の双方向 GRU。`models-event/event_v2.onnx`）。
  - 学習データ: PPT Lab の解析済み 70 本のうち、品質警告なし・火力のつじつまが合う 6,239 試合（12,330 人分・5,455 万コマ、`dataset-events/prod.npz`）。
  - きれいな試合は簡単すぎるので、学習のたびに実際の失敗をまねた乱れをかける（HOLD の灰色表示・HOLD 欄の固まり・NEXT の読み違い・
    1 手ぶん読めない・読み取りの遅れ・コマ落ち）。
  - 注意: 出力ファイルの「操作中のミノ」の欄はエンジンが筋書きを決めた後で書き換えた値なので、入力に使わない（使うとエンジンの答えを覗くことになる）。
  - 学習に使っていない 8 本（1,385 人分）での成績（±50 ms 以内）:

| | 置いた（適合率 / 再現率） | HOLD（適合率 / 再現率） |
|---|---|---|
| 乱れ無し | 99.99% / 99.98% | 97.4% / 99.9% |
| 乱れあり | 99.75% / 96.8% | 88.4% / 97.8% |

- エンジン v87（`TR_EVENT_MODEL`・`TR_EVENT_MODEL_WEIGHT`）: NEXT・HOLD の筋書きを決める処理で、各区間の「HOLD を押した確率」を点数に足す。
- 切り抜き（静止の試合以外）: **4z5O 第2 が直った**（2P 8.18〜9.28 秒。前に「1 手の見落とし」と書いたが、実際は HOLD の入れ替え（I をしまって Z を出す）の
  見落としで、Z と I の順番が逆だった）。gGD3 第49 は最初に火力が合わなくなる時刻が 10.7 秒 → 25.0 秒に延びた。ほかの直った試合は壊れていない。
- 基準 56 試合: 警告 0、火力の矛盾 0、106/112 人分が v85d と同じ手。速度は測り直し中（PC 自体の速さが時間で ±40% 変わるので、交互に流して比べる）。

## 4. 機械学習でどう強くするか（案）

1. **読み取りの確率を学習で決める**（すぐできる）: きれいな試合を正解として、HOLD・NEXT・出てきたミノの読み取りが正しい確率を、
   状態（灰色の HOLD、出現直後など）ごとに数える。いまの手決めの点数（±4×重み）の代わりにこの対数確率を使う。
2. **盤面の証拠を学習済みのモデルにする**（v86）: 区間読み取りモデルの確率をビームサーチの点数に足す。
3. **筋書きの候補を学習で絞る**（次の段階）: 読み取りの並び（1 コマごと）から「この区間で起きた操作（置いた・HOLD・何も無し）」を
   出す小さな系列モデルを、きれいな試合の組み立て結果で学習する。今は規則で列挙している候補を、確率の高い順に出させる。
   ビームサーチはその上位の候補だけを調べればよいので、速さも落ちにくい。

## 5. 注意（実験のやり方）
- 実験版の exe は `v85d-go-hold.exe` などの名前で動くので、「TetrisVideoRecovery が動いていないか」だけでは GPU の重なりを見逃す。
- gGD3 第50試合は v84b で直り v85d で直らなかったが、v85d の規則は働いておらず、1.2 秒の「まとめて補った手」の数が違うだけ。
  解析のたびに結果がゆれる試合の可能性がある（単独で 2 回ずつ流して確かめる予定）。

## 6. 試して、使えないと分かったこと
- **おじゃまの穴の位置で火力の区切りを決める**: 1 回の火力でも穴の列が途中で変わる（6 段から 2 段相殺した残り 4 段が [16,16,1,1]）。使えない。
- **HOLD 欄の「不明」への切り替わりを「HOLD が押された」証拠にする**: きれいな 800 試合で、切り替わりのうち本当に HOLD が
  押されていたのは 32%、HOLD が押されたうち切り替わっていたのは 6%（`scratch/attack-recheck/unclear_onset.py`）。使えない。

### 3.5 Noisy-reading benchmark: old beam search vs event model (2026-11-30)

`tools/event-model/bench_queue.py` + engine `--queue-bench` (b42d44f). 1,385 player-sides from the
8 videos held out of event-model training; their raw HOLD/NEXT readings are corrupted with the
training noise (`train_events.corrupt`) at strength 0.5 / 1.0 (/ 1.5), and both decoders solve the
same readings. Truth = the real analysis labels (last cut-off move excluded).
Caveat: the noise is the same family the model was trained on, so it favours the model somewhat.

| noise | decoder | exact sequence | per move (piece+HOLD) |
|---|---|---|---|
| none | old (weight 0) | 98.8% | 99.92% |
| none | v87 (weight 2, no gate) | 97.2% | 99.87% |
| none | v87e gate=1 weight 1 | 98.8% | 99.92% |
| 0.5 | old | 19.6% | 90.45% |
| 0.5 | v87 | 31.8% | 93.29% |
| 0.5 | v87e gate=1 weight 1 | 33.0% | 93.54% |
| 1.0 | old | 6.5% | 80.06% |
| 1.0 | v87 | 9.5% | 83.23% |
| 1.0 | v87e gate=1 weight 1 | 9.7% | 83.33% |

v87 without the gate put a HOLD one move early on 28 clean sides (the model's HOLD peak leaks into
the neighbouring edge). `TR_EVENT_MODEL_GATE=1` (v87e, 50eda42) consults the model only where the
HOLD box was unclear near the edge: clean results become identical to the old decoder while the
noisy gains stay. Engines frozen: 8ff59413102f_v87d-bench, ec27fe5bcb5f_v87e-gate.

### 3.6 Making the event model safe on clean readings (v87e–v87l, 2026-11-30)

Subset benchmark (1,385 clean + 1,385 at noise 0.5 + 1,385 at noise 1.0; exact sequence / per move, piece+HOLD):

| decoder | clean | noise 0.5 | noise 1.0 |
|---|---|---|---|
| old | 98.8% / 99.92% | 19.6% / 90.45% | 6.5% / 80.06% |
| v87 (gate 0, w2) | 97.2% / 99.87% | 31.8% / 93.29% | 9.5% / 83.23% |
| v87e gate 1 (unclear only) | 98.8% / 99.92% | 33.0% / 93.54% | 9.7% / 83.33% |
| v87h gate 3 (score proposed HOLDs only) | 98.8% / 99.92% | 20.1% / 90.71% | 6.5% / 80.53% |
| v87k gate 5 (each peak = exactly one HOLD within -0.06..+0.35 s) | 98.8% / 99.92% | 32.8% / 93.63% | 11.8% / 86.31% |
| v87l gate 6 (gate 5, range ends before the model's next lock) | 98.7% / 99.91% | 37.9% / 94.90% | 15.5% / 88.07% |

- The memo did not contaminate the benchmark (TR_EVENT_MODEL_MEMO=0 gives identical numbers).
- The gain comes from the "missing HOLD" penalty. The clean false HOLDs came from the same penalty: the model puts the HOLD peak at the spawn, the HOLD box changes ~0.2 s later at the next edge, and per-edge windows charged one peak twice. Gate 5 fixes that by construction.
- 21 non-video failure clips: v85d 15, v87 16 (4z5O #2 fixed only by a near tie: luck), v87e 15, v87k 15, **v87l 16** (4z5O #2 fixed on purpose; gGD3 #49 14 -> 7 errors).
- main56 A/B (alternating, same PC state): v87l per-match sum 337.5 / 338.0 s vs v85d 321.4 / 325.1 s (+4.5%); matches 11 and 20 no longer slow. Deterministic across two runs.
- main56 v87l differs from v85d in matches 9, 22, 24, 47 (9 and 24: last move). **Match 47 P1 move 42 (20.51 s) is a v87l regression**, confirmed on the video (green S is placed; v87l says T via HOLD). The HOLD box shows a Z shape from 20.8 s while S is still falling, and the model gives a false HOLD peak (0.83) at the S spawn. Match 22 P2 move 29 not yet checked.
- Not deployable yet. Engines frozen: v87e ec27fe5bcb5f, v87f b4092ae05e35, v87g 82ecde87842d, v87h cd5682db97d4, v87i 6a4e97504e5f, v87j a6ec3832e44f, v87k 764e5916dc44, v87l e0add3f1ff82.
