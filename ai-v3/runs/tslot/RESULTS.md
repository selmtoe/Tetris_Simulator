# T-slot stand-in rows (cceval, ac3ec4c) — 2026-12-17

The cceval T-slot simulation cleared the solid stand-in rows (the garbage that will rise, drawn as full rows under
the board) together with the rows the T-spin fills, so the shape terms judged a board several rows too low.
ac3ec4c puts the stand-in rows back before scoring. Same exe pair otherwise (a093aaa vs ac3ec4c), production env,
400 games per seed block, one job at a time.

| seeds | before (a093aaa) W / D / L | after (ac3ec4c) W / D / L |
|---|---|---|
| 7000000 | 298 / 75 / 27 | 319 / 56 / 25 |
| 7400000 | 296 / 85 / 19 | 294 / 90 / 16 |
| total | 594 / 160 / 46 | 613 / 146 / 41 |

Losses by kind (an.py rule): before REN-in 7, after a REN 11, other 28; after REN-in 3, after a REN 15, other 23.
REN-related losses 18 → 18, other losses 28 → 23. Losses did not rise: adopted (wasm rebuilt with it).

The re-run baseline differs from runs/slog/base-7000000 in 1 game of 400 (7000249: a win there, a draw here);
everything else is identical.
