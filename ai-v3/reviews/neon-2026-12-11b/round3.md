# Round 3 — adversarial pass on your own v2 (reviews/neon-2026-12-11b/r2.md)

Corrections:
1. My brief was wrong about the node count: the stacker is `CcStyleBot::new(base.nodes)` with base = `own30` → **30k nodes**
   per move (the `600` in `make_switch(me, 600, ...)` is `st_hf`, the fuel reward). The opponent is also own30. So our tree
   is shallow (30k nodes; with reuse `V3_REUSE=1`). Re-check every claim in v2 that relied on 600k (tree depth, how many
   plies the rise schedule actually lands inside the tree, forecaster cost ratio).
2. You were right and I was wrong on (a): new garbage enters at the bottom, so with existing garbage the topmost garbage
   row (the hole that matters) stays the old one. Only with no garbage yet (opening) does the first rise create a new,
   unknown hole. Keep that.

Task — attack your own v2 as a hostile reviewer, then give v3:
1. What in v2 is over-engineered for a 30k-node tree and could be cut without losing the owner's goals
   (forecast as rising garbage inside the search; no separate flatten mode; temporary 下穴-rule violation allowed when the
   forecast says it can be repaired in time; learned fire timing; death < 0 REN; many tuned parameters)?
   Candidates to scrutinise: Node.closed, in-tree V_fire vs. a root-only comparison, PlySched hysteresis, fc_lead_ms,
   fc_far_weight, the 7 V_fire params, the post-REN continuation, the exact reward numbers.
2. What is most likely to silently go wrong (bugs that would not crash but would make the experiment meaningless), and
   which cheap test catches each.
3. v3: the minimal-but-complete design, as an ordered list of steps, each with: what to build, the test/measurement, the
   go/no-go criterion, and the approximate CPU time on 12 threads (one heavy job at a time).
Keep it concise (aim for under ~2,500 words). Markdown on stdout. You may read repo files (read-only).
