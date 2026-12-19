# Night log (Claude)
- 07:42 main collection restarted (died20 fix), seed0 200000, Neon check-2 settings.
- 08:02 shard_0000: 200 games in 20 min (limit 16 -> per Neon: no stop, 10:50 hard stop decides), 243.2 MB (limit 280),
  died20 sanity: losing records 5848, died20=1 687 (11.7%, Neon range 10-25%), non-losing died20=1: 0.
- 08:13 W1-W4 DeepSeek jobs launched (ds-night-W1..W4).
- 08:15 GPU exp0 (shard_0000 only, conv2d hs128 dropout .2, 8 ep, 24 s total, ~3 s/epoch under actor load):
  best ep7 val_v_ce 1.044 brier 0.619 loss_auc 0.680 died20_auc 0.810.
  const baseline on that val (20 games, shares L/D/W .08/.49/.43): ce 1.150 brier 0.690 -> deltas -0.106 / -0.071.
- 08:45 W3 integrated (cd103e1; bench lib 33, fixed20 same), W2 integrated (9d9b091; 5 tests). W5 launched.
- 09:00 W4 integrated (8b5606ee4880; modefork 8 tests; frozen run/modefork-8b5606ee4880.exe)
- 09:02 W1 integrated (15 tests); exp0 rerun 24.3 s -> 12.5 s, val ep7 ce 1.040 vs 1.044 (dropout RNG order), azcheck ok
- 09:05 C1 arch sweep A1-A6 on shards 0-2 (600 games, 60 val games), 10 ep each ~25 s:
    s3 A1 params 156098 val epoch 7: val_v_ce=0.976642 val_v_brier=0.573967 val_loss_auc=0.687345 val_died20_auc=0.851589 val_q_ce=nan val_pol_ce=nan 
    s3 A2 params 156098 val epoch 7: val_v_ce=0.974707 val_v_brier=0.572682 val_loss_auc=0.689138 val_died20_auc=0.853711 val_q_ce=nan val_pol_ce=nan 
    s3 A3 params 104898 val epoch 7: val_v_ce=0.972425 val_v_brier=0.571860 val_loss_auc=0.684871 val_died20_auc=0.850011 val_q_ce=nan val_pol_ce=nan 
    s3 A4 params 112410 val epoch 7: val_v_ce=0.974346 val_v_brier=0.573619 val_loss_auc=0.686385 val_died20_auc=0.853388 val_q_ce=nan val_pol_ce=nan 
    s3 A5 params 76258 val epoch 7: val_v_ce=0.978863 val_v_brier=0.576438 val_loss_auc=0.683181 val_died20_auc=0.849769 val_q_ce=nan val_pol_ce=nan v
    s3 A6 params 126674 val epoch 7: val_v_ce=0.974782 val_v_brier=0.572827 val_loss_auc=0.690107 val_died20_auc=0.849147 val_q_ce=nan val_pol_ce=nan 
  reg sweep (A2/A3 x dropout .1/.3, wd 1e-3, aux 1.0):
    reg_A2_dropout0.1 best_ep 7 val_v_ce=0.972662 val_v_brier=0.571186 val_loss_auc=0.690893 val_died20_auc=0.846698
    reg_A2_dropout0.3 best_ep 10 val_v_ce=0.976856 val_v_brier=0.573937 val_loss_auc=0.687811 val_died20_auc=0.856792
    reg_A2_wd1e-3 best_ep 7 val_v_ce=0.975048 val_v_brier=0.572830 val_loss_auc=0.689565 val_died20_auc=0.852894
    reg_A2_aux1.0 best_ep 7 val_v_ce=0.975041 val_v_brier=0.573556 val_loss_auc=0.687858 val_died20_auc=0.852251
    reg_A3_dropout0.1 best_ep 7 val_v_ce=0.969534 val_v_brier=0.570074 val_loss_auc=0.688015 val_died20_auc=0.847192
    reg_A3_dropout0.3 best_ep 7 val_v_ce=0.973375 val_v_brier=0.572748 val_loss_auc=0.685335 val_died20_auc=0.848392
    reg_A3_wd1e-3 best_ep 7 val_v_ce=0.972604 val_v_brier=0.571965 val_loss_auc=0.685165 val_died20_auc=0.849207
    reg_A3_aux1.0 best_ep 7 val_v_ce=0.974705 val_v_brier=0.573725 val_loss_auc=0.686208 val_died20_auc=0.847164
  -> all within 0.01 ce / 0.01 AUC (noise on 60 val games); no arch wins clearly. Best ep ~7 of 10.
