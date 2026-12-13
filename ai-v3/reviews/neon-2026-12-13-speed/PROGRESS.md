# Progress — Make REN AI faster in simulator

## 2026-12-13 11:18 — Wave-1 combined-v1 verified 100% bit-identical; Wave-2 (w5, w6) launched
- **Wave-1 completion**: `w1-eval-plan` (DONE) and `w4-worker-parallel` (DONE); `w2-movegen` and `w3-search-switch` in final verification/benchmarking.
- **Audit fixes applied in `combined-v1` merge**:
  1. Caught & fixed missing `gc.ctx = None;` in `w2`'s `CcSearch::expand`.
  2. Upgraded `w4`'s `CcSearch::reroot_cloned` to direct zero-clone construction (no full 120k-node DAG clone) and made `ren-ai-worker.js` event-driven on `searchDone` (no 4ms `setTimeout` polling) + cache-busting query propagation + skip `specBegin` when helpers aren't ready.
  3. Fixed `w3`'s `build.ps1` to use `CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS` so WASM flags never leak into native builds.
  4. Shared `BoardCtx` column bitboards between `movegen_fast` and `make_children` (eliminates duplicate parent-board transpose).
- **Verified `combined-v1` (100% bit-identical!)**:
  - All 36 tests pass (25/25 `v3core`, 1/1 `v3`, 6/6 `tests/abi.rs`, 4/4 `tests/spec.rs`).
  - **0 mismatches** on 3 fixtures (`0xfa356eac`), 97-move WASM corpus (`0x028cddeb`), 149-move WASM+native corpus (`0x72d836b3`), and 4 full native self-play games / 1,078 pieces (`0x2bb3c0a0`).
  - **Quiet-CPU Paired WASM (120k nodes, baseline `ren-ai.wasm` vs `combined-v1`, 1-worker)**:
    - Fixtures (5 reps): `empty` **250.4 -> 100.0 ms (2.51x)**, `stack-midgame` **189.4 -> 100.4 ms (1.89x)**, `ren-midgame` **165.5 -> 99.7 ms (1.66x)** (compare Cold Clear 120k on same quiet CPU: `182.8 / 299.3 / 219.3 ms`; Cold Clear `@50ms`: `66.8 / 64.2 / 81.7 ms`).
    - 149-move 2P corpus: **130.1 -> 70.7 ms/move (1.84x; med 1.93x)** — mode 0 Normal **140.9 -> 86.6 ms (1.63x)**, mode 1 Stack **201.4 -> 103.2 ms (1.95x)**, mode 2 REN **26.5 -> 16.0 ms (med 0.8 -> 0.4 ms, 2.25x)**.
    - **3-worker parallel WASM (`bench_parallel_wasm.js`, 97 moves, `0x028cddeb`)**: mode 0 Normal drops further by **1.44x** (`100.1 -> 69.7 ms/move`), overall `113.6 -> 98.2 ms/move` (even faster on quiet CPU: Normal ~58 ms/move).
  - **Quiet-CPU `_rdtsc()` re-profile of `combined-v1` (97 moves native, 55.2 ms/move)**:
    - Stack (62.4%): `cc.static_val` 32.79%, `mg.bfs` 27.49%, `cc.install` 9.56%, `cc.descent` 5.63%, `cc.advance_p` 3.76%, `cc.plan_terms` 2.81%, `cc.backup` 2.42%, `cc.key_s` 1.63%.
    - Normal (30.0%): `cc.static_val` 41.10%, `cc.gen_piece` 16.85%, `cc.install` 8.16%, `cc.descent` 4.96%.
- **Wave 2 launched**:
  - `w5-pure-round2` (Tier-1 100% bit-identical): lazy `colext`, incremental `row_transitions`, fixed-well `plan_floor_cols`, fast `plan_fast_cols`, flat `edge_pool` arena, open-addressing `FastKeyMap`, WASM32-friendly `div_rank`.
  - `w6-stack-parallel` (Tier-2 decision-changing, strictly separate): 4-worker root-move-partitioned Stack search (NO `SharedArrayBuffer`) targeting ~35-50 ms/move Stack latency at 120k total disjoint nodes.
