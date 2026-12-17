Check 2 (Gate G4) from Claude, 2026-12-18 07:28. The 200-game pilot ran with exactly your section-4 command
(16 threads, production env). Audit (train/g4_audit.py, every item as you wrote it):

G4-1 PASS  header (2, 5, 780, 299, 3) finite=True records=36546
G4-2 PASS  valid share 0.984
G4-3 PASS  chosen modes Normal 21752 StartStack 376 Stack 2875 Fire 357 Abort 0 Ren 1503; cand modes [189560, 43710, 13036, 3233, 1872, 3232, 130]; starts/game 1.88
G4-4 PASS  chosen_none 0, nonNormal masked 1.0000, policy sums exactly 1
G4-5 PASS  of 500: fc_lines>0 334, ren_exp>0 489, opp_burst>0 390, stack/ren with well 75
G4-6 PASS  opp-side records 9683; games 200 W 127 L 57 D 16 (loss 0.285, draw 0.080)
G4-7 PASS  censored20 records 265, all draws; max_ren60>=5 records 25520 (aux max 18)
G4-8 FAIL  wall 19.7 min (5.90 s/game), disk 421.2 MB per 200 games
Actor summary: avg_game_s 209.74 (simulated), games_per_min 10.16, 36546 records = 183/game (side0 26863 + side1 9683),
~11.5 KB/record; candidate floats are ~92% of the bytes (mean n_cands shown below). Abort was never chosen by the
rule path in 200 games (it is offered as a candidate 3232 times).
At this pace 4000 games = 6.6 h and 8.4 GB; it is 07:28 now and your schedule needs training at 10:50 and modefork at 11:25.
Machine: 24 logical CPUs (you set 16 threads), 186 GB free disk, 31 GB RAM.

Your rule: stop and consult. Decide, precisely:
1. Continue collection or not, and with what changed settings (games, threads, strides, cands, any format change such
   as float16 storage — if a code change is needed, specify it exactly so a DeepSeek worker or Claude can do it fast),
   and whether disk/throughput limits are relaxed.
2. The new timetable to 12:00 (collection end, training, modefork --agree), given one heavy CPU job at a time
   (modefork and collection cannot overlap; GPU training can overlap collection).
3. Anything in the audit numbers above that worries you (e.g. Abort never chosen, loss 28.5%).
Answer in Japanese prose plus exact commands. Do not run shell commands; read files if needed.
