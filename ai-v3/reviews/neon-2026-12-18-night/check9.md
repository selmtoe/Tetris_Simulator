Check 9 from Claude. You decide; Claude reports facts and executes. No proposals from Claude. Do NOT run any shell
command; only read files inside the repository folder given by --add-dir.

Since check 8: DeepSeek N4 integrated (commit fe6059b; az_eval --ablate-plane, per-action AUC, by_rule,
train_phase2a.sh horizon/lambda/max-dloss flags; all tests pass incl. the bash dry-run test).
Collection data/mf_p2a_r1 finished (seed0 2000000 instead of 200000 because 200000 is the seed0 of az_p1_main, the
V training games): 1,500 games, 8,606 positions, 21,705 rollouts, forced_fallback 0, forced_miss 0, 17.3 core-s/pos,
wall 7.8 h at 16 threads. Log: ai-v3/logs/mf_p2a_r1.log. Its PAIR_STATS / EMP_STATS:
EMP_STATS kind=normal_start rule=all positions=4113 opt=normal futures=4113 kill_pct=6.9 die_pct=9.9 alive_pct=83.2 mean_s=-0.2288
EMP_STATS kind=normal_start rule=all positions=4113 opt=start_stack futures=4113 kill_pct=25.5 die_pct=11.2 alive_pct=63.3 mean_s=-0.0810
EMP_STATS kind=normal_start rule=Normal positions=1831 opt=normal futures=1831 kill_pct=7.1 die_pct=4.9 alive_pct=88.0 mean_s=-0.0748
EMP_STATS kind=normal_start rule=Normal positions=1831 opt=start_stack futures=1831 kill_pct=14.6 die_pct=17.3 alive_pct=68.1 mean_s=-0.3714
EMP_STATS kind=normal_start rule=StartStack positions=2282 opt=normal futures=2282 kill_pct=6.7 die_pct=14.0 alive_pct=79.3 mean_s=-0.3523
EMP_STATS kind=normal_start rule=StartStack positions=2282 opt=start_stack futures=2282 kill_pct=34.3 die_pct=6.4 alive_pct=59.4 mean_s=0.1521
EMP_STATS kind=stack_step rule=all positions=4493 opt=stack futures=4493 kill_pct=33.1 die_pct=5.5 alive_pct=61.4 mean_s=0.1671
EMP_STATS kind=stack_step rule=all positions=4493 opt=fire futures=4493 kill_pct=10.8 die_pct=19.9 alive_pct=69.3 mean_s=-0.4908
EMP_STATS kind=stack_step rule=all positions=4493 opt=abort futures=4493 kill_pct=2.0 die_pct=22.5 alive_pct=75.5 mean_s=-0.6564
EMP_STATS kind=stack_step rule=Stack positions=2993 opt=stack futures=2993 kill_pct=30.2 die_pct=6.5 alive_pct=63.3 mean_s=0.1073
EMP_STATS kind=stack_step rule=Stack positions=2993 opt=fire futures=2993 kill_pct=0.5 die_pct=26.5 alive_pct=73.0 mean_s=-0.7898
EMP_STATS kind=stack_step rule=Stack positions=2993 opt=abort futures=2993 kill_pct=1.3 die_pct=23.0 alive_pct=75.7 mean_s=-0.6776
EMP_STATS kind=stack_step rule=Fire positions=1500 opt=stack futures=1500 kill_pct=39.1 die_pct=3.5 alive_pct=57.5 mean_s=0.2867
EMP_STATS kind=stack_step rule=Fire positions=1500 opt=fire futures=1500 kill_pct=31.2 die_pct=6.9 alive_pct=61.9 mean_s=0.1060
EMP_STATS kind=stack_step rule=Fire positions=1500 opt=abort futures=1500 kill_pct=3.4 die_pct=21.6 alive_pct=75.0 mean_s=-0.6140
EMP_STATS kind=stack_step rule=Fire_surv positions=49 opt=stack futures=49 kill_pct=36.7 die_pct=6.1 alive_pct=57.1 mean_s=0.1837
EMP_STATS kind=stack_step rule=Fire_surv positions=49 opt=fire futures=49 kill_pct=8.2 die_pct=18.4 alive_pct=73.5 mean_s=-0.4694
EMP_STATS kind=stack_step rule=Fire_surv positions=49 opt=abort futures=49 kill_pct=6.1 die_pct=20.4 alive_pct=73.5 mean_s=-0.5510
EMP_STATS kind=stack_step rule=Fire_plan positions=1451 opt=stack futures=1451 kill_pct=39.1 die_pct=3.4 alive_pct=57.5 mean_s=0.2901
EMP_STATS kind=stack_step rule=Fire_plan positions=1451 opt=fire futures=1451 kill_pct=32.0 die_pct=6.5 alive_pct=61.5 mean_s=0.1254
EMP_STATS kind=stack_step rule=Fire_plan positions=1451 opt=abort futures=1451 kill_pct=3.3 die_pct=21.6 alive_pct=75.1 mean_s=-0.6161
PAIR_STATS pair=Start-Normal rule=all n=4113 pos0_pct=26.5 neg0_pct=9.9 tie0_pct=63.6 pos_nontie_pct=72.8 mean_d0=0.1478 std_d0=1.2604
PAIR_STATS pair=Start-Normal rule=Normal n=1831 pos0_pct=10.3 neg0_pct=14.9 tie0_pct=74.8 pos_nontie_pct=40.9 mean_d0=-0.2966 std_d0=1.1382
PAIR_STATS pair=Start-Normal rule=StartStack n=2282 pos0_pct=39.5 neg0_pct=5.9 tie0_pct=54.6 pos_nontie_pct=87.0 mean_d0=0.5044 std_d0=1.2403
PAIR_STATS pair=Fire-Stack rule=all n=4493 pos0_pct=6.0 neg0_pct=41.2 tie0_pct=52.8 pos_nontie_pct=12.8 mean_d0=-0.6579 std_d0=1.3190
PAIR_STATS pair=Fire-Stack rule=Stack n=2993 pos0_pct=3.3 neg0_pct=50.6 tie0_pct=46.0 pos_nontie_pct=6.2 mean_d0=-0.8971 std_d0=1.4126
PAIR_STATS pair=Fire-Stack rule=Fire n=1500 pos0_pct=11.4 neg0_pct=22.3 tie0_pct=66.3 pos_nontie_pct=33.9 mean_d0=-0.1807 std_d0=0.9424
PAIR_STATS pair=Fire-Stack rule=Fire_surv n=49 pos0_pct=6.1 neg0_pct=44.9 tie0_pct=49.0 pos_nontie_pct=12.0 mean_d0=-0.6531 std_d0=1.3635
PAIR_STATS pair=Fire-Stack rule=Fire_plan n=1451 pos0_pct=11.6 neg0_pct=21.5 tie0_pct=66.9 pos_nontie_pct=35.0 mean_d0=-0.1647 std_d0=0.9206
PAIR_STATS pair=Abort-Stack rule=all n=4493 pos0_pct=3.5 neg0_pct=49.5 tie0_pct=47.0 pos_nontie_pct=6.7 mean_d0=-0.8235 std_d0=1.3527
PAIR_STATS pair=Abort-Stack rule=Stack n=2993 pos0_pct=4.3 neg0_pct=47.7 tie0_pct=47.9 pos_nontie_pct=8.3 mean_d0=-0.7848 std_d0=1.3937
PAIR_STATS pair=Abort-Stack rule=Fire n=1500 pos0_pct=1.9 neg0_pct=52.9 tie0_pct=45.1 pos_nontie_pct=3.5 mean_d0=-0.9007 std_d0=1.2634
PAIR_STATS pair=Abort-Stack rule=Abort n=0 pos0_pct=0.0 neg0_pct=0.0 tie0_pct=0.0 pos_nontie_pct=0.0 mean_d0=0.0000 std_d0=0.0000

