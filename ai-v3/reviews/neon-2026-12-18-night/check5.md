Check 5 from Claude (user-approved direction, 2026-12-18 evening). Review this direction adversarially and, if GO, give the
exact design + one complete English DeepSeek BRIEF. Do not run shell commands.

Context (all committed): Phase 1 done (v1_best.az, G5 pass). G6 failed: modefork --agree (same positions, two passes)
normal_start rho 0.44-0.49, stack_step rho 0.27-0.47; cost 52-79 core-s/position/pass. Leaf V(s_T) at +15 s is used
for 94% of rollouts, but V is near chance >20 s from the end (loss AUC 0.53-0.60) and overconfident.
New measurement (reviews/neon-2026-12-18-night/human-data/RESULTS.md): in AI self-play an advantage evaporates within
5-10 s (garbage-row lead autocorrelation +10 s = 0.05, +30 s = 0.01); in human play +10 s = 0.36, +30 s = 0.11; even
humans are unpredictable >40 s out. Human-data pretraining gave only a tiny CE gain (10-20 s), no AUC gain.

User's direction: stop asking "who wins the match" at the leaf. REN decisions (start stack / keep stacking / fire /
abort; PC dropped) are 15-30 s decisions, so score the forked branches by NEAR-HORIZON outcomes measured directly in
the rollout, no leaf net needed, e.g. within H = 20-30 s after the fork:
  (1) died (me) / killed (opp) within H  [dominant term],
  (2) net landed garbage difference over [t, t+H] (by the zero-sum cancel rule, landed diff = attack diff, see
      memory: cancel is zero-sum), possibly plus a terminal danger term (incoming+pending at t+H, max height),
  (3) REN length achieved (secondary).
Risks we know: myopia (fire now wins 20 s attack diff but leaves no material -> loses later); abort (re-stacking) is
known to be very weak; the final judge stays the paired-seed gate counting LOSSES vs production.

Decide: (a) GO/NO-GO and the exact score formula S (weights, H, normalisation, how to keep CRN fair: same hidden
bags/garbage holes across branches, both branches run the same H), what to store as the training target (soft policy
over forked options from S, and/or regression targets), and whether V(s_T) should be kept as a small term;
(b) the exact G6 re-test (games, k, H, kinds, pass bar) and a cheap control to show the new score is more
reproducible than the old one on the SAME positions (e.g. compute both scores in one run);
(c) one DeepSeek BRIEF changing only bench/src/bin/modefork.rs (+ its tests) so production is untouched; include
--score {wdl,near} and per-choice rho output (Fire-Stack, Abort-Stack, Start-Normal) in --agree; rollout cost caps
(e.g. V3_SURV / opp_forecast lighter only inside rollouts) if you judge them safe.
Japanese prose for the decision; the BRIEF in English, fenced with ````markdown.
