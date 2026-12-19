Check 12 from Claude. You decide; Claude reports facts and executes. No proposals from Claude. Do NOT run any shell
command; only read files inside the repository folder given by --add-dir.

1) FACT CORRECTION to your check-11 cause 1. The R1 collection was NOT 100% pool:switch. ai-v3/runs/az/p2a_collect.sh
(committed) ran modefork-49750f1f8fad with --opp mix; at that commit opp_spec_for("mix", seed) already used the same
per-game table as now (seed-hashed: 0-39 pool:switch, 40-59 pool:prod, 60-84 pool:atk, 85-99 pool:openren; see
`git show 49750f1f8fad:ai-v3/bench/src/bin/modefork.rs` around line 1566). R1 records carry no opponent tag, so its
per-opponent position share is unknown, but games were ~40/20/25/15 by design. (The G6-A/G6-B audits and Check-5
runs also used --opp mix.)

2) N5 integrated (commit 6f533d56cc3a; frozen run/modefork-6f533d56cc3a.exe, run/abortfork-6f533d56cc3a.exe).
cargo test --release --workspace: 160 passed; Python tests pass; fixed20 hash f83d975e9f8678d9; swfixed 20/20
identical to the earlier reference when run with runs/long1/env.sh sourced (without env.sh the hashes differ from
that reference, which was made with env.sh). DeepSeek also guarded tune.rs ccbridge use with #[cfg(feature = "cc")]
(outside the brief; default build unchanged).

