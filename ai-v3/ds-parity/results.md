# v3core × libtetris ムーブ生成 差分テスト

## 概要

- `ds-parity` クレート（`v3core = ../core`, `libtetris = ../../third_party/cold-clear-reference/libtetris`、`[workspace]` で単体ビルド）
- 20,000 ボード × 7 ピース = 140,000 比較（seed `6840143426475628662`）
- ボード生成: 高さ 0–18 のランダム地形、穴、浮きブロック（オーバーハング）、ガベージ列、TSD 型 T-spin スロットを混合
- 比較: `v3core::movegen::gen_piece` vs libtetris `find_moves(MovementMode::ZeroG, SpawnRule::Row19Or20)`
- placement = 占有 4 セルの集合（+ T-spin none/mini/full）
- 空ボード検証: 7 ピースすべてでセル集合・スピン集合が完全一致（I 17, O 9, T 34, L 34, J 34, S 17, Z 17、spawn は両者 `(4,19)`）。SRS の中心・キック規約の一致を確認済み。
- 判定用に同じボードで libtetris の `ZeroGComplete` も実行

## 結果（20,000 ボード）

- 配置セル集合が全ピース一致: **18,575 / 20,000 = 92.875%**
- (セル, スピン) まで一致: **18,575 / 20,000 = 92.875%**（スピン不一致 0 のため同じ）
- ピース単位: **137,588 / 140,000 = 98.277%** 一致
- 差分は 1,425 ボード / 2,412 ピース
- 差分の方向は完全に一方向:
  - **core のみ 3,921 placement**（core の全 4,475,439 の 0.088%）
  - **libtetris のみ 0**
- core のみのピース別内訳: I 520, O 109, T 199, L 1,080, J 1,125, S 483, Z 405
- ボード種別の差分率: T-spin スロット 11.0% (395/3,583)、sparse 8.8%、heightmap 7.4%、garbage 3.1%
- 別 seed `987654321` でも 18,614/20,000 = 93.07%、libtetris のみ 0、core のみ 3,953。Complete でも不足する 15 placement はすべて合法手順を再生できた。

### 差分のクラス

1. **libtetris ZeroG の fast-mode 探索落ち — 2,407 ピース / 3,914 placement**
   - 同じボードの `ZeroGComplete` は core とセル集合が完全一致。
   - 2,405 ピースは全列高さ < 16 のボード。libtetris が `zero_g_starts` + `fast_mode`（above-stack 状態を展開しない枝刈り）を使う枝。
   - 残り 2 ピースは高さ ≥ 16 だが、ZeroG だけが行う DAS の repeat 試行が探索順を変えて落としたものと考えられる（この 2 例も core = Complete）。
   - libtetris のソース自身が「fast mode は取りこぼすので ZeroGComplete を使え」と明記している既知の近似。
2. **libtetris の探索自体の限界（ZeroGComplete でも不足）— 5 ピース / 7 placement**
   - すべて高さ ≥ 16 のボード。core の配置に対し、libtetris 自身の `PieceMovement` / `SonicDrop` で再生できる合法手順が存在（20–33 手、7/7 でセル・スピン一致）。
   - 33 手の 2 個は libtetris の 32 手 move 上限を超過。
   - 残り 5 個は 20–31 手で上限内なのに Complete でも見つからない。時間順の探索（速い手順を優先）と `checked`（状態 dedupe）の組み合わせで、短い手数の経路が捨てられるためと考えられる。実際、別 seed では `ZeroGComplete` が `ZeroG` より少ない配置を返す例も観測（seed 2 board #7145: Complete 135 < ZeroG 137）。
3. **libtetris のみにある配置 — 0**

### スピン

- 本 20,000 ボードでは、ZeroG と共通の placement におけるスピン状態の不一致は **0**。
- core のスピン付き placement は 42,150、lib ZeroG は 42,142（差 8 は ZeroG が配置ごと取りこぼしたスピン付き placement）。
- 別 seed `987654321`（20,000 ボード）では T の 2 例でスピン集合差が出た:
  - 同じ 4 セルで core と Complete が `{none, mini}`、ZeroG が `{mini}` のみ。
  - ZeroG が non-spin 経路を取りこぼしただけで、**スピン判定規則の差ではない**（Complete は core と一致）。
- core の `spin_status` は simulator の `checkForTSpin()` と一致:
  - 3 隅未満 → none、前 2 隅が埋まる or 5th kick → full、それ以外 → mini
  - simulator の `frontCornerDefs` は y 下向き座標だが、y 上向きに直すと libtetris の mini/non-mini corner と同一
  - `lastSrsKickIndex === 4` と libtetris の `i == 4` も同一