Training (exact command):
runs/az/train_phase2a.sh --init-az models/az/h25/v1_h25.az --fork-data data/mf_p2a_r1 --p1-data data/az_p1_main
 --out-dir models/az/p2a/r1 --arch-flags "--variant conv2d --channels 16,24,24,16 --strides 1,2,1,1 --pool 2,5 --hs 128"
 --pol-weight 0 --q-weight 1.0 --wdl-horizon-ms 25000 --lambda-val 3.0 --max-dloss 0.08 --dropout 0.2 --dq-reg 1e-3
 --val-mod 10 --run-ablate-plane --device cuda
Full log: ai-v3/logs/p2a_r1_train.log (Stage 1, Stage 1 ablate-plane, Stage 2, Stage 2 ablate, Stage 2 P1 eval).
Extra evals of Stage 1 with --max-dloss 0.02 and 1.0: ai-v3/logs/p2a_r1_eval_stage1_dloss{0.02,1.0}.log.
Key lines (Stage 1, then ablate-plane all, then Stage 2):
val init: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.801940 val_pol_ce=0.898373 val_q_score_std=0.000209 val_chosen_rank=5.591790 val_fork_q_ce=0.801940 val_fork_pol_ce=0.898373 val_fork_top1=0.396807 val_fork_r=0.398883
val epoch 1: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.611544 val_pol_ce=0.862744 val_q_score_std=0.170780 val_chosen_rank=2.309008 val_fork_q_ce=0.611544 val_fork_pol_ce=0.862744 val_fork_top1=0.661345 val_fork_r=0.514584
val epoch 2: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.588981 val_pol_ce=0.862105 val_q_score_std=0.189359 val_chosen_rank=2.380844 val_fork_q_ce=0.588981 val_fork_pol_ce=0.862105 val_fork_top1=0.671608 val_fork_r=0.528076
val epoch 3: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.581316 val_pol_ce=0.870497 val_q_score_std=0.247362 val_chosen_rank=2.481186 val_fork_q_ce=0.581316 val_fork_pol_ce=0.870497 val_fork_top1=0.706956 val_fork_r=0.539705
val epoch 4: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.575840 val_pol_ce=0.868510 val_q_score_std=0.227888 val_chosen_rank=2.497149 val_fork_q_ce=0.575840 val_fork_pol_ce=0.868510 val_fork_top1=0.719498 val_fork_r=0.542077
val epoch 5: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.572906 val_pol_ce=0.866845 val_q_score_std=0.229601 val_chosen_rank=2.620296 val_fork_q_ce=0.572906 val_fork_pol_ce=0.866845 val_fork_top1=0.720639 val_fork_r=0.542263
val epoch 6: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.570432 val_pol_ce=0.870081 val_q_score_std=0.234091 val_chosen_rank=2.662486 val_fork_q_ce=0.570432 val_fork_pol_ce=0.870081 val_fork_top1=0.724059 val_fork_r=0.544274
val epoch 7: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.569505 val_pol_ce=0.868175 val_q_score_std=0.246978 val_chosen_rank=2.656784 val_fork_q_ce=0.569505 val_fork_pol_ce=0.868175 val_fork_top1=0.728620 val_fork_r=0.546447
val epoch 8: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.567891 val_pol_ce=0.874532 val_q_score_std=0.240863 val_chosen_rank=2.670468 val_fork_q_ce=0.567891 val_fork_pol_ce=0.874532 val_fork_top1=0.728620 val_fork_r=0.546248
val epoch 9: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.567441 val_pol_ce=0.874961 val_q_score_std=0.245243 val_chosen_rank=2.659065 val_fork_q_ce=0.567441 val_fork_pol_ce=0.874961 val_fork_top1=0.730901 val_fork_r=0.547569
val epoch 10: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.566854 val_pol_ce=0.876430 val_q_score_std=0.240932 val_chosen_rank=2.662486 val_fork_q_ce=0.566854 val_fork_pol_ce=0.876430 val_fork_top1=0.730901 val_fork_r=0.547337
val epoch 11: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.566805 val_pol_ce=0.875072 val_q_score_std=0.253008 val_chosen_rank=2.648803 val_fork_q_ce=0.566805 val_fork_pol_ce=0.875072 val_fork_top1=0.730901 val_fork_r=0.548286
val epoch 12: val_v_ce=2.069912 val_v_brier=1.104310 val_loss_auc=0.643722 val_win_auc=0.671668 val_died20_auc=0.838179 val_q_ce=0.566471 val_pol_ce=0.875649 val_q_score_std=0.247649 val_chosen_rank=2.653364 val_fork_q_ce=0.566471 val_fork_pol_ce=0.875649 val_fork_top1=0.730901 val_fork_r=0.548001
state_max_diff 9.537e-7 cand_max_diff 3.576e-7 over 4 states, 28 candidates
ALL         861    0.9903   0.5441  0.2446  0.7061  0.0493  0.2985  0.5923  0.1092    0.5839    0.6996  0.0608
  Gate G5 overall: FAIL
  lambda_val=3.0000  unmasked_fork_rows=2204  q_ce=0.5665  v_only_ce=0.8013  const_ce=0.8104  delta_q_vs_v=-0.2348  delta_q_vs_const=-0.2440
  normal_start n=427  always_Normal=-0.2763  always_StartStack=-0.0023  net_argmax mean_S=0.0609  start_rate=0.6651
      +0.00      0.6651      0.0609           +0.5070     284
      +0.05      0.6347      0.0562           +0.5240     271
      +0.10      0.5831      0.0632           +0.5823     249
      +0.20      0.5129      0.0515           +0.6393     219
      Normal      predK=0.0812 empK=0.0749 AUC_K=0.9112  predD=0.0899 empD=0.1171 AUC_D=0.8362
      StartStack  predK=0.2686 empK=0.2717 AUC_K=0.7305  predD=0.1026 empD=0.0913 AUC_D=0.8006
      rule_Normal     n=194  pred_d=-0.1592  emp_d=-0.1392  r=+0.2558  Start AUC_K=0.7856 AUC_D=0.8357
      rule_StartStack n=233  pred_d=+0.4059  emp_d=+0.6180  r=+0.1403  Start AUC_K=0.6311 AUC_D=0.7303
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.080  n=427  rule_policy: mean_S_emp=0.0609  emp_kill_rate=0.2225  emp_die_rate=0.0539  rule_counts=[194, 233]
        +0.00         0.1616          69      0.0609        +0.0000        0.2365        0.0585         +0.0047
        +0.02         0.1452          62      0.0609        +0.0000        0.2365        0.0585         +0.0047
        +0.05         0.1311          56      0.0609        +0.0000        0.2365        0.0585         +0.0047
        +0.10         0.0913          39      0.0703        +0.0094        0.2389        0.0562         +0.0023
        +0.15         0.0656          28      0.0609        +0.0000        0.2295        0.0562         +0.0023
        +0.20         0.0492          21      0.0656        +0.0047        0.2272        0.0539         +0.0000
        +0.30         0.0304          13      0.0632        +0.0023        0.2248        0.0539         +0.0000
  stack_step n=450  always_Stack=0.1756  always_Fire=-0.4222  always_Abort=-0.6089  net_argmax mean_S=0.1867  stack%=98.2  fire%=1.8  abort%=0.0
      Stack       predK=0.3358 empK=0.3422 AUC_K=0.7858  predD=0.0546 empD=0.0556 AUC_D=0.7751
      Fire        predK=0.1106 empK=0.1111 AUC_K=0.9639  predD=0.1988 empD=0.1778 AUC_D=0.8801
      Abort       predK=0.0196 empK=0.0244 AUC_K=0.5469  predD=0.2258 empD=0.2111 AUC_D=0.8282
    Fire-Stack n=450  net_argmax mean_S=0.1867  fire_rate=0.0178  always_Stack=0.1756  always_Fire=-0.4222
    Abort-Stack n=450  net_argmax mean_S=0.1756  abort_rate=0.0000  always_Stack=0.1756  always_Abort=-0.6089
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.080  n=450  rule_policy: mean_S_emp=0.1511  emp_kill_rate=0.3311  emp_die_rate=0.0600  rule_counts=[300, 150, 0]
        +0.00         0.3133         141      0.1956        +0.0444        0.3489        0.0511         -0.0089
        +0.02         0.3000         135      0.1800        +0.0289        0.3400        0.0533         -0.0067
        +0.05         0.2867         129      0.1844        +0.0333        0.3444        0.0533         -0.0067
        +0.10         0.2267         102      0.1889        +0.0378        0.3489        0.0533         -0.0067
        +0.15         0.1689          76      0.1889        +0.0378        0.3422        0.0511         -0.0089
        +0.20         0.1311          59      0.1756        +0.0244        0.3356        0.0533         -0.0067
        +0.30         0.0733          33      0.1644        +0.0133        0.3244        0.0533         -0.0067
