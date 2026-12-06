# 結果: 高速ムーブ生成器

## やったこと
- `ds-movegen-fast` に新クレート `fast_movegen` を作成（`v3core = { path = "../core" }`、`[workspace]` で単独ビルド）。
- `fast_gen_moves` / `fast_gen_piece` を元と同じシグネチャで実装。BFS の意味論（spawn (4,19)/(4,20)、phase 1/2、SRS キック、最終セル+spin で最小時間に重複排除）は変えていない。
- 主な高速化:
  - 回転・x ごとの接触マスクを前計算し、1行1回の AND で当たり判定
  - 列ビットボードで hard drop 位置を計算（spawn からの落下位置キャッシュ付き）
  - BFS 状態を u32 にパックし、visited を固定ビットセットに
  - 重複排除をオープンアドレス法に
  - スレッドローカルな作業領域で確保回数を削減
- `third_party/` は読んでいない。

## 差分検証（同一結果の証明）
- 20,000 ランダム盤面（高さ0–18、穴・せり出し・ガベージ行）× 7ピース × hold なし/あり = 280,000 比較。
- 最終セル・spin・hold・time_ms・inputs・soft_rows がすべて一致。総ムーブ数 10,433,994（old/new 同数）。
- `cargo test --release` で 20,000 盤面のテストが通る。`cargo run --release` の最初にも同じ検証を実行する。

## ベンチマーク
512 盤面、7ピース、hold あり/なし、best of 5。Windows / rustc 1.97.1 / release（lto=thin）。

| 対象 | old v3core | new | 速度比 |
|---|---:|---:|---:|
| gen_moves（hold あり/なし混在） | 1,764,192 moves/s | 4,310,070 moves/s | 2.44x |
| hold なし | 1,056,806 moves/s | 2,353,881 moves/s | 2.23x |

- CPU 時間比でも 2.3–2.5x。20,000 盤面差分の所要時間は old 21.6s → new 9.9s（約 2.2x）。
- この環境は他プロセスが動いていて絶対値・速度比とも変動する（上の表はある測定例）。

## 実行方法
```
cd ds-movegen-fast
cargo run --release              # 20,000 盤面の差分検証 + ベンチマーク
cargo run --release -- diff 20000
cargo run --release -- bench 1024
cargo test --release             # 20,000 盤面の差分テスト
```
