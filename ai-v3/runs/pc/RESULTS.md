# Following a perfect clear (V3_PC=1, 9a4f40f) — 2026-12-17

Rule tested: in Normal mode, when the PC planner finds a perfect clear that completes before any garbage rises,
play its first move. Compared with the same code with the rule off (runs/tslot/fix-*, ac3ec4c), production env.

| | W | D | L | losses: REN-in / within 20 s after a REN / stack / other |
|---|---|---|---|---|
| off | 613 | 146 | 41 | 3 / 15 / 0 / 23 |
| PC rule on | 598 | 152 | 50 | 4 / 23 / 1 / 22 |

145 of 800 games changed. In the 12 newly lost games that replay exactly (side 0), the last PC plan was followed
tens of seconds or more before the death; most of those games die right after a REN later on. No game died from a
PC plan itself; the rule changes the course of the game and the post-REN losses went up.

Not adopted. The planner stays as a tool: per AZ-DESIGN its first move becomes a candidate and "pieces to PC" a
net input, and whether to go for it is learned. (Single-game reruns put the game on side 0, so the side-1 games of
the list are not reproduced by them.)
