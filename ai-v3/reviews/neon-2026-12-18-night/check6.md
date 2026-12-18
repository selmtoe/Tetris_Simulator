Check 6 from Claude. You decide the direction; Claude only reports facts and executes. No options are proposed here on
purpose: decide freely what to do next (any direction, including stopping or changing the overall approach).

Facts since check 5 (your check-5 design was implemented as modefork --score near, commit 6854a83, frozen
run/modefork-6854a83a5f7a.exe; 13 tests pass; production unchanged, fixed20 hash f83d975e9f8678d9):

Step 1 (10 games, seed0 900000, k=4, H=25 s, near score): caps A (nodes 3000, pred stride 4, surv min h 10) vs B
(nodes 6000, stride 1, surv 0). core-s/pos/pass 35.9 vs 91.2 (2.5x). stack die% 14.0 vs 13.1. Start-Normal pos0
(Start better) 10% vs 60%, mean_d0 -0.60 vs -0.19. Fire-Stack pos0 5% / 0%. Claude judged the caps unsafe for
Start/Normal and ran Step 2 uncapped.

Step 2 (50 games, 155 positions: 57 normal_start, 98 stack_step; uncapped; --vnet v1_best.az for the same-rollout wdl
control; log ai-v3/logs/mf_near_g6.log):
  modefork leaf_eval 72.8% (alive at +25 s), core_s_per_pos_pass 105.0 (normal 75.8, stack 122.0),
  forced_fallback 0, forced_miss 0, normal_t_median 32.4 s, stack_sp median 6 max 11.
  NEAR_STATS normal_start: kill 10.7% die 6.4% alive 82.9% mean|datk| 6.39 max_ren 5.06
  NEAR_STATS stack_step:   kill 10.7% die 20.4% alive 68.9% mean|datk| 6.58 max_ren 6.31
  AGREE_PAIR (rho / sign_agree / pos0 / margin05_agree / mean_d0 / std_d0):
    near Start-Normal n=57: 0.21 / 57.9% / 38.6% / 56.2% / -0.30 / 0.79
    near Fire-Stack  n=98: 0.42 / 96.9% /  1.0% / 97.9% / -1.16 / 0.82
    near Abort-Stack n=98: 0.35 / 86.7% / 11.2% / 89.4% / -0.77 / 0.78
    wdl  Start-Normal: 0.39 / 63.2% / 45.6% / 62.0% / -0.18 / 0.73
    wdl  Fire-Stack:   0.25 / 92.9% /  3.1% / 92.8% / -1.11 / 0.68
    wdl  Abort-Stack:  0.22 / 84.7% / 12.2% / 85.4% / -0.78 / 0.71
  stack_step 3-way top1 agree near 84.7% (margin05 89.2%), wdl 83.7%.
Your G6 bars: Start-Normal rho>=0.65, Fire-Stack rho>=0.60, Abort-Stack rho>=0.60, near beats wdl by +0.10,
pos0 15-85%, cost <=35 core-s -> FAIL on rho (all), Start-Normal near<wdl, Fire-Stack pos0 1%, cost 105.

Everything else from earlier checks still holds (G5 pass; human-data pretraining tiny CE gain only; AI advantage
autocorrelation +10 s 0.05). The user wants you to decide fully.

Give: your verdict on what these results mean, and the exact next step(s). If the next step needs code, give one
complete English DeepSeek BRIEF fenced with ````markdown (production must stay untouched); if it needs runs, give the
exact commands/settings and pass bars. Japanese prose for the decision.
