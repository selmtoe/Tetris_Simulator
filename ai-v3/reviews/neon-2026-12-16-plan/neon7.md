# [AZ-PREP-TASKS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-PREP-TASKS.md) レビュー

## 1. 不足しているコーディング作業

- **[game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L209-L215)（`reseed` のバグ修正と情報リーク遮断）**:
  - 現行の `reseed` は `p.bag.rng` のみを差し替え、既存の `Bag::hide_future`（[L29-L32](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L29-L32)）を呼んでいないため、`bag.buf` に残る最大 6 手が元の順のまま固定される。P4-3 の偶然分岐が成立しないため `hide_future` 呼び出し（両者同ツモ仕様の整理含む）が必須。
  - `PlayerState.bag` が `pub`（[L71](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L71)）のまま `View` に露出している。P1-2（`forecast.rs`）や P1-4（`renfeat.rs`）が未来ツモを誤読しないよう、`seen` から公開袋残余を復元するヘルパを追加し、`View` 経由の `bag` 参照を禁止すべき。
- **[game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L121-L132) / `bench/src/lib.rs`（Bot 内部状態の保存・復元と時刻別ログ）**:
  - P0-4 は `MatchState` の保存しか挙げていないが、`Switch` 等の `Bot` は固有の RNG・モード状態・キャッシュを持つ（だから `box_clone` がある）。Bot 状態のシリアライズ（または復元境界の明文化）がないと「復元後に 1 手残らず一致」を満たせない。
  - P4-2 の「20 秒以内死亡・30 秒火力差・60 秒最大 REN」には、[game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L135-L137) の終局集計 `MatchResult` だけでは足りない。`match_run` 中にタイムスタンプ別の累積火力・REN・生存スナップショットを採取する仕組みと、30/60 秒未満決着・時間切れ引き分け時のラベル定義が必要。
- **[rules.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L15-L63) / [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L238-L266) / JS 側（JS–Rust 規則一致ゴールデンテスト）**:
  - P0-3 で JSON 数値を渡すだけでは、T-Spin Mini の基礎火力と B2B 扱い（[rules.rs L27-L38](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L27-L38)）、PC 時の固定 10 段（REN/B2B 非加算、[L23-L26](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L23-L26)）、`lock_out`（[L61-L63](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L61-L63)）、同時着地時の相殺・せり上がり順（[game.rs L238-L266](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L238-L266)）の差異を検出できない。同一手順列を JS と Rust で流し、盤面・火力・時刻を比較する照合テストが抜けている。