ALL         861    0.9378   0.5463  0.2402  0.7012  0.0585  0.2985  0.5923  0.1092    0.6105    0.6623  0.0522
  Gate G5 overall: FAIL
  lambda_val=3.0000  unmasked_fork_rows=2204  q_ce=0.6946  v_only_ce=0.8268  const_ce=0.8104  delta_q_vs_v=-0.1323  delta_q_vs_const=-0.1159
  normal_start n=427  always_Normal=-0.2763  always_StartStack=-0.0023  net_argmax mean_S=0.0679  start_rate=0.5972
      +0.00      0.5972      0.0679           +0.5765     255
      +0.05      0.5621      0.0609           +0.6000     240
      +0.10      0.5246      0.0539           +0.6295     224
      +0.20      0.4941      0.0492           +0.6588     211
      Normal      predK=0.0330 empK=0.0749 AUC_K=0.8598  predD=0.0989 empD=0.1171 AUC_D=0.8305
      StartStack  predK=0.1932 empK=0.2717 AUC_K=0.7222  predD=0.1105 empD=0.0913 AUC_D=0.7583
      rule_Normal     n=194  pred_d=-0.1501  emp_d=-0.1392  r=+0.2491  Start AUC_K=0.7930 AUC_D=0.7749
      rule_StartStack n=233  pred_d=+0.3549  emp_d=+0.6180  r=+0.1323  Start AUC_K=0.6198 AUC_D=0.7045
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.080  n=427  rule_policy: mean_S_emp=0.0609  emp_kill_rate=0.2225  emp_die_rate=0.0539  rule_counts=[194, 233]
        +0.00         0.1405          60      0.0679        +0.0070        0.2295        0.0539         +0.0000
        +0.02         0.1265          54      0.0703        +0.0094        0.2319        0.0539         +0.0000
        +0.05         0.0937          40      0.0703        +0.0094        0.2319        0.0539         +0.0000
        +0.10         0.0609          26      0.0679        +0.0070        0.2295        0.0539         +0.0000
        +0.15         0.0468          20      0.0656        +0.0047        0.2272        0.0539         +0.0000
        +0.20         0.0398          17      0.0656        +0.0047        0.2272        0.0539         +0.0000
        +0.30         0.0258          11      0.0656        +0.0047        0.2272        0.0539         +0.0000
  stack_step n=450  always_Stack=0.1756  always_Fire=-0.4222  always_Abort=-0.6089  net_argmax mean_S=0.1756  stack%=100.0  fire%=0.0  abort%=0.0
      Stack       predK=0.2527 empK=0.3422 AUC_K=0.6921  predD=0.0668 empD=0.0556 AUC_D=0.6855
      Fire        predK=0.0115 empK=0.1111 AUC_K=0.7788  predD=0.2213 empD=0.1778 AUC_D=0.7992
      Abort       predK=0.0138 empK=0.0244 AUC_K=0.5183  predD=0.2128 empD=0.2111 AUC_D=0.7837
    Fire-Stack n=450  net_argmax mean_S=0.1756  fire_rate=0.0000  always_Stack=0.1756  always_Fire=-0.4222
    Abort-Stack n=450  net_argmax mean_S=0.1756  abort_rate=0.0000  always_Stack=0.1756  always_Abort=-0.6089
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.080  n=450  rule_policy: mean_S_emp=0.1511  emp_kill_rate=0.3311  emp_die_rate=0.0600  rule_counts=[300, 150, 0]
        +0.00         0.3333         150      0.1911        +0.0400        0.3444        0.0511         -0.0089
        +0.02         0.3289         148      0.1822        +0.0311        0.3422        0.0533         -0.0067
        +0.05         0.3200         144      0.1822        +0.0311        0.3422        0.0533         -0.0067
        +0.10         0.3044         137      0.1844        +0.0333        0.3444        0.0533         -0.0067
        +0.15         0.2911         131      0.1844        +0.0333        0.3444        0.0533         -0.0067
        +0.20         0.2689         121      0.1778        +0.0267        0.3378        0.0533         -0.0067
        +0.30         0.2533         114      0.1778        +0.0267        0.3378        0.0533         -0.0067
