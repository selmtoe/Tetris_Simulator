Check 8 from Claude: OVERALL STRATEGY decision (not a gate). You decide; Claude only reports facts and executes. The
user wants the long-term plan decided thoroughly NOW, while the Phase-2A collection (your check-7 step 3) keeps
running in the background (data/mf_p2a_r1, 1,500 games, K=1; G6-B passed). Do NOT run any shell command; only read
files inside the repository folder given by --add-dir. Read ai-v3/ROADMAP.md, ai-v3/AZ-DESIGN.md, this folder's
LOG.md and REPORT-2026-12-18.md, human-data/RESULTS.md, and the memory-derived rules in LEAD.md.

The user's question and idea (their words, translated): "What is the real bottleneck? Is it a ceiling? Is it that
Tetris returns to even so fast that it is hard? But positions exist where building a REN wins, so the AI could play
to always move toward such positions. What is hard about that?" And: "Data collection takes long, so we should decide
the direction thoroughly first."

Facts Claude gave the user (verify or correct them):
- Phase-2A only changes mode switches (start stack / fire / abort); placement is still the hand-written evaluator +
  search (production: own30 theta_snap_0850, 30k nodes in tests, 120k in the simulator). G6-B showed the production
  mode rules already agree well with 25 s outcomes (rule=StartStack: start better in 93.5% of non-ties; rule=Normal:
  start better in 29%; rule=Stack: fire better in 8.5%; rule=Fire: 50/50), so Phase-2A headroom looks small.
- Match-outcome V cannot rank positions >20 s before the end (loss AUC 0.53-0.61); AI advantage autocorrelation
  +10 s 0.05; within 25 s the WDL_25 net is good (die AUC 0.838, kill 0.892, died20 0.891).
- Fork cost: ~15 core-s per position at K=1 (6k-node rollouts, 25 s horizon). Machine: one laptop, 24 logical CPU
  threads, RTX 5060 Laptop GPU; one heavy CPU job at a time. Eval: net eval_state 0.21 ms, 32 candidates 3.6 ms.
- Collection speed observed: ~500 games of mf_p2a_r1 in well under the estimated time (check the log
  ai-v3/logs/mf_p2a_r1.log yourself if needed).

Decide, concretely and with justification:
1. What the true bottleneck(s) to large strength gains are (measurement/target, credit assignment, compute,
   search vs net, opponent model, anything else), and whether the user's idea (a measurable near-horizon yardstick
   such as "if I start/continue a REN now, do I win the exchange", then make placement/mode decisions move toward
   states where it is high) is the right core, wrong, or needs modification. Be adversarial to yourself.
2. The full roadmap from now to a clearly stronger production AI: phases, what each learns (which head, which target,
   which decisions: placement? mode? wait?), how targets are produced cheaply enough on this machine, data volumes,
   compute/time estimates, and the gate (losses-only paired test) for each phase. Include where the running Phase-2A
   fits (continue / use as step / stop) and what to do with its data.
3. Kill criteria: what result at each phase means "this direction is wrong, stop".
4. The exact next 1-2 actions Claude should take after the current collection finishes (and anything to start now in
   parallel that does not need heavy CPU, e.g. DeepSeek code work), with one complete English DeepSeek BRIEF fenced
   with ````markdown if code is needed now (production untouched).
Japanese prose for everything except the BRIEF.