- 09:20 W5 integrated (c5f5900d4971; waitfork 3 tests; frozen)
- 09:30 Neon check 2d: 5-fold CV arch probe (8 configs incl. V4 candidates) by Claude; W6a/W6b/W7 DeepSeek launched
- 09:47 arch_probe (8 configs x 5 folds, 800 games) started; azcheck speed under actor load: conv2d A1/A2 9.7 ms, A3 8.2, A4 17.4, A5 4.8, conv1d A6 1.3 ms per 32-cand position
- W7 integrated (tests pass)
- W6b integrated (8 tests)
- 09:42 arch_probe 5-fold (792 games, 86,899 records) done:
    V3_A2              params  156098 ce 0.9432}0.0161 (const 1.0476) brier 0.5640 lossAUC 0.6518 d20AUC 0.8741 wl_d20AUC 0.8570 0-20s ce 0.5046 auc 0.9187 20-40s ce 0.9355 auc 0.5773 a30r 0.551 r60r 0.626 ep 8.4 [82s]
    V3_A3              params  104898 ce 0.9417}0.0154 (const 1.0476) brier 0.5626 lossAUC 0.6521 d20AUC 0.8806 wl_d20AUC 0.8653 0-20s ce 0.5054 auc 0.9187 20-40s ce 0.9504 auc 0.5771 a30r 0.553 r60r 0.630 ep 9.2 [75s]
    V3_A7_deep4        params  110106 ce 0.9407}0.0153 (const 1.0476) brier 0.5620 lossAUC 0.6531 d20AUC 0.8810 wl_d20AUC 0.8659 0-20s ce 0.5029 auc 0.9211 20-40s ce 0.9483 auc 0.5773 a30r 0.554 r60r 0.630 ep 9.2 [84s]
    V3_A3_BN_EMA       params   80494 ce 0.9509}0.0151 (const 1.0476) brier 0.5691 lossAUC 0.6459 d20AUC 0.8598 wl_d20AUC 0.8456 0-20s ce 0.5113 auc 0.9130 20-40s ce 0.9553 auc 0.5712 a30r 0.540 r60r 0.606 ep 2.6 [103s]
    V3_A6_conv1d       params  126674 ce 0.9436}0.0154 (const 1.0476) brier 0.5640 lossAUC 0.6505 d20AUC 0.8775 wl_d20AUC 0.8622 0-20s ce 0.5068 auc 0.9145 20-40s ce 0.9588 auc 0.5653 a30r 0.546 r60r 0.629 ep 9.2 [61s]
    DIAG_scalar_mlp2   params   55814 ce 0.9391}0.0155 (const 1.0476) brier 0.5611 lossAUC 0.6506 d20AUC 0.8767 wl_d20AUC 0.8631 0-20s ce 0.5058 auc 0.9074 20-40s ce 0.9612 auc 0.5684 a30r 0.547 r60r 0.631 ep 8.6 [48s]
    V4_mlp2_plain      params   97262 ce 0.9472}0.0140 (const 1.0476) brier 0.5657 lossAUC 0.6505 d20AUC 0.8735 wl_d20AUC 0.8569 0-20s ce 0.4931 auc 0.9157 20-40s ce 0.9684 auc 0.5702 a30r 0.549 r60r 0.624 ep 4.8 [100s]
    V4_siamese         params   98726 ce 0.9544}0.0151 (const 1.0476) brier 0.5711 lossAUC 0.6450 d20AUC 0.8612 wl_d20AUC 0.8454 0-20s ce 0.5030 auc 0.9180 20-40s ce 0.9560 auc 0.5733 a30r 0.535 r60r 0.614 ep 2.4 [122s]
      vs V3_A3 V3_A2              folds won: ce 1/5  0-20s ce 2/5  wl_d20AUC 0/5
      vs V3_A3 V3_A3              folds won: ce 0/5  0-20s ce 0/5  wl_d20AUC 0/5
      vs V3_A3 V3_A7_deep4        folds won: ce 4/5  0-20s ce 4/5  wl_d20AUC 2/5
      vs V3_A3 V3_A3_BN_EMA       folds won: ce 0/5  0-20s ce 2/5  wl_d20AUC 0/5
      vs V3_A3 V3_A6_conv1d       folds won: ce 0/5  0-20s ce 3/5  wl_d20AUC 1/5
      vs V3_A3 DIAG_scalar_mlp2   folds won: ce 4/5  0-20s ce 2/5  wl_d20AUC 1/5
      vs V3_A3 V4_mlp2_plain      folds won: ce 0/5  0-20s ce 3/5  wl_d20AUC 0/5
      vs V3_A3 V4_siamese         folds won: ce 0/5  0-20s ce 2/5  wl_d20AUC 0/5
    wrote logs/arch_probe_800.json
  -> V4 gate NOT met (V4_mlp2 0/5, siamese 0/5 on ce). V3 continues (FILE_VERSION 3). Best V3: A7_deep4 (ce 4/5 vs A3, -0.001). BN/EMA models peak at ep 2-3 (overfit). DIAG scalar-only (no board plane) = conv models: the plane adds ~nothing at this data size.
