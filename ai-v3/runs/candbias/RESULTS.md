# 候補の線の長さの偏り（敵対的レビュー 6）

## やったこと

- `normal_cands` の候補ごとの `line_len`・`value`・選ばれた手かどうかを、固定シードの本番ゲームから取った局面で計測した。
- 均等化オプションを `normal_cands(..., equalise: bool)` として追加した。`true` のとき、探索木の最良線の終わり（葉または未知のピース）から、可視キュー長 `L = root.queue.len()`（本番の preview=5 なので 6）まで、ルール評価（`static_value` + `reward`）で1枚ずつ貪欲に置いて延長する。現在のピースは HOLD せず、キューが尽きたら保持している可視の HOLD ピースを1枚だけ置く（次の未知ピースを引いて即 HOLD するのと同じ）。途中で置けなくなった候補は `dies=true` として短いまま止める。
- ガベージ（`CancelPlan`）の時刻進行は `pv_line` と同じ。`pv_line` は内部で `pv_line_impl` を共有する形に整理した（挙動は同じ）。
- 本番の手は変えていない（`Switch` や `CcStyleBot` の選択経路は触っていない。`normal_cands` は本番の手選択からは呼ばれていない）。

## 計測（本番環境: `runs/long1/env.sh`、自分 `own30#theta=runs/tune5/theta_snap_0850.json;ren=20`、相手 `own30#...#pc=0`）

### 1) 本番の探索木そのもの（`linelen_30k.csv`, `linelen_120k.csv`）
- 30k: seeds 0..7、各ゲーム最大40局面、203 局面（6241 候補行）。
- 120k: seeds 0..4、各ゲーム最大25局面、55 局面（1736 候補行）。本番設定の 120k は 1 試合が重く（`V3_SURV=2` の fork など）、時間の都合で 55 局面に留めた。
- `line_len` は上位ほど長く、下位はほぼ 1 枚の強い偏りがある（両予算とも）。

| rank | 30k n | 30k 平均 line_len | 30k %len=1 | 30k %len=6 | 120k n | 120k 平均 line_len | 120k %len=1 | 120k %len=6 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | 203 | 5.99 | 0.0 | 99.0 | 55 | 6.00 | 0.0 | 100.0 |
| 1 | 203 | 5.92 | 0.0 | 94.6 | 55 | 6.00 | 0.0 | 100.0 |
| 2 | 203 | 5.63 | 0.0 | 74.4 | 55 | 5.85 | 0.0 | 87.3 |
| 3 | 203 | 4.98 | 1.0 | 47.3 | 55 | 5.71 | 0.0 | 83.6 |
| 4 | 203 | 4.23 | 2.0 | 27.1 | 55 | 5.22 | 0.0 | 54.5 |
| 5-7 | 609 | 3.20 | 13.0 | 8.7 | 165 | 4.88 | 0.6 | 47.3 |
| 8-15 | 1610 | 1.67 | 57.3 | 0.6 | 440 | 3.06 | 16.1 | 7.7 |
| 16+ | 3007 | 1.12 | 89.5 | 0.0 | 856 | 1.46 | 68.9 | 0.4 |

全体の `line_len` 分布:
- 30k: `{1:3698, 2:885, 3:417, 4:260, 5:224, 6:757}`、平均 2.15。
- 120k: `{1:662, 2:288, 3:196, 4:140, 5:101, 6:349}`、平均 2.87。

選ばれた手（`chosen=1`）の rank:
- 30k: 203 局面すべてで 1 候補が `chosen`（rank 0 が 163、1 が 38、2 が 2）。
- 120k: 55 局面すべてで 1 候補が `chosen`（rank 0 が 48、1 が 5、2 が 1、3 が 1）。

### 2) 同じ固定シード局面を 30k / 120k の新規探索で測ったもの（`linelen_fresh.csv`）
- seeds 2..7、各ゲーム最大40局面、200 局面を、本番の Normal 重みで 30k と 120k の新規探索（同じ探索を 30k→120k に伸ばす）で評価。30k は 6143 行、120k は 6142 行。
- 本番の探索木と同じく、順位が下がるほど線が短い（両予算とも）。120k の方が全体に少し長い。

| rank | 30k n | 30k 平均 line_len | 30k %len=1 | 30k %len=6 | 120k n | 120k 平均 line_len | 120k %len=1 | 120k %len=6 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | 200 | 5.99 | 0.0 | 99.0 | 200 | 6.00 | 0.0 | 99.5 |
| 1 | 200 | 5.93 | 0.0 | 95.0 | 200 | 5.99 | 0.0 | 99.5 |
| 2 | 200 | 5.49 | 0.0 | 70.5 | 200 | 5.95 | 0.0 | 96.0 |
| 3 | 200 | 4.71 | 1.0 | 37.0 | 200 | 5.72 | 0.0 | 82.0 |
| 4 | 200 | 4.17 | 1.5 | 21.0 | 200 | 5.41 | 0.0 | 67.0 |
| 5-7 | 600 | 2.95 | 13.7 | 6.5 | 600 | 4.43 | 2.2 | 31.2 |
| 8-15 | 1585 | 1.60 | 57.7 | 0.2 | 1584 | 2.58 | 25.8 | 4.9 |
| 16+ | 2958 | 1.09 | 91.2 | 0.0 | 2958 | 1.31 | 76.8 | 0.1 |

全体の `line_len` 分布:
- 30k: `{1:3701, 2:912, 3:399, 4:264, 5:180, 6:687}`、平均 2.08。
- 120k: `{1:2694, 2:1034, 3:577, 4:396, 5:286, 6:1155}`、平均 2.68。

