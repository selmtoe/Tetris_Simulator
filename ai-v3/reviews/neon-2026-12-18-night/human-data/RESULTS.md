# Advantage persistence: AI self-play vs human matches (2026-12-18, read-only analysis)

Features (opponent minus me): max height, garbage rows standing, combo = sum.

| | AI (data/az_p1_main, 1,787 games) | Human (PPT Lab, 6,661 matches with winner status ok) |
|---|---|---|
| Garbage-rows lead, corr with itself +10 s | 0.05 | 0.36 |
| Garbage-rows lead, +30 s / +60 s | 0.01 / 0.00 | 0.11 / 0.04 |
| Combo AUC for the winner, 0-10 s to end | 0.40 (inverted: AI stacks high for REN) | 0.83 |
| Combo AUC, 10-20 / 20-40 / 40-80 s | 0.46 / 0.54 / 0.52 | 0.59 / 0.55 / 0.51 |
| Lead >= 6 rows -> win %, 20-40 / 40-80 s | 67 / 65 | 70 / 64 |
| Match length (median) | ~210 s | ~39 s |

PPT Lab data: 7,805 reconstructed matches (88 videos, 106 h, 1.35 M moves), per-move board/hold/next/garbage rise
with hole masks/placement/time; winner in winner-detection.json (6,753 ok, 1,051 review); 26 suspicious, 36 terminal
anomalies; COM / Puyo / duplicate lists exist in tools/ppt-lab. No incoming-garbage meter (only rises).
