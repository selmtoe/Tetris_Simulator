# Design brief: REN stacking under opponent pressure (round 1)

You are a design partner, not a coder. Read the code if useful (read-only); do not edit files or run heavy jobs.
Repo: `C:\Users\hirom\Documents\tetris ai\ai-v3` (Rust). Key files: `bench/src/lib.rs` (module `switch`: Switch bot,
`stacker()`, `opp_forecast()`, stop/fire logic ~lines 450-545), `core/src/ccsearch.rs` (Cold-Clear-style DAG search,
`SB` root state, `advance`), `core/src/cceval.rs` (StdW eval weights incl. `st_*` stacking terms), `core/src/features.rs`
(`garbage_hole`, `hole_col_excess`, `sides_flat_rule_kept`, `side_holes_from`, `well_floor`), `core/src/game.rs`
(match engine), `bench/src/bin/drill.rs` (new drill, see below).

## Game facts (simulator = PPT-like versus)
- 10x40 board, preview 5 + hold, 7-bag. Our bot and an attack-type opponent bot (`own30#theta=runs/tune5/theta_snap_0850.json;ren=20;pc=0`).
- Attack sent → opponent's `incoming` (unconfirmed) → confirmed 1000 ms later (`pending`) → rises at the receiver's next
  lock **without** a line clear (if the lock clears lines, it rises after the 750 ms clear delay). Our attacks cancel
  pending first, then incoming. Garbage rows: one hole per row; the hole column changes between rows with p=0.3
  (so a 4-line chunk is usually one column, sometimes 2).
- REN (combo) garbage table: long REN is the win plan; ~13 REN usually kills. While clearing every piece, garbage does
  not rise (every lock clears), but pending accumulates and rises when the REN ends.

## Goal and the user's rules (owner of the project; priorities in order)
1. Never create hollows above the garbage on the side columns (temporary S/Z overhangs are OK if the search resolves them).
2. "下穴 rule": the side column directly above the latest garbage hole must be the lowest of all side columns
   (so garbage that rises keeps the stack fillable / the hole stays open). If the hole is inside the 4-wide well: no constraint.
3. Predict the opponent's attack with an opponent AI.
4. Fire (start the REN) at the last moment before the predicted attack would push the stack over the cap; keep stacking while there is margin.

## Current system (production "b6")
- Switch bot: Normal → Stack → Ren. In the drill stacking is forced from piece 1.
- Stacker = CC-style DAG search (600k nodes) with the base eval + stacking terms (fuel row +600, intrusion into the
  well −600, clears −1800, generic hole terms ×5, height /10, bumpiness /4; optional new shape terms st_hollow/st_step/st_hcx).
- Stop rule: `board height_max + confirmed pending >= cap (20)` → REN executor. **The opponent forecast is not used in
  production.** The search tracks incoming only as a number `inc` (decreased by our attack); it never simulates garbage
  rising inside the search.
- `opp_forecast(v, k, samples)`: runs the opponent's position forward k pieces with our own CC bot (2k nodes, theta 0850),
  queue beyond preview filled from random bags, `samples` (2) rollouts, returns mean lines sent (minus self-cancel). No
  model of the opponent's garbage receipt, timing only via piece-count ratio (avg ms per piece).
- An experiment `V3_FIRE` (projection = side max + incoming + forecast over 3 pieces + our growth; inside a margin switch
  the stacker to a "flatten" weight set; fire at first flat moment once projection ≥ cap) lost slightly (150-47 vs 154-43
  over 200 games). Forecast accuracy was never measured.

## What the user now wants (this round's input; take it seriously)
A. Training = **REN stacking under real opponent attack**: start from the opening or from 2 garbage rows with scattered
   holes, opponent attacking normally, episode until our first REN ends. Score = REN length, and **death must be worse than
   0 REN** (negative score). (Drill code exists: `bench/src/bin/drill.rs`; untested.)
B. **No separate "flatten" mode.** Instead: there are board states that satisfy the 下穴 rule and states that do not;
   temporarily breaking it in order to reach a rule-satisfying state later is fine. The opponent forecast should decide
   how much of that is allowed (how soon garbage will arrive).
C. **Use the forecast as simulated garbage rise**: rather than a scalar, predict the attack as garbage rows rising into our
   board ("just raise the board somewhat") — because rising garbage makes certain placements impossible; the search should
   see that.
D. Fire timing threshold(s) should also be learned / tuned, not hand-set.
E. GA/SPSA should tune many parameters (all ~40 stacker weights + forecast/fire parameters).
F. Plan carefully first; the system is complex.

Constraints: one heavy CPU job at a time (12 threads); full drill episode ~0.5–1 s CPU; search budget per move matters
(the PPT target has real time limits but the sim does not cap think time; still keep it reasonable). No hand-written
narrow rule filters for the stack-start decision (that is learned elsewhere).

## Your task (round 1)
Propose a concrete design for B, C, D and the training/evaluation loop (A, E). Specifically:
1. How to represent the forecast: distribution vs point estimate; per-time arrival (which of our future pieces it lands
   on, given 1000 ms confirm + rise-on-non-clearing-lock); how to model hole columns of predicted garbage (unknown — random
   with 0.3 change? worst case? several samples?); how to include already-known incoming/pending exactly.
2. Where it enters the search: rising garbage inside the CC search tree at the predicted ply (per node? per sampled
   scenario?), vs evaluating leaf boards after a hypothetical rise, vs an eval term. Cost and correctness trade-offs.
   How the 下穴 rule state and "temporary violation" are scored so the search plans back into compliance before the rise.
3. Fire decision: what quantity decides fire vs keep stacking (e.g. REN-executor expectation on the current board vs on
   the board after predicted rise, risk of topping out within N pieces), and which thresholds to tune.
4. Score for training (death penalty size, partial credit, cancel/attack terms?) and how to avoid the optimizer gaming it.
5. Order of work and checks (e.g. measure forecast calibration first), what can go wrong, and what you would NOT do.
Be concrete and critical. Point out anything in the user's ideas that is risky or wrong, with reasons.
Write your answer as markdown.