val init: val_v_ce=0.309941 val_v_brier=0.168508 val_loss_auc=0.865673 val_win_auc=0.905987 val_died20_auc=0.926666 val_q_ce=0.350785 val_pol_ce=2.028076 val_q_score_std=0.145049 val_chosen_rank=3.248698 val_fork_q_ce=0.566471 val_fork_pol_ce=0.875649 val_fork_top1=0.730901 val_fork_r=0.548001
val epoch 1: val_v_ce=0.337417 val_v_brier=0.180150 val_loss_auc=0.865708 val_win_auc=0.899310 val_died20_auc=0.926149 val_q_ce=0.349938 val_pol_ce=2.030978 val_q_score_std=0.144414 val_chosen_rank=3.500644 val_fork_q_ce=0.562232 val_fork_pol_ce=0.868471 val_fork_top1=0.744584 val_fork_r=0.550136
val epoch 2: val_v_ce=0.337300 val_v_brier=0.180442 val_loss_auc=0.863229 val_win_auc=0.897497 val_died20_auc=0.925629 val_q_ce=0.349648 val_pol_ce=2.031986 val_q_score_std=0.144762 val_chosen_rank=3.539254 val_fork_q_ce=0.560920 val_fork_pol_ce=0.872008 val_fork_top1=0.746864 val_fork_r=0.549547
val epoch 3: val_v_ce=0.338775 val_v_brier=0.181105 val_loss_auc=0.862308 val_win_auc=0.896897 val_died20_auc=0.925491 val_q_ce=0.349847 val_pol_ce=2.033431 val_q_score_std=0.148875 val_chosen_rank=3.523626 val_fork_q_ce=0.561303 val_fork_pol_ce=0.874749 val_fork_top1=0.751425 val_fork_r=0.548521
val epoch 4: val_v_ce=0.338025 val_v_brier=0.180807 val_loss_auc=0.862018 val_win_auc=0.896662 val_died20_auc=0.925367 val_q_ce=0.350093 val_pol_ce=2.033738 val_q_score_std=0.148891 val_chosen_rank=3.530796 val_fork_q_ce=0.561476 val_fork_pol_ce=0.875096 val_fork_top1=0.751425 val_fork_r=0.548190
state_max_diff 9.537e-7 cand_max_diff 4.768e-7 over 4 states, 29 candidates
ALL         861    0.8681   0.5114  0.2903  0.6281  0.0816  0.2985  0.5923  0.1092    0.6413    0.7234  0.0406
  Gate G5 overall: FAIL
  lambda_val=3.0000  unmasked_fork_rows=2204  q_ce=0.5609  v_only_ce=0.7801  const_ce=0.8104  delta_q_vs_v=-0.2191  delta_q_vs_const=-0.2495
  normal_start n=427  always_Normal=-0.2763  always_StartStack=-0.0023  net_argmax mean_S=0.0726  start_rate=0.6206
      +0.00      0.6206      0.0726           +0.5623     265
      +0.05      0.5831      0.0703           +0.5944     249
      +0.10      0.5550      0.0703           +0.6245     237
      +0.20      0.4988      0.0468           +0.6479     213
      Normal      predK=0.0803 empK=0.0749 AUC_K=0.9181  predD=0.0984 empD=0.1171 AUC_D=0.8242
      StartStack  predK=0.2677 empK=0.2717 AUC_K=0.7302  predD=0.1100 empD=0.0913 AUC_D=0.7646
      rule_Normal     n=194  pred_d=-0.2346  emp_d=-0.1392  r=+0.2452  Start AUC_K=0.8069 AUC_D=0.8031
      rule_StartStack n=233  pred_d=+0.4748  emp_d=+0.6180  r=+0.1789  Start AUC_K=0.6243 AUC_D=0.6888
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.080  n=427  rule_policy: mean_S_emp=0.0609  emp_kill_rate=0.2225  emp_die_rate=0.0539  rule_counts=[194, 233]
        +0.00         0.1171          50      0.0726        +0.0117        0.2342        0.0539         +0.0000
        +0.02         0.0937          40      0.0726        +0.0117        0.2342        0.0539         +0.0000
        +0.05         0.0820          35      0.0726        +0.0117        0.2342        0.0539         +0.0000
        +0.10         0.0703          30      0.0726        +0.0117        0.2342        0.0539         +0.0000
        +0.15         0.0492          21      0.0679        +0.0070        0.2295        0.0539         +0.0000
        +0.20         0.0375          16      0.0656        +0.0047        0.2272        0.0539         +0.0000
        +0.30         0.0187           8      0.0632        +0.0023        0.2248        0.0539         +0.0000
  stack_step n=450  always_Stack=0.1756  always_Fire=-0.4222  always_Abort=-0.6089  net_argmax mean_S=0.1844  stack%=98.0  fire%=2.0  abort%=0.0
      Stack       predK=0.3388 empK=0.3422 AUC_K=0.7906  predD=0.0515 empD=0.0556 AUC_D=0.7896
      Fire        predK=0.1100 empK=0.1111 AUC_K=0.9651  predD=0.1988 empD=0.1778 AUC_D=0.8700
      Abort       predK=0.0182 empK=0.0244 AUC_K=0.6542  predD=0.2236 empD=0.2111 AUC_D=0.8371
    Fire-Stack n=450  net_argmax mean_S=0.1844  fire_rate=0.0200  always_Stack=0.1756  always_Fire=-0.4222
    Abort-Stack n=450  net_argmax mean_S=0.1756  abort_rate=0.0000  always_Stack=0.1756  always_Abort=-0.6089
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.080  n=450  rule_policy: mean_S_emp=0.1511  emp_kill_rate=0.3311  emp_die_rate=0.0600  rule_counts=[300, 150, 0]
        +0.00         0.3089         139      0.1844        +0.0333        0.3444        0.0533         -0.0067
        +0.02         0.2978         134      0.1822        +0.0311        0.3422        0.0533         -0.0067
        +0.05         0.2867         129      0.1844        +0.0333        0.3444        0.0533         -0.0067
        +0.10         0.2378         107      0.1911        +0.0400        0.3511        0.0533         -0.0067
        +0.15         0.1800          81      0.1867        +0.0356        0.3467        0.0533         -0.0067
        +0.20         0.1289          58      0.1711        +0.0200        0.3311        0.0533         -0.0067
        +0.30         0.0622          28      0.1578        +0.0067        0.3244        0.0556         -0.0044