- 09:47 W6a integrated (pipeline 20, eval 8, e2e 2 tests pass)
- 10:26 C2-confirm 5-fold on 1,000 games (az_train/az_eval W6a/W6b), means:
    tag               ce     brier   lossAUC    d20AUC    wl_d20  ce_wins_vs_A7_d1
    A7_d1         0.9433    0.5625    0.6613    0.8729    0.8538  0/5
    A7_d2         0.9422    0.5621    0.6617    0.8733    0.8538  5/5
    A7_d1_w3      0.9441    0.5633    0.6609    0.8844    0.8686  1/5
    A3_d1         0.9434    0.5628    0.6602    0.8726    0.8535  3/5
    A7_d1_ema     0.9449    0.5633    0.6620    0.8754    0.8565  0/5
    C1D_d1        0.9446    0.5638    0.6595    0.8675    0.8473  1/5
    A7_d2_w3: ce 0.9436 d20 0.885 wl 0.870 lossAUC 0.661
  -> Step D choice (Neon rule: ce min, close -> died20 max): A7 (16,24,24,16 s1,2,1,1 p2,5 hs128) + dropout 0.2 + d20-weight 3.0 (ce +0.0014 vs best = far below se 0.011; died20 +0.012, within-loss +0.016). No BN/EMA (lost).
