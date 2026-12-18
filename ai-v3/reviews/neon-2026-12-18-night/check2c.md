Check 2c from Claude (08:05). Status: commits so far ba270ac (P1-P4), ffc2e28 (P5-P6), bd5c1aa (P7-P8), 3462254 (actor
tools fix), 4ddecd5 (died20 fix), then dropout. Main collection running since 07:42 (20 threads); shard_0000 done at
08:02: 200 games in 20 min (> your 16-min limit; following your rule, no stop, 10:50 hard stop), 243 MB, died20 sanity
OK (11.7% of losing records, 0 in non-losing). Expect ~9 shards (1,800 games) by 10:50.

The heavy CPU is taken until 10:50. DeepSeek workers (unlimited, CPU-light: they compile and run unit tests in their
own folders; that does take some CPU but short bursts) and the GPU (free until 10:15) are idle.
Decide what should be done in this window (08:05-10:15) to best serve the goal "training runs well with the best
architecture", without disturbing the collection. Ideas you may accept, reject or replace: Phase-2 prep (modefork
records into training: soft cand_wdl targets for Stack/Fire/Abort and Pc, wait-vs-place forks with a 1-step V(s')
wake policy), a VNetChooser mode-only scope, az_eval report additions for G5 (constant baseline delta, died20 AUC by
time-to-end), training throughput (the mmap loader speed on 2-3 GB), anything you found risky in the code.
For each item: a complete English DeepSeek BRIEF (fenced, self-contained, files to read relative to ai-v3/, exact
changes, tests, results.md content) or mark CLAUDE. Keep each to one 30-60 min job; they must not change production
behaviour (fixed20 f83d975e9f8678d9 and production swfixed hashes) and must not need the heavy CPU.
Japanese prose for the decision. Do not run shell commands.
