# v3 REN AI as a browser Web Worker - results

Drop-in replacement for `simulator/workers/cold-clear-wasm-worker.js` that runs **our** AI
(`bench::switch` - normal play + forced 4-wide REN stacking + REN executor) compiled to
`wasm32-unknown-unknown`.

Everything was done inside `ai-v3/ds-v3wasm/`; nothing outside it was edited. The changes that
would have to happen outside are in `proposed.patch` (one of them is **required** for wasm -
see section 7).

---

## 1. What was built

| file | what |
|---|---|
| `src/lib.rs` | The whole Rust side: settings, theta loading, `bench::switch` construction, snapshot codec, coordinate conversion and the C ABI (`v3_create`, `v3_analyze`, ...). |
| `Cargo.toml` | `cdylib` + `rlib`, own empty `[workspace]`, release profile (`lto`, `panic=abort`). |
| `vendor/v3core/` | A snapshot of `../core/src/*.rs` with **one** file changed (`ccsearch.rs`, 4 lines) because `../core` may not be edited; see section 7. |
| `vendor/bench/` | A snapshot of `../bench/src/lib.rs` (Cold Clear bridge disabled) built against that v3core; see `vendor/README.md`. |
| `v3.wasm` | Built artifact (352,996 bytes). |
| `v3-wasm.js` | Loader/bridge (`V3WasmBridge`); owns the binary snapshot encoder. Same role as `cold-clear-wasm.js`. |
| `v3-worker.js` | The worker; same message protocol as `cold-clear-wasm-worker.js`. |
| `test.html` | Browser smoke test: one `analyze` on an empty board + the three fixed positions. |
| `positions.json` | Test data for `test.html`: 3 snapshots + the move the **native** bot picks. |
| `src/lib.rs` unit test + `tests/abi.rs` | Native `cargo test`: piece-history/hold tracking, whole game, same-position check, coordinate check, theta check, snapshot round-trip. |
| `examples/gen_positions.rs` | Generates `positions.json` from the native bot. |
| `examples/dump_snapshot.rs`, `tools/dump_js_snapshots.js` | Debug helpers that proved the JS and Rust snapshot encoders are byte-identical. |
| `tools/node_check.js` | Runs the real `v3-worker.js` + `v3-wasm.js` + `v3.wasm` under Node/V8 (no browser available in this session); checks the 3 positions and the message protocol. |
| `build.ps1` | Build + copy `v3.wasm`; `-Test` also runs the tests and regenerates `positions.json`. |
| `proposed.patch` | Unified diff for the required `core` fix and the `bench` conveniences. |

The bot spec is the brief's
`switch:600:99:-1:20|own10#theta=runs/tune5/theta_snap_0850.json;ren=20`, with the theta file
embedded at compile time (`include_str!`) and applied in-process (wasm has no file system). All
the `V3_*` settings from the brief are installed with `v3core::cfg::set` before the bot is
created (`src/lib.rs::SETTINGS`).

---

## 2. Build (check 1)

```
cd ai-v3/ds-v3wasm
cargo build --release --target wasm32-unknown-unknown
copy target\wasm32-unknown-unknown\release\v3.wasm .\v3.wasm
```

Final build (clean target directory):

```
   Compiling v3core v0.1.0 (...\ds-v3wasm\vendor\v3core)
   Compiling bench v0.1.0 (...\ds-v3wasm\vendor\bench)
   Compiling v3wasm v0.1.0 (...\ai-v3\ds-v3wasm)
    Finished `release` profile [optimized] target(s) in 11.58s

v3.wasm = 352,996 bytes (344.7 KiB)
```

For comparison, `cold-clear.wasm` is 328,428 bytes. The crate is its own workspace
(`[workspace]` in `Cargo.toml`), so `cargo build` here does not join `../Cargo.toml`.

The module is freestanding: no imports (no WASI/env), `memory` is exported, and the ABI is plain
`#[no_mangle] extern "C"`. Verified with `WebAssembly.Module.imports()`:

