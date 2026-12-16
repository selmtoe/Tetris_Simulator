# Task: Puyo Puyo Tetris lock-down rules in the browser simulator, a stall-route executor for the AI, and a check page

The simulator engine is `../../simulator/app/player-engine.js` (with `runtime-config.js`, `settings.js`,
`virtual-controller.js` in the same folder; `index.html` at `../../index.html`). These files are READ ONLY for you:
copy the ones you change into `./sim/` (same relative names) and change the copies; we merge them afterwards.

## 1. Lock-down rules (Extended Placement Lock Down) as a setting
Today the lock timer resets on every successful move/rotation without limit. Add a setting `lockdownMode`:
`'extended'` (Puyo Puyo Tetris) and `'infinite'` (today's behaviour, keep it bit-identical). Extended:
- A grounded piece locks after `lockDelay` ms (setting exists) with no successful move/rotation.
- A successful move or rotation resets the timer, at most `lockResets` (new setting, default 15) times; after that
  the piece locks the moment it is grounded (it may still move/rotate in the air; it locks the instant it touches).
- The counter resets to 0 when the piece reaches a row lower than its lowest row so far; a rotation kick upward does
  not reset it unless the lowest row is renewed. DAS/ARR moves count once per successful cell moved? -> follow PPT:
  every successful shift counts as one move. Soft drop and gravity falls are not moves. Hold spawns a fresh piece
  (fresh timer, counter, lowest row).
- Add both settings to the settings UI next to the existing lock delay / gravity settings, persist like the others.
Default: `lockdownMode = 'extended'` only when the user has a finite lockDelay; with the current defaults
(gravity / lockDelay 9999999) nothing changes for human play. Write down every place you touched.

## 2. Stall-route executor for the AI
AI moves are executed from an input list today (find where the AI's move inputs are played: `aiMoveDelay`, the
worker messages in player-engine.js). Add support for a timed route: the worker may return
`route: [{at_ms, action}]` with actions `L, R, CW, CCW, SOFT1, HOLD, HARD` and times measured from the moment the
piece spawned; the engine performs each action at its time (frame accurate: at the first frame with elapsed >=
at_ms) and lets gravity / lock-down run normally in between. Old-style moves must keep working unchanged.

## 3. A check page `./sim/tests/stall-check.html` (+ js)
It loads the (copied) engine files, builds a player on a given board with a given piece/hold, runs the engine with
a FIXED frame step (16.67 ms, no requestAnimationFrame, no rendering needed; stub what the engine needs) under the
extended rules with the case's rules (lockDelay, lockResets, gravity, soft drop speed, input interval), executes a
route, and records where and when the piece locked. It reads `stall-fixtures.json` (format: see below; another
worker produces the real file — make your own 10 hand-written cases in the same format to test with) and prints a
table: case, expected placement/lock time, actual, OK/NG, and a summary line `PASS n / N`.
Fixture format (JSON array): `{ "id": str, "board": [10-bit ints, rows bottom-up], "piece": "T", "hold": null|"I",
"rules": {"lock_ms":500,"max_resets":15,"gravity_ms":1000,"soft_ms":50,"input_ms":50,"frame_ms":16.67,"margin_ms":34},
"routes": [{"placement": {"piece":"T","rot":0..3,"x":int,"y":int,"spin":"none|mini|full"}, "used_hold": bool,
"lock_at_ms": number, "steps": [{"at_ms": number, "action": "L"}]}] }`. Use the coordinate conventions of
`../core/src/movegen.rs` / `board.rs` (x = column of the piece centre as in v3core, y from the bottom) and write the
conversion to the simulator's coordinates in one clearly named function (read v3core's `piece.rs` to match).
Lock time tolerance: +-1 frame.

## Deliver
`./sim/...` changed copies, the check page, `results.md` (Japanese, short): what changed where, how the executor
works, how to run the check page (open it from a local file in a browser), known limits.

## Rules for you
- Work ONLY inside this folder (everything else read-only). No git. No servers, no PPT Lab, no deploy.
- You cannot run a browser; keep the check page simple and deterministic so a human can open it and read PASS/FAIL.
