
# Overnight run 2026-12-11 04:29

exe `oracle-721fd511f512.exe`

## Stage 1 (S_dev 210000+, 400 seeds)

- ran `b6ref` on 400 seeds from 210000 in 14 min
- ran `pure` on 400 seeds from 210000 in 16 min
- ran `cap21` on 400 seeds from 210000 in 13 min
- ran `cap22` on 400 seeds from 210000 in 11 min
- ran `wellhole` on 400 seeds from 210000 in 16 min
- ran `stopall` on 400 seeds from 210000 in 22 min
- ran `dig` on 400 seeds from 210000 in 13 min

| arm | W-L-D | long W-L-D | losses while ahead | RENs | fuel | max REN | REN≥13 |
|---|---|---|---|---|---|---|---|

# Overnight run 2026-12-11 06:13

exe `oracle-721fd511f512.exe`

## Stage 1 (S_dev 210000+, 400 seeds)


| arm | W-L-D | long W-L-D | losses while ahead | RENs | fuel | max REN | REN≥13 |
|---|---|---|---|---|---|---|---|
| b6ref | 321-76-3 | 142-73-3 | 39 | 660 | 9.2 | 10.8 | 30% |
| pure | 276-118-6 | 123-106-6 | 66 | 827 | 9.2 | 10.4 | 24% |
| cap21 | 319-74-7 | 117-63-7 | 31 | 586 | 9.5 | 11.0 | 32% |
| cap22 | 305-93-2 | 98-77-2 | 41 | 458 | 9.9 | 11.4 | 39% |
| wellhole | 324-71-5 | 146-68-5 | 37 | 698 | 9.2 | 10.9 | 31% |
| stopall | 292-94-14 | 148-89-14 | 49 | 1097 | 7.9 | 9.9 | 19% |
| dig | 312-84-4 | 134-74-4 | 34 | 691 | 9.1 | 10.8 | 27% |

| arm vs b6ref | Δscore | 95% CI | b wins/a loses | a wins/b loses | McNemar p |
|---|---|---|---|---|---|
| pure | -10.9% | [-16.8, -5.0] | 54 | 96 | 0.001 |
| cap21 | +0.0% | [-4.9, +4.8] | 47 | 44 | 0.834 |
| cap22 | -4.1% | [-9.0, +0.9] | 42 | 59 | 0.111 |
| wellhole | +1.0% | [-2.1, +4.1] | 20 | 18 | 0.871 |
| stopall | -5.9% | [-11.1, -0.6] | 44 | 64 | 0.067 |
| dig | -2.1% | [-7.4, +3.5] | 56 | 65 | 0.467 |

## Stage 2

single changes with Δscore > 0: ['wellhole']


## Stage 3 (S_test 220000+, 600 seeds): b6ref vs `wellhole` (({'V3_WELLHOLE': '1'}, ''))

- ran `b6ref` on 600 seeds from 220000 in 22 min
- ran `wellhole` on 600 seeds from 220000 in 23 min
| arm | W-L-D | long W-L-D | losses while ahead | RENs | fuel | max REN | REN≥13 |
|---|---|---|---|---|---|---|---|
| b6ref | 472-123-5 | 208-113-5 | 67 | 1101 | 8.9 | 10.8 | 28% |
| wellhole | 482-111-7 | 216-102-7 | 56 | 1088 | 8.9 | 10.8 | 28% |

**wellhole vs b6ref on held-out seeds: Δscore +1.8% CI [-0.8, +4.2], discordant 33/23, McNemar p 0.229**

done 06:59

## Extra check (S_ext 240000+, 800 seeds): b6ref vs wellhole

- ran `b6ref` on 800 seeds from 240000 in 28 min
- ran `wellhole` on 800 seeds from 240000 in 30 min
| arm | W-L-D | long W-L-D | losses while ahead | RENs | fuel | max REN | REN≥13 |
|---|---|---|---|---|---|---|---|
| b6ref | 646-145-9 | 282-133-9 | 79 | 1426 | 8.9 | 10.7 | 28% |
| wellhole | 658-129-13 | 294-117-13 | 67 | 1396 | 9.0 | 10.8 | 29% |

**wellhole vs b6ref, 800 more seeds: Δscore +1.8% CI [-0.6, +3.9], discordant 48/36, McNemar p 0.230**

pooled over 1800 seeds: wellhole won 101 / b6ref won 77 of the discordant games, McNemar p 0.084
