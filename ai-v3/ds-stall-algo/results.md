# ロングストール探索 (`stall-algo`)

## アルゴリズム
- 1 フレームを `FRAME_MS` とし、ロック判定をフレーム数で扱う。
  - `L = ceil(lock_ms / frame_ms)` (既定 30)、`M = floor((lock_ms - margin_ms) / frame_ms)` (既定 27)。
  - リセットは `M` ティック経過まで（ロック直前の 1 フレーム以上前に）行う。
  - 重力は `G = ceil(gravity_ms / frame_ms)` フレームごとに 1 段落ち（リセット時は次段落ちまで `G`）。
  - 入力間隔は `P = ceil(input_ms / frame_ms)` フレーム。
- 状態は「接地状態」`(x, y, rot, lowest_row, resets, last_rotation, lock_ticks, gravity_rem)` と
  「空中の重力区間入口」`(x, y, rot, lowest_row, resets, gravity_rem, input_cd)`。
  `lowest_row` は履歴上の最下段、`resets` は現在の最下段更新後の移動/回転回数。
- 接地状態では、リセット操作を `M` 付近まで待ってから行うのが最長なので、待ち時間をまとめて辺にする。
  更新は `(lowest_row 減少, resets 増加, y 減少)` の単調順序で進むため、最大値 DP（フレーム値の緩和）で解く。
- 空中は、次の重力落下フレーム `F` までに最大 `nmax` 回の入力列を「`F` に揃えて」行う閉包として扱い、
  落下後の次状態（接地/空中）をまとめて生成する。同じ落下時刻で `(resets が少ない, lowest_row が高い)` な
  状態をパレート支配で刈り込む。接地側も `(resets, 時刻, gravity_rem, lowest_row)` のパレートで刈り込む。
- `HOLD` は、現在ピースの最大生存フレーム `H` を求めて `H` フレーム目に押す。保持側は
  ロックタイマー/リセットカウンタ/最下段を新規にし、重力残量はエンジン同様に引き継ぐ。
  全体のロック時刻は `H + alt_lock - 1` フレーム。
- 最速ルートは入力間隔 `P` の BFS（`HARD` 終端）で別途求め、`StallRoute` の
  `min_lock_at_ms` / `min_steps` に入れる。配置集合は `v3core::movegen::gen_moves` のキー
  （セル集合 + spin、hold 有無）と一致するようフィルタする。
- `simulate` は探索と独立したフレーム逐次シミュレータ（SRS キック、T-spin、ロック規則、
  HOLD、SOFT1/HARD、重力カウントダウン）で、全テストでルートを再実行・検証する。
- 反時計回り等を含む配置は `v3core::board::Placement` の座標 (x 中心, y 中心, y 上向き, rot 0..3)。

## 典型的な最大ストール時間 (既定ルール)
- 空ボード: O ≈25.8 s, T/L/J/S/Z ≈32.8 s, I ≈55.8 s（重力 1000 ms の落下時間込み）。
  1 つの最下段あたりの接地ストールはリセット 15 回で最大 ~6.8 s（マージン込み）。
- ランダム 200 ケース（高さ 0..15、ゴミ穴あり）: ケースごとの最大ロック時刻は
  中央値 ≈69.4 s、最大 ≈181 s、最小 ≈10.8 s（最速配置の最大値）。

## 速度 (release, この環境)
- ランダム 200 ケース（配置全件 + hold、1 ケース 1 ピース）:
  平均 7–13 ms/case、中央値 5.5–10 ms、p95 20–36 ms、最悪 35–59 ms。
- 空ボード: O ≈0.4–0.6 ms、T/L/J/S/Z ≈2.4–8 ms、I ≈6–11 ms（全配置・hold なし）。
- 速度目標 5 ms/piece は高さのあるゴミボードの重いケースでは未達（空ボード・軽いボードは達成）。
  支配的なコストは空中閉包の生成と状態数。`stall-fixtures.json` は JS チェックページの
  重力タイマードリフト (±1 フレーム許容) を避けるため、ロック時刻 78 s 以下のルートを選んでいる
  (最初の 83 回落下まではフレーム単位で一致)。

## 制限・注意
- 15 回のリセットを使い切った後の空中での追加操作は、探索を有限にするため打ち切っている
  （仕様上は空中操作可能だが、ゴミ穴での I ピースの無限キック循環など longest が無限になる
  幾何があるため。`simulate` 自体は仕様通り空中操作を許す）。
- 重力はフレーム離散化 (`ceil(gravity_ms/frame_ms)` フレーム/段) で探索・simulator とも統一。
  JS エンジンの `gravityTimer += gravity` によるサブフレーム累積ドリフトは 83 回落下以降 1 フレーム
  ずれるため、fixtures は上記のとおり短いルートに限定している。
- 最速ルート BFS はパッシブ重力や 16 回目のリセット即ロックを陽にモデル化しない簡略 BFS
  （既定ルール・通常配置では `simulate` と一致を確認）。`gravity_ms=0` の最大探索は
  即時落下モデルを実装しテスト済み。
- `frame_ms` は f64、その他の時間/回数は u32。`simulate`/`stall_routes` は `rules` を値でも参照でも受ける。

## 実行
```
cargo test --release
cargo run --release --bin fixtures   # stall-fixtures.json (200 cases x 3 routes)
cargo run --release --bin bench      # 200 ランダムケースの速度・ストール時間
```
- `src/lib.rs`: `StallRules`, `Action`, `Step`, `StallRoute`, `stall_routes`, `simulate`
- `src/bin/fixtures.rs`, `src/bin/bench.rs`, `stall-fixtures.json`
