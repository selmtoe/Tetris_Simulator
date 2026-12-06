# Cold Clear — Algorithm Specification

## 日本語要約

本仕様は `third_party/cold-clear-reference` の Cold Clear 実装（`bot/src/dag.rs`,
`bot/src/modes/normal.rs`, `bot/src/evaluation/standard.rs`, `libtetris/src/moves.rs`,
`libtetris/src/board.rs`, `libtetris/src/piece.rs`, `libtetris/src/lock_data.rs`）を、
コードを見ずに再実装できる粒度で記述したものである。このスナップショットには
`bot/src/lib.rs` が含まれていないため、探索の駆動部と `Options` の既定値は
`simulator/cold-clear-wasm/src/lib.rs` と upstream の同等実装で補った。

- **探索の骨格**: 盤面を世代（置いたピース数）ごとの DAG に格納する、MCTS 風の逐次展開。
  ルートから子を確率的に選んで葉まで降り、その葉の全合法手を評価して DAG に追加し、
  値をバックアップする。プレイアウトは行わない。
- **選択**: 子の重みは `((子の値 - 最小値 + 10)^2 / (順位^2 + 1))`。順位はその時点の
  降順ソートでの添字。未知の次ピースの世代では、可能なピースを一様に選んでから子を選ぶ。
- **バックアップ**: 既知世代は「子の値 + 辺の報酬」の成分ごとの最大。未知ピース世代は
  ピースごとの最大を、可能ピース数で平均する（死亡ピースは最悪値 - 1000 で置換）。
  `Value{value, spike}` の 2 成分は独立に最大化される。
- **評価**: Standard 評価器。静的な盤面評価（高さ、bumpiness、cavity/overhang、covered、
  row transition、well、T-slot 先読み、b2b 状態など）と、手ごとの累積報酬（消去、T-spin、
  combo、B2B、パーフェクトクリア、移動時間、危険度）を分離する。
- **最終手**: ルートの候補を評価順に見て、受けるゴミに対して中央 3 列が 20 段以下になる
  最初の手を選ぶ。全滅なら spike 最大の手にフォールバックする。
- **手生成**: SRS 回転＋キック。ZeroG 用の空中開始位置テーブルから、入力時間をコストに
  した Dijkstra 風探索。DAS、ソフトドロップ、ホールドの時間を考慮し、最初に到達した
  正規化位置を最短入力として採用する。
- **不確実性**: `bot/src/lib.rs` の欠落、`HardDropOnly` の一部挙動、
  `advance_move` のフォールバック時のキュー整合性、T-slot 形状検出の解釈など。
  詳細は `results.md` に記す。

---

## 0. Scope and conventions

### 0.1 Source snapshot

The specification describes the following files in
`C:\Users\hirom\Documents\tetris ai\third_party\cold-clear-reference`:

| file | role |
|---|---|
| `bot/src/dag.rs` | DAG, generations, tree policy, backup, deduplication |
| `bot/src/modes/normal.rs` | think/expansion/suggest driver for the normal mode |
| `bot/src/evaluation/mod.rs` | `Evaluator` / `Evaluation` traits |
| `bot/src/evaluation/standard.rs` | Standard evaluator (the main one) |
| `bot/src/evaluation/changed.rs` | near-duplicate of Standard (see §8.8) |
| `libtetris/src/board.rs` | board, queue, bag, locking, line clears |
| `libtetris/src/piece.rs` | piece cells, SRS rotation, spawn rules |
| `libtetris/src/lock_data.rs` | placement kinds, garbage, combo table |
| `libtetris/src/moves.rs` | move generation |
| `libtetris/src/lib.rs` | module exports, controller type |

Two files are absent from this snapshot: `bot/src/lib.rs` (which in upstream contains
`Options`, `BotMsg`, `Info`, `BotPollState`, and the re-exports of the driving types)
and `bot/src/modes/pcloop.rs`. The concrete driver lives in the missing
mode/interface modules (`modes/mod.rs`, `desktop.rs`, `web.rs`). Where the absent
`Options` matters, this document uses the defaults in
`simulator/cold-clear-wasm/src/lib.rs`, which match upstream: `ZeroG`, `Row19Or20`,
hold on, speculation on, `min_nodes = 0`, `max_nodes = 4_000_000_000`,
`threads = 1`. The core algorithms below are all present in the snapshot.

### 0.2 Notation

* Board rows are indexed `y = 0 .. 39` from the **bottom**; columns `x = 0 .. 9` from
  the left. The visible playfield is `y < 20`; rows `20 .. 39` are the buffer.
* `H[x]` is the **column height**: one more than the highest filled cell in column
  `x`, or 0 if the column is empty. It is **not** the number of filled cells; holes
  below the top are allowed.
* `O(x, y)` means "cell occupied". It is true if `x < 0` or `y < 0` or `x >= 10` or
  `y >= 40`, or if the bit is set inside the field. Thus walls, floor, out-of-bounds
  left/right, and above-the-board all count as occupied. `E(x, y)` is `!O(x, y)`.
* A **piece** is one of `I O T L J S Z`; its **orientation** is `N E S W`
  (`North, East, South, West`). A placement is `(piece, orientation, x, y, tspin)`,
  where `(x, y)` is the SRS rotation point (not the top-left cell).
* `all7` is the set `{I,O,T,L,J,S,Z}`.
* Arithmetic on evaluation values is `i32` with truncation toward zero for division.

---

## 1. Board, pieces, bags, locks

### 1.1 Field representation

The field is 40 rows × 10 columns. Each row is a 10-bit mask (bit `x` = column `x`);
a row is full when all 10 bits are set. The board also stores:

* `combo` (unsigned count of consecutive line-clearing placements),
* `b2b_bonus` (back-to-back flag),
* `hold_piece` (`None` or a piece type),
* `next_pieces` (a FIFO deque of **known** upcoming pieces),
* `bag` (the set of piece types not yet revealed in the current 7-bag).

`set_field(field)` replaces all 40 rows and recomputes `H` (highest filled cell + 1);
it does not touch combo, b2b, hold, queue, or bag.

Locking a piece writes its four cells and raises `H` for each column as needed. Lines
are removed after locking; the rows above a removed line shift down, and each `H[x]`
is reduced by the number of cleared lines and then trimmed while the top cell of that
column is empty. `lock.locked_out` is true iff all four cells are at `y >= 20` (the
piece is entirely in the buffer); a piece with at least one cell in rows 0..19 is not
locked out.

### 1.2 Piece cells

The four cell offsets relative to the rotation point in orientation **North** are:

| piece | North cells `(dx, dy)` |
|---|---|
| I | `(-1,0) (0,0) (1,0) (2,0)` |
| O | `(0,0) (1,0) (0,1) (1,1)` |
| T | `(-1,0) (0,0) (1,0) (0,1)` |
| L | `(-1,0) (0,0) (1,0) (1,1)` |
| J | `(-1,0) (0,0) (1,0) (-1,1)` |
| S | `(-1,0) (0,0) (0,1) (1,1)` |
| Z | `(-1,1) (0,1) (0,0) (1,0)` |

For the other orientations apply, to every North offset `(dx, dy)`:

* East: `(dy, -dx)`
* South: `(-dx, -dy)`
* West: `(-dy, dx)`

The set of four cells is what matters; their listing order is irrelevant.

### 1.3 Rotation and SRS kicks

