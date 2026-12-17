Adversarial review of a training plan. Reply in Japanese, final answer only (no progress narration). Do NOT run any
shell command or git; only read files.

Project: a Tetris battle AI (Puyo Puyo Tetris 2 rules) in ai-v3/. Goal: near-zero losses against strong opponents.
The current production bot ("Switch", bench/src/lib.rs) is rule-based: a cold-clear-style search for normal stacking
(core/src/ccsearch.rs, hand-tuned theta runs/tune5/theta_snap_0850.json), a 4-wide REN stacking mode, and many
hand-written thresholds. Read ai-v3/AZ-DESIGN.md (the AlphaZero-style plan), ai-v3/WAIT-THEORY.md (waiting as a
candidate move, just implemented), ai-v3/ROADMAP.md, then the code you need: bench/src/bin/actor.rs (data generation),
bench/src/bin/branch.rs (an existing "replay the same game from decision N with a different choice" tool),
core/src/azdata.rs, core/src/encode.rs, train/az_train.py, train/az_model.py, bench/src/waitcand.rs, bench/src/cands.rs.

The plan being proposed now (attack THIS):
1. First build the improvement operator (the MCTS role): in each generated game, at one position (preferring forced
   positions and mode-change points), branch the top 4-6 candidates (normal moves, mode candidates such as "start the
   4-wide stack", and wait candidates W(p, delta)), play each branch 60-90 s with both sides moving, 2 chance samples
   (piece order and garbage holes) shared by all candidates, and use the best candidate as the policy target.
   Built by extending branch.rs.
2. Round 1: the current production bot plays (opponents: production copy / attack-type / opening-REN pool / itself),
   ~15k games, one forced alternative per game (half a stack start, half a random wait with random wake answers);
   records every 8 decisions in Normal mode plus forced and wake turns; value head = game result, aux heads = death in
   20 s, attack difference in 30 s, max REN in 60 s; policy head = the branch result where present, else the search
   value softmax. Train on GPU (RTX 5060).
3. From round 2: real self-play: the bot using the newest net plays itself (40%) and others; branch again; train;
   accept a new net only if it does not lose more than production (400 games, +400 if close). Judged by losses only;
   draws are not worse.

The user's worry: the data quality is poor and the bot cannot get stronger this way. Questions to answer:
- Can this loop actually produce a bot stronger than production? Where does real improvement come from, and is the
  branch operator strong/clean enough (noise from 2 chance samples, 60-90 s horizon, rollouts by the old policy,
  one position per game, the opponent model in rollouts)? Estimate how many games/branches the signal needs.
- Is round 1 data (production play + rare forced moves, records every 8 decisions) useful or mostly wasted?
- Will the net be used at all in play (where does it enter the decision: reranking candidates, mode choice, waits)?
  If the net only reranks the existing search's top candidates, is the ceiling just production?
- Is the order right (operator first, then round 1, then self-play)? What should come first instead?
- Cost: real CPU hours on this PC (a game takes ~4.5 s wall per 8 threads today), and whether a cheaper design gives
  the same signal (e.g. more branches per game, shorter rollouts with a value net, oracle positions, etc.).
- Anything in the existing code that would silently corrupt the targets (labels, flags, forced-move handling,
  wait records, encode v4, the policy target for wait candidates which is currently none).

Be hostile and concrete: file + line or design section, the failure scenario, and a cheap way to show it. No praise.
End with: (a) your verdict on whether to proceed with this plan as is, (b) the plan you would run instead, in order,
(c) your ranked top 10 problems.
