# Long unattended plan (40–60 h) for ai-v3 REN AI — please review and design

You are reviewing a plan for a Tetris-like versus game AI (PPT-style rules). Source code is readable under
`C:\Users\hirom\Documents\tetris ai\ai-v3` (Rust: `core/src/ccsearch.rs`, `bench/src/lib.rs` module `switch`,
`bench/src/bin/oracle.rs`, `bench/src/bin/drill.rs`, `bench/src/bin/stopbranch.rs`, `bench/src/bin/branch.rs`;
Python: `train/oracle_pred.py`, `runs/cma1/cma1.py`). The previous design review is in
`reviews/neon-2026-12-11b/` (BRIEF.md, r1–r3.md, PLAN-ja.md) — read it for context on the V3_PLAN stacker.

## The bot (Switch) today
Modes Normal → Stack → Ren → Done (restarts allowed). Normal = attack-type DAG search bot ("CC-style", 30k nodes).
- **Start decision**: learned predictor `models/oracle_pred_r1.txt` (train/oracle_pred.py). It was trained on
  oracle data (`bench/src/bin/oracle.rs`, datasets data/oracle3..8, largest oracle8 = 33k rows) collected with the
  **old** stacker (height-cap stop rule "b6": fire when height+pending ≥ 20, no attack forecast). At candidate
  moments it predicts win/loss/draw of "start stacking now" vs "never"; it starts when predicted margin ≥ +2.
- **Stacker (new, V3_PLAN, shipped 2026-12-12)**: the opponent's attack is forecast with an opponent-model AI
  (OppFc, opponent's weights, 5k nodes, real timing), pending/incoming/forecast garbage rise as solid rows inside
  the stacker's search at their lock slot; the search also carries a "fire here" stop value per node; the root
  fires when its stop value beats every move. 12 parameters tuned by CMA-ES (30 generations) on a drill
  (stack against an attacking opponent; reward = REN-based, capped at 15 REN; death while stacking/REN = −12).
  Result on 300 held-out drill episodes vs b6: +1.09 score (se 0.63), deaths 9.0% → 4.7%, kill 34%≈34%,
  REN≥13: 49% vs 48%. Not yet measured in full matches.
- The user watched it in the simulator: stacking under forecast attack is "very high completion". Problems:
  (1) **start timing is bad**, (2) it should learn to **compromise** = abort the REN stack and hand control to
  the normal attack AI immediately (that is all "compromise" means). The user believes the death rate can drop
  while keeping the win rate.

## The user's idea for labels (agreed)
Counterfactual branching. Take games; at stacking moments fork the game: (a) continue the REN plan, (b) abort →
normal attack AI from this moment. Play both to the end (several futures each: redraw unseen pieces and garbage
holes). In games where continuing died, there is a boundary: before it, switching would have survived/won; after
it, too late. In games where continuing survived, continuing was right — also labels. Same machinery gives the
start decision: at non-stacking moments, "start now" vs "not now" (this is what oracle.rs already does).
So one data pipeline → two decision models (start, abort), both trained on the **new** stacker.

## Known costs (this PC: 24 threads, one heavy job at a time)
- oracle8 (old stacker): ~1,750 games, 3 futures per candidate, REN branch played 30 s past the decision → 33k rows
  in ~19 h wall.
- Full match bench (predbench / oracle.rs with max_cands 0): 400 seeds ≈ 14 min. Paired win-rate SE at 400 seeds
  ≈ 2–2.5 points.
- Drill 300 episodes ≈ 2 min. CMA-ES generation (12 candidates × 128 episodes) ≈ 7–13 min.
- Simulator now gives the REN AI 120k nodes (Cold Clear's default); all training so far was at 30k.

## Constraints
- Unattended 40–60 h, no human. Every phase needs automatic gates and a fallback so no time is wasted if a phase
  fails or is worse. Log to files; commit source before each build; freeze each exe as `run/<bin>-<sha12>.exe`.
- One heavy CPU job at a time. Never touch other projects' data.
- Root-cause fixes only, no per-case hacks; no hand-written rule filters for the start decision (learned).
- Ship to the simulator only through a clear gate (full-match win rate not worse AND death rate lower, on fresh
  seeds, paired). The user will review in the morning.
- The user's view on REN kill: 13 REN borderline, 15+ comfortable; no forced early fire.

## Questions — please answer concretely
1. Critique the label design (continue vs abort; start vs not). Pitfalls: selection bias (only dying games),
   label noise (how many futures per fork?), horizon (play to game end vs fixed window), what exactly the target
   is (P(win) difference? win − loss?), how the abort model's input features should look (board, stack state,
   own/opponent forecast, incoming, opponent board), and whether abort should be a root action compared against
   the stacker's own values or a separate classifier with a threshold. How to avoid the start↔abort loop
   (abort then immediately restart).
2. The ordering: the start model depends on stacking+abort behaviour, and abort labels depend on which starts
   happen. Propose an iteration scheme (e.g. round 1 abort labels from current starts; round 2 start labels
   with abort enabled; …) that fits the time.
3. A full **schedule for ~50 h** with phases, hours, compute, sample sizes, the automatic gate at each phase and
   what to do on failure. Include a cheap first phase (e.g. classify the 4.7% drill deaths and full-match deaths:
   how many were "abort would have saved").
4. 30k vs 120k nodes for data and evaluation.
5. Anything else that would waste the 50 h, and how to make the run robust (crash resume, disk, determinism
   checks).
Answer in English, structured, concise but complete. This is planning only — do not edit files.