## 例（ASCII は上が高い行）

### 1. ZeroG の fast-mode 落ち（seed 1, board #10, L）

```
......#...  y=10
.......#..  y= 9
..#...#.#.  y= 8
........#.  y= 7
.##...#.#.  y= 6
####.#####  y= 5
###...####  y= 4
##.#.#.###  y= 3
##########  y= 2
##########  y= 1
#######.#.  y= 0
```

core のみ: `(4,8)(4,9)(5,9)(6,9) none`。ZeroG 43 → Complete 44。
Complete が見つけた手順: `[Left, SonicDrop, Cw, Cw, Right]`。

### 2. Complete でも不足（seed 1, board #5473, J）

```
......#...  y=16
.#........  y=15
.#....#...  y=14
.#....#...  y=13
.#........  y=12
......#.##  y=11
.#.......#  y=10
......#..#  y= 9
.#......##  y= 8
.#....#.##  y= 7
.#....#.##  y= 6
.##...#.##  y= 5
.##.#.#.##  y= 4
.#..###.##  y= 3
###.###.##  y= 2
..#####.#.  y= 1
#######.##  y= 0
```

core のみ 2 個: `(4,8)(4,9)(5,8)(6,8) none`、`(6,8)(7,8)(7,9)(7,10) none`。
ZeroG = Complete = 63、core = 65。libtetris のプリミティブで再生した 33 手（32 手上限超過）:

```
R R R R CCW D L CW L L L CCW L CCW R R R CCW R CCW
L L L CCW L CCW R R R CCW R CCW L
```

→ 同じセル・スピンに到達（合法）。

### 3. 上限内なのに Complete が落とす（seed 1, board #11507, L）

```
....#.....  y=17
..........  y=16
...#..#...  y=15
..........  y=14
.........#  y=13
......#...  y=12
..#.......  y=11
..#..#....  y=10
#.##.....#  y= 9
#.#.......  y= 8
.....#....  y= 7
#.##......  y= 6
..#......#  y= 5
.....#....  y= 4
.#........  y= 3
...#.....#  y= 2
.#........  y= 1
#.##..#..#  y= 0
```

core のみ: `(2,7)(3,7)(4,7)(4,8) none`。20 手で到達できる:

```
R R R CW D CCW L L L L CW CW CW CW L CW CW CCW CCW R
```

libtetris 自身のプリミティブで再生 OK。32 手上限では説明できない例。

### 4. 参考: スピン集合差（seed 2, board #9938, T）

```
.#........  y=13
.#........  y=12
.#.....#..  y=11
.......#..  y=10
.......#..  y= 9
.#.....#..  y= 8
###..#.#..  y= 7
.##...##..  y= 6
###...##..  y= 5
##....##..  y= 4
####..##..  y= 3
#####.##..  y= 2
########.#  y= 1
####.#####  y= 0
```

セル `(0,8)(0,9)(0,10)(1,9)`: core = `{none, mini}`、Complete = `{none, mini}`、ZeroG = `{mini}`。
ZeroG が non-spin 経路を取りこぼしただけ。

## 判定

- **我々の core が正しい**（少なくとも今回差が出た点については）。
  - 空ボードで SRS 規約が一致。
  - 差分はすべて core ⊃ libtetris の方向で、libtetris のみにある配置は 0。
  - 3,921 個の core のみ配置のうち 3,914 個は libtetris の ZeroGComplete も同じ配置を見つける。残り 7 個も libtetris 自身の操作プリミティブで合法手順を再生できた。
  - スピン規則は simulator / libtetris と一致し、規則由来のスピン不一致は 0。
- libtetris 側は「ルールが間違い」ではなく、**ZeroG が設計上不完全**（fast-mode）で、**ZeroGComplete も 32 手上限と時間順 state dedupe のため完全ではない**、というのが結論。
- ただし本テストは core が libtetris のどのモードよりも広い、という片方向の結果であり、core の完全性を証明したものではない。libtetris が見つけて core が見つけない配置は 0 だった。
- 注意: 高さ ≤ 18 のボードに限定。simulator の y < 0（盤上外）を自由とする扱いと core の壁扱いの差などは未検証。

## 再現

```
cargo build --release --offline
./target/release/ds-parity --boards 20000
./target/release/ds-parity --boards 20000 --seed 987654321
```

ログ: `run20k_final2.log`, `run20k_seed2_final.log`
