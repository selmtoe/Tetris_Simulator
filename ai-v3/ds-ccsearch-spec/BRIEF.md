# Task: write a precise algorithm specification of Cold Clear's search (no code)

Read the Cold Clear source in `C:\Users\hirom\Documents\tetris ai\third_party\cold-clear-reference\bot\src\` (especially `dag.rs`, `modes/normal.rs`, `evaluation/standard.rs`, `lib.rs`) and `...\libtetris\src\moves.rs` (move generation).

Write `SPEC.md` (English is fine, plus a short Japanese summary at the top) that describes the ALGORITHMS precisely enough that someone can re-implement them WITHOUT looking at the code:
- the DAG/tree structure, how nodes are keyed and merged (transpositions), generations;
- how a node is selected for expansion (exact selection rule, randomness, exploration formula);
- how children are generated and evaluated; how values are backed up (max? average over speculative pieces? bag tracking);
- speculation over unknown next pieces; how the final move is chosen; how accumulated reward vs. static value are combined;
- every feature of the Standard evaluator with its exact definition (bumpiness, cavities, overhangs, covered cells, t-slot detection, well depth, jeopardy, timed jeopardy, move_time, wasted_t, combo, etc.);
- the move generation algorithm (ZeroG mode, spin detection, input minimisation).

IMPORTANT (license): do NOT paste source code or near-verbatim code into SPEC.md. Describe in prose, math and pseudocode in your own words. Constants and default weights may be listed.

## Rules for you
- Work ONLY inside your current folder. Write only SPEC.md and results.md here. No git, no GPU, no servers.
- Finish by writing `results.md` (Japanese, short): where SPEC.md is and anything uncertain.
