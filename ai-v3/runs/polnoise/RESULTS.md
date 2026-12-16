# polnoise (2026-12-17): are fork-rollout policy labels among the top Normal moves signal or luck?
Setup: production switch (env long1 + abort a1) vs the usual opponent; one Normal decision of ours per game seed
(7300000.., 15..60 s in); top-4 Normal moves of a fresh 30k search there (bench::cands::normal_cands); for each move
8 futures, the move forced, unseen pieces and garbage holes redrawn with the SAME redraw r for every move, 90 s after
the moment. 33 positions usable (23 seeds found no Normal moment in the scan), 1,056 futures.
Outcomes: win 163, draw (90 s cap) 864, loss 29.
Top-1 agreement between two disjoint redraw groups (4 moves: chance = 25%):
| redraws per group | W/L only (ties excluded) | W/L, then sent-received |
|---|---|---|
| 1 | 4/10 = 40% (92% of pairs tie) | 31/125 = 25% |
| 2 | 0/11 = 0% (83% tie) | 12/64 = 19% |
| 4 | 2/7 = 29% (79% tie) | 4/31 = 13% |
Conclusion: with this budget the label is luck. Among the search's top-4 Normal moves the outcome difference is far below
the redraw noise (and 82% of 90 s futures are draws). Rollout policy labels between near-equal Normal moves would teach
the net noise. Use the search itself (its scores / visit shares) as the Normal-move policy target, and keep fork rollouts
for the big decisions (start a stack, fire, abort), where the outcomes differ by much more (to be measured the same way).