- Next: Independently verify `w1` (DONE) and `w4` (DONE) on quiet CPU, wait for `w2`/`w3` to finish and pull any extra `w2` movegen win, launch `w7-think-ahead` (Tier-2 Cold-Clear-style time-slicing + background think-ahead) as soon as a slot opens, then verify Wave 2 and assemble `final/` + `RESULT.md`.

## 2026-12-13 09:43 — Wave 1 (w1..w4) launched via Claude's launcher; monitoring & preparing verification harness
- Claude started `tools/launcher.ps1` and launched all 4 Wave-1 DeepSeek workers (`w1-eval-plan`, `w2-movegen`, `w3-search-switch`, `w4-worker-parallel`).
- Monitoring worker progress and preparing the unified paired benchmark + bit-identicality verification suite (native + WASM, `positions.json` + 149-move 2P corpus + whole native self-play games).

## 2026-12-13 09:29 — Baseline profiling complete (native + WASM); Wave 1 briefs prepared
### Measured Baseline (120,000 nodes)
- **WASM (`ren-ai.wasm` = 584,266 B, V8/Deno)** on 3 `positions.json` fixtures vs `cold-clear.wasm`:
  - `empty` (REN mode=1 Stack): REN **477.3 ms** vs CC 120k **413.8 ms** (CC@50ms: 15,932 nodes)
  - `stack-midgame` (REN mode=0 Normal): REN **420.6 ms** vs CC 120k **659.9 ms** (CC@50ms: 20,979 nodes)
  - `ren-midgame` (REN mode=0 Normal): REN **345.2 ms** vs CC 120k **461.6 ms** (CC@50ms: 14,452 nodes)
- **WASM (`ren-ai.wasm`) on real 97-move 2P self-play game (`corpus_120k.txt`, seed 50064, preview=10, 120k nodes)**:
  - **Total: 51,812 ms (avg 534.1 ms/move)**; `moves_hash=0x028cddeb`
  - Mode 0 (Normal, n=22): **avg 702.1 ms**, med 659.2 ms, max 1023.7 ms (15.45 s)
  - Mode 1 (Stack, n=43): **avg 767.9 ms**, med 774.3 ms, max 1664.9 ms (33.02 s = **63.7% of game**)
  - Mode 2 (REN, n=32): **avg 104.6 ms**, **med 3.0 ms**, max 1368.4 ms (3.35 s)
- **Native cycle breakdown (seed 50064, 97 moves, total 47.47 s = 489 ms/move)**:
  - **Stack mode (73.2% of time, avg 808 ms/move)**: `cc.static_val` 43.48% (`st_deficit` 10.04%, `st_holecol` 8.97%, `core_feat` 7.29%, `tslot` 7.07%, `st_plan` 4.63%, `heights` 1.41%), `cc.gen_piece` 27.06% (`mg.bfs` 25.31%), `cc.plan_terms` 13.89%, `cc.install` 4.06%, `cc.descent` 2.62%, `sw.build_plan` 2.61%, `cc.key_s` 2.05%, `cc.advance_p` 1.99%, `cc.backup` 1.49%, double `xf_now` on stack start (`sw.start_extra` = 22.9% of `empty`).
  - **Normal mode (19.7% of time, avg 425 ms/move)**: `sw.pred_xf` (`opp_forecast`) 38.06%, `cc.think_loop` 56.04% (after `reroot` keeps ~59.6k nodes), `cc.reroot` 5.56%; inside search: `ev.st_plan` (`features::plan`) 25.83%, `mg.bfs` 20.74%, `ev.tslot` 10.70%, `ev.core_feat` 8.36%, `cc.install` 5.26%, `cc.key_s` 3.02%.

## 2026-12-13 09:16 — Codebase audit complete
- Audited simulator workers, `ds-v3wasm`, `bench`, `core`, earlier speed work (`ds-search-speed`, `speed-claude`).
- Verified toolchain (`rustc 1.97.1`, `wasm32-unknown-unknown`, Deno 2.9.8 / V8 15.0, VS 18 MSVC linker).