ALL         861    0.8575   0.5128  0.2991  0.6115  0.0894  0.2985  0.5923  0.1092    0.6428    0.6947  0.0238
  Gate G5 overall: FAIL
  lambda_val=3.0000  unmasked_fork_rows=2204  q_ce=0.6859  v_only_ce=0.8248  const_ce=0.8104  delta_q_vs_v=-0.1388  delta_q_vs_const=-0.1245
  normal_start n=427  always_Normal=-0.2763  always_StartStack=-0.0023  net_argmax mean_S=0.0632  start_rate=0.5855
      +0.00      0.5855      0.0632           +0.5800     250
      +0.05      0.5574      0.0726           +0.6261     238
      +0.10      0.5176      0.0609           +0.6516     221
      +0.20      0.4871      0.0539           +0.6779     208
      Normal      predK=0.0297 empK=0.0749 AUC_K=0.8492  predD=0.0972 empD=0.1171 AUC_D=0.8264
      StartStack  predK=0.1995 empK=0.2717 AUC_K=0.7131  predD=0.0970 empD=0.0913 AUC_D=0.7152
      rule_Normal     n=194  pred_d=-0.1527  emp_d=-0.1392  r=+0.1811  Start AUC_K=0.8037 AUC_D=0.7034
      rule_StartStack n=233  pred_d=+0.4393  emp_d=+0.6180  r=+0.1840  Start AUC_K=0.6042 AUC_D=0.6725
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.080  n=427  rule_policy: mean_S_emp=0.0609  emp_kill_rate=0.2225  emp_die_rate=0.0539  rule_counts=[194, 233]
        +0.00         0.1241          53      0.0632        +0.0023        0.2248        0.0539         +0.0000
        +0.02         0.1101          47      0.0656        +0.0047        0.2272        0.0539         +0.0000
        +0.05         0.0867          37      0.0679        +0.0070        0.2295        0.0539         +0.0000
        +0.10         0.0539          23      0.0632        +0.0023        0.2248        0.0539         +0.0000
        +0.15         0.0422          18      0.0679        +0.0070        0.2295        0.0539         +0.0000
        +0.20         0.0351          15      0.0679        +0.0070        0.2295        0.0539         +0.0000
        +0.30         0.0258          11      0.0632        +0.0023        0.2248        0.0539         +0.0000
  stack_step n=450  always_Stack=0.1756  always_Fire=-0.4222  always_Abort=-0.6089  net_argmax mean_S=0.1667  stack%=99.1  fire%=0.4  abort%=0.4
      Stack       predK=0.2722 empK=0.3422 AUC_K=0.7074  predD=0.0569 empD=0.0556 AUC_D=0.7391
      Fire        predK=0.0088 empK=0.1111 AUC_K=0.7479  predD=0.2094 empD=0.1778 AUC_D=0.8496
      Abort       predK=0.0103 empK=0.0244 AUC_K=0.5914  predD=0.2030 empD=0.2111 AUC_D=0.8133
    Fire-Stack n=450  net_argmax mean_S=0.1756  fire_rate=0.0067  always_Stack=0.1756  always_Fire=-0.4222
    Abort-Stack n=450  net_argmax mean_S=0.1667  abort_rate=0.0067  always_Stack=0.1756  always_Abort=-0.6089
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.080  n=450  rule_policy: mean_S_emp=0.1511  emp_kill_rate=0.3311  emp_die_rate=0.0600  rule_counts=[300, 150, 0]
        +0.00         0.3267         147      0.1733        +0.0222        0.3400        0.0556         -0.0044
        +0.02         0.3200         144      0.1711        +0.0200        0.3378        0.0556         -0.0044
        +0.05         0.3044         137      0.1733        +0.0222        0.3400        0.0556         -0.0044
        +0.10         0.2844         128      0.1800        +0.0289        0.3400        0.0533         -0.0067
        +0.15         0.2711         122      0.1756        +0.0244        0.3356        0.0533         -0.0067
        +0.20         0.2489         112      0.1733        +0.0222        0.3333        0.0533         -0.0067
        +0.30         0.2333         105      0.1778        +0.0267        0.3378        0.0533         -0.0067