Each `(piece, orientation)` has a list of five **rotation points** (offsets relative to
the piece's rotation point). They encode the SRS kick tests. For a rotation from
orientation `a` to `b`, the candidate translation for test `i` is

```
delta_i = RP(piece, a)[i] - RP(piece, b)[i]
candidate position = (x + delta_i.x, y + delta_i.y)
```

Tests are tried `i = 0, 1, 2, 3, 4` in that order; the first candidate with no occupied
cell wins. If all five are blocked, the rotation fails and the piece stays put. The
rotation-point lists are:

**I**
```
N: (0,0)  (-1,0)  (2,0)  (-1,0)  (2,0)
E: (-1,0) (0,0)   (0,0)  (0,1)   (0,-2)
S: (-1,1) (1,1)   (-2,1) (1,0)   (-2,0)
W: (0,1)  (0,1)   (0,1)  (0,-1)  (0,2)
```

**O**
```
N: (0,0) ×5
E: (0,-1) ×5
S: (-1,-1) ×5
W: (-1,0) ×5
```

**T, L, J, S, Z** (all share the same table)
```
N: (0,0) ×5
E: (0,0)  (1,0)  (1,-1)  (0,2)  (1,2)
S: (0,0) ×5
W: (0,0)  (-1,0) (-1,-1) (0,2)  (-1,2)
```

For O the cells do not change shape under rotation; the translated rotation points
keep the four cells in the same absolute positions.

### 1.4 T-spin detection on rotation

When a rotation of a **T** piece succeeds, count occupied diagonal corners around the
target rotation point. The four diagonals are split into two **mini** corners and two
**non-mini** corners according to the target orientation:

| target orientation | mini corners | non-mini corners |
|---|---|---|
| North | `(-1,1) (1,1)` | `(1,-1) (-1,-1)` |
| East | `(1,1) (1,-1)` | `(-1,-1) (-1,1)` |
| South | `(1,-1) (-1,-1)` | `(-1,1) (1,1)` |
| West | `(-1,-1) (-1,1)` | `(1,1) (1,-1)` |

Let `mc` be the number of occupied mini corners and `nc` the number of occupied
non-mini corners (out-of-bounds counts as occupied). If `mc + nc < 3`, the spin status
is `None`. Otherwise:

* `Full` if the successful test index was `4` (the last SRS test), **or** `mc == 2`;
* `Mini` otherwise.

The status is attached to the piece and is cleared by a successful lateral shift, by a
successful sonic drop that actually moves the piece, and by the gravity drop in
TwentyG mode. It is therefore preserved only when the piece is rotated into its final
resting position (or when the search is still moving it in the air without shifting).

### 1.5 Spawn rules

* `Row19Or20`: spawn as North at `(x=4, y=19)`. If not obstructed, return it. Otherwise
  try `y=20`; if not obstructed, return it; otherwise return `None`.
* `Row21AndFall`: spawn as North at `(x=4, y=21)`. If not obstructed, try to shift down
  by one (to `y=20`) and return the piece whether or not the shift succeeded (the shift
  is reverted on obstruction, so in rare cases the returned piece stays at `y=21`).
  If `y=21` is obstructed, return `None`.

`obstructed(piece)` is true if any of its four cells is occupied.

### 1.6 Queue and 7-bag

`next_pieces` is the FIFO of **known** future pieces. `queue[0]` is the piece that
spawns next. The `bag` set holds the piece types of the current 7-bag that have **not
yet been revealed**.

`add_next_piece(p)`:

```
bag.remove(p)
if bag is empty: bag = all7
queue.push_back(p)
```

Thus a bag is refilled immediately when its seventh piece is revealed; the queue may
contain pieces from the just-completed bag and from the next bag.

`get_next_piece()` returns `queue[0]` if present, otherwise
`Err(bag)` (the set of still-possible pieces).

`next_bag()` reconstructs the set of piece types that may still spawn **from the bag
containing `queue[0]`**, including the queued pieces of that bag but excluding pieces
already played. Algorithm:

```
B = bag
for p in reverse(queue):          // newest queued piece first
    if B == all7:
        B = empty
    B.insert(p)
return B
```

Why: walking the queue backwards, a point at which the accumulated set is already all
seven marks a bag boundary; the next older queued piece belongs to the previous bag, so
the accumulator is reset. The final set is the unplayed portion of the bag that owns
the front of the queue. Examples:

* empty queue, `bag = {I,O,T,L,J,S}` → `{I,O,T,L,J,S}` (six possible pieces);
* queue `[A,B]`, `bag = all7 \ {A,B}` → `all7` (all seven accounted for);
* queue `[G,H]` where `G` is the last piece of one bag and `H` starts the next,
  `bag = all7 \ {H}` → after `H`, `B = all7`; before `G`, reset to empty and insert
  `G`, giving `{G}` (only `G` remains in the front piece's bag).

`next_bag().len()` is therefore the number of piece types still unplayed in the bag of
the next piece (7 minus the number of pieces already played from that bag), and
`next_bag().contains(T)` says whether a T can still appear in that bag.

`next_queue()` iterates front-to-back; `advance_queue()` pops the front and returns it.

### 1.7 Lock results

`lock_piece(placement)` writes the four cells, removes full lines, and produces:

* `placement_kind`: one of `None, Clear1..Clear4, MiniTspin, MiniTspin1,
  MiniTspin2, Tspin, Tspin1, Tspin2, Tspin3`, determined by
  `(number of cleared lines, tspin status)`;
* `cleared_lines`: the indices that were cleared (bottom-up);
* `locked_out`: all four cells at `y >= 20`;
* `perfect_clear`: all `H[x] == 0` after clearing;
* `b2b`: whether this placement **continued** an existing back-to-back (not the new
  state);
* `combo`: `Some(k)` where `k` is the number of consecutive clears **before** this
  placement, for a clearing placement; `None` for a non-clearing placement;
* `garbage_sent`: base garbage + b2b + combo, or 10 for a perfect clear.

Placement-kind table:

| kind | base garbage | `is_hard` (can continue B2B) | `is_clear` |
|---|---:|---|---|
| `None` | 0 | no | no |
| `Clear1` | 0 | no | yes |
| `Clear2` | 1 | no | yes |
| `Clear3` | 2 | no | yes |
| `Clear4` | 4 | yes | yes |
| `MiniTspin` | 0 | yes | no |
| `MiniTspin1` | 0 | yes | yes |
| `MiniTspin2` | 1 | yes | yes |
| `Tspin` | 0 | yes | no |
| `Tspin1` | 2 | yes | yes |
| `Tspin2` | 4 | yes | yes |
| `Tspin3` | 6 | yes | yes |

Garbage calculation:

```
g = base_garbage(kind)
if kind.is_clear:
    if kind.is_hard:
        if old_b2b: g += 1; did_b2b = true
        new_b2b = true
    else:
        new_b2b = false
    g += COMBO_GARBAGE[min(old_combo, 11)]
    new_combo = old_combo + 1
else:
    new_combo = 0
    // new_b2b unchanged
if perfect_clear: g = 10
```

`COMBO_GARBAGE = [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 5]`. The reported `combo` is
`old_combo` (the index used). A non-clearing placement preserves `b2b_bonus`; a
non-hard clear breaks it; a hard clear sets it.

### 1.8 Queue consistency helper

Throughout the DAG, a placement is applied with an `advance` routine that assumes the
placement is either the current `queue[0]` or a piece currently in the hold slot:

1. Lock the placement on the board (removing lines and updating combo/b2b).
2. Pop `queue[0]` as `n`.
3. If `n` is not the placed piece type, the move must have used hold:
   put `n` into the hold slot; the returned previous hold must be the placed piece
   type. If the hold slot was empty, pop another queue piece and require it to equal
   the placed piece type.

The routine returns the lock result. It asserts the queue/hold contract; a placement
that is neither the next piece nor the hold piece is a contract violation.

---

## 2. DAG structure

### 2.1 Generations

The search tree is stored as a list of **generations**. Generation `g` contains all
nodes whose board is `g` placements deeper than the root board. `generations[0]` is the
root (the current board, 0 pieces placed since the search started).

* A generation has a **generation piece** `P_g`: the piece type that must be known in
  order to generate all children of every node in that generation. It is fixed for the
  generation, independent of the path taken to a node.
* A generation is **known** when `P_g` is known, and **speculated** when `P_g` must be
  guessed from the bag. There are never known generations after the first speculated
  generation (once one piece is unknown, all later ones are too).
* When the game reveals a new piece that determines `P_g`, that generation is converted
  from speculated to known. Its node indices and slab keys do not change, so links from
  the previous and next generations remain valid.

The generation piece is determined by the board's queue and hold state:

| hold state | reserve piece | `P_g` |
|---|---|---|
| hold disabled | `queue[0]` | `queue[0]` |
| hold empty | `queue[0]` | `queue[1]` (the piece after the reserve) |
| hold full | hold piece | `queue[0]` |

Reason: a node's children are obtained either by placing the reserve directly or, when
hold is enabled and empty, by holding the reserve and placing the generation piece; when
hold is full, holding the next piece swaps the reserve out and reveals `queue[0]`.
`P_g` is the piece that becomes relevant after the reserve is consumed.

`DagState` stores the generations in a `VecDeque`, a `root` slab key (always 0 after
initialization), a `gens_passed` counter used to give node ids an absolute generation
number, and the `use_hold` flag.

### 2.2 Node, child, and children lists

```
Generation:
    nodes[]            // one per distinct board
    children[]         // aligned with nodes; one child list per node, or empty
    dedup map          // simplified board -> node index, within this generation

Node:
    parents[]          // slab keys (in generation g-1) of every edge into this node
    evaluation         // E = Value
    marked             // leaf currently being evaluated
    death              // true once all continuations are known to die

Child (an edge):
    placement          // FallingPiece (kind, orientation, x, y, tspin)
    reward             // R = Reward of this placement
    original_rank      // rank at list construction (currently not used by the UI)
    node               // slab key in generation g+1
```

The children list of a node has one of two forms:

* `Known(P, list)`: the generation piece is `P`; `list` is a plain vector of edges.
* `Speculated(map)`: `map[p]` is either `None` or a vector of edges for the hypothesis
  "`P_g = p`". The map covers the pieces in `bag` at the time of speculation.

`children[node_index]` is `None` if the node has not been expanded yet; `Some(slice)`
is a list of edges (a `Known` list, or the chosen piece's list after conversion).

### 2.3 Simplified board key and transposition merging

Nodes are merged **within a generation only** (never across generations). The key is:

```
key = (
    grid,                 // rows y = 0 .. max(H)-1, each a 10-bit mask
    combo,
    b2b_bonus,
    next_bag(),           // reconstructed bag of the next piece
    reserve,              // hold piece if hold occupied, else queue[0]
    reserve_is_hold,      // whether reserve came from the hold slot
)
```

The grid omits trailing completely empty rows: only rows strictly below
`max(H)` are stored, so boards differing only in empty sky are equal. The key does not
include the generation piece, because it is fixed per generation; it does not include
the queue order beyond the reserve, because all nodes in a generation share the same
known suffix (and later pieces are represented by the bag / speculation). The dummy
value `Piece::I` is used for `reserve` when hold is disabled.

`reserve` and `reserve_is_hold` distinguish the two ways to reach the same field with
the same reserve piece type: one path leaves hold empty (the reserve is `queue[0]`),
the other fills the hold slot (the reserve is the hold piece). They have different
costs and different available moves, so they must remain distinct.

When a new child is built:

1. Compute the key.
2. If the key exists in the child generation's dedup map, reuse that node index. The
   existing node's evaluation is kept; the new edge still stores its own placement and
   reward, and the parent is appended to the node's parent list.
3. Otherwise append a new node (with the edge's static evaluation), append a `None`
   child slot for it, and insert the key with an owned copy of the grid.

Edges from different parents to the same node are therefore distinct edges with
possibly different rewards; only the node's continuation is shared.

### 2.4 Initial generations

Given the current queue:

```
q = queue
if use_hold and hold is empty:
    skip q[0]                     // that is the reserve
generation 0: children = Known(q.next()) if available, else Speculated
for each remaining p in q:
    append a Known(p) generation
```

The root generation starts with one node (the current board) and a single `None` child
slot. Its dedup map is unused (the root node is never inserted). If there are not
enough pieces to determine `P_0`, the root's children variant is `Speculated` (its one
node slot is `None` until expansion); otherwise it is `Known`. Initialization requires
at least one queue piece when hold is empty (the reserve is skipped); when hold is
occupied or hold is disabled, an empty queue is allowed and produces a speculated root.
The interface normally supplies enough pieces.

### 2.5 Node ids, marks, death

A `NodeId` is `(absolute generation, slab key)`, where
`absolute generation = gens_passed + index in the VecDeque`. Updating a node whose
absolute generation is already `< gens_passed` is ignored (stale result).

`marked` prevents two concurrent thinkers from returning the same leaf. `find` marks a
leaf before returning it; `unmark` clears the mark if the thinker decides not to expand
it (for example, speculation disabled); `update_*` clears the mark when the result is
installed.

`death` means every continuation of the node is known to lose. It is set when a
recomputation finds no non-death child. It is never cleared afterwards: a node's
children are installed at most once, so a dead node cannot later acquire a live
continuation in normal operation.

### 2.6 Appending speculated generations on demand

Whenever the descent needs the generation after the last existing one, a new
`Speculated` generation with zero nodes is appended. It is empty until the last
generation's leaves are expanded; `build_children` then creates nodes in it.

---

## 3. Search driver

### 3.1 The think cycle

The DAG does not run a loop by itself; the driver repeatedly performs one leaf
expansion:

```
think():
    if (not min_thinking_reached() or nodes() < max_nodes) and not is_dead():
        if find_and_mark_leaf(forced_lines) returns a leaf:
            return Thinker(node, board, options)       // Ok
        else:
            return Err(true)                           // could search but no leaf now
    else:
        return Err(false)                              // stop searching
```

The `Thinker` snapshots the leaf node id, the board at that leaf (including any
speculative pieces appended during descent), and the options. It then produces the
children (possibly in a worker thread) and the result is installed by
`finish_thinking`:

```
finish_thinking(result):
    outstanding_thinks -= 1
    Known(node, children)      -> update_known
    Speculated(node, map)      -> update_speculated
    Unmark(node)               -> unmark
```

`outstanding_thinks` counts leaves handed out but not yet installed; multiple leaves may
be outstanding. Only the main thread mutates the DAG. The synchronous wasm wrapper
instead runs one `think` + `execute` + `finish` per iteration.

`min_thinking_reached()` is:

```
nodes() > min_nodes
and forced_analysis_lines is empty
and get_next_candidates() is not empty
```

So the bot waits until it has at least `min_nodes + 1` nodes, has finished forced lines,
and has a usable root move list.

`is_dead()`:

* root children `Known` and the root's child slice exists and is empty → true;
* root children `Known` but the slot is `None`, or root is `Speculated` → false.

For a `Speculated` root the code tests whether the per-piece `EnumMap` slice is empty.
With a seven-variant piece enum that is never true, so in practice only a `Known` root
can report death.

### 3.2 Adding a piece and resolving speculation

`add_next_piece(p)`:

1. `board.add_next_piece(p)` (append to the queue, update the bag).
2. Walk the generations from front to back. At the first generation whose children are
   `Speculated`, convert it:
   * for every node slot, keep only the edge list for hypothesis `p`, dropping the
     other hypotheses;
   * set the children variant to `Known(p)`;
   * run backup starting at that generation, updating every node in it and then their
     ancestors;
   * stop.
3. If no speculated generation exists, append a new `Known(p)` generation.

The contract is that `p` must be a possible piece of the current bag; if it is not, the
selected hypothesis is `None` for every node. Those nodes become ordinary unexpanded
leaves (their slots stay `None`, they are not marked dead); expanding them afterwards
violates the bag contract and is outside the specified behaviour.

Note that the queue is updated before the conversion: this is what makes `P_g` known
for the converted generation. The queue/hold state after the reveal is consistent with
the speculative traversal that appended the hypothesized piece.

### 3.3 Reset

`reset(field, b2b, combo)` replaces the field and the combo/b2b state, then throws away
the whole DAG and rebuilds the initial generations from the existing queue/hold/bag.

Before discarding, it tries to detect that the change was a pure garbage insertion:

```
if new_b2b == old_b2b and new_combo == old_combo:
    dif = min over columns (new_H[x] - old_H[x])
    is_garbage = true
    for y in 0 .. (40 - dif):
        if new_row(y + dif) != old_row(y):
            is_garbage = false; break
    if is_garbage: garbage_lines = Some(dif) else None
else:
    garbage_lines = None
```

The comparison means: the new board is the old board translated upward by `dif` rows
(the old row `y` appears at new row `y+dif`), which is what happens when `dif` garbage
rows are inserted at the bottom. `get_row(y)` returns a solid row for `y < 0` and an
empty row for `y >= 40`. The formula is designed for `dif >= 0`; a negative `dif` or
one larger than 40 makes the ranges degenerate (the out-of-bounds row values usually
make the comparison fail). If the boards are identical, `dif = 0` passes and
`Some(0)` is returned, so the caller shifts by zero and still appends the previous
plan as a forced line.

After the reset, `gens_passed` is increased by `generations.len() + 1`, the generation
list is cleared, `root = 0`, and the initial generations are built again. The returned
`garbage_lines` lets the caller shift forced analysis lines and the previous plan by
that amount. If no garbage was detected, forced analysis lines are cleared.

### 3.4 Advancing a played move

`advance_move(mv)` tries to reuse the existing tree:

1. Look in the root generation's `Known` child list for an edge whose placement is
   **exactly** `mv` (same piece, orientation, x, y, tspin).
2. If found: set `root` to that child node; apply `advance(board, mv)` (lock and queue
   update); pop the front generation; `gens_passed += 1`.
3. If not found: lock `mv` on the board without the queue-consistency helper; discard
   all generations; `gens_passed += generations.len() + 1`; rebuild from the queue.

The fallback is a "tree miss" path: the move was not in the tree, so the search state is
thrown away. In this snapshot it does not advance the queue itself; the caller is
expected to keep the external board synchronized (see `results.md`).

### 3.5 Forced analysis lines

`forced_analysis_lines` is a list of paths (sequences of placements). They are searched
before the ordinary tree policy, in reverse list order (last added first). A path is
followed by matching each next placement with `same_location` among the current node's
children:

* if the path is fully consumed and the reached node is an unexpanded leaf, that leaf is
  marked and returned;
* if the path diverges or is exhausted at a node that already has children, the path is
  removed from the list and the next forced path is tried;
* if the path's next placement does not match the randomly selected piece group of a
  speculated generation, the attempt fails for this descent and the path is removed.

On reset with detected garbage, every existing forced line has its pieces' `y`
increased by the garbage line count, and the previous principal variation (also shifted)
is appended as a new forced line. If no garbage was detected, the list is cleared.

---

## 4. Leaf selection (tree policy)

### 4.1 Descent

`find_and_mark_leaf(forced_lines)` first tries the forced lines (§3.5). If none yields a
leaf, it calls the normal descent with a chooser.

The descent starts at the root generation with the root board. At each step it has a
current generation index `g`, a current slab key `n`, and a traversal board:

1. Ensure generation `g+1` exists (append a speculated one if `g` is the last).
2. Look at generation `g`'s children for node `n`:
   * `Known`: the child slice, or `None` if the node is unexpanded.
   * `Speculated`: if the node's map exists, first choose a piece group (see §4.2),
     append that piece to the traversal board's queue, and use the group's child slice.
     If the map is `None`, the node is a leaf.
3. If the child slice is `None`:
   * if `n` is already marked, return `None` (someone else is evaluating it);
   * otherwise mark `n` and return `(NodeId(g, n), board)`.
4. If the child slice is `Some`:
   * call the chooser with the **next** generation's node array and the slice;
   * the chooser returns one edge, or `None`;
   * if `None`, return `None` (the descent fails, no backtracking);
   * otherwise apply the edge's placement to the traversal board with `advance`, set
     `g += 1`, `n = edge.node`, and continue.

The chooser receives the next generation's nodes because an edge's value is
`next_node.evaluation + edge.reward`.

### 4.2 Choosing a piece group in a speculated generation

The node's map is `EnumMap<Piece, Option<child list>>`. Build the list of pieces `p`
whose slot is `Some` (under normal operation this is exactly the pieces in `bag`).
Choose one **uniformly at random** among them. Append that piece to the traversal
board's queue with `add_next_piece`, so the subsequent `advance` can resolve the
hold/queue semantics. The child list for that piece is then used for the normal child
selection.

This models the next unknown bag piece as uniform over the remaining bag. No weighting
is applied here; the equal probabilities are exactly the 7-bag conditional
probabilities.

If the map exists but has no `Some` group, the code's `choose(...).unwrap()` would
panic; this should not occur because speculation installs a group for every possible
bag piece.

### 4.3 Child weighting (the exploration formula)

Given the child slice (already sorted best-to-worst by the most recent backup), let
`e_i` be the value of edge `i`:

```
e_i = node(next_i).evaluation + edge_i.reward     // Value + Reward
```

Death children (`node.death == true`) have no value. Compute the minimum over non-death
children by taking the **last** non-death entry of the sorted slice. Because the slice
is sorted descending by the full `Value` order (lexicographic on `value`, then `spike`),
the last non-death entry has the minimum `value` (and, among equal `value`, the minimum
`spike`). Call its value `minV`.

For each child `i`:

```
if death:
    w_i = 0
else:
    d_i = (e_i.value - minV.value) + 10
    w_i = floor(d_i^2 / (i^2 + 1))          // i is the current rank, 0 = best
```

Then sample an index with probability `w_i / sum(w)`. `i` is the current position in
the sorted slice, not a stored visit count. If all weights are zero (or the sampler
cannot be constructed), the descent returns `None`.

Properties of this formula:

* the `+10` floor keeps the numerator positive, but integer truncation can still make a
  weight zero for a sufficiently low-ranked, low-value child (for example `d_i = 10`
  and `rank >= 10`, where `100 / 101 = 0`);
* the square makes value differences dominant;
* the `i^2 + 1` denominator penalizes lower-ranked moves independently of their value;
* there are no visit counts and no UCB term; exploration is purely this rank/value
  weighted random descent.

The random source is `thread_rng` in a normal build. A deterministic build (or wasm)
uses a seeded counter and a `StepRNG` to feed the same weighted sampler; the
distribution is identical but the draw sequence is reproducible.

### 4.4 Marks and failure

The descent stops at the first unexpanded node and marks it. It does not backtrack. If a
marked leaf is encountered, the whole descent returns `None`; the driver's `think` then
returns `Err(true)` and can try again later. If a chooser returns `None` (forced path
mismatch) the descent also returns `None`.

This is why the search is a DAG expansion scheduler rather than a recursive tree walk:
each call claims one leaf; other calls claim other leaves concurrently.

---

## 5. Expanding a leaf

### 5.1 The three cases

`Thinker.think(evaluator)` inspects the leaf board's queue:

**Case A: no known next piece** (`get_next_piece()` is `Err(possibilities)`).
This means the queue is empty and `possibilities` is the raw `bag` set.
* if speculation is off: return `Unmark`.
* else: for every piece `p` in `possibilities`, clone the board, append `p` (which makes
  it the only queue piece), build the children, and store them under `p` in the map.
  Return `Speculated(node, map)`.

**Case B: next is known, hold is empty, and the piece after next is unknown.**
This happens when `use_hold` is on, `hold_piece == None`, and
`get_next_next_piece()` is `None`.
* if speculation is off: return `Unmark`.
* else: possibilities = the raw `bag` after popping the known next piece (clone the
  board, `advance_queue`, then take `get_next_piece().unwrap_err()`). For every `p`,
  clone the board, append `p` to the queue, build the children, store under `p`.
  Return `Speculated(node, map)`.
  The appended `p` is the piece that a hold of the known next piece would reveal.

**Case C: next and hold information are sufficient.**
Build the children directly from the leaf board and return `Known(node, children)`.

The contract is that case A implies the hold slot is known (otherwise the driver cannot
determine a piece at all); the interface must not call `think` with an empty queue and
an empty hold when hold is enabled.

### 5.2 Building the direct and hold branches

`make_children(board)`:

1. Pop `next` from the queue (`advance_queue().unwrap()`).
2. Spawn `next` with the configured spawn rule. If the spawn is blocked, return an
   **empty** child list (no direct and no hold children).
3. Add every legal placement of the spawned piece with `hold = false`.
4. If hold is enabled:
   * perform the hold swap: `old = board.hold(next)`; if `old` is `None`, pop the next
     queue piece as the piece to spawn. Call it `held`.
   * if `held` has the same piece type as `next`, skip the hold branch (it would be a
     duplicate placement with an extra hold cost).
   * spawn `held`; if the spawn is blocked, return the children collected so far.
   * add every legal placement of `held` with `hold = true`.

The hold swap mutates the board: the hold slot becomes `next`, and either the previous
hold piece or the popped queue piece is spawned.

### 5.3 Legal placements and filters

`find_moves(board, spawned, mode)` (§9) returns all reachable placements for the
spawned piece, each with an input list and a time.

For each placement `mv`:

```
can_be_hd = board.above_stack(mv.location)
            and all H[x] < 18
result = board.clone()
lock = result.lock_piece(mv.location)
if lock.locked_out:
    discard
else if can_be_hd and lock.placement_kind == MiniTspin:
    discard                      // "useless mini t-spin", not in a real hole
else:
    move_time = mv.inputs.time + (hold ? 1 : 0)
    (value, reward) = evaluator.evaluate(lock, result, move_time,
                                         spawned.kind.0)
    emit ChildData { mv: mv.location, board: result, evaluation: value,
                     reward: reward }
```

`above_stack(piece)` is true iff every cell has `y >= H[x]` (the piece is entirely at or
above the skyline). The `can_be_hd` filter removes zero-line mini T-spins that occur
while the piece is floating above a low stack, because those are almost always
accidental rotations rather than real spin slots. Mini T-spin clears (1 or 2 lines) are
not filtered.

Locked-out placements are dropped both here and in `lock_check` during move generation.
A placement is not dropped merely for placing cells above row 19; it is dropped only if
**all** cells are at `y >= 20`.

### 5.4 Installing children

Before any of this, `build_children` processes the raw `ChildData` list:

1. Sort it best-to-worst by `evaluation + reward` (descending; stable, so ties keep the
   `find_moves` order). The index after sorting is stored as the edge's
   `original_rank`; it is currently not read by the UI (the candidate's rank is
   recomputed as its current index in the sorted root list).
2. For each entry, in sorted order:
   * compute the simplified board key (§2.3) using the board **after** the lock, with
     the grid truncated at `max(H)` and `reserve = hold_piece` if the hold slot is
     occupied, otherwise `queue[0]` (or the dummy `I` when hold is disabled);
   * merge into an existing node of the child generation if the key is present;
   * otherwise create a node whose initial evaluation is this edge's static `Value`,
     append a `None` child slot, and insert the key together with an owned grid copy;
   * append this parent's slab key to the node's parent list;
   * append an edge `{placement, reward, original_rank, child node}` to the parent's
     child list.
3. The resulting edge slice is allocated in the parent generation's bump arena.

The child board must have at least one known next piece when the hold slot is empty and
hold is enabled, otherwise the reserve lookup would have no value; the generation-piece
invariant guarantees this under the normal driver contract.

`update_known(node, children)` and `update_speculated(node, map)`:

1. Ignore stale node ids (`node.generation < gens_passed`).
2. Compute `g = node.generation - gens_passed`; get generations `g` and `g+1`.
3. In the parent generation, for the node's slot:
   * `Known` variant: install the children from `build_children` (the argument must be
     the plain list; a `Speculated` parent here is unreachable in normal operation).
   * `Speculated` variant: install the whole per-piece map (each `Some` list built by
     `build_children`).
   * If the generation has already been converted to `Known(p)` (a race with
     `add_next_piece`), take only the `p` group from the passed map and install that.
4. Clear the node's `marked`.
5. Run backup starting at generation `g` with this node as the changed node.

---

## 6. Backup

### 6.1 Edge value

For an edge `parent -> child` with reward `R`:

```
value(parent, child) = node(child).evaluation + R      // Value + Reward
```

This is `(child.value + R.value, child.spike + (R.attack == -1 ? 0 : R.attack))`.
`R.attack == -1` marks a non-clearing placement, so it contributes no spike; a clearing
placement contributes its `garbage_sent` to the cumulative spike.

If `node(child).death` is true, the edge has no value.

### 6.2 Known generation: componentwise maximum

`process_children(edges)`:

1. Sort the edge slice best-to-worst by `value(parent, child)` (descending). Death
   edges sort last.
2. Remove death edges from the end of the slice (they are no longer considered).
3. Initialize the result to the first non-death edge value; for every later non-death
   edge, apply `improve`:

```
improve(A, B) = (max(A.value, B.value), max(A.spike, B.spike))
```

4. If no non-death edge remains, the result is "death".

Thus a node is **not** valued by one argmax move. It stores the componentwise maximum of
`value` and `spike` over its children, which may come from two different moves. The
source comments explicitly note this (the Standard evaluator tracks both move score and
largest spike, and they may occur on different moves).

### 6.3 Speculated generation: average over pieces

For a node whose children are a per-piece map:

```
P = number of piece groups with Some(edges)      // possibilities
total = zero Value
deaths = 0
worst = None
for each piece group with Some(edges):
    Vp = process_children(edges)                 // componentwise max, or death
    if Vp is death:
        deaths += 1
    else:
        total += Vp
        if worst is None or Vp < worst:          // full Value order
            worst = Vp
if worst is None:
    result = death
else:
    result = (total + deaths * death_value(worst)) / P
```

where

```
death_value(V) = (V.value - 1000, 0)
```

The division is componentwise integer division by `P` (truncation toward zero). The
`deaths` groups are replaced by the worst non-death group's value minus 1000 (spike
zeroed), so a possible death lowers the expected value without making the node dead
unless **every** piece group dies.

This is an expectimax backup at chance nodes: each possible piece has probability
`1/P`, each piece's value is the max over the placements available under it, and the
node value is the expectation over pieces.

### 6.4 Propagation

`backup(start_generation, changed_node_ids)`:

```
gen = start_generation
to_update = changed_node_ids
while to_update is not empty:
    next_to_update = []
    for node_id in to_update:
        recompute node_id in generation gen from its children in gen+1
        if the recomputation produced a value different from the stored value,
           or produced death where the node was not previously dead:
            for every parent p of the node:
                if p not already in next_to_update: append p
        install the new value / death state
    if gen == 0: break
    gen -= 1
    to_update = next_to_update
```

Only the parents of nodes whose value changed (or that newly became dead) are visited.
The traversal is breadth-first upward, so all children of a parent are processed before
the parent. `parents` is the list of all parent slab keys recorded for the node (a
deduplicated node may have many). Duplicates in the next batch are suppressed by a
linear `contains` check.

An unexpanded node (`children[node] == None`) is skipped during recomputation; its
stored value remains the static leaf value from creation.

### 6.5 Re-sorting and ranks

`process_children` sorts the edge slice in place by current edge value, descending, with
death last. This sorted order defines the rank `i` used by the tree policy's weight
formula, and it also determines which move is first in `get_plan` and in the candidate
list. The sort is stable, so ties keep their previous relative order (which traces back
to the order in which `find_moves` produced placements).

### 6.6 Speculation conversion and backup

When `add_next_piece` converts a speculated generation, it runs backup with **all** of
the generation's node ids as changed nodes. Installing the selected piece's lists may
change every node's value (or make some nodes leaves with no children). The propagation
then updates the previous generations up to the root. Nodes whose selected list is
`None` are unexpanded leaves and are skipped by the recomputation.

### 6.7 Staleness

Any update or unmark for an absolute generation below `gens_passed` is ignored. This
happens when a thinker finishes after the bot has already played a move or reset the
tree.

---

## 7. Final move selection

### 7.1 Candidate construction

`get_next_candidates()` requires at least two generations. It reads the root's `Known`
child list; if the root is `Speculated` or unexpanded, there are no candidates.

For each root edge (`i` = current index in the sorted child list):

* skip if the child node is dead;
* clone the root board and apply `advance(board, edge.placement)` to obtain the lock
  result and the post-move board;
* `evaluation = node(child).evaluation + edge.reward` (Value + Reward);
* `hold = (root_board.hold_piece != post_move_board.hold_piece)` — i.e. whether the
  move changed the hold slot (used hold);
* emit a candidate with `mv = edge.placement`, `lock`, `board`, `evaluation`,
  `original_rank = i` (current rank, not the stored `original_rank` field).

The list is best-to-worst because the root child slice was last sorted by backup.
`candidate_scores()` exposes the same combined evaluation as `(value, spike)` for
UI/debug purposes.

### 7.2 Standard's safety filter

`Standard.pick_move(candidates, incoming)` walks the candidates in order:

```
backup = None
for cand in candidates:
    if incoming == 0:
        return cand
    if for all x in {3,4,5}:
           incoming - cand.lock.garbage_sent + H_cand[x] <= 20:
        return cand
    if backup is None or backup.evaluation.spike < cand.evaluation.spike:
        backup = cand
return backup
```

The safety condition estimates the central three columns' height after receiving
`incoming` garbage minus the garbage this move sends. If no move is safe, the move with
the largest `spike` among the unsafe candidates is used (strict `>` means ties keep the
earlier, higher-valued candidate). `incoming == 0` prevents the filter entirely.

`candidates` is non-empty when this is called, so `backup` cannot be `None` at the
return.

### 7.3 Book override

`suggest_move` may consult an opening book:

* book lookup is attempted only if all column heights are `<= 10`;
* if the book suggests a placement, it is matched against the candidate list by
  `same_location` (same piece type and same four cells, ignoring rotation/tspin);
* if matched, that candidate is used, `Info::Book` is reported (nodes 0, depth 6, empty
  plan), and the candidate's `hold` flag is used;
* if the book suggests something not in the candidate list, a debug message is emitted
  and the search's own pick is used (but the reported info is still `Book` in this
  snapshot);
* if the book has no suggestion, the normal path is used.

### 7.4 Principal variation and input path

If no book move was returned, `Info::Normal` includes the principal variation from
`get_plan()`:

```
node = root
board = root board
for each generation in order:
    if generation is Known and node's child slice has a first edge:
        append (edge.placement, advance(board, edge.placement))
        node = edge.node
    else:
        stop
```

It follows the first (best) child until a speculated generation or an unexpanded node is
reached.

The actual input sequence is obtained by calling `find_moves` again on the current root
board with the chosen piece's spawn and the configured movement mode, then selecting the
placement whose `location` is **exactly** the candidate's `mv`; its `inputs` are placed
in the returned `Move`. The candidate's `hold` flag is also returned.

`Info` contains `nodes` (total DAG nodes), `depth`, `original_rank` (candidate index),
and `plan`.

### 7.5 `depth()`

`depth()` starts at `generations.len() - 1` and, walking generations from the last
backwards, decrements for each `Known` generation whose child vector is empty; it stops
at the first generation that is not of that form. A `Speculated` generation always
stops the loop, so a trailing speculated generation is included even if it currently
has no nodes. The value is informational and can differ by one from the deepest
populated generation in that case.

---

## 8. The Standard evaluator

### 8.1 Return values and arithmetic

`evaluate(lock, board_after_lock, move_time, placed_piece)` returns

```
Value  = (value  = static_value,  spike = 0)
Reward = (value  = accumulated_score, attack = is_clear ? garbage_sent : -1)
```

`Value` and `Reward` are combined by

```
(V.value, V.spike) + (R.value, R.attack) =
    (V.value + R.value,
     if R.attack == -1 then V.spike else V.spike + R.attack)
```

`Value + Value` is componentwise addition. `Value / k` divides each component by `k`
with integer truncation toward zero. `Value * k` multiplies each component by `k`.
`improve(A,B)` takes the componentwise max. `death_value(V)` subtracts 1000 from
`value` and sets `spike = 0`.

The static value describes the quality of the resulting board; the accumulated score
is the move's immediate reward and is added along the path. The DAG therefore computes
`sum of per-move rewards + final static board quality`, with `spike` accumulating the
garbage/attack of clearing moves on the path.

### 8.2 Accumulated reward (per move)

Let `kind = lock.placement_kind`, `m = move_time` (the input time plus 1 if hold was
used).

```
acc = 0

if lock.perfect_clear:
    acc += perfect_clear                       // 999

if stack_pc_damage or not lock.perfect_clear:
    if lock.b2b:                               // this clear continued B2B
        acc += b2b_clear                       // 104
    if lock.combo is Some(c):
        idx = min(c, 11)
        acc += combo_garbage * COMBO_GARBAGE[idx]   // 150 * table
    acc += kind_bonus(kind):
        Clear1 -143, Clear2 -100, Clear3 -58, Clear4 390,
        Tspin1 121, Tspin2 410, Tspin3 602,
        MiniTspin1 -158, MiniTspin2 -93
        (None, Tspin, MiniTspin, and all zero-line kinds: 0)
```

Then:

```
if placed_piece == T and kind not in {Tspin1, Tspin2, Tspin3}:
    acc += wasted_t                            // -152
```

Note: a **full T-spin zero** (`Tspin`), a mini T-spin zero, a mini T-spin clear, and
every ordinary T placement are all penalized. Only full T-spin single/double/triple are
exempt.

```
m2 = m + (kind.is_clear ? 40 : 0)              // line-clear-delay approximation
acc += move_time * m2                          // -3 * m2
```

Then danger:

```
h = max(H) after the lock, before the T-slot simulation
acc += jeopardy * max(h - 10, 0) * (timed_jeopardy ? m2 : 10) / 10
```

All products are `i32`; the final `/10` truncates toward zero. With default
`timed_jeopardy = true`, slow clears while high are penalized much more.

`kind.is_clear` is the table in §1.7: it is true for every line clear (including mini
T-spin clears) and false for `None`, `MiniTspin`, `Tspin`.

### 8.3 Static value

Let `h0 = max(H)` after the lock and before the T-slot simulation (call the board at
this point `B0`). The static value starts at 0 and is built in the following order; the
T-slot simulation may replace the board with a post-cut board `B1`, and several terms
use `B0` while later terms use `B1`.

1. **Back-to-back state** (uses `B0`): if `B0.b2b_bonus` is true, `+= back_to_back`
   (52). This is the state after the move, so maintaining a B2B chain is rewarded.
2. **Top pressure** (uses `h0`):
   * `+= top_quarter * max(h0 - 15, 0)` (−511 per row above 15);
   * `+= top_half * max(h0 - 10, 0)` (−150 per row above 10).
3. **T-slot simulation** (uses a clone of `B0`; see §8.4). Each successful cut adds
   `tslot[lines]` (8, 148, 192, 407 for 0, 1, 2, 3 lines). A 2- or 3-line cut updates
   the clone and the loop may find another slot, up to `ts` times; a 0- or 1-line cut
   does not update the board and terminates the loop.
4. **Height** (uses the final board after the cuts, `B1`):
   `+= height * max(H)` (−39 per row of the post-cut stack).
5. **Well** (uses `B1`): find the well column, depth, and add
   `well_depth * min(depth, max_well_depth)`; if the capped depth is nonzero, also add
   `well_column[well]`. See §8.5.1.
6. **Row transitions** (uses `B1`): for each of the 40 rows,
   `popcount((row | (1<<10)) XOR ((row << 1) | 1))`, summed, times
   `row_transitions` (−5). See §8.5.2.
7. **Bumpiness** (uses `B1` and the well column): `bump * bumpiness +
   bump_sq * bumpiness_sq` (−24 and −7 by default). See §8.5.3.
8. **Cavities and overhangs** (uses `B1`): four weights applied to the counts and their
   squares: `cavity_cells * C + cavity_cells_sq * C^2 + overhang_cells * O +
   overhang_cells_sq * O^2`. See §8.5.4.
9. **Covered cells** (uses `B1`): `covered_cells * K + covered_cells_sq * K2`, where
   `K` is the returned covered count and `K2` is its sum of squares. See §8.5.5.

Terms 6–9 are guarded by `if` checks on the corresponding weight groups; terms 4 and 5
(height and well) are always evaluated. The default weights are given in §8.6.

### 8.4 T-slot detection and simulation

The evaluator estimates how many T-spin opportunities the board offers and prices them
in. The estimate of T availability is computed on `B0`:

```
if use_bag:
    ts = [T in next_bag()] + [next_bag().len() <= 3] + [hold_piece == T]
else:
    ts = 1 + [hold_piece == T]
```

So `ts` is at most 3: one for a T still in the bag of the next piece, one for the bag
being nearly exhausted (at most three piece types unplayed, so a fresh bag with a T is
close), and one for a T in hold. With `use_bag = false`, one T is always assumed.

The simulation loop runs `ts` times. In each iteration it looks for a cutout location
in this priority order:

1. `sky_tslot_left`
2. `sky_tslot_right`
3. `tst_twist_left` or `tst_twist_right`; if one is found, run `cave_tslot` on it; if
   `cave_tslot` fails, use the detected twist piece itself when at least three of its
   four diagonal corners are occupied and it is `on_stack` (some cell has an occupied
   cell directly below). If this entire twist branch yields nothing (no detector
   matched, or `cave_tslot` and the fallback both failed), try the `fin` detectors next.
4. `fin_left`
5. `fin_right`

If no location is found, stop. Otherwise "cut" the T:

```
place T at the location with tspin = Full
lock it on a clone of the current board
inspect the resulting placement kind:
  Tspin   (0 lines) -> bonus tslot[0], do not update the board, stop
  Tspin1  (1 line)  -> bonus tslot[1], do not update the board, stop
  Tspin2  (2 lines) -> bonus tslot[2], update the board, continue
  Tspin3  (3 lines) -> bonus tslot[3], update the board, continue
  anything else -> unreachable (the detectors guarantee a T-spin)
```

Important details:

* For 0- and 1-line cuts the board is **not** updated and the loop stops, even though
  `lock_piece` was run on the clone. For 2- and 3-line cuts the cleared board is kept
  and the loop can find another slot.
* The bonus is indexed by the number of cleared lines, not by the placement kind name.
* `tslot[0] = 8`, `tslot[1] = 148`, `tslot[2] = 192`, `tslot[3] = 407` by default.
* The static terms 4–9 use the final post-cut board, while terms 1–3 use the pre-cut
  board `B0` and `h0`.

#### 8.4.1 Shape detectors — exact predicates

All detectors scan a window of consecutive column heights. Let `c` be the window's
leftmost column, and let `h` be the current column-height array. `O(x,y)` and `E(x,y)`
are as defined in §0.2 (out-of-bounds counts as occupied). Rows are checked from
**top to bottom**: the first row is at `y0`, and each subsequent row is one less in `y`.
`?` means no check; `#` means `O`; `_` means `E`. The rotation point of the detected
piece is `(c + dx, y_result)`.

**`sky_tslot_right`** — window `[_, h1, h2]` at columns `c, c+1, c+2`:
`h1 = H[c+1]`, `h2 = H[c+2]`; condition `h1 < h2`; `y0 = h2 + 1`.
Checks (all at column `c`):

| y | requirement |
|---|---|
| `h2+1` | `O(c, h2+1)` |
| `h2` | `E(c, h2)` |
| `h2-1` | `O(c, h2-1)` |

Result: T, **South**, `(c+1, h2)`.

**`sky_tslot_left`** — window `[h1, h2, _]` at `c, c+1, c+2`:
`h1 = H[c]`, `h2 = H[c+1]`; condition `h2 < h1`; `y0 = h1 + 1`.
Checks at column `c+2`:

| y | requirement |
|---|---|
| `h1+1` | `O(c+2, h1+1)` |
| `h1` | `E(c+2, h1)` |
| `h1-1` | `O(c+2, h1-1)` |

Result: T, **South**, `(c+1, h1)`.

**`tst_twist_left`** — window `[h1, h2, _]` at `c, c+1, c+2`:
`h1 = H[c]`, `h2 = H[c+1]`; condition `h1 <= h2` **and**
`O(c-1, h2) == O(c-1, h2+1)`; `y0 = h2 + 1`.
Checks:

| y | requirements |
|---|---|
| `h2+1` | `O(c+2, h2+1)` |
| `h2` | `E(c+2, h2)` |
| `h2-1` | `E(c+2, h2-1)` |
| `h2-2` | `E(c+1, h2-2)`, `E(c+2, h2-2)` |
| `h2-3` | `E(c+2, h2-3)` |

Result: T, **West**, `(c+2, h2-2)`.

**`tst_twist_right`** — window `[_, h1, h2]` at `c, c+1, c+2`:
`h1 = H[c+1]`, `h2 = H[c+2]`; condition `h2 <= h1` **and**
`O(c+3, h1) == O(c+3, h1+1)`; `y0 = h1 + 1`.
Checks:

| y | requirements |
|---|---|
| `h1+1` | `O(c, h1+1)` |
| `h1` | `E(c, h1)` |
| `h1-1` | `E(c, h1-1)` |
| `h1-2` | `E(c, h1-2)`, `E(c+1, h1-2)` |
| `h1-3` | `E(c, h1-3)` |

Result: T, **East**, `(c, h1-2)`.

**`fin_left`** — window `[h1, h2, _, _]` at `c..c+3`:
`h1 = H[c]`, `h2 = H[c+1]`; condition `h1 <= h2 + 1`; `y0 = h2 + 2`.
Checks:

| y | requirements |
|---|---|
| `h2+2` | `O(c+2,h2+2)`, `O(c+3,h2+2)` |
| `h2+1` | `E(c+2,h2+1)`, `E(c+3,h2+1)` |
| `h2` | `E(c+2,h2)`, `E(c+3,h2)`, `O(c+4,h2)` |
| `h2-1` | `E(c+2,h2-1)`, `E(c+3,h2-1)` |
| `h2-2` | `O(c+2,h2-2)`, `E(c+3,h2-2)`, `O(c+4,h2-2)` |

Result: T, **West**, `(c+3, h2-1)`.

**`fin_right`** — window `[_, _, h1, h2]` at `c..c+3`:
`h1 = H[c+2]`, `h2 = H[c+3]`; condition `h2 <= h1 + 1` **and**
`O(c-1, h1)` **and** `O(c-1, h1-2)`; `y0 = h1 + 2`.
Checks:

| y | requirements |
|---|---|
| `h1+2` | `O(c,h1+2)`, `O(c+1,h1+2)` |
| `h1+1` | `E(c,h1+1)`, `E(c+1,h1+1)` |
| `h1` | `E(c,h1)`, `E(c+1,h1)` |
| `h1-1` | `E(c,h1-1)`, `E(c+1,h1-1)` |
| `h1-2` | `E(c,h1-2)`, `O(c+1,h1-2)` |

Result: T, **East**, `(c, h1-1)`.

Because out-of-bounds is occupied, checks like `O(c-1, ...)` at `c = 0` and
`O(c+4, ...)` at `c = 6` count the walls as filled. The `_` checks at out-of-bounds
would fail, so detectors near the walls only match where the predicate is satisfiable.

#### 8.4.2 `cave_tslot`

Given a detected twist piece `tst` (from `tst_twist_left` or `tst_twist_right`), first
sonic-drop it. Let `(x, y)` be its rotation point and `r` its orientation. Return a
T-South placement if:

**r = East:**

* **A:** `E(x-1,y)`, `O(x-1,y-1)`, `O(x+1,y-1)`, `O(x-1,y+1)` →
  T South at `(x, y)`;
* **B:** `E(x+1,y-1)`, `E(x+2,y-1)`, `E(x+1,y-2)`, `O(x-1,y)`, `O(x+2,y)`,
  `O(x,y-2)`, `O(x+2,y-2)` → T South at `(x+1, y-1)`.

**r = West:**

* **A:** `E(x+1,y)`, `O(x+1,y+1)`, `O(x+1,y-1)`, `O(x-1,y-1)` →
  T South at `(x, y)`;
* **B:** `E(x-1,y-1)`, `E(x-2,y-1)`, `E(x-1,y-2)`, `O(x+1,y)`, `O(x-2,y)`,
  `O(x-2,y-2)`, `O(x,y-2)` → T South at `(x-1, y-1)`.

Other orientations: fail.

If `cave_tslot` fails, the fallback uses the **pre-drop** `tst`: count the four
diagonal corners `O(tst.x-1,tst.y-1) + O(tst.x+1,tst.y-1) + O(tst.x-1,tst.y+1) +
O(tst.x+1,tst.y+1)`; if at least 3 are occupied and `on_stack(tst)` is true (some cell
has `O(cell.x, cell.y-1)`), use `tst` itself. `on_stack` is true at `y=0` because
`O(x,-1)` is occupied.

### 8.5 Helper feature definitions

#### 8.5.1 Well

```
well = 0
for x = 1 .. 9:
    if H[x] <= H[well]: well = x       // ties go to the RIGHTMOST minimum
```

The well depth counts rows starting at `y = H[well]` up to but not including `y = 20`
that are "full except for the well column":

```
depth = 0
for y = H[well], H[well]+1, ..., 19:
    if every x != well has O(x,y):
        depth += 1
    else:
        break
depth = min(depth, max_well_depth)
```

The well column itself is not checked; a floating block above the well does not stop
the count. The loop ignores rows `y >= 20`. The result can be negative in a
configuration with negative `max_well_depth` (the `fast_config` uses −2). Then:

```
static += well_depth * depth
if depth != 0: static += well_column[well]
```

#### 8.5.2 Row transitions

For each row mask `r` (10 bits), define an 11-bit comparison that includes a solid cell
outside each wall:

```
d = (r | (1 << 10)) XOR ((r << 1) | 1)     // 16-bit shift; only bits 0..10 matter
transitions = number of 1 bits in d
```

Bit `0` compares the left wall (1) with cell 0; bits `1..9` compare adjacent cells; bit
`10` compares cell 9 with the right wall (1). Sum `transitions` over all 40 rows and
multiply by `row_transitions` (−5). An empty row contributes 2; a full row contributes
0.

#### 8.5.3 Bumpiness

Input: `H` and the well column. Initialize `b = -1`, `bs = -1`, and
`prev = 1 if well == 0 else 0`. For `i = 1, 2, ..., 9`:

```
if i == well: continue
d = abs(H[prev] - H[i])
b  += d
bs += d * d
prev = i
return (abs(b), abs(bs))
```

Notes:

* the `-1` starting value is intentional; a perfectly flat board returns `(1, 1)`, not
  `(0, 0)`;
* when `well == 0`, the first loop iteration compares column 1 with itself (contributing
  zero) and the effective pairs run `(1,2) ... (8,9)`;
* when `well != 0`, the pairs connect the columns on either side of the well (the well
  is skipped in the chain);
* both returned values are made nonnegative with `abs`.

#### 8.5.4 Cavities and overhangs

Scan rows `y = 0 .. max(H)-1`, columns `x = 0..9`. Skip if `O(x,y)` or if
`y >= H[x]` (that is, skip filled cells and cells above the top of the column). For a
hole cell `(x,y)`:

```
if x > 1 and H[x-1] <= y-1 and H[x-2] <= y:
    overhangs += 1; continue
if x < 8 and H[x+1] <= y-1 and H[x+2] <= y:
    overhangs += 1; continue
cavities += 1
```

The height inequalities are equivalent to `E(x-1,y-1) and E(x-2,y)` (left) or
`E(x+1,y-1) and E(x+2,y)` (right): a hole is classified as an **overhang** if it has
this two-cell diagonal opening on either side; otherwise it is a **cavity**. The left
test is tried first; a cell is counted at most once. The four weights then use `C`,
`C^2`, `O`, `O^2`.

#### 8.5.5 Covered cells

For each column `x`, iterate `y` downward from `H[x]-3` to 0 (in the code this is the
reversed range `0 .. H[x]-2`, which excludes the top two rows). For each empty cell:

```
cells = min(6, H[x] - y - 1)      // number of filled cells above it, capped at 6
covered += cells
covered_sq += cells * cells
```

Thus every hole with at least two cells above it in the same column contributes, not
only the topmost hole (the doc comment says "topmost", but the implementation counts all
such holes). `covered_sq` is the sum of the squares; the evaluator applies
`covered_cells * covered + covered_cells_sq * covered_sq`.

### 8.6 Default weights

`Standard::default()`:

| field | value | field | value |
|---|---:|---|---:|
| `back_to_back` | 52 | `bumpiness` | −24 |
| `bumpiness_sq` | −7 | `row_transitions` | −5 |
| `height` | −39 | `top_half` | −150 |
| `top_quarter` | −511 | `jeopardy` | −11 |
| `cavity_cells` | −173 | `cavity_cells_sq` | −3 |
| `overhang_cells` | −34 | `overhang_cells_sq` | −1 |
| `covered_cells` | −17 | `covered_cells_sq` | −1 |
| `tslot` | `[8, 148, 192, 407]` | `well_depth` | 57 |
| `max_well_depth` | 17 | `well_column` | `[20, 23, 20, 50, 59, 21, 59, 10, -10, 24]` |
| `move_time` | −3 | `wasted_t` | −152 |
| `b2b_clear` | 104 | `clear1` | −143 |
| `clear2` | −100 | `clear3` | −58 |
| `clear4` | 390 | `tspin1` | 121 |
| `tspin2` | 410 | `tspin3` | 602 |
| `mini_tspin1` | −158 | `mini_tspin2` | −93 |
| `perfect_clear` | 999 | `combo_garbage` | 150 |
| `use_bag` | true | `timed_jeopardy` | true |
| `stack_pc_damage` | false | `sub_name` | `None` |

`Standard::fast_config()` is a second preset:

| field | value | field | value |
|---|---:|---|---:|
| `back_to_back` | 10 | `bumpiness` | −7 |
| `bumpiness_sq` | −28 | `row_transitions` | −5 |
| `height` | −46 | `top_half` | −126 |
| `top_quarter` | −493 | `jeopardy` | −11 |
| `cavity_cells` | −176 | `cavity_cells_sq` | −6 |
| `overhang_cells` | −47 | `overhang_cells_sq` | −9 |
| `covered_cells` | −25 | `covered_cells_sq` | 1 |
| `tslot` | `[0, 150, 296, 207]` | `well_depth` | 158 |
| `max_well_depth` | −2 | `well_column` | `[31, 16, -41, 37, 49, 30, 56, 48, -27, 22]` |
| `move_time` | −1 | `wasted_t` | −147 |
| `b2b_clear` | 74 | `clear1` | −122 |
| `clear2` | −174 | `clear3` | 11 |
| `clear4` | 424 | `tspin1` | 131 |
| `tspin2` | 392 | `tspin3` | 628 |
| `mini_tspin1` | −188 | `mini_tspin2` | −682 |
| `perfect_clear` | 991 | `combo_garbage` | 272 |
| `use_bag` | true | `timed_jeopardy` | false |
| `stack_pc_damage` | false | `sub_name` | `None` |

### 8.7 Value algebra

```
Value = (value, spike)
Reward = (value, attack)

Value + Value   = (a.value+b.value, a.spike+b.spike)
Value + Reward  = (a.value+b.value,
                   if b.attack == -1 then a.spike else a.spike + b.attack)
Value / n       = (a.value/n, a.spike/n)          // truncating
Value * n       = (a.value*n, a.spike*n)
improve(A,B)    = (max(A.value,B.value), max(A.spike,B.spike))
modify_death(V) = (V.value - 1000, 0)
```

The derived `Ord` on `Value` is lexicographic: `value` first, then `spike`. This is the
order used for sorting candidates, choosing `worst` in speculative backup, and the
`<` comparisons. The tree policy's weight uses only the `value` component.

`weight(V, min, rank)` returns `((V.value - min.value) + 10)^2 / (rank^2 + 1)` in
`i64`, truncating. The `+10` offset keeps the numerator positive, but the truncated
result is positive only when `e^2 >= rank^2 + 1`; a low-value child at high rank can
receive weight 0.

### 8.8 `evaluation/changed.rs`

In this snapshot `changed.rs` is a near-exact duplicate of `standard.rs`: identical
fields and defaults, identical `fast_config`, identical `evaluate`, all helper
functions, the shape detectors, and the same `Value`/`Reward` algebra. The only
differences are:

* `name()` returns `"Changed"` instead of `"Standard"`;
* `standard.rs` has a `Value::components()` accessor `(value, spike)` that `changed.rs`
  lacks.

So the description in §8 applies to both, and the two evaluators behave identically in
this snapshot.

---

## 9. Move generation

### 9.1 Output

`find_moves(board, spawned, mode)` returns a list of `Placement`s:

```
Placement = {
    inputs: { movements: list of up to 32 input tokens, time: u32 },
    location: FallingPiece,
}
```

Input tokens: `L` (left), `R` (right), `C` (clockwise rotation), `V` (counter-clockwise
rotation), `D` (sonic drop). The list is capped at 32 tokens. `time` is a tick estimate
(see §9.5).

`Placement` ordering (for the priority queue) is by `(time, number of inputs)` with the
comparison reversed, so a max-heap pops the smallest time, and among equal times the
fewest inputs. This makes the search a time-ordered Dijkstra-like exploration.

### 9.2 Modes

* `ZeroG` (the default): open-sky start table, fast pruning, and DAS repeat attempts.
* `ZeroGComplete`: open-sky start table, **no** fast pruning, no DAS repeat attempts
  (the repeat loop is only enabled for `ZeroG`).
* `TwentyG`: start from the spawn (or a single sonic-dropped spawn in the tall-board
  case), apply a gravity drop after each input, and insert `D` markers as needed.
* `HardDropOnly`: in the open-sky case, enumerate the zero-G starts, sonic-drop each,
  record the resulting placement, and do **not** enqueue them for further movement; in
  the tall-board case the code still starts a queue and explores (only pushes reached
  via a `D` input are suppressed). It is a testing/edge mode rather than a strict
  "only hard drops" mode in every situation.

### 9.3 Open-sky start table

If `max(H) < 16`, the sky is guaranteed clear for a piece at `y=19` (the lowest cell
offset in any orientation is −2, giving `y=17`, above the highest possible stack row
15). The search starts from a precomputed set of positions at `y=19`:

* for `TwentyG`: a single start at the spawn, no inputs, `time = 0`;
* otherwise: the `zero_g_starts(piece)` table.

Each start is `(piece, orientation, x, y = 19)` together with a prefix of inputs and a
time. The prefix transforms a freshly spawned North piece at `x=4` into that start. The
table below uses `L = left`, `R = right`, `C = cw`, `V = ccw`, `-` = no inputs, and
`x:inputs(time)`. All entries are at `y = 19`.

**O (North only)**
```
0:LLLL(7)  1:LLL(5)  2:LL(3)  3:L(1)  4:-(0)
5:R(1)     6:RR(3)   7:RRR(5) 8:RRRR(7)
```

**I**
```
North: 1:LLL(5) 2:LL(3) 3:L(1) 4:-(0) 5:R(1) 6:RR(3) 7:RRR(5)

West:  0:LVLLL(7) 1:LVLL(5) 2:LVL(3) 3:LV(2) 4:V(1)
East:  5:C(1) 6:RC(2) 7:RCR(3) 8:RCRR(5) 9:RCRRR(7)
       0:LCLLLL(9) 1:LCLLL(7) 2:LCLL(5) 3:LCL(3) 4:LC(2)
West:  5:RV(2) 6:RVR(3) 7:RVRR(5) 8:RVRRR(7) 9:RVRRRR(9)
South: 2:LCLCL(5) 3:CLCL(4) 4:CLC(3) 5:CC(3)
       6:CRC(3) 7:CRCR(4) 8:RCRCR(5)
```

**T, L, J, S, Z (shared)**
```
North: 1:LLL(5) 2:LL(3) 3:L(1) 4:-(0) 5:R(1) 6:RR(3) 7:RRR(5) 8:RRRR(7)

West:  1:LVLL(5) 2:LVL(3) 3:LV(2) 4:V(1)
East:  4:C(1) 5:RC(2) 6:RCR(3) 7:RCRR(5) 8:RCRRR(7)
       0:LCLLL(7) 1:LCLL(5) 2:LCL(3) 3:LC(2)
West:  5:RV(2) 6:RVR(3) 7:RVRR(5) 8:RVRRR(7) 9:RVRRRR(9)
South: 1:LCLCL(5) 2:CLCL(4) 3:CLC(3) 4:CC(3)
       5:CRC(3) 6:CRCR(4) 7:RCRCR(5) 8:RCRCRR(7)
```

The listed times follow the timing model in §9.5; for example `LLLL` costs
`1 + 2 + 2 + 2 = 7` and `LLL` costs `1 + 2 + 2 = 5`.

For each start:

```
orig_y = 19
sonic_drop(start)
if not fast_mode: mark start as visited
lock_check(start, locks, inputs)          // inputs WITHOUT the drop token
if mode != HardDropOnly:
    append D to inputs
    if mode != TwentyG: inputs.time += 2 * (orig_y - start.y)
    push (inputs, start) into the priority queue
```

The placement recorded for the immediate drop therefore has no `D` token and no drop
time; the queued copy used for further stack movement includes the `D` marker and, in
every mode except `TwentyG`, the drop time. This is deliberate: the recorded input path
is "move and let gravity/drop finish", while the queue explores movement from the
ground.

If `max(H) >= 16`, the fast path is skipped:

```
fast_mode = false
if mode == TwentyG:
    sonic_drop(spawned)
    movements = [D]
else:
    movements = []
mark spawned as visited
push (movements, spawned, time = 0)
```

### 9.4 Main search

The queue is a binary heap of `Placement` ordered as in §9.1. While it is non-empty:

1. Pop the placement with minimum `(time, len(inputs))`.
2. If the input list is not full (32 tokens), attempt, in this order:
   * `L`, `R`;
   * `C`, `V` if the piece is not O;
   * if mode is `ZeroG`: `L` and `R` again with **repeat = true** (DAS);
   * `D`.
3. Sonic-drop the popped position (clearing T-spin status if it moves) and run
   `lock_check` with the popped input list. This records the placement even if it was
   not enqueued for further movement.

`attempt`:

```
orig_y = p.y
if input does not apply to p: return
M = copy of the input list
if input == D:
    M.time += 2 * (orig_y - p.y)       // 1 cell per 2 ticks
else:
    M.time += 1
if M.last == input:
    M.time += 1                        // release delay when repeating
append input to M
while repeat and M is not full and input applies again:
    append input; M.time += 2          // DAS repeat
if (not fast_mode) or p.tspin != None or not above_stack(p):
    dropped = (mode == TwentyG and sonic_drop(p))   // mutates p
    if mark p as visited (first time):
        if dropped and M is not full: append D (no time added)
        if not (mode == HardDropOnly and input == D):
            push (M, p)
```

Notes:

* `fast_mode` is true only for `ZeroG` and `max(H) < 16`. In fast mode, a state is only
  enqueued if it is a T-spin state or is **not** entirely above the stack. This keeps
  the search from spending time on every lateral nudge in open sky while still
  exploring stack/hole traversal and spin slots.
* `above_stack(p)` is true iff every cell has `y >= H[x]`; the negation means the piece
  has at least one cell inside the stack region (possibly in a covered hole).
* `visited` is keyed by the full `FallingPiece` including `tspin`, so the same cells
  with different spin status are distinct states. The first state to be generated is
  marked; later paths to the same state are not enqueued. Because the heap pops in
  nondecreasing time, the retained path is intended to be the shortest-time path (this
  is a visited-on-push Dijkstra approximation; see `results.md`).
* `TwentyG`: after each successful input the piece is dropped by `sonic_drop`; if that
  moved it, a `D` token is appended to the input path (without adding time) so the input
  engine knows to let the piece reach the ground before the next lateral move. If the
  move list is full, the `D` is omitted and the final hard drop is expected.
* `D` is also a normal expansion input; it lowers the piece until it rests. Repeating
  `D` immediately incurs the release delay in the same way as other repeated inputs.

### 9.5 Timing model

The `time` is an estimate of player input ticks, not game frames:

* ordinary `L`, `R`, `C`, `V`: `+1`;
* `D`: `+2` per cell dropped;
* immediate repetition of the same input: `+1` additional (button release);
* DAS repeat (`ZeroG` only): each extra lateral shift after the first costs `+2`;
* hold: the caller adds `+1` to the move time (not inside `find_moves`);
* `TwentyG` gravity drops: free (the `D` marker appended after the drop adds no time).

`find_moves` caps a path at 32 input tokens. The evaluator later adds 40 to the move
time for a clearing placement and multiplies by the `move_time` weight.

### 9.6 Lock check and canonicalization

`lock_check(piece, locks, inputs)`:

```
if all four cells have y >= 20: return           // entirely in the buffer
key = canonical(piece)
if key not already in locks:
    locks[key] = Placement { inputs, location = piece }   // first path wins
```

The first input sequence that reaches a canonical location with a given spin status is
kept; later, possibly longer, sequences for the same key are ignored. `canonical`
normalizes equivalent orientations so that different rotations of the same cells share
a key:

| piece | normalization |
|---|---|
| T, L, J | unchanged |
| O | N unchanged; E → N with `y-1`; W → N with `x-1`; S → N with `x-1, y-1` |
| S, Z | N and W unchanged; E → W with `x+1`; S → N with `y-1` |
| I | N and W unchanged; E → W with `y-1`; S → N with `x-1` |

The stored `location` remains the original `FallingPiece`, including its rotation and
`tspin`. The canonical key still contains the `tspin` field (it is part of the
`FallingPiece` hash/equality), so two paths that reach the same cells with different
spin statuses are distinct entries and both can be returned. This is the input
minimisation mechanism: the heap explores in nondecreasing time and `lock_check` keeps
the first input list per key; there is no separate post-processing of paths. The
returned list is the `locks` values; its order is the hash-map iteration order unless
the `deterministic-search` feature is enabled, in which case it is sorted by
`(piece, orientation, x, y, tspin)` using the enum declaration orders
(`I,O,T,L,J,S,Z`; `N,S,E,W`; `None,Mini,Full`). This ordering can affect tie-breaking
in the search.

### 9.7 Rotation and spin summary

* Rotation uses the five-point SRS table in §1.3, tests in order, first unobstructed
  wins, otherwise the piece is unchanged.
* T-spin status is set only on a successful T rotation, using the corner counts in
  §1.4.
* Lateral shifts and sonic drops clear the status when they move the piece.
* A placement's `tspin` is therefore meaningful only if the last effective action was a
  rotation that left the piece in its final resting position (no further fall).

### 9.8 Output of `suggest_move`

The chosen placement's exact `FallingPiece` is used to find the input list from a fresh
`find_moves` call; the returned `Move` contains `hold`, the movement list, and the
expected location. If `find_moves` does not contain the exact location, the lookup
panics; under normal operation the candidate came from the same generator and mode.

---

## 10. Parameters, reproducibility, and behaviour notes

### 10.1 Options

From the wasm wrapper (matching upstream defaults):

| option | default |
|---|---|
| `mode` | `ZeroG` |
| `spawn_rule` | `Row19Or20` |
| `use_hold` | true |
| `speculate` | true |
| `min_nodes` | 0 |
| `max_nodes` | 4,000,000,000 |
| `threads` | 1 |

`threads` is irrelevant to the synchronous wrapper; the original uses a worker pool.
The search stops only when `min_thinking_reached()` and `nodes() >= max_nodes`, or when
the root is dead. With the default huge `max_nodes`, the caller normally controls the
number of think iterations.

### 10.2 Randomness

The tree policy has two random choices:

1. the piece group at a speculated node (uniform over possible bag pieces);
2. the child within a group (weighted by §4.3).

Native builds use `thread_rng`; wasm and `deterministic-search` builds use a seeded
counter and a `StepRNG` so the same sequence of `WeightedIndex` draws is reproducible.
Bit-exact reproduction additionally requires the same `rand` version and the same order
of `find_moves` iterations (see the deterministic sort in §9.6).

### 10.3 Complexity

* One think iteration descends the current DAG (depth × child-list scan), expands one
  leaf with all legal placements, and propagates values up only along the parents of
  changed nodes.
* The DAG size is bounded by the configured `max_nodes`; the depth is effectively
  bounded by time/node budget and the queue/speculation structure.
* `find_moves` explores the reachable input-state graph with a 32-token cap; its cost
  grows with the number of distinct `(rotation, x, y, tspin)` states and their moves.
* Deduplication within a generation keeps the node count much smaller than the number
  of edge paths; the parent lists can still be large.

### 10.4 Invariants and assumptions

1. All nodes in a generation have the same generation piece `P_g` and the same known
   future-piece suffix beyond the reserve. Everything that can differ between nodes is
   in the key: the truncated grid, combo, b2b state, reconstructed next bag, reserve
   piece, and whether that reserve is the hold piece.
2. Speculation enumerates exactly the remaining bag; the caller must reveal pieces
   consistent with the bag.
3. A node's value is the componentwise maximum over its non-death children (known
   generation), or the uniform expectation over piece groups of those maxima
   (speculated generation).
4. `spike` accumulates attack from clearing moves; `value` accumulates per-move score
   and the final static board value.
5. The root candidate's evaluation includes the root edge reward plus the child node's
   future value.
6. Death is absorbing: once a node is marked dead, it stays dead and is removed from
   its parent's child list.
