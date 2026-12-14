# ppt2bot — ai-v3 plays Puyo Puyo Tetris 2 (Steam)

The production ai-v3 Switch bot (normal play + forced 4-wide REN stacking + REN executor,
the same settings as the web simulator) driving the real Steam game
`PuyoPuyoTetris2.exe` (v1.0.0.1, x64) through memory reads and a virtual Xbox 360 pad.

```
PPT2 memory ──ppt2.py──► ppt2_bot.py ──stdin/stdout──► ppt2bot.exe (this crate)
   (board, piece, queue,        │   ▲                       think: placement
    hold, combo, b2b,           │   └──────────────────────  path : input ops
    garbage, opponent)          ▼
                         padctl.exe (SCP virtual pad) ──► game
```

* `ai-v3/ppt2bot/` (this crate): the AI server.
* `C:\Users\hirom\Documents\AI-Agent-Workspace\ppt-re\ppt2_bot.py`: the game driver
  (uses `ppt2.py`, `ppt2_sync.py`, `pad.py`/`padctl.exe`, `drive.py` from the same folder).

## Run

1. Build the server (its own target dir, so `ai-v3/target` is never touched):

   ```powershell
   cd "C:\Users\hirom\Documents\tetris ai\ai-v3\ppt2bot"; $env:CARGO_TARGET_DIR="$PWD\target"; cargo build --release --features cc
   ```

2. Start PPT2 and enter an **offline** mode (Marathon, or vs CPU with player 1 as Tetris).
   Never use it online against people.

3. Run the driver (it brings the game window to the front; the game only runs while it has focus):

   ```powershell
   cd C:\Users\hirom\Documents\AI-Agent-Workspace\ppt-re; python ppt2_bot.py --auto-continue
   ```

   Options: `--player 0` (which player slot is ours), `--nodes 30000` (search nodes per move),
   `--pieces N` / `--seconds N` (stop after), `--verbose` (print the board at each decision),
   `--auto-continue` (press A on result / continue screens so Marathon restarts by itself),
   `--log file` (default `ppt2_bot.log`), `--no-prethink`, `--debug-garbage` (log the garbage
   meter / garbage rows), `--keep-pad`. Ctrl+C stops it. The log has one line per piece and an
   `== round end` line per finished round (both stack heights, WIN/LOSS).
   vs CPU: ひとりで → VS → ワンプレイ, 2 players, player 1 = Tetris, COM = Tetris (level via
   ハンデせってい, Down raises it). Start the driver on the VS setup screen with the cursor on
   ゲームスタート and `--auto-continue`; it starts and continues matches by itself.
   When the driver exits it unplugs the virtual pad; the game then shows
   "デバイスとの接続が切断されました" and pauses. That is expected.

## GUI (recommended)

`C:\Users\hirom\Documents\AI-Agent-Workspace\ppt-re\ppt2_gui.pyw` (double-click) or
`python ppt2_gui.py` in that folder. A small always-on-top control panel:

* **仮想コントローラー**: connect / disconnect the virtual pads (1P = SCP slot 4, 2P = slot 3; measured
  in みんなで → VS) and drive menus with ← ↑ ↓ → A B START LB on the chosen pad.
