# P4-4 (V1) モード判断の方策答え by ロールアウト：結果

## 作ったもの
- `ai-v3/bench/src/bin/modeplay.rs` を追加。指定した局面（`normal`: 開始/続ける、`stack`: 積む/撃つ/やめる）で、各モード候補を K 回ずつ同じ偶然シードで分岐して打ち比べる。
  - 分岐は `abortfork` と同じく `prefix` 相当の局面を `MatchState` クローン＋`reseed` で複製（`core/src/game/save.rs` は経由せずクローン。セーブ/復元形式にする必要はない）。
  - 偶然シードは候補に依存させず、局面・パス・f だけから決める。`reseed` は判断時刻にするので、全候補が同じ見えていないツモ・下穴から始まる。
  - 評価は horizon_ms 後まで。score = 平均 W/D/L（勝=1, 引=0, 負=-1）＋ `V3_MP_ATK_W`×平均火力差（判断時からの `sent` 差分の変化、既定重み 1）。W/D/L の内訳と攻撃差も行列に残す。
  - 出力は縦長 CSV 1 行 = 1 局面/パス/候補（`version,pass,chance,seed,side,kind,dec,time_ms,horizon_ms,rollouts,option,mode,wins,draws,losses,wdl_sum,wdl,atk_sum,attack_diff,score,hits,tied,best`）。`wdl_sum` と `atk_sum` は整数なので、後のバイナリ形式へは容易に変換できる。
  - `V3_MP_AGREE=1` で同じ局面を異なる偶然ベースで 2 回評価し、最良候補の一致率を表示する。同点は候補順（`normal`: keep→start、`stack`: stack→fire→abort）で決め、`tied` 列に記録。
  - 主な環境変数：`V3_MP_KIND=both|normal|stack`、`V3_MP_CHANCE`、`V3_MP_ATK_W`、`V3_MP_STACK_AT`、`V3_MP_NORMAL_T0/T1`、`V3_MP_STACK_T0/T1`。CLI は `modeplay <me> <opp> <positions> <seed0> <threads> <K> <horizon_ms> <out.csv>`。

## 追加/変更したファイル
- 追加：`ai-v3/bench/src/bin/modeplay.rs`
- 追加（チェック出力）：`ai-v3/runs/modeplay/check50.csv`、`check50_stdout.txt`、`check50_stderr.txt`、`check50_time.txt`
- 追加：`results.md`
- 既存ソースの変更なし（`core`・`bench` の本番処理は不変）。一時ビルド用ディレクトリは削除し、テスト用に一時変更した `Cargo.toml`/`bench/Cargo.toml`/`Cargo.lock` は元に戻した。

## 50 局面の偶然一致チェック（review の依頼）
実行条件：`me=own30#theta=runs/tune5/theta_snap_0850.json;ren=20`、`opp=own30#theta=runs/tune5/theta_snap_0850.json;pc=0`、`positions=50 seed0=9000 threads=1 K=1 horizon_ms=4000`、`V3_MP_KIND=both V3_MP_AGREE=1`、`V3_MAXH=20`、`V3_PLAN` なし（3 万ノード、短い horizon）。normal は判断時刻 2–6 s、stack は 0.5–2.5 s の範囲で決定的に標本化（`V3_MP_STACK_AT=0` で積み開始を強制）。

出力（`runs/modeplay/check50_stdout.txt`）：
```
AGREEMENT positions=50 same_best=30 (60.0%)
AGREEMENT kind=normal positions=25 same_best=22 (88.0%)
AGREEMENT kind=stack positions=25 same_best=8 (32.0%)
AGREEMENT ties pass0=7 pass1=9 (of 50 positions)
```
CPU 時間 284.69 s、wall 294.27 s（1 スレッド、`check50_time.txt`）。5 分弱に収まった。
- 参考：4 秒 horizon はとても短いため、大半の future は引き分け（W/D/L=0）で、スコアは主に攻撃差で決まっている。stack の一致率 32% は「撃つ/やめる/積む」の偶然によるぶれが大きいことを示すが、4 秒という短さの影響も受ける。実運用の 60–90 秒 horizon での一致率は未計測。
- 実運用のパラメータ例：同じ CLI で `K=2–4`、`horizon_ms=60000–90000`、本番環境（`V3_PLAN=1` など）。今回のチェックは `K=1`×2 パスで合計 2 通りの偶然を見ている。

## 追加したテストと結果
`modeplay.rs` 内に 5 テストを追加：
- `option_tables_and_chance_seeds`：候補表と偶然シードの決定性・候補非依存
- `best_option_ties_break_by_order`：同点の順序規則
- `fork_hits_target_and_is_deterministic`：分岐が対象判断に到達し、同条件で再現する（normal、両 side）
- `stack_decision_forks_reach_target`：stack の 3 候補が対象判断に到達
- `record_rows_have_all_columns`：CSV の列数・候補順・best 列

結果：
- `v3core` lib テスト：42 passed
- `bench` lib テスト：4 passed
- `modeplay` テスト：5 passed
- `ds-v3wasm` の `cargo test --release`：全テスト通過（unit 4、abi 6、cxrise 1、full_think_ahead 4 passed/1 ignored、spec 4）

## 未検証・注意
- この非公開コピーには `third_party/cold-clear-reference/` が無いため、`ai-v3/` 直下での `cargo test --release -p v3core -p bench` は `libtetris` のパス解決で失敗する（変更前からの環境要因）。そのため上記 v3core/bench テストは、`cc` 機能（ccbridge）を一時的に外したマニフェストで `v3core --lib` と `bench --lib --bin modeplay --no-default-features` を実行して確認した。`Cargo.toml` 類は元に戻してある。`ds-v3wasm` は通常のコマンドで通過した。
- 本番の 60–90 秒 horizon・本番環境（`V3_PLAN=1` 等）での実行時間と一致率は未確認。チェックは 30k ノード・4 秒 horizon で 5 分弱 CPU だったので、実運用はより長い CPU 時間になる。
- 記録は「局面の再現方法（seed/side/kind/dec/time_ms）」と候補値を CSV にした段階で、学習入力（盤面・特徴）との結合やバイナリ形式への変換は未実装（別ジョブ想定）。
