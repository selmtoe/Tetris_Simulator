# Make the REN AI move faster in the simulator (lead: Gemini Neon, workers: DeepSeek)

## The problem
In the web simulator (`simulator/`, deployed to GitHub Pages), the debug-only "REN AI" moves visibly slower
than Cold Clear at the same AI setting. The user wants it at least as fast as Cold Clear.

## Your role (Neon)
You lead this. You read the code, find where the time goes, decide what to change, and write task briefs for
DeepSeek workers who do the implementation. You review and measure their results, iterate, and finish with a
recommended, verified change set. The user has said DeepSeek may be used **without limit, in parallel**.
Do not hand back "a plan" only: run the workers and get to a measured result.

## How to run a DeepSeek worker
1. Make a fresh folder `C:\Users\hirom\Documents\tetris ai\ai-v3\reviews\neon-2026-12-13-speed\jobs\<name>\`.
2. Put a copy of the sources it needs there (for Rust: `core`, `bench`, `ds-v3wasm`, the root `Cargo.toml`
   and `Cargo.lock`; never copy any `target` folder; for JS: the files it edits from `simulator/`).
   Give the copied workspace its own `[workspace]` so cargo does not join the real one.
3. Write `BRIEF.md` in that folder: the exact task, files, how to build and test, what "done" means, and the
   rules below. DeepSeek is good at well-specified implementation, weak at open-ended design: be concrete.
4. Start it (PowerShell; quoting through bash/cmd breaks):
   `Start-Process powershell -WindowStyle Hidden -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','"C:\Users\hirom\Documents\tetris ai\scratch\research\ds-run.ps1"','-Dir','"<the job folder>"'`
   It runs `dsh.cmd headless --permission-mode workspace-write --approval-policy never` with the prompt
   "Read BRIEF.md in the current folder and do the task completely. Write results.md when done." and logs
   to `run.log` (UTF-16) in that folder. It writes `results.md` when finished.
5. Run several at once when the tasks are independent. Check `results.md` and verify claims yourself
   (build, run the tests/benchmarks) before trusting them.

## Where the time goes (starting points, verify them)
- `simulator/workers/ren-ai-worker.js`: every `analyze` does one full blocking search (default 120,000
  nodes, `nodesFor`) inside `bridge.analyze`. Nothing is searched while the piece falls / between moves.
  Cold Clear (`simulator/workers/cold-clear-wasm-worker.js`) keeps a tree, thinks incrementally in small
  time slices and keeps thinking ahead between moves.
- `ai-v3/ds-v3wasm/src/lib.rs` (wasm bridge, built with `build.ps1`), `ai-v3/bench/src/lib.rs`
  (module `switch`: Normal/Stack/Ren modes; `V3_PLAN` stacker with an opponent-forecast `OppFc` and
  `build_plan`; abort model), `ai-v3/core/src/ccsearch.rs` (the search, `CcStyleBot`).
  The settings the wasm uses are in `install_settings` / `SETTINGS` in `ds-v3wasm/src/lib.rs`.
- Earlier speed work you can read: `ai-v3/ds-search-speed/` (results.md), `ai-v3/speed-claude/RESULT.md`.
- Ideas to evaluate (you decide): profile first (native `bench` binaries, and the wasm in a browser or
  deno); cheaper per-node work; tree reuse between moves; thinking ahead between moves; multiple workers
  (root/opponent-forecast parallelism across several Web Workers; no SharedArrayBuffer is available on
  GitHub Pages without cross-origin isolation); wasm SIMD / opt flags.

## Hard rules
- **Same decisions.** The bot was tuned at fixed node counts. A pure speed-up must give bit-identical moves for
  the same position, seed and node budget. Prove it: compare moves of old vs new on many positions and on
  whole self-play games (e.g. `ai-v3/ds-v3wasm/positions.json` and its tests, plus native games).
  If a change (e.g. parallel search) cannot keep moves identical, keep it separate and say so; it then needs a
  win-rate check that Claude will run (do not run match benchmarks of 100+ games yourself).
- **CPU:** a long data-collection job (`abortfork-*.exe`, 22 threads) is running on this PC until about 11:00
  and must not be stopped. Your timings will be noisy until then; use repeated single-thread measurements and
  ratios (old vs new in the same run). Do not run more than 4 DeepSeek workers at once.
- Never touch: `ai-v3/runs/`, `ai-v3/models/`, `ai-v3/run/`, anything under `tools/ppt-lab`, `frozen/`,
  `dataset*`, `test-clips/`, secrets (`C:\Users\hirom\secrets\`, any token files).
- No git commands that change anything (no commit, push, checkout, reset, stash). No deploys.
  Do not edit the real `ai-v3/core`, `ai-v3/bench`, `ai-v3/ds-v3wasm` or `simulator/` files: all work happens
  in job folders. Claude integrates the final change after checking it.
- Rust: `export PATH="$HOME/.cargo/bin:$PATH"` in bash, or use `C:\Users\hirom\.cargo\bin\cargo.exe`.
  No node on PATH; for JS tests use `C:\Users\hirom\AppData\Local\deno\node_compat_bin\node.exe`.

## Deliverable
Write `C:\Users\hirom\Documents\tetris ai\ai-v3\reviews\neon-2026-12-13-speed\RESULT.md`:
what was slow and why (measured), what each worker did, measured speed-up per change (ms per move at 120k
nodes, native and wasm, old vs new), the identical-move evidence, the final patch files (in a `final/` folder,
as copies of changed files plus a unified diff), and anything that changes decisions, listed separately.
Keep `PROGRESS.md` in the same folder updated as you go (newest first) so the work can be resumed.

## Update from Claude (09:55): how DeepSeek workers are started now
Your sandbox cannot start dsh, so Claude runs a launcher (`tools\launcher.ps1`, already running) that starts a worker
for every `jobs\<name>\` folder containing `BRIEF.md` **and an empty file named `READY`** but no `run.log`
(max 4 at once). So: to start a worker, prepare its folder and BRIEF.md, then create `READY` last. Do not call
Start-Process/ds-run.ps1 yourself. Wave 1 (w1..w4) was started by Claude at 09:47. A worker is finished when its
`results.md` exists. Wait inside your turn with blocking shell loops (your run ends when your turn ends).
When you are completely done, create an empty file `STOP` in this folder (stops the launcher).

## Update from Claude (11:45): think-ahead is REQUIRED
The user says Cold-Clear-style thinking ahead is mandatory, not optional: the REN AI must search in the background
while pieces fall / lines clear (between `analyze` calls), keep or re-root its work when the real next position
arrives, and answer `analyze` quickly, so the simulator stops stuttering on every move. Do this (your planned
w7-think-ahead) with high priority. Keep the move-identity rule where possible: e.g. finish the same fixed
120k-node search early in the background and return its move instantly; if a design changes moves, list it
separately as before. Claude is integrating the verified `combined-v1` into the real repo and the simulator now;
do not change `jobs/combined-v1` any more (make new versions in new folders, e.g. `combined-v2`).
