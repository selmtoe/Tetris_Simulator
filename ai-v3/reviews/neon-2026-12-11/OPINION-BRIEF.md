# Request for an opinion: what should the ai-v3 REN AI work on overnight?

This is a follow-up to your earlier review (`reviews/neon-2026-12-11/report.md`). This time I only want your opinion. Read the code as you need.

**Read-only. Do not edit, build or run anything.**

## What happened after your review

**Confirmed and fixed**
- Hollows are now counted only in side columns, from the root's well floor. Covering the garbage hole (下穴) under fuel no longer counts as a hollow, and filling the well no longer hides side holes.
- The height cap is now per stack (the edge-well cap of 18 no longer sticks).
- The fire check always uses the garbage hole.
- `V3_PURESTACK` option added: no T-slot bonus; minis and PCs penalised like clears.

**Not a bug**: HOLE_CHANGE 0.3. The user's simulator uses the same 30% per-row hole change; my brief was imprecise.

**SPSA**: stopped, for the reasons you gave.

## 200-game results

- Same seeds, 190000–190199; attack-type opponent; 30k nodes on both sides.
- "short" = games won by an opening REN in under 25 s. These 88–90 games are nearly identical in every arm.

| Arm | All (W-L-D) | Short | Long |
|---|---|---|---|
| b6: current stacker + per-stack cap fix | 162-36-2 | 88-0 | 74-36-2 |
| n1: new hollow count, generic hole terms off, temporary overhangs allowed | 108-91-1 | 65-11 | 43-80-1 |
| x1: n1 + 1-ply filter back | 122-77-1 | | |
| x2: n1 + left-right balance 300 | 115-84-1 | | |
| x3: n1 without the 下穴 term | 121-78-1 | | |
| y3: new terms + generic hole terms kept + 1-ply filter | 153-43-4 | | 60-38-4 |

- b6 vs y3, discordant games: 29 vs 23. Not significant.

## Rule-keeping at stack end (40 games, seeds 190100+)

| | b6 | y3 |
|---|---|---|
| Stacks with a side hollow | 9 of 81 | 18 of 97 |
| 下穴 outside the well and its column not lowest | 10 of 20 | 8 of 21 |

The hand-made shape terms did not make the stacker keep the rules better.

## Main finding: what limits fuel

When the stack stops at the height cap (20), the board holds on average:
- **8.9 rows** of garbage and seed below the well floor;
- **10.0 rows** of fuel;
- only **2.4 wasted rows** above the fuel.

Average max REN is about 10.8. Better stacking can win back about 2 rows at most. The garbage under the stack takes about 9.

## The user's standing goals

- Build long RENs; a REN of about 13 or more kills.
- Wins matter more than attack.
- The AI should discover flexible tricks itself; avoid hand-written rules where possible.
- The user's stacking rules: no hollows above the garbage, the 下穴 column lowest, fire at the last flat moment before the predicted attack.

## Overnight constraints

- One heavy CPU job at a time (12–22 threads).
- About 8 hours.
- A 200-game arm at 30k nodes takes about 17 minutes.
- The tools available are the ones in the repo: `oracle.exe` (games and branch rollouts), the stackbench scripts, `data/oracle8` (35k rows of simulated REN-start outcomes), and the `V3_PRED` model.

## What I want from you

Your honest opinion, as a numbered list:

1. What is the most promising direction for the next 8 hours, and why?
   - My current idea: start stacking when the garbage floor is low, or dig the garbage down before stacking, since the garbage under the stack is what limits fuel.
   - Is that right or wrong? What would you do instead?
2. A concrete overnight experiment plan: which arms, which metrics, and how to judge significance with paired seeds.
3. Anything in my reasoning above that you think is wrong.

Keep it practical. Japanese or English is fine.
