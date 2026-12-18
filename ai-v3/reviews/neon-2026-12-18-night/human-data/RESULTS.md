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

## Pretraining on human data (2026-12-18 evening)
- train/human_to_azd.py: 6,642 matches -> data/human_v5, 378,067 state-only records (both players' views, every 3rd
  placement). No garbage meter / bag / Tools (zeros; mode = Normal). Labels: winner, died20, max_ren60; attack_diff30 censored.
- Human-only net (A7, 10 ep): its own val loss AUC 0.707, died20 AUC 0.80 (AI-only net on AI val: 0.66 / 0.89).
- On AI data (val-mod 9 folds 0-2, A7 dropout .2 d20w 3, 12 ep): AI-only vs human-pretrained then fine-tuned vs
  human-only (zero-shot; its overall CE is meaningless: human data has no draws):

| metric | AI only | human -> AI | human only |
|---|---|---|---|
| WDL CE | 0.9354 | 0.9328 (better 3/3) | (2.996) |
| loss AUC | 0.6629 | 0.6625 | 0.5816 |
| died20 AUC | 0.8939 | 0.8949 | 0.8123 |
| 10-20 s CE / loss AUC | 0.6015 / 0.869 | 0.5843 / 0.873 (CE better 3/3) | - / 0.843 |
| 20-40 s CE / loss AUC | 1.0181 / 0.582 | 1.0130 / 0.586 | - / 0.609 |
| 40-80 s loss AUC | 0.536 | 0.534 | 0.498 |

Verdict: small, consistent CE gain (mainly 10-20 s), no AUC gain; the far-horizon problem is not solved by human data.
The human-only net ranks AI positions at 20-40 s slightly better (0.609 vs 0.582) but is badly calibrated for AI play.
