Check 7 from Claude. You decide the direction; Claude only reports facts and executes. No options are proposed on
purpose. Your check-6 design was implemented by DeepSeek (commit 69985eef569d, frozen run/modefork-69985eef569d.exe;
16 Rust tests + Python tests pass; production unchanged, fixed20 hash f83d975e9f8678d9). All runs used
source runs/long1/env.sh, V3_CAND_EQ=1, V3_CAND_STACK_NODES=6000, V3_CAND_ABORT_NODES=6000, default --me (production
own30 theta_snap_0850 ren=20), --max-pc-per-game 0. Do NOT run any shell command; only read files inside the
repository folder given by --add-dir.

Gate V-H25 (your exact step-2a command; models/az/h25/v1_h25.az, best epoch 11; logs/v1_h25_train.log,
logs/v1_h25_eval.log):
  die_25 AUC 0.838 (bar 0.85 -> FAIL by 0.012), kill_25 AUC 0.892 (pass), wdl_ce delta -0.181 vs constant,
  -0.111 vs heuristic (pass), azcheck state_max_diff 9.5e-7 (pass). Class shares pred/emp kill .108/.116 alive
  .853/.841 die .039/.044. By mode die AUC: Normal 0.838, Stack 0.733, Ren 0.920. By time-to-end (decided games):
  0-10 s loss AUC 0.976, 10-20 s 0.813, 20-40 s 0.610. died20 AUC 0.891. ECE 0.0074.

G6-A step 1 (20 games, seed 950000, k=2): opp-pred-stride 1 vs 4: Start-Normal lines identical (pos0 14.3%,
mean_d0 -0.268 both), stack die% 18.1 vs 18.6, cost 35.4 vs 31.0 core-s/pos -> stride 4 adopted.

G6-A audit (50 games, seed 960000, k=2, stride 4; logs/mf_emp_g6a.log): 241 positions (93 normal_start, 148
stack_step), forced_fallback 0, forced_miss 0, core_s_per_pos 31.0 (K=1 equiv 15.5).

EMP_STATS kind=normal_start rule=all positions=93 opt=normal futures=186 kill_pct=7.5 die_pct=4.8 alive_pct=87.6 mean_s=-0.0699
EMP_STATS kind=normal_start rule=all positions=93 opt=start_stack futures=186 kill_pct=15.1 die_pct=12.9 alive_pct=72.0 mean_s=-0.2366
EMP_STATS kind=normal_start rule=Normal positions=79 opt=normal futures=158 kill_pct=5.1 die_pct=5.7 alive_pct=89.2 mean_s=-0.1203
EMP_STATS kind=normal_start rule=Normal positions=79 opt=start_stack futures=158 kill_pct=8.9 die_pct=13.9 alive_pct=77.2 mean_s=-0.3291
EMP_STATS kind=normal_start rule=StartStack positions=14 opt=normal futures=28 kill_pct=21.4 die_pct=0.0 alive_pct=78.6 mean_s=0.2143
EMP_STATS kind=normal_start rule=StartStack positions=14 opt=start_stack futures=28 kill_pct=50.0 die_pct=7.1 alive_pct=42.9 mean_s=0.2857
EMP_STATS kind=stack_step rule=all positions=148 opt=stack futures=296 kill_pct=30.4 die_pct=6.8 alive_pct=62.8 mean_s=0.1014
EMP_STATS kind=stack_step rule=all positions=148 opt=fire futures=296 kill_pct=9.1 die_pct=19.3 alive_pct=71.6 mean_s=-0.4865
EMP_STATS kind=stack_step rule=all positions=148 opt=abort futures=296 kill_pct=2.7 die_pct=19.9 alive_pct=77.4 mean_s=-0.5709
EMP_STATS kind=stack_step rule=Stack positions=98 opt=stack futures=196 kill_pct=29.1 die_pct=7.1 alive_pct=63.8 mean_s=0.0765
EMP_STATS kind=stack_step rule=Stack positions=98 opt=fire futures=196 kill_pct=0.5 die_pct=26.0 alive_pct=73.5 mean_s=-0.7755
EMP_STATS kind=stack_step rule=Stack positions=98 opt=abort futures=196 kill_pct=1.5 die_pct=17.9 alive_pct=80.6 mean_s=-0.5204
EMP_STATS kind=stack_step rule=Fire positions=50 opt=stack futures=100 kill_pct=33.0 die_pct=6.0 alive_pct=61.0 mean_s=0.1500
EMP_STATS kind=stack_step rule=Fire positions=50 opt=fire futures=100 kill_pct=26.0 die_pct=6.0 alive_pct=68.0 mean_s=0.0800
EMP_STATS kind=stack_step rule=Fire positions=50 opt=abort futures=100 kill_pct=5.0 die_pct=24.0 alive_pct=71.0 mean_s=-0.6700
PAIR_STATS pair=Start-Normal rule=all n=93 pos0_pct=15.1 neg0_pct=18.3 tie0_pct=66.7 mean_d0=-0.1667 std_d0=0.8176
PAIR_STATS pair=Start-Normal rule=Normal n=79 pos0_pct=10.1 neg0_pct=19.0 tie0_pct=70.9 mean_d0=-0.2089 std_d0=0.8214
PAIR_STATS pair=Start-Normal rule=StartStack n=14 pos0_pct=42.9 neg0_pct=14.3 tie0_pct=42.9 mean_d0=0.0714 std_d0=0.7525
PAIR_STATS pair=Fire-Stack rule=all n=148 pos0_pct=8.8 neg0_pct=56.1 tie0_pct=35.1 mean_d0=-0.5878 std_d0=0.9995
PAIR_STATS pair=Fire-Stack rule=Stack n=98 pos0_pct=6.1 neg0_pct=71.4 tie0_pct=22.4 mean_d0=-0.8520 std_d0=1.0790
PAIR_STATS pair=Fire-Stack rule=Fire n=50 pos0_pct=14.0 neg0_pct=26.0 tie0_pct=60.0 mean_d0=-0.0700 std_d0=0.5197
PAIR_STATS pair=Abort-Stack rule=all n=148 pos0_pct=4.7 neg0_pct=64.2 tie0_pct=31.1 mean_d0=-0.6723 std_d0=0.9349
PAIR_STATS pair=Abort-Stack rule=Stack n=98 pos0_pct=7.1 neg0_pct=64.3 tie0_pct=28.6 mean_d0=-0.5969 std_d0=0.9494
PAIR_STATS pair=Abort-Stack rule=Fire n=50 pos0_pct=0.0 neg0_pct=64.0 tie0_pct=36.0 mean_d0=-0.8200 std_d0=0.8875
PAIR_STATS pair=Abort-Stack rule=Abort n=0 pos0_pct=0.0 neg0_pct=0.0 tie0_pct=0.0 mean_d0=0.0000 std_d0=0.0000

Against your G6-A bars: cost pass; forced pass; StartStack rule positions 14 (<20 FAIL); Fire rule positions 50
(pass); Start-Normal overall pos0 15.1% (bar 20-80% FAIL); mean_d(rule=StartStack) +0.071 > mean_d(rule=Normal)
-0.209 (pass); Fire-Stack rule=Fire pos0 14.0% (bar >=15% FAIL); mean_d(rule=Fire) -0.07 > mean_d(rule=Stack)
-0.85 (pass). Abort rule positions: 0.

Give your verdict and the exact next step(s). If code is needed, one complete English DeepSeek BRIEF fenced with
````markdown (production untouched); if runs, exact settings and pass bars. Japanese prose for the decision.