3) G6-R2 audit: your exact settings (runs/az/p2a_r2_collect.sh), 80 games, seed0 2090000, data/mf_p2a_r2_audit,
log ai-v3/logs/mf_p2a_r2_audit.log. Output:
modefork score=emp games=80 positions=447 records=447 leaf_eval=766/1112 (68.9%) wall_s=826.412 core_s_per_pos=6.3901 core_s_per_pos_pass=6.3901 forced_exact=1112 forced_fallback=0 forced_miss=0 pc_positions=0 pc_follow_hits=0 shards_skipped=0 skipped_games=0 normal_t_median_s=64.90 stack_sp_median=14.00 stack_sp_max=27
EMP_STATS kind=normal_start rule=all positions=229 opt=normal futures=229 kill_pct=7.0 die_pct=6.6 alive_pct=86.5 mean_s=-0.1266
EMP_STATS kind=normal_start rule=all positions=229 opt=start_stack futures=229 kill_pct=19.2 die_pct=15.3 alive_pct=65.5 mean_s=-0.2664
EMP_STATS kind=normal_start rule=Normal positions=150 opt=normal futures=150 kill_pct=4.0 die_pct=4.0 alive_pct=92.0 mean_s=-0.0800
EMP_STATS kind=normal_start rule=Normal positions=150 opt=start_stack futures=150 kill_pct=10.7 die_pct=18.0 alive_pct=71.3 mean_s=-0.4333
EMP_STATS kind=normal_start rule=StartStack positions=79 opt=normal futures=79 kill_pct=12.7 die_pct=11.4 alive_pct=75.9 mean_s=-0.2152
EMP_STATS kind=normal_start rule=StartStack positions=79 opt=start_stack futures=79 kill_pct=35.4 die_pct=10.1 alive_pct=54.4 mean_s=0.0506
EMP_STATS kind=stack_step rule=all positions=218 opt=stack futures=218 kill_pct=39.0 die_pct=7.3 alive_pct=53.7 mean_s=0.1697
EMP_STATS kind=stack_step rule=all positions=218 opt=fire futures=218 kill_pct=19.7 die_pct=16.5 alive_pct=63.8 mean_s=-0.2982
EMP_STATS kind=stack_step rule=all positions=218 opt=abort futures=218 kill_pct=4.6 die_pct=21.1 alive_pct=74.3 mean_s=-0.5872
EMP_STATS kind=stack_step rule=Stack positions=85 opt=stack futures=85 kill_pct=34.1 die_pct=10.6 alive_pct=55.3 mean_s=0.0235
EMP_STATS kind=stack_step rule=Stack positions=85 opt=fire futures=85 kill_pct=4.7 die_pct=31.8 alive_pct=63.5 mean_s=-0.9059
EMP_STATS kind=stack_step rule=Stack positions=85 opt=abort futures=85 kill_pct=1.2 die_pct=24.7 alive_pct=74.1 mean_s=-0.7294
EMP_STATS kind=stack_step rule=Fire positions=133 opt=stack futures=133 kill_pct=42.1 die_pct=5.3 alive_pct=52.6 mean_s=0.2632
EMP_STATS kind=stack_step rule=Fire positions=133 opt=fire futures=133 kill_pct=29.3 die_pct=6.8 alive_pct=63.9 mean_s=0.0902
EMP_STATS kind=stack_step rule=Fire positions=133 opt=abort futures=133 kill_pct=6.8 die_pct=18.8 alive_pct=74.4 mean_s=-0.4962
EMP_STATS kind=stack_step rule=Fire_surv positions=11 opt=stack futures=11 kill_pct=9.1 die_pct=18.2 alive_pct=72.7 mean_s=-0.4545
EMP_STATS kind=stack_step rule=Fire_surv positions=11 opt=fire futures=11 kill_pct=0.0 die_pct=36.4 alive_pct=63.6 mean_s=-1.0909
EMP_STATS kind=stack_step rule=Fire_surv positions=11 opt=abort futures=11 kill_pct=0.0 die_pct=27.3 alive_pct=72.7 mean_s=-0.8182
EMP_STATS kind=stack_step rule=Fire_plan positions=122 opt=stack futures=122 kill_pct=45.1 die_pct=4.1 alive_pct=50.8 mean_s=0.3279
EMP_STATS kind=stack_step rule=Fire_plan positions=122 opt=fire futures=122 kill_pct=32.0 die_pct=4.1 alive_pct=63.9 mean_s=0.1967
EMP_STATS kind=stack_step rule=Fire_plan positions=122 opt=abort futures=122 kill_pct=7.4 die_pct=18.0 alive_pct=74.6 mean_s=-0.4672
PAIR_STATS pair=Start-Normal rule=all n=229 pos0_pct=17.0 neg0_pct=14.0 tie0_pct=69.0 pos_nontie_pct=54.9 mean_d0=-0.1397 std_d0=1.2284
PAIR_STATS pair=Start-Normal rule=Normal n=150 pos0_pct=10.0 neg0_pct=17.3 tie0_pct=72.7 pos_nontie_pct=36.6 mean_d0=-0.3533 std_d0=1.2173
PAIR_STATS pair=Start-Normal rule=StartStack n=79 pos0_pct=30.4 neg0_pct=7.6 tie0_pct=62.0 pos_nontie_pct=80.0 mean_d0=0.2658 std_d0=1.1442
PAIR_STATS pair=Fire-Stack rule=all n=218 pos0_pct=9.6 neg0_pct=38.1 tie0_pct=52.3 pos_nontie_pct=20.2 mean_d0=-0.4679 std_d0=1.1969
PAIR_STATS pair=Fire-Stack rule=Stack n=85 pos0_pct=5.9 neg0_pct=56.5 tie0_pct=37.6 pos_nontie_pct=9.4 mean_d0=-0.9294 std_d0=1.4855
PAIR_STATS pair=Fire-Stack rule=Fire n=133 pos0_pct=12.0 neg0_pct=26.3 tie0_pct=61.7 pos_nontie_pct=31.4 mean_d0=-0.1729 std_d0=0.8453
PAIR_STATS pair=Fire-Stack rule=Fire_surv n=11 pos0_pct=0.0 neg0_pct=27.3 tie0_pct=72.7 pos_nontie_pct=0.0 mean_d0=-0.6364 std_d0=1.1499
PAIR_STATS pair=Fire-Stack rule=Fire_plan n=122 pos0_pct=13.1 neg0_pct=26.2 tie0_pct=60.7 pos_nontie_pct=33.3 mean_d0=-0.1311 std_d0=0.7991
PAIR_STATS pair=Abort-Stack rule=all n=218 pos0_pct=3.7 neg0_pct=51.4 tie0_pct=45.0 pos_nontie_pct=6.7 mean_d0=-0.7569 std_d0=1.2745
PAIR_STATS pair=Abort-Stack rule=Stack n=85 pos0_pct=7.1 neg0_pct=52.9 tie0_pct=40.0 pos_nontie_pct=11.8 mean_d0=-0.7529 std_d0=1.4785
PAIR_STATS pair=Abort-Stack rule=Fire n=133 pos0_pct=1.5 neg0_pct=50.4 tie0_pct=48.1 pos_nontie_pct=2.9 mean_d0=-0.7594 std_d0=1.1249
PAIR_STATS pair=Abort-Stack rule=Abort n=0 pos0_pct=0.0 neg0_pct=0.0 tie0_pct=0.0 pos_nontie_pct=0.0 mean_d0=0.0000 std_d0=0.0000
CLOCK_STATS kind=all total=447 lt30=245 ge30=202 ge30_pct=45.2
CLOCK_STATS kind=normal_start total=229 lt30=84 ge30=145 ge30_pct=63.3 start_rule_lt5=15 start_rule_ge5=64
CLOCK_STATS kind=stack_step total=218 lt30=161 ge30=57 ge30_pct=26.1
OPP_COUNTS switch=235 prod=36 atk=82 openren=94 unknown=0 ren_pct=73.6 nonren_pct=26.4
OPP_EMP_STATS opp_group=ren kind=normal_start rule=all positions=181 opt=normal futures=181 kill_pct=3.3 die_pct=8.3 alive_pct=88.4 mean_s=-0.2155
OPP_EMP_STATS opp_group=ren kind=normal_start rule=all positions=181 opt=start_stack futures=181 kill_pct=14.4 die_pct=17.7 alive_pct=68.0 mean_s=-0.3867
OPP_EMP_STATS opp_group=ren kind=normal_start rule=Normal positions=120 opt=normal futures=120 kill_pct=1.7 die_pct=5.0 alive_pct=93.3 mean_s=-0.1333
OPP_EMP_STATS opp_group=ren kind=normal_start rule=Normal positions=120 opt=start_stack futures=120 kill_pct=7.5 die_pct=20.0 alive_pct=72.5 mean_s=-0.5250
OPP_EMP_STATS opp_group=ren kind=normal_start rule=StartStack positions=61 opt=normal futures=61 kill_pct=6.6 die_pct=14.8 alive_pct=78.7 mean_s=-0.3770
OPP_EMP_STATS opp_group=ren kind=normal_start rule=StartStack positions=61 opt=start_stack futures=61 kill_pct=27.9 die_pct=13.1 alive_pct=59.0 mean_s=-0.1148
OPP_EMP_STATS opp_group=ren kind=stack_step rule=all positions=148 opt=stack futures=148 kill_pct=21.6 die_pct=10.8 alive_pct=67.6 mean_s=-0.1081
OPP_EMP_STATS opp_group=ren kind=stack_step rule=all positions=148 opt=fire futures=148 kill_pct=13.5 die_pct=24.3 alive_pct=62.2 mean_s=-0.5946
OPP_EMP_STATS opp_group=ren kind=stack_step rule=all positions=148 opt=abort futures=148 kill_pct=2.7 die_pct=30.4 alive_pct=66.9 mean_s=-0.8851
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Stack positions=57 opt=stack futures=57 kill_pct=12.3 die_pct=15.8 alive_pct=71.9 mean_s=-0.3509
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Stack positions=57 opt=fire futures=57 kill_pct=5.3 die_pct=47.4 alive_pct=47.4 mean_s=-1.3684
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Stack positions=57 opt=abort futures=57 kill_pct=1.8 die_pct=36.8 alive_pct=61.4 mean_s=-1.0877
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Fire positions=91 opt=stack futures=91 kill_pct=27.5 die_pct=7.7 alive_pct=64.8 mean_s=0.0440
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Fire positions=91 opt=fire futures=91 kill_pct=18.7 die_pct=9.9 alive_pct=71.4 mean_s=-0.1099
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Fire positions=91 opt=abort futures=91 kill_pct=3.3 die_pct=26.4 alive_pct=70.3 mean_s=-0.7582
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Fire_surv positions=8 opt=stack futures=8 kill_pct=0.0 die_pct=25.0 alive_pct=75.0 mean_s=-0.7500
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Fire_surv positions=8 opt=fire futures=8 kill_pct=0.0 die_pct=50.0 alive_pct=50.0 mean_s=-1.5000
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Fire_surv positions=8 opt=abort futures=8 kill_pct=0.0 die_pct=37.5 alive_pct=62.5 mean_s=-1.1250
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Fire_plan positions=83 opt=stack futures=83 kill_pct=30.1 die_pct=6.0 alive_pct=63.9 mean_s=0.1205
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Fire_plan positions=83 opt=fire futures=83 kill_pct=20.5 die_pct=6.0 alive_pct=73.5 mean_s=0.0241
OPP_EMP_STATS opp_group=ren kind=stack_step rule=Fire_plan positions=83 opt=abort futures=83 kill_pct=3.6 die_pct=25.3 alive_pct=71.1 mean_s=-0.7229
OPP_PAIR_STATS opp_group=ren pair=Start-Normal rule=all n=181 pos0_pct=15.5 neg0_pct=14.4 tie0_pct=70.2 pos_nontie_pct=51.9 mean_d0=-0.1713 std_d0=1.2953
OPP_PAIR_STATS opp_group=ren pair=Start-Normal rule=Normal n=120 pos0_pct=8.3 neg0_pct=17.5 tie0_pct=74.2 pos_nontie_pct=32.3 mean_d0=-0.3917 std_d0=1.2536
OPP_PAIR_STATS opp_group=ren pair=Start-Normal rule=StartStack n=61 pos0_pct=29.5 neg0_pct=8.2 tie0_pct=62.3 pos_nontie_pct=78.3 mean_d0=0.2623 std_d0=1.2662
OPP_PAIR_STATS opp_group=ren pair=Fire-Stack rule=all n=148 pos0_pct=9.5 neg0_pct=31.1 tie0_pct=59.5 pos_nontie_pct=23.3 mean_d0=-0.4865 std_d0=1.3778
OPP_PAIR_STATS opp_group=ren pair=Fire-Stack rule=Stack n=57 pos0_pct=7.0 neg0_pct=45.6 tie0_pct=47.4 pos_nontie_pct=13.3 mean_d0=-1.0175 std_d0=1.7720
OPP_PAIR_STATS opp_group=ren pair=Fire-Stack rule=Fire n=91 pos0_pct=11.0 neg0_pct=22.0 tie0_pct=67.0 pos_nontie_pct=33.3 mean_d0=-0.1538 std_d0=0.9129
OPP_PAIR_STATS opp_group=ren pair=Fire-Stack rule=Fire_surv n=8 pos0_pct=0.0 neg0_pct=25.0 tie0_pct=75.0 pos_nontie_pct=0.0 mean_d0=-0.7500 std_d0=1.2990
OPP_PAIR_STATS opp_group=ren pair=Fire-Stack rule=Fire_plan n=83 pos0_pct=12.0 neg0_pct=21.7 tie0_pct=66.3 pos_nontie_pct=35.7 mean_d0=-0.0964 std_d0=0.8447
OPP_PAIR_STATS opp_group=ren pair=Abort-Stack rule=all n=148 pos0_pct=5.4 neg0_pct=43.2 tie0_pct=51.4 pos_nontie_pct=11.1 mean_d0=-0.7770 std_d0=1.5014
OPP_PAIR_STATS opp_group=ren pair=Abort-Stack rule=Stack n=57 pos0_pct=10.5 neg0_pct=40.4 tie0_pct=49.1 pos_nontie_pct=20.7 mean_d0=-0.7368 std_d0=1.7822
OPP_PAIR_STATS opp_group=ren pair=Abort-Stack rule=Fire n=91 pos0_pct=2.2 neg0_pct=45.1 tie0_pct=52.7 pos_nontie_pct=4.7 mean_d0=-0.8022 std_d0=1.2943
OPP_PAIR_STATS opp_group=ren pair=Abort-Stack rule=Abort n=0 pos0_pct=0.0 neg0_pct=0.0 tie0_pct=0.0 pos_nontie_pct=0.0 mean_d0=0.0000 std_d0=0.0000
OPP_EMP_STATS opp_group=nonren kind=normal_start rule=all positions=48 opt=normal futures=48 kill_pct=20.8 die_pct=0.0 alive_pct=79.2 mean_s=0.2083
OPP_EMP_STATS opp_group=nonren kind=normal_start rule=all positions=48 opt=start_stack futures=48 kill_pct=37.5 die_pct=6.2 alive_pct=56.2 mean_s=0.1875
OPP_EMP_STATS opp_group=nonren kind=normal_start rule=Normal positions=30 opt=normal futures=30 kill_pct=13.3 die_pct=0.0 alive_pct=86.7 mean_s=0.1333
OPP_EMP_STATS opp_group=nonren kind=normal_start rule=Normal positions=30 opt=start_stack futures=30 kill_pct=23.3 die_pct=10.0 alive_pct=66.7 mean_s=-0.0667
OPP_EMP_STATS opp_group=nonren kind=normal_start rule=StartStack positions=18 opt=normal futures=18 kill_pct=33.3 die_pct=0.0 alive_pct=66.7 mean_s=0.3333
OPP_EMP_STATS opp_group=nonren kind=normal_start rule=StartStack positions=18 opt=start_stack futures=18 kill_pct=61.1 die_pct=0.0 alive_pct=38.9 mean_s=0.6111
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=all positions=70 opt=stack futures=70 kill_pct=75.7 die_pct=0.0 alive_pct=24.3 mean_s=0.7571
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=all positions=70 opt=fire futures=70 kill_pct=32.9 die_pct=0.0 alive_pct=67.1 mean_s=0.3286
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=all positions=70 opt=abort futures=70 kill_pct=8.6 die_pct=1.4 alive_pct=90.0 mean_s=0.0429
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Stack positions=28 opt=stack futures=28 kill_pct=78.6 die_pct=0.0 alive_pct=21.4 mean_s=0.7857
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Stack positions=28 opt=fire futures=28 kill_pct=3.6 die_pct=0.0 alive_pct=96.4 mean_s=0.0357
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Stack positions=28 opt=abort futures=28 kill_pct=0.0 die_pct=0.0 alive_pct=100.0 mean_s=0.0000
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Fire positions=42 opt=stack futures=42 kill_pct=73.8 die_pct=0.0 alive_pct=26.2 mean_s=0.7381
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Fire positions=42 opt=fire futures=42 kill_pct=52.4 die_pct=0.0 alive_pct=47.6 mean_s=0.5238
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Fire positions=42 opt=abort futures=42 kill_pct=14.3 die_pct=2.4 alive_pct=83.3 mean_s=0.0714
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Fire_surv positions=3 opt=stack futures=3 kill_pct=33.3 die_pct=0.0 alive_pct=66.7 mean_s=0.3333
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Fire_surv positions=3 opt=fire futures=3 kill_pct=0.0 die_pct=0.0 alive_pct=100.0 mean_s=0.0000
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Fire_surv positions=3 opt=abort futures=3 kill_pct=0.0 die_pct=0.0 alive_pct=100.0 mean_s=0.0000
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Fire_plan positions=39 opt=stack futures=39 kill_pct=76.9 die_pct=0.0 alive_pct=23.1 mean_s=0.7692
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Fire_plan positions=39 opt=fire futures=39 kill_pct=56.4 die_pct=0.0 alive_pct=43.6 mean_s=0.5641
OPP_EMP_STATS opp_group=nonren kind=stack_step rule=Fire_plan positions=39 opt=abort futures=39 kill_pct=15.4 die_pct=2.6 alive_pct=82.1 mean_s=0.0769
OPP_PAIR_STATS opp_group=nonren pair=Start-Normal rule=all n=48 pos0_pct=22.9 neg0_pct=12.5 tie0_pct=64.6 pos_nontie_pct=64.7 mean_d0=-0.0208 std_d0=0.9240
OPP_PAIR_STATS opp_group=nonren pair=Start-Normal rule=Normal n=30 pos0_pct=16.7 neg0_pct=16.7 tie0_pct=66.7 pos_nontie_pct=50.0 mean_d0=-0.2000 std_d0=1.0456
OPP_PAIR_STATS opp_group=nonren pair=Start-Normal rule=StartStack n=18 pos0_pct=33.3 neg0_pct=5.6 tie0_pct=61.1 pos_nontie_pct=85.7 mean_d0=0.2778 std_d0=0.5583
OPP_PAIR_STATS opp_group=nonren pair=Fire-Stack rule=all n=70 pos0_pct=10.0 neg0_pct=52.9 tie0_pct=37.1 pos_nontie_pct=15.9 mean_d0=-0.4286 std_d0=0.6670
OPP_PAIR_STATS opp_group=nonren pair=Fire-Stack rule=Stack n=28 pos0_pct=3.6 neg0_pct=78.6 tie0_pct=17.9 pos_nontie_pct=4.3 mean_d0=-0.7500 std_d0=0.5089
OPP_PAIR_STATS opp_group=nonren pair=Fire-Stack rule=Fire n=42 pos0_pct=14.3 neg0_pct=35.7 tie0_pct=50.0 pos_nontie_pct=28.6 mean_d0=-0.2143 std_d0=0.6739
OPP_PAIR_STATS opp_group=nonren pair=Fire-Stack rule=Fire_surv n=3 pos0_pct=0.0 neg0_pct=33.3 tie0_pct=66.7 pos_nontie_pct=0.0 mean_d0=-0.3333 std_d0=0.4714
OPP_PAIR_STATS opp_group=nonren pair=Fire-Stack rule=Fire_plan n=39 pos0_pct=15.4 neg0_pct=35.9 tie0_pct=48.7 pos_nontie_pct=30.0 mean_d0=-0.2051 std_d0=0.6861
OPP_PAIR_STATS opp_group=nonren pair=Abort-Stack rule=all n=70 pos0_pct=0.0 neg0_pct=68.6 tie0_pct=31.4 pos_nontie_pct=0.0 mean_d0=-0.7143 std_d0=0.5383
OPP_PAIR_STATS opp_group=nonren pair=Abort-Stack rule=Stack n=28 pos0_pct=0.0 neg0_pct=78.6 tie0_pct=21.4 pos_nontie_pct=0.0 mean_d0=-0.7857 std_d0=0.4103
OPP_PAIR_STATS opp_group=nonren pair=Abort-Stack rule=Fire n=42 pos0_pct=0.0 neg0_pct=61.9 tie0_pct=38.1 pos_nontie_pct=0.0 mean_d0=-0.6667 std_d0=0.6042
OPP_PAIR_STATS opp_group=nonren pair=Abort-Stack rule=Abort n=0 pos0_pct=0.0 neg0_pct=0.0 tie0_pct=0.0 pos_nontie_pct=0.0 mean_d0=0.0000 std_d0=0.0000

Against your G6-R2 bars: (1) forced 0 PASS; (2) opponent share: nonren 26.4% (bar 30-60%) FAIL, ren 73.6% (bar
40-70%) FAIL; (3) ge30 all 45.2% PASS, stack_step ge30 26.1% PASS, StartStack rule t>=5 s 64/79 = 81% PASS;
(4) nonren normal_start rule=Normal die start_stack 10.0% > normal 0.0% PASS; mean_d StartStack +0.266 > Normal
-0.353 PASS; mean_d Fire -0.173 > Stack -0.929 PASS; (5) 6.39 core-s/pos, 826 s wall / 80 games = 10.3 s/game ->
2,000 games ~5.7 h PASS. Your rule: any FAIL -> do not start the main collection, report to Neon.

Decide the verdict and the exact next step (e.g. whether and how to change the opponent mix or sampling, then the
main collection), with commands and bars; a DeepSeek BRIEF fenced with ````markdown only if code is needed.
Japanese prose.