```
imports: []
exports: memory, v3_abi_version, v3_add_next_piece, v3_alloc, v3_analyze, v3_commit,
         v3_create, v3_dealloc, v3_destroy, v3_move_size, v3_node_count, v3_reset
```

---

## 3. Native tests (checks 2 and 4)

```
cargo test --release -- --nocapture
```

```
running 1 test
test history_tests::advance_draw_hold_swap_and_resync ... ok
test result: ok. 1 passed; 0 failed

running 5 tests
test embedded_theta_matches_bench_file_theta ... ok
test move_conversion_matches_simulator_shapes ... ok
test same_position_native_vs_abi ... ok
test snapshot_round_trip ... ok
test two_instances_play_a_whole_game ... ok
test result: ok. 5 passed; 0 failed
```

### 3.1 Whole game through the same ABI (check 2)

`two_instances_play_a_whole_game` creates two `v3_create` handles and plays a full
`v3core::game::run_match`. Every move the ABI returns is checked inside `AbiBot::choose`:

* the piece is the current piece, or the hold piece / next piece when `hold=1`;
* `board.fits(piece, rotation, x, y)`;
* `board.drop_y(piece, rotation, x, y) == y` (a grounded placement);
* the placement round-trips through the simulator coordinate conversion (`from_sim`).

Result:

```
whole game: winner Some(1) time 20500 ms pieces [52, 46] sent [6, 31] max_ren [4, 12] in 27.91s
```

Side 1 wins at 20.5 s of simulated time; both sides sent garbage; max REN 4 and 12. The game
ends by top-out, not by the time cap. (Wall time is machine-dependent; earlier runs took
9-22 s for the same deterministic game.)

### 3.2 Same-position check (check 4)

For each fixed position the test builds the **native** bot with real bench code -
`bench::switch::make_switch("own10#theta=../runs/tune5/theta_snap_0850.json;ren=20", 600, 99,
None, 20)` - and compares its move with the move that goes through `v3_create`/`v3_analyze`
(embedded theta, binary wire format, simulator coordinates).

| position | native bot | ABI path |
|---|---|---|
| `empty` (empty board, T, `[I,L,J,S,Z]`, no hold, ren -1) | `T hold=0 rot=0 x=8 y=39` | same |
| `stack-midgame` (replay frame 21, S, hold Z, incoming 4, opponent board) | `S hold=0 rot=0 x=5 y=39` | same |
| `ren-midgame` (replay frame 33, Z, hold T, ren 3, incoming 5) | `T hold=1 rot=1 x=0 y=23` | same |

The two non-empty positions are real decisions from `../replays/ren3/g50064.json`, converted to
v3core's bottom-up rows.

### 3.3 Coordinate conversion (mirrors `executeAiMove`)

`move_conversion_matches_simulator_shapes` checks, for every piece/rotation and several anchors,
that the returned `(x, y, rotation)` - after replaying the simulator's own `getMinoShape_forAI`
tables **and** the `+1` x-offset that `executeAiMove` applies to the I piece - describes exactly
the v3core placement cells (converted to top-down rows). This is the same conversion as Cold
Clear's `simulator_anchor`:

* `x_sim = x_v3 + (I: rot 0/3 -> -1, rot 1/2 -> -2, else 0)`
* `y_sim = 39 - y_v3 + (I: rot 2/3 -> -1, else 0)`
* `rotation` is 0..3 (0 = spawn, 1 = R, 2 = 180, 3 = L)
* board input: the simulator's `board[y]` (row 0 = top) becomes v3core `rows[39-y]` (row 0 =
  bottom); any non-`null` cell is filled.

### 3.4 Theta

