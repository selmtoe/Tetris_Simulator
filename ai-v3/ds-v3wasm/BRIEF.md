# Task: run the ai-v3 REN AI inside the browser simulator as a Web Worker

Work ONLY inside this folder (`ai-v3/ds-v3wasm/`). Do not edit, move or delete any file outside it.
No git commands. No GPU. Do not touch anything under `%LOCALAPPDATA%\PPTLab` or any secrets/cookies files.
If something outside this folder must change, write it as a unified diff in `proposed.patch` and explain why in results.md.

## Goal
The simulator (`../../simulator/`) plays Cold Clear through a Web Worker:
`../../simulator/workers/cold-clear-wasm-worker.js` + `cold-clear-wasm.js` + `cold-clear.wasm`
(Rust side: `../../simulator/cold-clear-wasm/src/lib.rs`; the worker is created in
`../../simulator/app/player-engine.js` line ~16). Read those files first.

Build a drop-in replacement worker that runs **our** AI instead:
- `v3-worker.js` (same message protocol as cold-clear-wasm-worker.js: same incoming message types and
  fields, same outgoing message types and result format, so the simulator only has to point at a different file),
- `v3-wasm.js` (loader, like cold-clear-wasm.js),
- `v3.wasm` (built from a new Rust crate in this folder, `cdylib`, target `wasm32-unknown-unknown`).

## Our AI
- Crates: `../core` (v3core) and `../bench` (library). Use `bench` with `default-features = false`
  (the Cold Clear bridge is behind feature `cc`; `cargo check -p bench --lib --no-default-features --target wasm32-unknown-unknown` already passes).
- The bot = `bench::make_bot(spec)` with spec
  `switch:600:99:-1:20|own10#theta=runs/tune5/theta_snap_0850.json;ren=20`
  (switch = normal play + forced 4-wide REN stacking + REN executor; it implements `v3core::game::Bot`,
  `choose(&View) -> Option<Move>`). `theta=` currently reads a file path: in wasm there is no file system,
  so embed `../runs/tune5/theta_snap_0850.json` with `include_str!` and find a way to apply it
  (patch proposal if a small change in bench is needed, e.g. accept inline JSON).
- Settings: in wasm there are no environment variables. All settings are read through `v3core::cfg::var`;
  set them in-process with `v3core::cfg::set(key, Some(value))` before creating the bot:
  `V3_TIMECAP=600000 V3_REND=0.5 V3_TRIG_GAP=10 V3_TRIG_MIN=0 V3_RETRIG=1 V3_HOLEFLOOR=1 V3_DEFICIT=150 V3_FLAT=1 V3_MAXH=20 V3_TRIG=2 V3_WELL=3 V3_OSIM_MAX=6`
- The bot needs a `View { me, opp, now }` with both players' `PlayerState` (board, current, queue, hold, b2b, ren,
  pending/incoming garbage, last_pieces_ms, seen pieces). Find what the simulator's snapshot already sends.
  If the opponent's state is missing, accept an optional `opponent` object in the snapshot (document exact fields)
  and fall back to an empty opponent when absent. Note PlayerState has a private `bag` field: see how to build one
  (constructor in `../core/src/game.rs`); propose a small public constructor in proposed.patch if needed.
- Coordinates: check carefully how the simulator's board rows/columns map to v3core's `Board` (rows[y] bit x, y=0 bottom)
  and how moves (piece, rotation, x, y, hold, spin) must be returned. Cold Clear's bridge does the same conversion; copy its logic.
- Node budget: map the snapshot's node limit to the bot's node count if practical (default 10k per move).

## Checks (must pass, report outputs in results.md)
1. `cargo build --release --target wasm32-unknown-unknown` in this folder (give the crate its own empty `[workspace]`
   table so it is not part of ../Cargo.toml). Report wasm size.
2. A native `cargo test` that drives the same ABI functions through a whole game: two instances of the bot playing
   each other with `v3core::game` (or a simple loop), checking every returned move is legal and the game ends.
3. A tiny `test.html` that loads v3-worker.js, sends one `analyze` for an empty board with a preview queue, and prints
   the reply (I will open it in a browser; you cannot).
4. Same-position check: for 3 fixed positions, the native bot (bench::make_bot, same settings) and the ABI path return the same move.

Write `results.md`: what you built, how the simulator should switch to it (the exact change in player-engine.js, as a diff,
not applied), protocol differences if any, test outputs, open problems.
