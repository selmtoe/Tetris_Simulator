# Task: the longest stall ("wait") route for every placement under Puyo Puyo Tetris lock-down rules

Our AI will get a new root choice: place the same placement but LATER, stalling the falling piece as long as the
rules allow (to wait for the opponent / for a garbage rise). Write the algorithm in Rust that, for a board and a
piece, gives every reachable final placement together with the longest possible time until it locks and the input
route that achieves it.

## The rules (Extended Placement Lock Down, Puyo Puyo Tetris)
- A piece whose bottom touches the floor/blocks ("grounded") does not lock at once: it locks after LOCK_MS (500 ms)
  with no successful move or rotation.
- A successful move (left/right) or rotation resets that timer to 0 again.
- That reset works at most MAX_RESETS (15) times: after the 15th successful move/rotation, the piece locks the
  moment it is grounded (it may still move/rotate while it is in the air; it locks the instant it touches).
- The move/rotation counter resets to 0 when the piece reaches a row LOWER than any row it was on before (its lowest
  y so far). A rotation that kicks the piece up does not reset it unless the lowest row is renewed.
- Gravity: while not grounded the piece falls 1 row every GRAVITY_MS (a parameter; e.g. 1000 ms; 0 = instant).
  Soft drop moves it down 1 row per SOFT_MS (parameter, e.g. 50 ms); hard drop locks at once.
- Inputs take time: one input every INPUT_MS (parameter, e.g. 50 ms; the AI's input interval).
- Frame granularity FRAME_MS (16.67 ms): the simulator advances in frames; a reset must happen at least one frame
  before the timer would reach LOCK_MS (use a safety margin parameter MARGIN_MS, default 34 ms).
- Hold: if the piece we want to place is in HOLD, first stall the CURRENT piece as long as possible anywhere
  (never letting it lock), then press hold (the held piece spawns fresh: new timer, new counter, new lowest row),
  then stall the real piece as long as possible ending in the target placement. Hold can be used once per piece.
- Spawn, SRS rotation with kicks, collision, T-spin detection: exactly as in `../core` (crate `v3core`:
  `movegen.rs`, `piece.rs`, `board.rs`; read them; spawn position and kick tables are there). Also read the
  simulator engine `../../simulator/app/player-engine.js` (read only) for how gravity, soft drop, lock timer and
  rotation work frame by frame, so your model matches it. Where the JS has no 15-reset limit yet, follow the rules
  above (another worker adds them to the simulator now).

## Deliver (a crate here, `[workspace]` empty table at the end of Cargo.toml, `v3core = { path = "../core" }`)
1. `pub struct StallRules { lock_ms, max_resets, gravity_ms, soft_ms, input_ms, frame_ms, margin_ms }`.
2. `pub fn stall_routes(board, piece, hold, queue_next, rules) -> Vec<StallRoute>`: for every final placement
   reachable (same placement set as `v3core::movegen::gen_moves`, incl. spin status), the MAXIMUM time from spawn to
   lock and a route achieving it, plus the minimum-time route for comparison. `StallRoute { placement, used_hold,
   lock_at_ms, steps: Vec<Step> }`, `Step { at_ms: u32 /* from the moment the piece spawns */, action }`, action in
   `L, R, CW, CCW, SOFT1 (one row down), HOLD, HARD`. Search over states (x, y, rot, lowest_y, resets_used, grounded,
   time) — think about the structure: the long stall descends row by row, spending up to 15 resets (~15 x 0.5 s)
   on each new lowest row; make it exact and fast (aim < 5 ms per piece for all placements).
3. A route checker `simulate(board, piece, hold, route, rules) -> Result<(placement, lock_at_ms), String>` that
   replays a route frame by frame with the rules above (independent from the search code) and is used by the tests:
   every returned route must lock exactly at its placement at its lock time, never earlier.
4. Export fixtures for the simulator check: `cargo run --release --bin fixtures` writes `stall-fixtures.json`:
   200 cases (random boards like real games: heights 0..15, garbage rows, all 7 pieces, with/without hold) each with
   the board (rows bottom-up as 10-bit ints), piece, hold, rules, and for 3 placements per case the max-stall route
   (steps) and the expected placement and lock time.
5. Tests + a benchmark, and `results.md` (Japanese, short): the algorithm, typical max stall times, speed.

## Rules for you
- Work ONLY inside this folder (everything else read-only). No git. No GPU. No servers, no PPT Lab.
- Rust: `%USERPROFILE%\.cargo\bin\cargo.exe` (stable, msvc). Do not read code under `third_party/`.