`embedded_theta_matches_bench_file_theta` parses the embedded JSON with the same code as
`bench::apply_theta` and compares every weight field with `bench::apply_theta(file)`: identical
(`b2b 37, height -32, top_half -103, ren_root 0` before the spec's `ren=20`).
`snapshot_round_trip` checks the binary codec (also for truncated input).

---

## 4. The worker protocol

`v3-worker.js` accepts exactly the messages `cold-clear-wasm-worker.js` accepts and posts the
messages `player-engine.js` consumes:

### Incoming

| message | handling |
|---|---|
| `analyze` | one full decision. Fields used: `board`, `currentPiece`, `nextQueue`, `holdPiece`, `canHold`, `isB2B`, `ren`, `incoming`, `nodeLimit`, `requestId`, `seed`/`now` (optional), `opponent` (optional). `weights`, `thinkTimeMs`, `background`, `pieces`, `phase`, `averagePieceMs` are accepted but see section 6. |
| `commit` | accepted, nothing to do (no retained search tree; the next snapshot is authoritative). |
| `addNextPiece` | accepted, nothing to do (the next snapshot already has the full visible queue). |
| `reset` | **soft**: keeps the long-lived bot (the simulator sends this on every garbage rise via `invalidateAiSearch`, and a REN plan must survive that). An extra `{type:'reset', hard:true}` is supported for tooling and drops the bot. |
| `pause` / `stop` | accepted, nothing runs in the background. |

### Outgoing

| message | payload |
|---|---|
| `move` | `{type:'move', requestId, piece, hold, rotation, tspin, x, y, inputs:[], inputCount, nodes, depth:0, controllerInputs:null}` - Cold Clear's shape and coordinate convention. `tspin` is `'full'`/`'mini'`/`null` like Cold Clear (the simulator recomputes T-spins itself). |
| `noLegalMove` | `{type:'noLegalMove', requestId, reason:'no-legal-placement'}` (only when the bot finds no legal placement, i.e. spawn blocked). |
| `debug` | `Tree RESET|REUSED (v3 REN AI); node budget=N` (the simulator's debug overlay colours these). |
| `decisionWork` | `{nodesAdded: budget, absoluteLimit: budget, budget: raw nodeLimit}` |
| `nodeCount` | `{count: budget, template:null, shift:0}` |
| `error` | `{message}` on any exception (e.g. malformed snapshot). |

### Snapshot wire format

`v3-wasm.js::v3EncodeSnapshot` builds, and `src/lib.rs::decode_snapshot` parses, a bounds-checked
little-endian buffer:

```
"V3S1" | u32 version=1 | u8 flags(bit0 = opponent present)
player me:  u16 rows[40] (rows[0] = bottom, bit x = column)
            u8 current, u8 next_len, u8 next[next_len], u8 hold,
            u8 can_hold, u8 b2b, i32 ren, u32 incoming, u32 pieces, u32 avg_piece_ms
[player opp: same, when flags bit0 is set]
u32 now_ms | u32 seed
```

`pieces`: the piece counter (`PlayerState::pieces`; the engine only uses it in diagnostic
output). `seed`: only used by the worker when it creates the bot (default `0x5eed1234`); the ABI
ignores it per-call. The JS and Rust encoders were checked to be byte-identical
(`tools/dump_js_snapshots.js` vs `examples/dump_snapshot.rs`).

---

## 5. Switching the simulator to it (check 3)

Copy the three artifacts next to the other workers:

```
copy /Y ai-v3\ds-v3wasm\v3-worker.js  simulator\workers\
copy /Y ai-v3\ds-v3wasm\v3-wasm.js    simulator\workers\
copy /Y ai-v3\ds-v3wasm\v3.wasm       simulator\workers\
```

`v3-worker.js` loads `./v3-wasm.js` and `./v3.wasm` relative to itself, so all three must stay in
the same directory.

### Option A - true drop-in (one line; replaces Cold Clear)

```diff
--- a/simulator/app/player-engine.js
+++ b/simulator/app/player-engine.js
@@ -15,4 +15,4 @@
         if (this.isAi) {
             this.aiWorker = new Worker(this.aiModel === 'ga-v1'
                 ? './simulator/workers/ga-worker.js?v=ga-v1-pages'
-                : './simulator/workers/cold-clear-wasm-worker.js?v=search-draws-v4');
+                : './simulator/workers/v3-worker.js?v=v3-1');
```

No other change is needed: the model dropdown still says "Cold Clear", but the worker behind it
is the v3 AI.

### Option B - add a `v3` model next to Cold Clear

`runtime-config.js` (the dropdown is generated from this object), diff:

```diff
--- a/simulator/app/runtime-config.js
+++ b/simulator/app/runtime-config.js
@@ -29,4 +29,10 @@
         description: '相手の盤面・HOLD・見えるNEXTを参照する学習個体。2P対戦専用。',
         requiresOpponent: true
-    })
+    }),
+    'v3': Object.freeze({
+        id: 'v3',
+        name: 'v3 REN AI',
+        shortName: 'v3 REN',
+        description: '4ワイドREN積み＋REN実行（own10, tuned theta）'
+    })
 });
```

`player-engine.js`, diff:

```diff
--- a/simulator/app/player-engine.js
+++ b/simulator/app/player-engine.js
@@ -15,4 +15,6 @@
         if (this.isAi) {
             this.aiWorker = new Worker(this.aiModel === 'ga-v1'
                 ? './simulator/workers/ga-worker.js?v=ga-v1-pages'
+                : this.aiModel === 'v3'
+                    ? './simulator/workers/v3-worker.js?v=v3-1'
                 : './simulator/workers/cold-clear-wasm-worker.js?v=search-draws-v4');
```

### Optional - let the bot see the opponent

`player-engine.js` only attaches the opponent snapshot for `ga-v1`. The v3 bot runs without it
(empty opponent board), but the opponent-aware REN trigger works better with it:

```diff
--- a/simulator/app/player-engine.js
+++ b/simulator/app/player-engine.js
@@ -1206,3 +1206,3 @@
-        if (this.aiModel === 'ga-v1' && this.opponent) {
+        if ((this.aiModel === 'ga-v1' || this.aiModel === 'v3') && this.opponent) {
             const nowMs = Math.max(0, performance.now() - gameStartTime);
             aiWorkerStartPayload.opponent = this.aiPlayerSnapshot(this.opponent, nowMs);
```

`aiPlayerSnapshot` already returns `board, currentPiece, nextQueue, holdPiece, canHold, isB2B,
ren, incoming, phase, pieces, averagePieceMs`; the encoder accepts exactly those fields (and
`incoming` as either a number or the packet array). Without the hunk the worker falls back to an
empty opponent, as required by the brief.

None of these diffs are applied. They are not in `proposed.patch` either: that file is for
changes outside `ds-v3wasm/` other than this integration step; the copy + diff above is the
integration step.

### test.html

`test.html` is deliberately tiny: it loads `./v3-worker.js`, posts one `analyze` for an empty
board with `queue [I,L,J,S,Z]`, prints every reply (`debug`, `decisionWork`, `nodeCount`,
`move`), then fetches `positions.json` and re-checks the 3 fixed positions (a fresh Worker per
position, expected moves generated from the native bot) and prints `PASS`/`FAIL`.
It must be served over HTTP (`python -m http.server` from the repo root, then open
`/ai-v3/ds-v3wasm/test.html`); `file://` cannot fetch `v3.wasm`.

**Verification here:** Chrome/Edge cannot be started in this session (the sandbox denies the
named pipes Chromium's Mojo needs: `FATAL ... platform_channel.cc Check failed ...`), so I could
not literally open the page. Instead I ran the **real** `v3-worker.js` + `v3-wasm.js` +
`v3.wasm` under Node 24 (V8) with a worker-global shim (`tools/node_check.js`, in-process `vm`
contexts, `importScripts` emulated). This executes the same worker code path, the same wasm and
the same encoder:

```
empty-board analyze:
  <- {"type":"debug","message":"Tree RESET (v3 REN AI); node budget=10000"}
  <- {"type":"decisionWork","nodesAdded":10000,"absoluteLimit":10000,"budget":120000}
  <- {"type":"nodeCount","count":10000,"template":null,"shift":0}
  <- {"type":"move","requestId":1,"piece":"T","hold":false,"rotation":0,"tspin":null,"x":8,"y":39,"inputs":[],"inputCount":5,"nodes":10000,"depth":0,"controllerInputs":null} (248 ms)
  OK: matches the native bot
empty: got T,0,0,8,39 want T,0,0,8,39 (242 ms) nodes 10000
stack-midgame: got S,0,0,5,39 want S,0,0,5,39 (83 ms) nodes 10000
ren-midgame: got T,1,1,0,23 want T,1,1,0,23 (73 ms) nodes 10000
sequence analyze#1: move T,0,0,8,39
sequence commit: ok
sequence addNextPiece: ok
sequence analyze#2 (same worker): move T,0,3,2,27
sequence reset (soft): ok
sequence analyze#3 after soft reset: move T,1,1,0,23
sequence reset (hard): ok
sequence analyze#4 after hard reset: move T,0,0,8,39
ALL OK
```

The first empty-board analyze (the exact one `test.html` sends) takes ~80-260 ms in V8; the three
positions 27-89 ms. The first decision of a game creates the bot (theta parse + construct); later
ones only search.

---

## 6. Differences from the Cold Clear worker

Protocol-visible differences:

1. **Search lifetime.** Cold Clear keeps a DAG and re-roots it on `commit`; v3 rebuilds the search
   from the snapshot on every `analyze`. `commit`/`addNextPiece` are therefore no-ops, and there
   is no background "thinking ahead" (no `setTimeout` loop, no background node growth). The bot
   object itself is long-lived because the switch/REN policy carries counters (decision index,
   mode, REN state).
2. **`reset` is soft** (see section 4). Cold Clear destroys its tree there; v3 must not, because
   the simulator sends `reset` on every garbage rise. A new game gets a new `Player` and therefore
   a new Worker in the simulator (`bootstrap.js`), so the soft reset is safe. `hard:true` is an
   extension for test tooling.
3. **`weights` is ignored.** The bot's weights are the tuned theta compiled into the module.
   Consequently the simulator's "ban perfect clear" (`perfect_clear = -999`) and the weights UI
   have no effect on this worker.
4. **Node budget.** `nodeLimit` is mapped to the v3 search budget as
   `clamp(round(nodeLimit / 12), 1000, 10000)`, default 10000 (the tuned `own10` budget). The
   simulator's default 120000 therefore runs the bot at exactly 10000 nodes. `thinkTimeMs` is not
   used (the search is not interruptible); the simulator's `decisionWaitMs` simply becomes 0 when
   a decision takes longer than `aiThinkTime`.
5. **Garbage.** The snapshot sends one number (`pendingGarbage + queued lines`); it is treated as
   *confirmed* garbage (`pending`), the conservative reading (it rises at the next lock). The
   individual packet timings are not available to the worker.
6. **Opponent.** Optional as described in section 5; when absent an empty opponent board is used.
7. **`canHold`.** `v3core::game::PlayerState` has no `can_hold` flag (the native engine allows
   holding every piece). When the snapshot says `canHold:false`, the worker passes
   `hold = Some(current)` to the engine, which makes the hold branch a no-op (`alt == cur`), so
   only plain placements are considered. This avoids the simulator's "AI returned a hold while
   hold is disabled" stall. A proper core fix is sketched in section 7.3.
8. **Piece history.** The snapshot only has the visible window (current + preview); the v3 search
   wants the current 7-bag mask. The worker maintains the drawn-piece history itself: the first
   snapshot seeds it (`current + queue`), and each later snapshot is expected to be the previous
   window shifted by one piece; the new preview is appended. A HOLD *swap* (non-empty hold slot)
   replaces the current piece without drawing anything, which is recognised by the unchanged
   queue, so the history does not grow. If the window is not a valid successor (custom sequence,
   preview length change) it resynchronises to the window. Covered by the
   `history_tests::advance_draw_hold_swap_and_resync` unit test.
9. **Move extras.** `inputs` is `[]` (v3 has an input *count*, not a key sequence); `inputCount`
   carries it. `depth` is 0, `nodes` is the configured node budget, `controllerInputs` is null.
   `player-engine.js` uses none of these for v3.
10. **`averagePieceMs` / `pieces` / `now`** are not in the simulator's `analyze` payload. The
    worker therefore uses no per-piece history (the bot falls back to its 250 ms default for the
    opponent-forecast horizon) and an internal decision counter for `now` unless the snapshot
    provides `now`.

---

## 7. Things outside this folder - `proposed.patch`

### 7.1 REQUIRED: `core/src/ccsearch.rs` is broken on 32-bit targets

`key_s` (the SipHash transposition key) stores `usize` values in fixed 8-byte slots:

```rust
buf[0..8].copy_from_slice(&40usize.to_ne_bytes());   // 4 bytes on wasm32 -> panic
...
buf[n..n + 8].copy_from_slice(&0isize.to_ne_bytes());
buf[n..n + 8].copy_from_slice(&1isize.to_ne_bytes());
buf[n..n + 8].copy_from_slice(&ql.to_ne_bytes());
```

On `wasm32-unknown-unknown` `usize` is 4 bytes, so the first search expansion panicked:

```
RuntimeError: unreachable
  ... core::slice::copy_from_slice_impl::len_mismatch_fail
  ... v3core::ccsearch::CcSearch::make_children
```

`cargo check` passes (it is not a type error), so the brief's "already passes" check does not
catch it. The fix (in `proposed.patch`) changes the four values to `u64`/`i64`; on 64-bit targets
the encoded bytes - and therefore the hash values and all native results - are unchanged.

Because `../core` may not be edited, `vendor/v3core/` is a snapshot of `../core/src` (`lib.rs`
and the 15 modules). A file-by-file SHA-256 comparison shows that **only** `ccsearch.rs`
differs, in exactly those four lines. `vendor/bench/` is a pristine snapshot of
`../bench/src/lib.rs`.

The snapshot also makes the deliverable reproducible: the parent tree changed *during this
session* (`../bench/src/lib.rs` gained `Switch::force: Vec<u32>` and `BranchInfo::xf` at
2026-12-09 02:09, which broke a clean build). The snapshot is the revision the reported tests and
`v3.wasm` were built from. `src/lib.rs` sets the snapshot's `force: Vec::new()`, which behaves
exactly like the pre-`force` revision for the brief's spec (the new field only forces stacking at
listed decision indices).

After applying `proposed.patch` to `../core` and `../bench`, the vendored shims can be dropped and
`Cargo.toml` can use the real crates again:

```toml
v3core = { path = "../core" }
bench  = { path = "../bench", default-features = false }
```

### 7.2 `bench::make_bot` does not accept the brief's spec

`bench::make_bot` only parses `cc`, `own`, `beam`, `nn`; the `switch:...` spec is parsed inside
`bench/src/bin/replay.rs`. Calling `bench::make_bot("switch:600:99:-1:20|own10#...")` panics with
`unknown bot switch:600:99:-1:20|own10#...`. `proposed.patch` adds the same branch to
`make_bot`, so the brief's literal call works.

`bench::apply_theta` is also file-only. `proposed.patch` accepts inline JSON when the value
starts with `[`/`{`, so the spec can be written
`switch:...|own10#theta=[37.47,...];ren=20` in a wasm host. I verified the patched bench path
against the current snapshot (37,750-byte `bench/src/lib.rs`) by compiling the patched file in a
throw-away crate: it built `switch(own10k)` and returned `T rot 0 x 8 y 39` for the empty
position - the same move as the ABI.

Until that patch is applied, `src/lib.rs` builds the same bot itself from
`bench::switch::{stacker, renner, Switch}` and applies the embedded theta with a local copy of
`apply_theta`. `same_position_native_vs_abi` proves that this equals the real
`bench::switch::make_switch(...theta=<file>...)` bot.

### 7.3 `PlayerState::can_hold` (not needed, but cleaner)

`PlayerState` has no `can_hold` field, hence the workaround in section 6.7. A cleaner fix would
add `pub can_hold: bool` to `PlayerState` and have `root_from_view`/`make_children` skip the hold
branch when it is false. I did not include it in `proposed.patch` because it touches more code
(the search node `S` is `Copy` and would need the flag threaded through) and the workaround is
sufficient.

No public constructor was needed for `PlayerState`: it is built with
`PlayerState::new(seed, preview)` and its public fields are overwritten. The private `bag` field
is not read by the bot: `ccsearch::root_from_view` derives the current bag mask from `me.seen`,
and `ren`/`features` use the queue and hold. `seen` is maintained by the worker (section 6.8).

---

## 8. Open problems / limitations

1. **Browser verification.** I could not launch Chromium in this session (the sandbox denies the
   named pipes it needs), so `test.html` was not opened in a real browser here. Its exact worker
   code and encoder were executed under Node/V8 (section 5) and its script parses; the remaining
   risk is browser-only plumbing (Worker fetch/`importScripts` paths), which mirrors the Cold
   Clear worker 1:1.
2. **Speed.** A 10k-node v3 decision takes ~30-260 ms in V8 here (first decision slower). The
   simulator is not blocked (it is a Worker), and `decisionWaitMs` collapses to 0 when the search
   is slower than `aiThinkTime`, so the game simply runs at the search speed. On slower machines
   the effective piece time can be noticeably above the configured one. Lowering the cap in
   `v3-worker.js` (`V3_MAX_NODES`) trades strength for speed.
3. **No time-budgeted search.** `thinkTimeMs` is ignored; the search cannot be interrupted
   mid-decision. A `reset` or `pause` sent during a decision is processed after it finishes (the
   simulator's `requestId` check discards stale moves).
4. **Fidelity of the trigger forecast.** The bot's opponent-attack forecast
   (`bench::switch::opp_forecast`) builds its own bot from `V3_OSIM_SPEC`; its default spec
   contains `theta=<file>`, which is unreadable in wasm. `src/lib.rs` pins `V3_OSIM_SPEC=2`, so
   native and wasm both use default forecast weights. This is a small deviation from the tuned
   replays (the *played* move's weights are the tuned theta). Applying `proposed.patch` (inline
   theta) and setting `V3_OSIM_SPEC` to an inline-theta spec would restore it.
5. **`canHold` workaround.** When `canHold:false` the engine is told the hold slot contains the
   current piece; hold-related REN features are then slightly off for that one decision (6.7).
6. **Bot recreation on budget change.** If `nodeLimit` changes during a game, the worker
   recreates the bot and loses the switch/REN mode counters. `nodeLimit` is a settings constant in
   practice.
7. **T-spin accounting.** The bot returns its own `spin`, but the simulator recomputes T-spins
   from the executed input path; if its pathfinder does not end on a rotation, the simulator may
   score a placement differently from the v3 search's expectation. This affects scoring/attack,
   never legality.
8. **Seen history assumption.** The bag mask is reconstructed from the visible-window shifts; a
   custom queue (`knownCustomSequence`) or a changed preview count causes a resynchronisation
   (the mask then assumes the window is a fresh bag prefix for that decision).
9. **`proposed.patch` must be applied for a clean tree.** As delivered, the required core fix
   lives in `vendor/v3core`; the parent `core/` is untouched, so any *other* tool that compiles
   `core` for a 32-bit target will still hit the panic until the patch is applied.

---

## Appendix - ABI reference

Exports (`v3.wasm`):

```c
u32  v3_abi_version(void);                  // 1
u32  v3_move_size(void);                    // 28
u8*  v3_alloc(u32 size);
void v3_dealloc(u8* ptr, u32 size);
V3Bot* v3_create(u32 nodes, u32 seed);      // 0 on allocation failure
void v3_destroy(V3Bot*);
void v3_reset(V3Bot*);
u32  v3_analyze(V3Bot*, const u8* snap, u32 len, V3Move* out); // 1 move, 0 none, 2 bad snapshot
u32  v3_commit(V3Bot*);                     // always 1 (no retained tree)
u32  v3_add_next_piece(V3Bot*, u8 piece);   // always 1 (the queue is in the snapshot)
u32  v3_node_count(V3Bot*);                 // node budget of the last decision
```

```c
typedef struct { u32 status; u8 piece; u8 hold; u8 rotation; u8 tspin;
                 i32 x; i32 y; u32 nodes; u32 depth; u32 input_count; } V3Move; // 28 bytes
```

`piece` is an ASCII tetromino letter, `hold` 0/1, `rotation` 0..3, `tspin` 0/1/2,
`x`/`y` in the simulator's top-down coordinates (section 3.3).
