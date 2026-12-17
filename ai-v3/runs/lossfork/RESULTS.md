# B3 (garbage rising inside the Normal search, cxrise=1) on the loss scenes — 2026-12-17

41 losses of the production code (runs/tslot/fix-*, ac3ec4c, seeds 7000000 / 7400000), each replayed to 20 s before
the death, then A = as is, B = cxrise=1 for normal play, up to 30 s after the death. f = 0 keeps the real pieces,
f = 1..8 redraw the unseen pieces and garbage holes (same redraw for A and B). Tool: bench/src/bin/lossfork.rs
(run/lossfork-ac3ec4c-base.exe, built on ac3ec4c).

| | A lost | B lost |
|---|---|---|
| real pieces (41) | 41 (all: the replay check) | 13 |
| redrawn futures (328) | 17 | 24 |

Redrawn pairs: A survives / B loses 11, A loses / B survives 4, both lose 13.

Reading: the real-pieces row is biased — the scene was picked because A lost there, so any change of play avoids
much of that loss. The redrawn futures are the fair comparison: B loses more (24 vs 17; discordant 11 vs 4).
B3 is not adopted.