- **[ren-ai-worker.js](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/workers/ren-ai-worker.js#L12-L90) / `ds-v3wasm`（Timed 経路の共通選択器化とサブワーカー同期）**:
  - `subs` の補助ワーカー 2 基（[L78-L89](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/workers/ren-ai-worker.js#L78-L89)）へ `V3_RULES` を転送する作業が P0-3 にない。
  - P1-1 の `OppFc` キャッシュ統合と 3 万ノード化は、`ren-ai-worker.js` の補助ワーカー並列 `opp_forecast`（[L27-L32](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/workers/ren-ai-worker.js#L27-L32)）の FFI・RNG 照合プロトコル変更を伴うが、記載がない。
  - P2-2 が同期版 `decide(view)` のみ分離すると、Timed 経路（`v3_spec_begin_timed` / `v3_stack_step_begin`）が別経路のまま残る。最終決定フェーズを両経路で共通化する `ds-v3wasm` 側タスクが必要。
- **[pc_solver_api.cpp](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/pc-solver/pc_solver_api.cpp#L43-L123) / `pcfind`（ABI 変換・キャッシュ・`Move` 変換）**:
  - `sfinder_find_pc` は毎呼出しで `core::Factory::create()` を再構築し（[L82](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/pc-solver/pc_solver_api.cpp#L82)）、単一の `maxDepth`（[L118](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/pc-solver/pc_solver_api.cpp#L118)）かつ `holdEmpty` の真偽値しか受け取らない（保持ピース指定は列先頭差し込みが必要）。さらに sfinder 固有の `PieceType` 順（[L25](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/pc-solver/pc_solver_api.cpp#L25)）と下起点座標を返すだけなので、Factory の再利用、探索深さ・段数ループ、Rust `movegen` での合法手・`hold`・`time_ms` への変換と一致テストが別途必要。
- **`core/src/vnet.rs` / `ds-v3wasm`（重みフォーマット検証と WASM サイズ予算）**:
  - P3-1 の特徴量版番号と重みヘッダのスキーマ一致検証、および P5-2 で WASM に埋め込む重みのサイズ上限・量子化要否の確認タスクが抜けている。

---

## 2. 壊れるリスクのある作業

### 決定性（Determinism）を壊す箇所
- **P0-1 の `OnceLock` 採用**: プロセス全体で 1 回しか初期化できないため、並列実行される `cargo test` でテスト順依存のフレークが起き、P0-3 の「値を変えて反映確認」や複数ルール比較が不可能になる。`OnceLock` をやめ、`Arc<Rules>` 等を対局・Bot インスタンスごとに保持すべき。
- **P0-4 の保存項目不足**: 記載の「盤面・袋・予告・時刻」だけでは、[game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L183) の `MatchState.rng`（穴位置乱数）、`planned`（相手の進行中着手）、`rise_at`（消去待ち時刻）、`reseed`、および `PlayerState` の `bag.buf`（private）・`gmask`・`last_pieces_ms`・`seen`・`prev_ren` が欠落し、復元後に分岐する。
- **P2-1 の候補順・P1-5 の PC 一致**: 候補生成に `HashMap` や浮動小数点の単純ソートを使うと順序が揺れる（決定的な tie-break が必須）。また `sfinder_find_pc` は最初に見つかった 1 解しか返さず、時間切れで破棄する判定をネイティブとブラウザで別実装にすると一致条件が崩れる。

### ブラウザ時間制限経路（Timed Path）を壊す箇所
- **P2-1 / P5-2 の多モード同時探索**: [ren-ai-worker.js](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/workers/ren-ai-worker.js#L12-L25) の Timed 経路は、先読み木 `bg_next` / `bg_stack` を 4 ms スライス（`TIMED_SPEC_CHUNK`）と 14 ms 背景思考（`BG_SLICE_MS`）で回す前提になっている。1 手ごとに通常上位 K 手＋土台探索最良手＋REN 探索最良手＋10 秒見通し（N 通り探索）＋PC 探索＋64 候補 NN 推論を全部走らせると、`thinkTimeMs` 超過や先読み木ヒット率低下を招く。
- **P1-1（3 万ノード化）と P1-5（`sfinder-pc.wasm`）の同期ブロッキング**: 補助ワーカー 2 基が `opp_forecast` で長引くと `SPEC_WATCHDOG_MS`（[L60](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/workers/ren-ai-worker.js#L60)）やオフライン無制限経路のビット一致前提（[L8-L11](file:///C:/Users/hirom/Documents/tetris%20ai/simulator/workers/ren-ai-worker.js#L8-L11)）を壊す。PC 探索をメインワーカーで同期実行すればスライス制御が破綻し、タイムアウト付き非同期にすればネイティブとの再現性が崩れる。

### JS と Rust の規則二重化を悪化させる箇所
- **P0-1 の未実装ルール先行追加と P0-3 の最後尾配置**: [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L1-L2) は思考時間 0・単一 `LINE_CLEAR_MS`・ARE なし・ロック遅延なしの簡易モデルである。P0-1 で段数別消去時間や出現待ち等を構造体だけ定義してもシミュレーションが追従せず、しかも P0-3 を最後尾に置くと JS と異なる規則で P4 学習データを量産するリスクがある。
- **P6-1 の両側手実装**: 待ちルールを Rust と `player-engine.js` に別実装すると、最もズレやすい時間境界ロジックが二重管理になる。

---

## 3. より良い順番と、今夜 1 エージェントで終えられる範囲

### 現行順の依存バグ
1. `P3-1`（`encode.rs`）〜`P3-4` が `P2-1`（`cands.rs`）より前にあるが、候補構造体と候補特徴量なしでエンコーダや 64 候補ベンチは組めない。
2. `P4-1〜4`（データ生成）が `P1-2`・`P1-5` より前、かつ `P5-1` がその後にあるため、0 埋め特徴で学習したネットへ推論時だけ非ゼロ値を流す（または全データ再生成する）手戻りが起きる。
3. `P0-3` が最後尾のため、規則ズレの検出が最も遅れる。

### 推奨する順番（V0 最小縦貫を優先）
1. **規則・再現性の土台**: `P0-1`（現行実装範囲＋`Arc<Rules>`）→ `P0-2` → `P0-3`（サブワーカー転送＋JS/Rust 照合テスト含む）→ `P0-4`（`MatchState` 全項目＋`hide_future` 修正＋`Bot` 復元方針）
2. **探索・候補の土台**: `P2-2`（Timed/Untimed 共通選択口）→ `P2-3` → `P1-1`（`ds-v3wasm`/ワーカー更新込み）→ `P1-3` 残り → `P1-4`（`seen` 由来）→ `P2-1`（まずは forecast/PC なしの V0 候補セット）
3. **ネットと学習パイプライン（V0）**: `P3-1`（スキーマ版管理）→ `P3-2` → `P3-3` → `P3-4` → `P4-4` → `P4-1`・`P4-2` → `P5-1` → `P5-3` → `P5-2`（重み埋込＋Timed 検証）
4. **拡張（V1）**: `P1-2`（10 秒見通し）→ `P1-5`（`pcfind`）→ `P4-3`（60〜90 秒ロールアウト方策改善）

### 今夜 1 エージェントで終えられる現実的な範囲
現行メモの「今夜は P0〜P3」は過大（最低数日分）。1 エージェントが一晩でテスト緑・回帰ゼロで完了できる現実ラインは以下の **5 点** である：
1. `P0-1`（現行規則の `Rules` 構造体＋JSON 読込、`OnceLock` なし）
2. `P0-2`（31 か所の置換＋固定 20 試合完全一致）
3. `P0-4`（`MatchState` 完全シリアライズ＋[game.rs L211](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L211) の `hide_future` 修正＋復元一致テスト）
4. `P2-2`・`P2-3`（`Switch` の候補生成／選択分離＋強制手フック＋固定 20 試合完全一致）
5. 余力があれば `P1-3` の残り関数切り出し（小規模・低リスク）

---

## 4. 削除・削るべき項目

- **P1-6（土台積み消去罰つまみ）**: 完了済み（`8f30321`）。作業表から削除し、完了記録へ移す。
- **P1-3 の完了済み前半記述**: 残作業（候補評価用ヘルパ化）だけを残し、完了済み記述を削る。
- **P0-1 の `OnceLock` 指定と未実装ルール項目**: `OnceLock` は有害なので削除。ARE・ロック遅延・段数/TSpin/PC 別消去時間・同時撃ち切替など [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs) に処理がない項目も P0-1 から削り、実コードが参照する定数だけに絞る。
- **P5-2 の「ワーカーから 10 秒見通しを渡す口」**: `P1-2` は Rust 実装なのでそのまま WASM（本体または補助ワーカー）で計算できる。JS 経由の独自受け渡し口は不要な二重経路のため削除。
- **P1-5 のブラウザ側 `sfinder-pc.wasm` 連携（V0 準備から削除／V1 送り）**: V0 ネットの効果確認前にネイティブ C++ とブラウザ WASM の二重 PC 経路を維持するのは割に合わない。
- **P6-1（待ちルール）と P6-2（探索内 8-bit 差分ネット）**: V0 準備リストに置くと `P2-1`/`P3-1` の設計が肥大化するため、[AZ-PREP-TASKS.md](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/AZ-PREP-TASKS.md) からは削除し設計書側へ退避すべき。
