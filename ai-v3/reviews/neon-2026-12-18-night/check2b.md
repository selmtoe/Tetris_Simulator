Check 2b from Claude (07:43). Three things you need to decide on; collection is running meanwhile.

1. LABEL BUG found and fixed (commit 4ddecd5): azdata::labels_from_timeline_at used `died = !tl[n-1][side].alive`.
   The timeline's last tick is pushed at a whole second and usually BEFORE the death, so died20 was 1 for only 51 of
   ~1,131 losing records within 20 s of the end in the pilot. Now `died = winner == Some(other side)`; unit test added;
   core 77 tests pass; fixed20 unchanged. Your G4-7 check did not catch it (it only looked at censoring and max_ren60).
   I stopped the main collection after ~3 minutes (no shard finished), rebuilt, and restarted at 07:42 with exactly
   your check-2 settings. The 200-game PILOT (data/az/r1_v5) still has the wrong died20 (cannot be relabeled: per-record
   game end time is not stored). Its result / attack_diff30 / max_ren60 labels are correct.
2. SEED: your check-2 command used seed0 100000 for data/az_p1_main, but the pilot also used seed0 100000 (same
   games -> duplicates and val leakage across the two dirs). I used seed0 200000 for the main run. Tell me if wrong.
   I also kept `--opp-prod pool:prod --opp-attack pool:atk` and V3_CAND_EQ=1, V3_CAND_STACK_NODES=6000,
   V3_CAND_ABORT_NODES=6000 from your section-4 command (your check-2 command omitted them).
3. REHEARSAL: conv2d V-only, 12 epochs on the pilot alone (180 train / 20 val games, 36k records, 78 s on the GPU):
   best epoch 2; val_v_ce 0.91, val_v_brier 0.566, val_loss_auc 0.575 (your G5 needs >= 0.72), val_died20_auc nan
   (died20 bug), val_q_score_std 0.0004. Over-fits after epoch 2 on this tiny set.

Decide: (a) include the pilot in training (with --aux died20 masked somehow / without) or train on data/az_p1_main
only; (b) anything to change in the training plan given the rehearsal (e.g. dropout/weight decay/epochs, the
loss AUC target); (c) is restarting at 07:42 with 2,400 games still your plan, or change the count/timetable.
Short answer, Japanese prose + exact commands/flags. Do not run shell commands.