（`chosen` は実際の本番対局で打たれた手。新規探索の木は本番の再利用木と完全には同じでないため、`chosen=1` の rank は 30k で 0:135/1:42/2:13/... と散らばる。本番木では上記の通りほぼ rank 0〜3。）

### 均等化オプションの結果
- 30k 200 局面: 6143 候補のうち 6133（99.84%）が `line_len=6` に到達。残り 10 は延長中に置けなくなり `dies=true`（内訳: len 1 が 6、2 が 1、4 が 1、5 が 2）。
- 120k 200 局面: 6142 候補のうち 6135（99.89%）が `line_len=6`。残り 7 も同様に `dies=true`（len 1 が 5、2 が 1、5 が 1）。
- 本番木 30k でも 6241 候補中 6229（99.8%）が 6、12 が `dies=true` で短いまま。

### 時間（native release、6 スレッド実行中の値なので目安）
- 新規 30k: `normal_cands` 無効 87.2 us/局面、均等化有効 5288.4 us/局面（+5201.2 us/局面、約 60.6 倍）。候補約 30.7 個/局面なので約 172 us/候補。
- 新規 120k: 無効 131.0 us/局面、有効 4483.4 us/局面（+4352.4 us/局面、約 34.2 倍）。約 146 us/候補。
- 均等化は1候補あたり最大で可視キュー 5 枚分の貪欲探索（各ピースの全配置を `static_value` + `reward` で評価。T スロット先読みは省略）を行うため、`normal_cands` 自体より数十倍重い。探索本体（30k/120k ノード）に比べれば小さいが、毎手 32 候補で 4〜5 ms 程度（native）かかる。

## 追加・変更したファイル

- 変更: `ai-v3/core/src/ccsearch.rs`（`pv_line_filled`、`greedy_pick`、`pv_line_impl`、テスト `pv_line_tests::filled_line_reaches_visible_queue`）
- 変更: `ai-v3/bench/src/cands.rs`（`normal_cands` に `equalise: bool` を追加、テスト `equalise_lines_to_visible_queue`）
- 変更: `ai-v3/bench/src/bin/polnoise.rs`（`normal_cands(..., false)` に追従）
- 追加: `ai-v3/bench/src/bin/linelen.rs`（計測ツール）
- 追加: `results.md`、`linelen_fresh.csv`、`linelen_30k.csv`、`linelen_120k.csv`（計測結果 CSV。列は `budget,seed,side,decision,t,rank,line_len,value,chosen,eq_line_len,eq_dies,rose,eq_rose`）
- 注意: このフォルダには `third_party/cold-clear-reference/` が無く、そのままでは workspace 解決が失敗したため、一時的な最小スタブを置いて `--no-default-features --locked --offline` でビルド・テストし、スタブは削除した。その際 `ai-v3/Cargo.lock` を cargo が一時的に更新したので、元の zstd/hermit-abi のバージョン・チェックサムに戻した（改行は CRLF に戻したが、元ファイルとバイト単位で同一かは未確認）。`bench` の既定 feature `cc` と `tune` は未検証（下記）。

## テストと結果

- `cargo test --release --offline --locked -p v3core -- --nocapture`: 43 passed; 0 failed（`filled_line_reaches_visible_queue` を含む）。
- `cargo test --release --offline --locked -p v3core pv_line -- --nocapture`: 2 passed。
- `cargo test --release --offline --locked -p bench --lib --no-default-features -- --nocapture`: 5 passed; 0 failed（`cands::tests::deterministic_and_diverse`、`cands::tests::equalise_lines_to_visible_queue` を含む）。
- `cargo test --release --offline --locked -p bench --bin linelen --no-default-features -- --nocapture`: 0 tests、ビルド成功。
- `ai-v3/ds-v3wasm` で `cargo test --release --offline --locked`: 全テスト成功（exit 0）。
  - `abi` 4 passed、`spec` 4 passed（`corpus_is_bit_identical_and_reports_guess_rate`、`self_play_game_is_bit_identical` を含む）、`cxrise_stepped` 1 passed、`full_think_ahead` 4 passed / 1 ignored（`stepped_stack_no_bg_is_bit_identical` と `full_think_ahead_self_play_games_finish_cleanly` を含む）。
- 依頼の `cargo test --release -p v3core -p bench`（既定 feature `cc`）は、`third_party/cold-clear-reference/libtetris` が無いためこの環境では実行できなかった（`bench` の既定 feature は `ccbridge` をコンパイルし、`simulator/cold-clear-wasm` がそのパスを要求する。`bench/src/bin/tune.rs` は `--no-default-features` でも `ccbridge` を参照してコンパイルエラーになる既知の状態）。`cc` feature 自体は変更していない。

## 未確認・気になる点

- 均等化の貪欲延長は Normal 用の簡易評価（`plan` 項・ネット評価・`cx_*` 価値項なし、`ts=0` で T スロット先読みなし）。`CancelPlan` のガベージ進行は `pv_line` と同じ経路で処理しているが、延長部分の評価は近似。
- 均等化で置けなくなった候補（上記 0.1〜0.2%）は `dies=true` で `line_len < L` のまま。全候補を必ず同じ長さにすることはできていない。
- 120k の本番ゲーム木は 55 局面のみ（重いため）。同じ固定シード 200 局面での新規 120k 探索の結果も併記したが、本番の再利用木と新規探索木は完全一致ではない。
- 時間は共有マシン・6 スレッド実行中の実測で、負荷により変動する。wasm での時間は測っていない。
