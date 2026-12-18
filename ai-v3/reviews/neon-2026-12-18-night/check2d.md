Check 2d from Claude (09:25). All of W1-W5 are integrated, tested and committed:
W3 cd103e1 (bench lib 33 tests, fixed20 f83d975e9f8678d9), W2 9d9b091 (5 tests), W4 8b5606ee4880 (modefork 8 tests,
frozen run/modefork-8b5606ee4880.exe), W1 (15 tests; real shard 24.3 s -> 12.5 s for 8 epochs, same metrics within
dropout RNG noise, azcheck 2.4e-7), W5 c5f5900d4971 (waitfork 3 tests, frozen). Production untouched (fixed20 same;
swfixed will be checked after the actor stops, as you said).
Collection: shard_0000..0003 done (800 games; ~20-24 min/shard), expect ~8 shards by 10:50.

C1 results (shards 0-2 = 600 games, val = game_id%10==0 = 60 games, 10 epochs, dropout .2, wd 1e-2, lr 5e-4, batch 512),
best epoch val metrics (all best at ep 7 except one):
A1 params 156098 val epoch 7: val_v_ce=0.976642
A2 params 156098 val epoch 7: val_v_ce=0.974707
A3 params 104898 val epoch 7: val_v_ce=0.972425
A4 params 112410 val epoch 7: val_v_ce=0.974346
A5 params 76258 val epoch 7: val_v_ce=0.978863
A6 params 126674 val epoch 7: val_v_ce=0.974782

Regularization sweep (A2/A3):
reg_A2_dropout0.1 best_ep 7 val_v_ce=0.972662 val_v_brier=0.571186 val_loss_auc=0.690893 val_died20_auc=0.846698
reg_A2_dropout0.3 best_ep 10 val_v_ce=0.976856 val_v_brier=0.573937 val_loss_auc=0.687811 val_died20_auc=0.856792
reg_A2_wd1e-3 best_ep 7 val_v_ce=0.975048 val_v_brier=0.572830 val_loss_auc=0.689565 val_died20_auc=0.852894
reg_A2_aux1.0 best_ep 7 val_v_ce=0.975041 val_v_brier=0.573556 val_loss_auc=0.687858 val_died20_auc=0.852251
reg_A3_dropout0.1 best_ep 7 val_v_ce=0.969534 val_v_brier=0.570074 val_loss_auc=0.688015 val_died20_auc=0.847192
reg_A3_dropout0.3 best_ep 7 val_v_ce=0.973375 val_v_brier=0.572748 val_loss_auc=0.685335 val_died20_auc=0.848392
reg_A3_wd1e-3 best_ep 7 val_v_ce=0.972604 val_v_brier=0.571965 val_loss_auc=0.685165 val_died20_auc=0.849207
reg_A3_aux1.0 best_ep 7 val_v_ce=0.974705 val_v_brier=0.573725 val_loss_auc=0.686208 val_died20_auc=0.847164

az_eval --state-only on s3_A2 (same 60 val games), sections 5-6:
5) Baseline deltas & Gate G5 check  (delta = net - baseline; negative is better)
metric delta               vs_constant  vs_heuristic
----------------------------------------------------
wdl_ce                         -0.1306       -0.0212
wdl_brier                      -0.0907       -0.0144
roc_auc_loss                       n/a       +0.0232
roc_auc_win                        n/a       +0.0230
died20_roc_auc                     n/a       +0.0725
died20_bce                     -0.0380       -0.0132
died20_brier                   -0.0062       -0.0015
  [PASS] ce_delta_ok          vs_constant wdl_ce <= -0.05
  [PASS] brier_delta_ok       vs_constant wdl_brier <= -0.03
  [PASS] died20_auc_ok        died20 ROC-AUC >= 0.8
  [PASS] loss_auc_ok          loss ROC-AUC >= 0.65
  [FAIL] loss_auc_target_ok   loss ROC-AUC target >= 0.7
  Gate G5 overall: PASS

6) Temporal breakdown (estimated time-to-end, within-loss died20, match clock)
  note: tte_est is estimated from max(t_ms) per game (~1-2 s resolution), not from the true game-over timestamp; game key = (dirname(abspath(file)), game_id).
  A) WDL + died20 by estimated time-to-end (decided games only, result != 0)
  tte_bin         N   WDL_CE   Brier      cCE  cBrier   AUC_L   AUC_W   d20N  d20pos   d20BCE  d20AUC    hAUC
  -----------------------------------------------------------------------------------------------------------
  0-10s         344   0.4368  0.2171   0.8572  0.5104  0.9460  0.9404    344   0.326   0.6297  0.8860  0.8687
  10-20s        496   0.5233  0.2791   0.7943  0.4607  0.9161  0.9047    496   0.157   0.4518  0.9144  0.7564
  20-40s        395   0.8710  0.5320   0.8624  0.5145  0.6295  0.6068    395   0.000   0.0280     n/a     n/a
  40-80s        604   0.9102  0.5554   0.8706  0.5210  0.6028  0.5106    604   0.000   0.0236     n/a     n/a
  80s+         3079   0.8266  0.5074   0.8629  0.5149  0.5844  0.5165   3079   0.000   0.0272     n/a     n/a
  B) died20 within losing games only (result == -1, uncensored)
     n=1594  pos_rate=0.1192  NET: BCE=0.2978 Brier=0.0806 AUC=0.8292  |  HEUR: BCE=0.3403 Brier=0.0867 AUC=0.7573
  C) WDL + died20 by match clock t_ms (all eval records)
  clock           N   WDL_CE   AUC_L   d20N  d20pos  d20AUC    hAUC
  -----------------------------------------------------------------
  0-30s        1326   0.9186  0.7151   1326   0.039  0.8501  0.7438
  30-90s       1223   0.9973  0.6159   1223   0.028  0.8394  0.8016
  90s+         4710   0.9846  0.6749   4631   0.022  0.8372  0.7966


All architecture / regularization differences are <= 0.01 in ce and AUC: noise level on 60 val games. Note the
heuristic baseline is close (net - heuristic ce -0.021) and AUC_L beyond 20 s to the end is ~0.60.
Decide: (1) the final architecture + hyper-parameters for Step D (or a better way to choose, e.g. k-fold / larger val,
given the noise); (2) what to do with the idle GPU, DeepSeek and my time 09:25-10:50 (anything that raises the value
of the night: e.g. the far-from-end signal, features, labels, Phase-2 readiness, the G6 command with W4's new flags --
give the exact G6 command now that W4 changed modefork: its flags are in bench/src/bin/modefork.rs); (3) any timetable
change. Japanese prose, exact commands, complete English DeepSeek BRIEFs if any (one file set each, no overlap with
running work, must not change production). Do not run shell commands.