ALL       21292    0.3158   0.1671  0.1344  0.8031  0.0625  0.1001  0.8661  0.0338    0.8801    0.9023  0.0290
  Gate G5 overall: PASS

Stage 1 --max-dloss 0.02 override tables:
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.020  n=427  rule_policy: mean_S_emp=0.0609  emp_kill_rate=0.2225  emp_die_rate=0.0539  rule_counts=[194, 233]
        +0.00         0.1054          45      0.0703        +0.0094        0.2319        0.0539         +0.0000
        +0.02         0.1007          43      0.0726        +0.0117        0.2342        0.0539         +0.0000
        +0.05         0.0937          40      0.0726        +0.0117        0.2342        0.0539         +0.0000
        +0.10         0.0726          31      0.0726        +0.0117        0.2342        0.0539         +0.0000
        +0.15         0.0632          27      0.0679        +0.0070        0.2295        0.0539         +0.0000
        +0.20         0.0492          21      0.0656        +0.0047        0.2272        0.0539         +0.0000
        +0.30         0.0304          13      0.0632        +0.0023        0.2248        0.0539         +0.0000
    rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  max_dloss=0.020  n=450  rule_policy: mean_S_emp=0.1511  emp_kill_rate=0.3311  emp_die_rate=0.0600  rule_counts=[300, 150, 0]
        +0.00         0.3133         141      0.1956        +0.0444        0.3489        0.0511         -0.0089
        +0.02         0.3000         135      0.1800        +0.0289        0.3400        0.0533         -0.0067
        +0.05         0.2867         129      0.1844        +0.0333        0.3444        0.0533         -0.0067
        +0.10         0.2267         102      0.1889        +0.0378        0.3489        0.0533         -0.0067
        +0.15         0.1689          76      0.1889        +0.0378        0.3422        0.0511         -0.0089
        +0.20         0.1311          59      0.1756        +0.0244        0.3356        0.0533         -0.0067
        +0.30         0.0733          33      0.1644        +0.0133        0.3244        0.0533         -0.0067

Earlier preview on the first 700 games (same settings, Stage 1 only): logs/p2a_preview700.log.

Your check-8 plan says after this: report to you, then (a) Phase-2A selection match 400 pairs @30k if offline G2A
passes, else (b) V3_STACK_CLEARPEN=10 hygiene A/B. Decide: did G2A pass (your bars: delta_q_vs_v < -0.005,
normal_start calibration monotone, rule_override delta_vs_rule >= 0, ablate-plane kill criteria), which model
(stage1/stage2), which V3_VNET_EPS / MAX_DLOSS, and the exact next run(s) with commands and pass bars. Japanese prose.
