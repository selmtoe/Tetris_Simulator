# Adversarial review: WAIT-THEORY.md (waiting as a search move)

Read `WAIT-THEORY.md` in this folder. It claims a rigorous theory of when lock timing matters in the ai-v3 training
match simulation, and a design that treats waiting as a move in a 2-ply tree (me -> event -> me).

The rules it relies on are the real code: `ai-v3/core/src/game.rs` (`match_run`, `PlayerState::confirm`, `cancel`,
`rise`, `apply_move`), `ai-v3/core/src/rules.rs` (line_clear_ms 650, garbage_grace_ms 950), the stall search
`ai-v3/ds-stall-algo/src/lib.rs` and `ai-v3/ds-stall-algo/src/wake.rs`, candidates `ai-v3/bench/src/cands.rs`,
`ai-v3/bench/src/wait.rs`, the opponent forecast in `ai-v3/bench/src/lib.rs` (OppFc / forecast) and the net input
`ai-v3/core/src/encode.rs`.

All the code you need is copied into CODE.md in this folder. Read only BRIEF.md, WAIT-THEORY.md and CODE.md with your file-reading tool. Do not run any shell command (it will be refused).

Your job: break it. Check every claim against the code, not against general Tetris knowledge. In particular:
1. Theorem 1: is the boundary set B complete? Find any rule interaction in `match_run` whose result changes when T
   moves inside an interval (anything besides the next piece's start time). Include same-time ordering, the shared
   hole RNG, `ready_at`, `last_pieces_ms` (seen by the opponent's speed estimate), B2B/REN state, reseed, the
   timeline ticks, time cap, death timing.
2. Corollary 1 (earliest in an interval dominates): find counterexamples or missing conditions.
3. Corollary 3 (the opponent has already fixed its current piece and lock time): is it true in `match_run`? When is
   it false (e.g. the opponent's piece becomes controllable after my decision, line-clear delays, both ready at the
   same time)?
4. The event node (e1/e2/e3): are these all the outcomes? Missing branches?
5. The value formula, the opponent weights, the safety rule: logical holes, double counting, inconsistency between
   planning and execution, exploitable behaviour.
6. Cost claims in 4.5 against the real code (what the candidate builder actually recomputes per branch).
7. Anything else that makes the design wrong or not implementable as written.

Write findings as a numbered list, each with: the claim, why it is wrong (code reference file:line), severity
(fatal / important / minor) and a concrete fix. Do not modify any file. Do not run matches.
Reply in Japanese.
