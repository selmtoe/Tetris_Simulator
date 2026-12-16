# 結果 (ds-pcfind)

## やったこと
- sfinder-cpp (MIT, Copyright (c) 2019 knewjade) の field / bits / piece・factory / SRS 移動生成 / perfect finder を Rust クレート `pcfind` に移植した。`LICENSE-sfinder-cpp` と各移植ファイル先頭にライセンス表記を置いた。
- 公開 API:
  - `pub fn find_pc(rows_bottom_up: &[u16], pieces: &[u8], max_depth: usize, max_lines: usize, hold_empty: bool) -> Option<Vec<Op>>`
  - `pub struct Finder` (`Finder::new()` でテーブルを一度だけ構築し、`find_pc(&self, ...)` を再利用)
  - `Op { piece, rotation, x, y, cells: [(i32,i32);4] }`
- 6 行以内 (60 bit) は 1 個の `u64` 盤面 + 事前計算済みピースマスク/ハードドロップ衝突マスクで処理する高速経路。6 行超または `max_lines > 6` は 4×`u64` の汎用経路にフォールバックする。
- 探索ループ内のヒープ確保なし (`[Move; 256]` の固定配列)。最初の 1 解を返す仕様ではスコア/TSpin 計算が結果に影響しないため省略。失敗状態の転置メモ化 (遅延確保、解の発見順は不変) を追加した。早期解発見時の元実装の未使用バッファ内容も、必要な場合のみメモなし再探索で一致させている。
- C++ 版は `build.rs` で `cc` クレートにより `simulator/pc-solver/pc_solver_api.cpp` と sfinder-cpp の `src/core/*.cpp`, `src/finder/*.cpp` を MSVC / C++17 / O2 でビルドし、FFI で直接比較する。

## 差分テスト結果 (オリジナル C++ 比較)
3000 ランダム局面 (空盤面和 + 高さ 2/4/6 のランダム部分盤面、7-bag 5..11 ピース、hold empty/not、max_depth=必要ピース数、max_lines 4/6) で比較。
計算量の極端な局面を避けるため、探索 1000 状態を超えるサンプルは再サンプリングしている。

- `found_both = 749`, `not_found_both = 2251`, `found_only_rust = 0`, `found_only_cpp = 0`
- **不一致 (mismatch) = 0**
- 解が一致した数: `exact_solution_diff = 0` (見つかった全 749 件で C++ と完全に同じ解)
- 両者の解を盤面に再適用して空になることを確認: `replay_failures = 0`
- C++ の factory 毎回構築版と再利用版の差: 0
- 追加テスト: 汎用経路 (7/8 行・max_lines 7/8 など) 104 件、メモ化が有効な中規模探索 25 件、max_depth を必要数より増やした早期解 8 件もすべて不一致 0。

## ベンチマーク (同じ 3000 局面、release ビルド)
実行例 (`cargo run --release --bin bench`):

| 実装 | positions/sec | 合計時間 | 最悪 1 局面 |
|---|---:|---:|---:|
| C++ (factory 毎回構築) | 1002.2 pos/s | 2993.5 ms | 66.19 ms |
| C++ (factory 再利用) | 906.1 pos/s | 3311.1 ms | 88.70 ms |
| Rust (Finder 再利用) | 3444.3 pos/s | 871.0 ms | 22.17 ms |

- C++ 比: factory 毎回構築版の **3.44 倍**、factory 再利用版の **3.80 倍** (最悪時間でも約 3.0〜4.0 倍高速)。
- 参考: フィルタなしの重い局面ではメモ化によりさらに大きな差が出る (例: 11 ピース / 6 ラインの難問で C++ 18 秒台 → Rust 約 2 秒)。

## 実行方法
```
%USERPROFILE%\.cargo\bin\cargo.exe test --release --offline -- --nocapture
%USERPROFILE%\.cargo\bin\cargo.exe run --release --offline --bin bench
```
1 つ目で 3000 局面の差分テスト (C++ と FFI 比較)、2 つ目で 3000 局面の C++ (per-call / reused) と Rust のベンチマークを実行する。
