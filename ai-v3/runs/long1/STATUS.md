# STATUS long1 (newest first)

- 12:40 P3 result: a12 (a1+a2 rows) = no change on val A (0.4: -0.2 pt; 0: +0.5 pt, se 1.5-1.7). Production keeps a1 at 0.4.
  P2 redo started (P4a): paired start data, A = start now vs B = skip only this candidate (new Switch.skip_at),
  same redraw, cap 150 s, candidates thinned evenly over the whole game (V3_AF_EVEN), seeds 5_000_100+.
  Speed work (Neon + DeepSeek, reviews/neon-2026-12-13-speed): wave 1 integrated and deployed (2907910, same moves, ~1.8x).
- 01:05 P2c (val A): veto 3.05 = no change (348-33-19 vs 352-37-11, dwin 0.0), veto 4.11 = worse (-6.4 pt, draws 62).
  Start veto s1 NOT adopted (production stays r1 + a1). P3a started: on-policy abort data (a1 on), 4_000_000+, K=2,
  stride 2, <=8/stack -> stop at ~4,500 rows, then train a2 on a1+a2 rows (a2 weight 2) and sweep on val A / val B.
- 00:20 (12-13) P2a stopped at 3,008 rows / 744 games. Start-veto sveto_s1 (h16 wd.05 ep8): held-out NLL gain +0.025;
  among r1 starts the lowest 20% by score lose within 90 s 6.0% vs 3.2% for the rest (weak). P2c: val A 400 seeds,
  veto thr 3.05 (~10% of r1 starts) and 4.11 (~20%), base = vA-a1-0.4.csv (a1 on).
- 19:30 P2a rate ~250 rows/h (about 3 candidates/game, K=4): stop moved to 3,000 rows (~07:00 on 12-13). Early: loss
  rate within 90 s of a start = 4.9% all candidates, 2.4% for r1 starts (e >= 2). Trainer: train/start_veto.py.
- 19:15 P1e (120k, stopped at 179 seeds as enough): a1 thr 0.4 167-11-1 vs base 267-28-5 (300), paired +4.2 pt (se 1.9).
  SHIPPED A1 to the simulator (commit 0c9e4fa, ren-ai-8 / v58 / app-v30, deployed). P2a start data running since 19:02
  (run/abortfork-5a54e9eb5890.exe, 3_000_000+, K=4, abort a1 on, V3_CANDX=0, <=8 moments/game 8 decisions apart).
  Next: stop P2a at ~7,000 rows, train start-veto (label = loss within 90 s of a forced start), sweep V3_SVETO_THR on val A,
  confirm on val B (base = a1 on).
- 18:13 P1d (val B, 800 seeds from 8_000_000): base 683-109-8 (85.9%, die 3.9%); a1 thr 0.4: 701-79-20 (88.9%), dwin +3.0
  (se 1.1), ddie -1.5 (se 0.7), 0.65 aborts/game -> gate passed, A1 = abort_a1 @ 0.4. thr 0.2 similar (+2.9, more aborts).
  P1e: 120k-node check (300 seeds from 9_000_000), then ship A1 to the simulator if not worse; then phase 2.
- 16:35 P1c (val A, 400 seeds): base 350-40-10, die 4.2%. a1 thr 0.4: 352-37-11, dwin +0.6 (se 1.6), die 1.5% (-2.8, se 1.0),
  0.77 aborts/game. thr 0: dwin +0.1, die 1.2%, 3.1 aborts/game, draws 23. thr -0.3: dwin -6.1. Base losses: 17 stack/REN,
  7 <5 s after a REN, 4 at 5-15 s, 12 >15 s after. P1d: val B 800 seeds from 8_000_000 (base, thr 0.4, 0.2).
- 15:20 P1a stopped at 7,240 rows / 377 games. Abort model a1 (h32 wd.02 ep6, models/abort_a1.txt): held-out NLL ~=
  constant; top decile actual gain +0.36/12 per future, rest <= 0. Death head (runs/long1/death_head.py): even rows with
  23% stack/REN death risk show ~0 gain from aborting (normal play dies there too). P1c sweep running on val A
  (400 seeds from 7_000_000: base, thr 0 / 0.4 / -0.3).
- 12:55 abortfork 8fa98f48482e adds last_ren_end_ms,last_ren_len to games.csv; use it for every bench from now (the baseline arm
  of the phase-1 sweep answers how many normal-mode losses come right after a REN).
- 09:55 P1a at 3,259 rows / 180 games (~750 rows/h). Preliminary abort model (h16, wd .05, 8 ep): abort on average
  -4.3 pt per moment; model ranks bad aborts well but no region with positive gain yet. Autopsy: games that died in
  stack/REN (7/180): abort +14 pt per moment; games lost in normal mode (26/180): abort ~0. Losses are mostly in normal
  mode. Stop P1a at ~7,200 rows (~15:00), then train/sweep.
- 05:38 P0b done (abortfork 4774bf8, 800 seeds from 1_000_000, 30k): plan 691-103-6 (86.8%) vs old 613-173-14 (77.5%),
  paired +9.2 pt (se 1.9); deaths in stack/REN 5.0% vs 8.5%. Most plan losses are in normal mode (see autopsy). P1a running.
- 2026-12-12 ~05:10 Quick full-match check (oracle exe 17ce806, 400 seeds from 230000, 30k, opp = attack bot): new
  stacker (V3_PLAN, cma1 gen30) 348-47-5 vs old stop rule 313-80-7; paired 78 better / 42 worse games (+8.8 pt wins).
- 2026-12-12 ~05:00 Phase 0 tooling done (commit 4774bf8: abortfork, abort hook, OppFc determinism fix; fork==replay
  checked 6/6). Pipeline `runs/long1/phase01.sh` running: P0b bench (plan vs old, 800 seeds from 1_000_000, 30k),
  then P1a abort data (1500 seeds from 2_000_000, K=2, stride 2, <=8 moments/stack, DIV=1). Progress in
  `runs/long1/progress.log`. Next: analyse P0b with `runs/long1/bench.py p0-old.csv p0-plan.csv`; after P1a,
  death autopsy (dying games: rows where abort beats continue) and `train/abort_pred.py`.