- 10:58 actor stopped (9 shards, 1,800 games); swfixed 20/20 identical to after-P8 (production unchanged after W1-W7)
- 11:00 Step D: models/az/v1_best.az (A7, dropout .2, d20w 3, 12 ep, best ep 8; all 1,800 games, val-mod 9 fold 0). azcheck 7.2e-7; eval_state 0.21 ms, 32 cands 3.6 ms. G5 PASS (ce -0.111 vs const, -0.035 vs heur; died20 AUC +0.103 vs heur; loss AUC target 0.70 not met). Within-loss died20 AUC 0.876 vs heur 0.767.
- 11:19 G6 k=4 (40 games, 134 positions, 18.7 min, forced_miss 0, leaf 93.8%): normal_start r 0.708 rho 0.44 top1 59%; stack_step r 0.330 rho 0.27 top1 87%; pc (12) r -0.22. stack_step < 0.70 -> case A k=8; only 20 games (same seed0) to fit before 12:00 (deviation from Neon's 40 for time).
- 11:34 G6 k=8 (20 games, 60 pos): normal_start r 0.54 rho 0.49 top1 68%; stack_step r 0.52 rho 0.47 top1 90%; core 79 s/pos/pass. Still below Neon's re-pass bar (rho >= 0.60 / 0.55) -> Phase-2A NO-GO until target fix (Neon check 4).
- 20:22 check-5 Step 1 (10 games, near score, k=4, H=25 s): caps A (nodes 3000, pred stride 4, surv min h 10) vs none B
  (nodes 6000, stride 1, surv 0): core-s/pos/pass 35.9 vs 91.2 (2.5x); stack die% 14.0 vs 13.1 (ok) BUT Start-Normal
  pos0 (Start better) 10% vs 60% and mean_d0 -0.60 vs -0.19 -> caps change the measured Start/Normal decision -> NOT
  safe; Step 2 runs uncapped (B flags). Fire-Stack pos0 5% / 0% in both (Fire almost never better at sampled sp~6).
- 21:03 check-5 G6 (50 games, 155 positions, near vs wdl on the same rollouts, k=4, H=25 s, uncapped): FAIL.
  Start-Normal rho near 0.21 / wdl 0.39 (sign agree 58 / 63%); Fire-Stack near 0.42 / wdl 0.25 (Fire better in 1% only);
  Abort-Stack near 0.35 / wdl 0.22; cost 105 core-s/pos/pass (bar 35). Near improves stack pairs by +0.14..0.17 but
  is below the bar; Start-Normal is not reproducible with either score.
- 23:59 check-6 Neon verdict: stop chasing per-position rho; unify V and Q on WDL_25s [kill,alive,die] (no proxy terms), unbiased multinomial CE (pol-weight 0), --score emp, --rollout-no-new-start, --opp-pred-stride, --boundary-sample; az_train/az_eval --wdl-horizon-ms; new gates V-H25, G6-A (cost/boundary), G6-B (holdout lift), then paired gate. DeepSeek N2 launched.
- 00:48 Gate V-H25 (models/az/h25/v1_h25.az, best ep 11): die_25 AUC 0.838 (bar 0.85, FAIL by 0.012), kill_25 AUC 0.892 (pass), CE -0.181 vs const / -0.111 vs heuristic (pass), azcheck 9.5e-7 (pass). Stack-mode die AUC 0.733. Waiting for G6-A before check 7.
- 00:58 G6-A step 1 (20 games, seed 950000, emp k=2, no-new-start, boundary): opp-pred-stride 1 vs 4: Start-Normal identical (pos0 14.3/14.3, mean_d0 -0.268/-0.268), stack die% 18.1 vs 18.6, cost 35.4 vs 31.0 core-s/pos -> stride 4 adopted. Notable: at production Fire points Stack still scores higher (0.425 vs Fire 0.225); StartStack rule positions only 6 in 20 games.
- 01:18 G6-A 50-game audit (seed 960000, logs/mf_emp_g6a.log): 241 positions, K=1 cost 15.5 core-s (pass), forced 0 (pass), StartStack rule 14 (<20 FAIL), Fire rule 50 (pass), Start-Normal pos0 15.1% (<20 FAIL), mean_d StartStack +0.071 > Normal -0.209 (pass), Fire-Stack rule=Fire pos0 14.0% (<15 FAIL), mean_d Fire -0.07 > Stack -0.85 (pass). Check 7 to Neon.
- 01:26 check-7 Neon: V-H25 conditional PASS (v1_h25 adopted); G6-A conditional NO-GO: bugs found (start_rule capture limited by normal_t_min/max; modefork cands lack V3_SURV dies flag; Fire_surv/Fire_plan merged; chooser lacks V3_VNET_PC=0 guard). DeepSeek N3 patch, then G6-B 50-game re-audit, then collection 1,500 games K=1, G7 offline, G8 gate.
- 02:28 G6-B (50 games, seed 970000, logs/mf_g6b_audit.log): PASS all bars. forced 0; 32.5 core-s/pos (k=2); StartStack 73, Fire 50; Start-Normal pos_nontie 71.4%, d(StartStack)-d(Normal) = +0.865; Fire-Stack d(Fire)-d(Stack) = +0.88, pos_nontie(Fire) 50%. Fire_surv n=0 (all 50 Fire rule positions are Fire_plan) -> diagnostic not triggered -> GO collection. Seed: Neon's check-7 command says seed0 200000, which is the seed0 of data/az_p1_main (V training games); used 2000000 (Neon's check-6 pilot seed) to avoid replaying the same games.
- 07:19 check-8 Neon strategy: bottleneck = search/net disconnect (placement frozen; 93% of losses in Normal/after-REN), then fast mixing, board-plane blindness, rollout cost. User's idea judged correct core: U25 = max(Q25 Normal, Q25 StartStack) exchange value, distil into in-search SearchNet (Phase 3). Bugs: K=1 Boltzmann policy saturation (pol-weight 0), train_phase2a.sh init/arch/horizon mismatch, MAX_DLOSS 0.02 blocks StartStack (use 0.08). Roadmap 2A->2B->3->3.5->4->5 with kill criteria. DeepSeek N4 (Python/scripts only) launched.
- 07:43 Preview Phase-2A on first 700 games (Stage 1, init v1_h25, pol 0, dq-reg 1e-3, val-mod 10; logs/p2a_preview700.log): fork q_ce 0.557 vs v_only 0.754 vs const 0.777; ablate-plane all -> q_ce 0.657 (+0.100, board IS read); normal_start net mean_S 0.127 vs rule 0.080 (override 22.6% at eps 0, die +0.0); stack_step net 0.162 vs rule 0.133 (override 30%, die -0.0095); n=212/210 val positions only. Full 1,500 games expected ~13:00.
- 10:19 Phase-2A r1 trained (models/az/p2a/r1, 8,606 fork positions): stage1 fork q_ce 0.5665 vs v_only 0.8013 (ablate-plane 0.6946); normal_start net 0.061 vs rule 0.061 at dloss 0.08 (+0.0117 at dloss 0.02); stack_step net override 31% (mostly Fire->Stack) +0.044, die -0.009. Check 9 to Neon.
- 10:26 check-9 Neon: G2A PASS, model v2a_stage2, EPS 0.15, V3_VNET_PC=0. Step 0: MAX_DLOSS rule -> 0.02 gives normal_start +0.0047 (<0.005) -> 0.04 gives +0.0070, n 21, die 0 -> MAX_DLOSS 0.04. Ablation q_ce me 0.591 / opp 0.646 / cand 0.642 (base 0.561). Step 1 gate 400 @30k pool:switch seed 3100000 started.
- 12:11 Step 1 gate (400 pairs @30k vs pool:switch, seed 3100000, stage2, EPS 0.15, MAX_DLOSS 0.04, PC 0): PASS_STRONG. W/D/L base 175/37/188 -> cand 291/0/109, McNemar b=128 c=49 p=2.5e-9; REN losses 74->68; starts/game 1.83->2.86; avg time 221->103 s. Loss mode_end base {Normal 183, Ren 5} cand {Normal 77, Stack 1, Ren 31}. Games <=30 s: base 88 (W40 L48), cand 130 (W106 L24). Check 10 to Neon.
- 12:18 check-10 Neon: PASS_STRONG looks real (no leak; Fire_plan->Stack late counter + more mid-game starts/aborts), but suspects pool:switch overfit. Step A EPS=1e6 sanity (40 pairs), Step B 30k 4-opponent suite (seed 3200000), Step C 120k 5-opponent suite only if both pass.
- 12:31 Step A PASS: 39/40 identical (all 10 base<=30 s games identical), L 17 vs 16, starts 1.75 vs 1.75; one diff seed 3100006 side 0 (base L at 394 s, cand W at 245 s). Step B started.
- 14:32 Step B (30k, 4 unseen opponents x200, seed 3200000): FAIL. losses base/cand openren 85/59, atk 8/22, pc 25/37, prod 11/28 (total 129/146); REN losses 29/36, 4/16, 16/28, 3/23. pool:switch overfit confirmed -> Step C not run. Check 11 to Neon.
- 14:43 check-11 Neon: R1 rejected. 4 causes: single opponent, opening-heavy sampling (84% 0-30 s), closed-loop Fire->Stack/Abort overrides, lambda 3 / max_dloss 0.04 wrong for losses-only. Plan: N5 code (stratified boundary sampling, opp tags, mode_start/mode_stack scopes, override counters, eval breakdowns) -> G6-R2 audit 80 games -> R2 collection 1,600-2,000 games mix (switch 40 prod 20 atk 25 openren 15) -> train, offline G2A-R2, check 12 before any gate.
- 15:09 N5 integrated (6f533d56cc3a): 160 Rust tests, Python tests pass, fixed20 same, swfixed 20/20 identical with env.sh. FACT CORRECTION: R1 collection already used --opp mix (seed-based switch 40 / prod 20 / atk 25 / openren 15, same table as R2) -> Neon's cause 1 (100% pool:switch) is wrong; to be reported in check 12. G6-R2 audit started (80 games, seed 2090000).
- 15:23 G6-R2 audit (80 games, seed 2090000): forced 0, cost 6.39 core-s/pos, 10.3 s wall/game, ge30 45.2% (stack 26.1%), StartStack t>=5 81%, signal checks pass; FAIL on opponent share: positions nonren 26.4% (bar 30-60), ren 73.6% (bar 40-70); OPP_COUNTS switch 235 prod 36 atk 82 openren 94. Check 12 to Neon (with the R1 --opp mix correction).
- 15:31 check-12 Neon: no main collection yet; diagnose first. Step 1 done (logs/diag13_step1.out, eval_r1s2_on_r2audit_*, p2a_r1_eval_stage2_l10_d0.00): EPS_L10 stays 0.15 (normal_start n_overrides 18 >= 5). Step 2 ablation (base + armA mode_start l3, armB mode_stack l3, armC mode l10 d0, armD mode_start l10 d0; pool:switch and pool:prod x100, seed 3300000) started.
- 17:12 Step 2 done (15:31-17:12). Loss changes vs base (switch/prod): A start l3 45->40 / 9->13 (REN-L 15->29, 1->10; N->SS ~200/arm) FAIL; B stack l3 45->33 / 9->8 PASS_STRONG/tie; C mode l10 d0 45->19 (p=2e-5) / 9->9 PASS_STRONG/tie; D start l10 45->45 / 9->7. Check 13 to Neon.
- 17:18 check-13 Neon: branch 2 holds (lambda 10 / max_dloss 0 fixes it); branch 1 rejected. Running runs/az/diag14_suite30k.sh: base + armC on openren/atk/pc, armE mode_stack l10 on all 5 (1,100 games).
- 19:20 diag14 done (17:18-18:48). armC ALL5 L 119->61, armE 119->63. FACT: pool:openren games are identical to pool:switch under runs/long1/env.sh (100/100 rows, sorted md5 equal); cause: with env.sh the production predictor scores the empty opening board +5.07 >= V3_PRED_THR 2 at decision 0 (V3_CAND_MIN=0), so pool:switch already starts a REN at decision 0, same as openren's forced at=Some(0). Without env.sh they differ. Check 14 to Neon.
- 19:29 check-14 Neon: Arm C (mode l10 eps .15 md 0) adopted as R1 candidate. Track A: runs/az/gate15_r1_120k.sh (120k, switch/strong/atk/pc x200, seed 3400000, early stop). Track B: DeepSeek N6 (openren fix, --opp-weights, --policy-vnet), integrate only after Track A.
- 01:46 120k suite done (19:30-01:46): ALL 800 L 115->67 (p_one 9.7e-6), RENL 55->36; switch 66->34 PASS_STRONG, strong 19->11 PASS_STRONG, atk 9->7, pc 21->15; me1 0->0. Integrating N6.
- 02:25 N6 integrated a451c8936761 (frozen modefork/abortfork/poolcheck/swfixed-a451c8936761). 165 Rust tests, Python tests ok, fixed20 f83d975e9f8678d9, swfixed 20/20 identical (env.sh), pool:switch rows unchanged, pool:openren now differs (4-game check). Check 15 to Neon.
- 02:31 check-15 Neon: 120k PASS all bars. Run 1 runs/az/audit16_r2b.sh (G6-R2b 80 games, seed 2095000, opp-weights + on-policy Arm C) then Run 2 runs/az/gate16_r1_120k_ext.sh (switch120 + fixed openren, 120k x200, seed 3400000).
- 06:53 Run 1 (G6-R2b 80 games) and Run 2 (120k ext) done. Run 1: health ok (policy_games 55, overrides 126), nonren 65.5%, ge30 31.8%, stack_step ge30 13.0%, sp_max 32, Start-Normal d0 -0.03, Fire-Stack d0 -0.62, core_s_per_pos 14.17, wall 1575 s. Run 2: switch120 PASS_STRONG L 79->41 (RENL 33->22, me2 2->12); openren distinct, L 15->8, RENL 5->5. ALL6 1200 pairs L 209->116. Simulator now runs Arm C (5fddd99, 99a7196). Check 16 sent.
