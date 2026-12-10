# Adversarial review request: ai-v3 REN stacking AI

You are a hostile reviewer. Your job is to find what is **wrong**: bugs, flawed design, bad experiments and wrong conclusions. Do not praise anything.

- Rank findings by how much they could hurt the win rate or the validity of the conclusions.
- For each finding, cite file:line and give a concrete failure scenario.
- Say which findings you verified in code and which are suspicion.
- **Read only.** Do not edit, build, or run anything. Write your report as your final answer (Japanese or English is fine).

## Game context (Puyo Puyo Tetris 2 versus rules, Tetris vs Tetris)

- **REN (combo)**: consecutive line clears. Long RENs send a lot of garbage and cancel incoming garbage.
- **Strategy**: build "fuel". Keep a 4-wide empty well; the columns outside it are the "sides" and get filled. Each row whose sides are full and whose well is empty is one fuel row. When the REN fires, each piece clears one fuel row.
- **Garbage**: incoming garbage rises from the bottom. Garbage that rises together shares one hole column (PPT2 rule). It also rises after line clears.
- **The user's stacking rules, in priority order**:
  1. Never create a hollow (covered empty cell) above the garbage. If no piece can be placed without one, a REN should not be built.
  2. The column above the latest garbage hole (下穴) must be the minimum height among **all** stacked side columns, on both sides. Ties are fine and even best. If that hole is inside the 4-wide well there is no constraint.
  3. Predict the opponent's attack by searching ahead with an opponent AI.
  4. Fire at the last moment when both side tops are flat and the 下穴 is not buried, before the predicted attack would push the height over the cap.

  Temporary overhangs (e.g. S/Z stood up) are OK if the search finds the board gets clean before the attack arrives. Keep stacking while there is margin.

## Architecture: the Switch bot (bench/src/lib.rs, module `switch`)

**Modes**: Normal → Stack → Ren → Normal. With RETRIG on, the cycle repeats.

**Normal**
- Plays with a Cold-Clear-style best-first search (`core/src/ccsearch.rs`) and an evaluation (`core/src/cceval.rs`).
- About 30k nodes per move in production; the SPSA tuning below uses 10k.
- Every piece, a ridge model (`V3_PRED`, `models/oracle_pred_r1.txt`) predicts the REN-length gain from starting to stack now. If the prediction is ≥ `V3_PRED_THR`, it enters Stack.

**Stack**
- `pick_well` fixes the 4-wide well column (`V3_WCHOOSE`).
- `stacker()` builds the stacker from the base eval:
  - +600 per fuel row (`plan_floor`, `core/src/features.rs`).
  - −600 per cell inside the well; line clears heavily penalised.
  - Height terms divided by `V3_TOPDIV`; holes ×5.
  - New shape terms: `V3_SHOLLOW` per covered cell beyond the root count, `V3_SSTEP` per row beyond 1 of a side-column step, `V3_SHCX` per row the 下穴 column stands above the lowest other side column. Search eval: `cceval.rs`, block starting `if w.st_hollow != 0`.
  - Root values are set before each `stack.choose` (`st_h0`, `st_hc`).
  - The 下穴 comes from `PlayerState.gmask` (risen garbage rows; `core/src/game.rs`: `rise`, `apply_move` → `compact_mask`).
- **Stop reasons**: height ≥ `max_h` (20), and others. Optional `V3_FIRE` forecast-fire / flatten phase.

**Ren**: a separate REN executor bot (`renner`) runs the REN.

**Optional strict rules**: `V3_STRICT` judges each root move on the end board of its best search line (`CcSearch::pv_board`), via `strict_bad` and `sides_flat_rule_kept` in `features.rs`.

**Simulator (browser)**: `ds-v3wasm/src/lib.rs` builds a `PlayerState` from a binary snapshot. Garbage rows now travel in bit 15 of each wire row.

## Experiments so far (200 games each)

- **Setup**: same seeds 190000–190199; opponent attack-type; both sides 30k nodes.
- **Metrics**: W/L/D, average fuel at fire, average max REN.

| Arm | W | L | D | Avg fuel | Avg max REN |
|---|---|---|---|---|---|
| base | 159 | 35 | 6 | 8.7 | 10.8 |
| strict rules, per-move judging (old garbage detection) | 119 | 67 | 14 | | |
| strict on PV end, hole-col only (old detection) | 93 | 104 | 3 | | |
| strict on PV end, hole-col only (gmask detection) | 126 | 73 | 1 | | |
| strict on PV end, both rules | 122 | 72 | 6 | | |
| forecast flatten-then-fire | 161 | 37 | 2 | | |
| + strict hollow | 140 | 56 | 4 | | |
| + strict both | 120 | 69 | 11 | | |
| shape terms s1 (SHOLLOW 2000, SSTEP 300, SHCX 800, HOLECOL 0) | 154 | 43 | 3 | 8.6 | 10.4 |
| s2 (half of s1) | 157 | 37 | 6 | | |
| s1 + fire | 150 | 47 | 3 | | |

- In the base, every stack ended by the height cap (reason 2).
- With s1, stacks containing a hollow above the garbage fell from 30/70 to 10/58. Big steps barely changed (2.06 → 1.93 rows per stack).
- **Now running**: SPSA (`runs/spsa1/spsa.py`, log `runs/spsa1/log.jsonl`).
  - Tunes 8 soft weights; seed-paired, 48 games per side per iteration; 10k nodes; training seeds 400000+.
  - Fitness = result + 0.02 × sent-line difference.
  - Win rate rose 77.5% → 83% over 43 iterations.

## What to attack

1. Bugs in the new code: the shape terms in the `cceval.rs` stacking block, gmask tracking in `game.rs`/`board.rs`, `garbage_hole` / `hole_col_excess` / `hollows` in `features.rs`, the Stack-mode block in `bench/src/lib.rs` (`st_h0`/`st_hc`, tree reuse via `keep`), and the wasm gmask path.
2. Whether the stacker eval can, by design, produce the stacking the user wants. Where does it reward the wrong thing? Why might fewer hollows not give longer RENs?
3. Experiment validity: noise, seeds, opponent choice, 10k vs 30k nodes, SPSA setup (step sizes, fitness, overfitting, the rising win rate across iterations being caused by something other than better weights).
4. What is missing from the design, and what you would do instead, concretely.