* **AI**: per player `ai-v3` / `Cold Clear` / `なし`, node budget, and **操作速度 %** (slider, live).
  100 % = one input every 2 frames (the game's limit); lower values only lengthen the gap between
  inputs (no extra wait after the spawn).
* **▶ 開始 / ■ 停止 (F9)**, **一時停止 / 再開 (F10)**: global hotkeys, usable while the game has the
  focus. While paused the AI releases the pad, so a person can take over.
* 自動で続行 (A on result screens, only within 60 s after the AI's last piece and never before the
  first one, so it cannot walk through the main menu), 先読み, ゲームを前面に保つ.
* Table per player: pieces, PPS, mode, REN, wins–losses, pre-think hit rate; log (also written to
  `ppt2_gui_1p.log` / `ppt2_gui_2p.log`).

**ai-v3 vs Cold Clear**: みんなで → VS → ワンプレイ, にんずう 1P = pad, 2P = pad, 3P/4P OFF, both Tetris
(ノーマルA). In the GUI set 2P to `Cold Clear`, connect 1P and 2P, press A on ゲームスタート, ▶ 開始.
Needs the exe built with `--features cc` (the GUI's "AI をビルド" does that). Cold Clear comes from
`ccbridge` (benchmark-only bridge, not distributed).

## Server protocol (`ppt2bot.exe`, one line per command)

| command | answer |
|---|---|
| `think <me> [opp <opp>] now <ms>` | `move <hold> <piece> <rot> <x> <y> <spin> <ms> <mode>` or `none` |
| `path <rows> <piece> <x> <y> <rot> <tx> <ty> <trot> <tspin>` | `path op:x,y,r ...`, `alt <x> <y> <r> op:x,y,r ...` or `nopath` |
| `reset <seed>` | `ok` |
| `quit` | — |

A player is `<rows> <cur> <queue> <hold> <canhold> <b2b> <ren> <incoming>`: `rows` = 40
comma-separated row masks, bottom row first, bit x = column x; pieces as letters `IOTLJSZ`;
`queue`/`hold` `-` when empty; `ren` -1 = no combo. `spin` 0/1/2 = none/mini/full.
`path` is a Dijkstra over (x, y, rot, last-was-rotation) with the core's SRS kicks; ops are
`L R CW CCW SD` (soft drop to the floor), the hard drop is implied, each op carries the state
expected after it. The target must be reached with the same spin status (a T-spin path ends
with the rotation, a non-spin T never ends with a rotation into a 3-corner slot).
When the target is no longer reachable (the piece already fell past it), `alt` returns the best
reachable lock instead (simple holes/bumpiness/height score) with its path.

Bot = `bench::switch::make_switch("own30#theta=runs/tune5/theta_snap_0850.json;ren=20", 600, 99, None, 20)`
plus the simulator's `SETTINGS` (copied in `src/bot.rs`; the REN-start predictor
`models/oracle_pred_r1.txt`, the abort model `models/abort_a1.txt` and the theta are embedded with
`include_str!`). An environment variable of the same name overrides a setting.
`PPT2BOT_NODES` sets the node budget (default 120000, the simulator's default).
`PPT2BOT_BOT` picks the brain: `v3` (default) or `ccN` (Cold Clear with N thousand nodes, e.g.
`cc30` ≈ 150 ms per move; needs `--features cc`). The driver's `--bot` sets it.

It does not depend on `ds-v3wasm` on purpose: that crate builds `Switch` with a struct literal and
breaks whenever bench adds a field; `make_switch` follows bench.

## Game ↔ core mapping (verified)

* **Piece ids**: `0=S 1=Z 2=J 3=L 4=T 5=O 6=I` (from the colours of locked pieces on the live
  board; HANDOFF-AI.md's "2=L 3=J" is wrong; this is the MisaMino/Zetris order).
* **Piece position**: PPT2's `(u8 piece+12, u8 piece+16, u8 piece+24)` is exactly v3core's
  `(x, y, rot)` (SRS centre, y up, rot 0..3 clockwise) for every piece, I and O included.
  Derived from Zetris' `piecedefs` + `fixInput` (`x-1`, `24-(23-raw)` box origin, O/I offsets) and
  confirmed live: spawn is `(4, 19, 0)`, the same as `movegen::spawn`.
* **Piece type**: use `u8 piece+8`. `current_piece()` (`[96,160,312,280]`) lags one frame
  behind a spawn; deciding on it made the first test run play the wrong piece half the time.
* **New piece**: the piece struct (`playerMain+7360`) is a new allocation for every piece (spawn or
  hold), so its address changing is the new-piece signal. `dropped` (+28) is 1 for ~6 frames after a
  lock.
* **Board**: `cell(c, r)`, r = 0 bottom, 28 rows. Measured: **the falling piece and the ghost are
  not in the board array** (empty board while an O falls from y 19 to 12). The "25 − piece.y" rule
  is Zetris' `baseBoardHeight`, used only for its T-spin-mini check / `BoardHeight`, not to cut the
  board. ai.py's "tower" (heights 20,20,20…) therefore did not come from ghost cells; this bot
  never saw it (likely causes there: the lagging piece type and a topped-out board). The driver still (a) drops the active piece's cells if they
  appear and (b) removes full rows (line-clear animation frames) before sending the board.
* **combo** (`playerMain+7396`) counts consecutive clears (1 after the first clear), so
  `ren = combo − 1` (the game's "n REN" banner = our ren n). **b2b** (+7397) non-zero = active.
* **Incoming garbage**: `i32(i64(playerBase+176) + 96)` (swap mode: `+132` and `+168`), as in Zetris.
* **Buttons**: A = CCW, B = CW, D-pad Left/Right move, Up = hard drop, Down = soft drop,
  LB = hold.

## Execution (closed loop)

Every game frame (60 Hz counter, `ppt2_sync.FrameSync`):

1. New piece → read state (+ the opponent's when slot 1−player is a Tetris player) → `think`.
2. If the move holds: press LB until the piece struct changes.
3. `path` from the piece's actual `(x, y, rot)` to the placement. Each op's button is pressed until
   the game's x / rotation / y equals the op's expected state; a button is never pressed in two
   consecutive frames (so every press is one tap, no DAS/ARR modelling; soft drop is held).
4. Gravity or a kick that differs from the plan → `path` again from the actual state. An op that
   does not complete in 12 frames → re-plan.
5. Before the hard drop the landing cells are compared with the planned cells; on a mismatch it
   re-plans (up to 40 frames), then drops anyway.
6. **Pre-think**: while a piece is being moved, a second thread already asks `think` for the next
   piece on the predicted board (planned lock applied, queue advanced; the new last preview piece
   comes from the bag in memory, `u8 pm+6908+4*i`, `i = u8 pm+7392 .. 14`). At spawn the prediction
   is used only if the real state token is byte-identical (≈97 % of pieces); otherwise it thinks
   again. This removes the think delay at high gravity.
7. A piece whose state does not change for 180 frames (result/WINNER screen with a stale piece) is
   treated as idle; a new game is detected (empty board after idle) and the bot is `reset`.

## Verified (2026-12-14, this PC)

| check | result |
|---|---|
| `ppt2.py` returns a correct board in a live Marathon game | yes (pieces and colours match the screen) |
| `pad.set(A)` / B rotate, Left/Right move, Up hard-drops, LB holds | yes (closed loop reaches every target) |
| board rule ("25 − piece.y") | not needed: the array holds only the stack (see above); decisions are sane |
| AI places full pieces in Marathon | yes — see results below |
| vs CPU (中辛 and 激辛) complete matches | yes — see results below |
| `cargo test --release` (path finder: TSD path ends in a rotation, I placement) | pass |

### Results (2026-12-14)

**Marathon** (offline, `--auto-continue`):

| run | length | pieces | notes |
|---|---|---|---|
| 1 (no pre-think) | 500 s | 1072 | normal play, then 4-wide stack → REN cycles (REN of 11–18 pieces); 2 top-outs, both at level ≈13–15 (1–2G) |
| 2 (pre-think) | 600 s | 1433, 3 games | pre-think hit 1393 / miss 37; best score 974,694; 104 lines at level 11 after 2:06; all deaths at high gravity in stack mode |

The Marathon deaths are a speed limit, not bad decisions: at 1–2G the piece falls ~1 row per
frame while the pad can move it only 1 column per 2 frames (tap; DAS is 11 frames, ARR 2), so wide
moves to the REN well fail late in the game (`nopath` 52 times in run 2, all near the end of a game).

**vs CPU** (ひとりで → VS → ワンプレイ, we = りんご Tetris, COM1 = ティ Tetris, WIN数 2,
hard drop ON, hold ON):

| COM level | finished rounds | won | notes |
|---|---|---|---|
| 中辛 | 9 logged (+ earlier unlogged runs: 3/3, 11 rounds / 591 pieces) | 9 | heights at round end: ours 3–17, COM 21–28; COM mostly topped out while we were mid-REN (max REN 11) |
| 激辛 (hardest) | 5 | 5 | 32–65 pieces per round, ours 2–9 high at the end, COM 24–28; mismatch 0 |

The 6th 激辛 round was cut after 14 pieces: the game went into its pause menu, whose cursor still
pointed at キャラクターセレクト from an earlier manual menu change, and `--auto-continue` pressed A
on it. That is a driver/menu artefact, not a lost round. (Avoid it by leaving the pause-menu cursor
on ゲームをつづける.)

Garbage: incoming meter values were seen in vs CPU (e.g. `inc=2`) and garbage rows (cell id 9) were
handled as normal stack; the meter is non-zero only between the attack's arrival and our next lock.

**Same moves as the simulator.** `ppt2bot replay <file> [nodes]` feeds wire snapshots (the simulator's
`V3S1` format; `PPT2BOT_DUMP=<file>` records them from a live game) to the bot in order, like the
simulator's worker. On `ds-v3wasm/tests/corpus_120k.txt` (149 decisions of a 2P game) the native bot and
the simulator's deployed `simulator/workers/ren-ai.wasm` (run with Deno, `v3_analyze`) chose identical
moves on 149/149 at 120k and at 250k nodes.

**Inputs the simulator sends** (fixed 2026-12-14; before, the driver sent wall-clock time): `now` = ms
since the round's first piece (the REN-start predictor uses `now / 1000` as a feature, so epoch time
gave it out-of-range input), the opponent's piece count `p=` and average piece time `a=` (spawn → lock
EWMA 0.75/0.25 from 350 ms, as `player-engine.js` `averagePieceMs`), garbage rows `g=` (cell id > 6).

**New game = new bot.** The simulator gives every game a brand-new Worker (fresh bot, seed 0x5eed1234).
`reset` used to call `Switch::reset`, which keeps `info.starts`, so from the second round on the opening
was judged as a re-stack (`V3_PRED_THR_RE` = 6 instead of `V3_PRED_THR` = 2) and the opening REN
rarely started (runs B/C: 17 of 19 later rounds opened in normal mode). `reset` now builds a new bot;
on 5 empty-board openings the old exe went stack → normal after a reset, the new one stack → stack.

**Search time** (native, quiet CPU, same corpus; avg / p90 / max ms for Normal and Stack decisions):

| nodes | Normal | Stack | all |
|---|---|---|---|
| 30k | 82 / 102 / 114 | 39 / 48 / 76 | 54 |
| 60k | 107 / 146 / 186 | 81 / 105 / 128 | 80 |
| 120k | 164 / 201 / 228 | 156 / 189 / 203 | 115–130 |
| 250k | 277 / 355 / 448 | 288 / 339 / 383 | 231 |
| 350k | 387 / 481 / 520 | 440 / 529 / 603 | 335 |
| 500k | 496 / 626 / 666 | 616 / 791 / 847 | 447 |

At 120k the native build (fat LTO, `target-cpu=native`) is ~1.5× faster than the simulator's wasm
(110 vs 165 ms/decision, same moves). Pre-thinking hides the search behind the previous piece's
inputs + the game's 116 ms spawn delay (~300 ms), so **120k (the simulator's default) never makes the
piece wait; 250k fits on average but its p90 decisions wait ~50–150 ms; 500k+ waits every piece.**
Training (bench) uses 30k (`own30`); the simulator and the abort model's check use 120k.

**Training-equivalent speed.** bench charges 50 ms per input (hard drop and hold included), 50 ms per
soft-drop row, 750 ms per line clear and no spawn delay. PPT2 at 100 % is one input per 2 frames (33 ms);
**67 % = one input per 3 frames = 50 ms**, the same input interval (the GUI has a 67 % button). The pace is
dominated by the game's spawn delay and line-clear animation, so PPS hardly changes (1.6–1.8 at both).

**ai-v3 (1P) vs Cold Clear 30k (2P)**, みんなで VS (rounds = finished rounds):

| run | ai-v3 nodes | speed (both) | driver | rounds ai-v3 – CC |
|---|---|---|---|---|
| 0 | 30k | 100 % | old (epoch `now`) | 1 – 6 (5.5 min) |
| A | 30k | 67 % | fixed | 0 – 1 (10 min, one long round) |
| B | 120k | 67 % | fixed | **4 – 0** (15 min) |
| C | 120k | 100 % | fixed | **4 – 2** (15 min) |

So with the simulator's inputs and node budget ai-v3 beats Cold Clear 30k (8 – 2 over B + C); the speed
setting (67 % vs 100 %) made little difference. Small samples (one heavy CPU benchmark was running).

**Hesitation on screen** (run C, 1,774 ai-v3 decisions): the spawn → first input wait is 0 ms for the
median piece, ≥ 100 ms for 15 % and ≥ 300 ms for 4 %. These are pre-think misses (garbage or an
unexpected state; the bot then searches from scratch) and pre-thinks that were not finished, both made
longer by CPU load (a 22-thread benchmark ran at 100 % CPU; 120k then takes 300–500 ms instead of ~110).
The game's own 60 Hz counter showed no dropped frames. The driver's frame wait used to busy-spin one
core per AI (two AIs in the GUI = two spinning threads sharing Python's GIL); it now polls with
0.5 ms sleeps (`PPT2_SPIN=1` restores spinning): 0 missed frames out of ~5,800 per AI in a 2-minute
two-AI check.

**Idle time after a lock** (`--timing`, 270 pieces vs CPU): lock → next piece controllable is the
game's own delay, median 116 ms without a line clear and 732 ms after a clear (line-clear animation;
in REN every piece clears). The driver's spawn → first input is 3 ms median (p90 9 ms), and the
pre-think hit rate was 268/268, so nothing on our side waits.

## Known limits

* Think time is ~30–250 ms per piece (30k nodes). The game does not wait for the bot (no
  frame-stepping on PPT2: a debugger stops its rendering), so at high gravity a slow decision
  costs a few frames of falling; the closed loop re-plans from wherever the piece is.
* Gravity is not modelled in the AI's reachability (the core assumes 0G). At 20G some planned
  tucks are impossible; the driver then re-plans/drops where it can.
* The opponent model only sees the opponent's board/queue/hold; it is not told the opponent's
  pending garbage meter in swap mode.
* A virtual pad slot left plugged by a killed process made `padctl` fail ("plug failed");
  `padctl.cs` now unplugs and retries (up to 3×, 0.7 s apart).
* Garbage hole positions and the incoming queue's timing (confirm delay) are not read; incoming
  is treated as confirmed (`pending`), like the simulator.
