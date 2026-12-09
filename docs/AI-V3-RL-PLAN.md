# ai-v3 REN: plan from the learned trigger to reinforcement learning (2026-12-10)

## Where we are
- Predictor r1 (MLP) is trained on oracle rows. Each row is "start the REN stack now" at a candidate moment, with 12 simulated futures and the win/loss count within 30 s.
- With predictor threshold +2, the trigger scored 112-50-238 over 400 games, against 63-36-301 for "never REN" and 120-83-197 for the hand rule.
- Weaknesses:
  - The oracle rows are expensive: 12 futures for one label.
  - Candidates are sparse: one every 30 pieces.
  - The only decision learned is "start now or not". Normal play does not steer toward REN-friendly positions; the AI waits for one to happen.
  - Well choice, the stack, and when to fire are still hand-written.
  - The label covers only 30 s after the decision, not the whole game.

## Direction
Self-play reinforcement learning, starting from r1. Every real game is data: each decision taken in it gets the actual result of the game. No more 12-future rows.

## Phase 1: start decision by self-play (policy iteration)
1. **Recorder.** Play games with the current policy (r1 at +2) plus exploration.
   - Dense candidate moments: every few pieces instead of every 30.
   - At some moments start the stack at random, or with a lowered threshold. The data must also cover "started where it would not have" and "waited where it would have started".
   - Log per moment: features (as now), action (start / wait), and what followed: game result, time to the result, max REN, sent difference.
2. **Targets.**
   - Q(s, start) and Q(s, wait) = outcome of the rest of the game under the current policy: win +1, loss −1, draw 0.
   - Possibly also an "outcome within H s" head to cut variance.
   - TD bootstrapping between consecutive moments (value of the next moment) cuts the noise of long games.
3. **Policy.** Start when Q(start) − Q(wait) > margin.
   - Retrain, bench, repeat: about 3–5 rounds, each round on new games of the newest policy.
4. **Use of the old data.** The oracle rows (22k+) initialise Q(start) and stay as an extra training set.
5. **Cost.** One game gives dozens of decisions, against one decision per 12 futures now: roughly 10× more data per CPU hour, likely more.

## Phase 2: decisions during the REN
Add these as learned actions, with the same data and the same targets:
- well choice (0–6 at the start moment);
- give up the stack (go back to normal play);
- fire the REN now vs keep stacking;
- (later) hold the T piece for cancels, timing against incoming garbage.

## Phase 3: steer normal play toward winning REN situations (the main goal)
- Give the normal search a learned "REN potential" term at its leaves: value of the best REN option from that position (including the opponent's state).
  - The search then prefers placements that build toward a good REN start instead of waiting for one.
- This needs a fast model: board-only or cheap features, small MLP, no opponent forecast search per leaf. Distil it from the Phase 1 Q model.
- Weight λ of the term: tuned by bench, then learned in the same self-play loop.

## Phase 4 (later): one value network for the whole game
- Win probability from both sides' state, used as the leaf value of normal, stack and REN modes.
- Self-play with varied opponents: attack type, dig type, latest self.

## Evaluation (every step)
- Fixed paired benches.
  - 400 games on unused seeds vs the attack-type opponent, 30k vs 30k.
  - Compare against the previous best (now: pred2 = +62).
  - Report W, L, D, W−L, and the paired margin ± SE.
- Replay pages of wins and losses for a visual check.

## Compute
- Search is CPU-only: 12 cores / 24 threads, about 700 games/h at 30k vs 30k on 22 threads.
- Training runs on the GPU (RTX 5060).
- One heavy job at a time: oracle collection stops once the self-play recorder runs.
