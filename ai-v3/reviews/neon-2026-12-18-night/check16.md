# Check 16 — results of Run 1 (G6-R2b audit) and Run 2 (120k ext gate)

Do NOT run any shell command; only read files inside the repository folder given by --add-dir.
This report is facts only (no proposals). You decide the next step, as in checks 12–15.

Both runs were executed exactly as written in neon_check15.md, in series (Run 1 02:31–02:57, Run 2 02:57–06:53, 2026-12-20).

## Run 1 — G6-R2b 80-game audit (files to read in full)
- ai-v3/logs/mf_p2a_r2b_audit.log (modefork summary, EMP_STATS, PAIR_STATS, CLOCK_STATS, OPP_COUNTS, OPP_EMP_STATS, OPP_PAIR_STATS)
- ai-v3/logs/audit16_r2b_crosstab.txt (PER_OPP, CROSS_TAB, STACK_DEPTH_TAB)
- ai-v3/logs/eval_r1s2_on_r2b_audit_l10_d0.00.log (az_eval completed, no errors; fork_lift, by_clock, by_opp_group, rule_override)
- ai-v3/logs/audit16_r2b.out

Key lines (copied):
- modefork score=emp games=80 positions=481 records=481 wall_s=1574.669 core_s_per_pos=14.1739 forced_exact=1254 forced_fallback=0 forced_miss=0 stack_sp_median=11.00 stack_sp_max=32 policy_games=55 policy_rollout=1 policy_mode_overrides=126
- OPP_COUNTS switch=129 prod=126 atk=82 openren=37 strong=107 unknown=0 ren_pct=34.5 nonren_pct=65.5
- CLOCK_STATS kind=all ge30_pct=31.8 ; kind=normal_start ge30_pct=60.8 ; kind=stack_step total=292 ge30=38 ge30_pct=13.0
- PAIR_STATS pair=Start-Normal rule=all n=189 mean_d0=-0.0317 (rule=Normal -0.1901, rule=StartStack +0.2500)
- PAIR_STATS pair=Fire-Stack rule=all n=292 mean_d0=-0.6164 (rule=Stack -0.9762, rule=Fire -0.1290, Fire_plan -0.0857)
- deaths: nonren sp>=12 rule=all Abort D=0.0% Fire D=2.2% Stack D=1.1%; ren sp>=12 Abort D=29.2% Fire D=10.4% Stack D=6.2% (STACK_DEPTH_TAB)

Measured against your check-15 Run 1 bars:
| bar | required | measured |
|---|---|---|
| 1 health | forced_fallback 0, forced_miss 0, unknown 0, policy_games 48..72, policy_rollout 1, overrides >0, az_eval ok | 0, 0, 0, 55, 1, 126, ok |
| 2 opponent balance | nonren_pct 35–65 and ren_pct 35–65, all 5 >0, strong and openren >= 5% | nonren 65.5 / ren 34.5; all >0; strong 22.2%, openren 7.7% |
| 3 coverage | all ge30 >= 30.0, stack_step ge30 >= 15.0, stack_sp_max >= 18 | 31.8, 13.0, 32 |
| 4 signal | mean_d0(StartStack) > mean_d0(Normal) in Start-Normal; mean_d0(Fire) > mean_d0(Stack) in Fire-Stack; non-zero deaths in nonren or sp>=12 | Start-Normal mean_d0 -0.0317; Fire-Stack mean_d0 -0.6164; deaths present (see above) |
| 5 speed | core_s_per_pos <= 14.0 and wall_s <= 2400 | 14.1739, 1574.7 |

## Run 2 — 120k ext gate (read in full)
- ai-v3/logs/gate16_r1_120k_ext_summary.txt
- ai-v3/runs/az/out/p2a_r1_armC_120k_ext/switch120/{summary.txt,stats.json,gate_meta.txt}
- ai-v3/runs/az/out/p2a_r1_armC_120k_ext/openren/{summary.txt,stats.json,gate_meta.txt}

Copied:
- [switch120] PASS_STRONG base=88/33/79 cand=143/16/41 (dL=-38 b=61 c=23 p_one=2.039e-05) RENL 33->22 st 1.77->1.58 t 270s->143s; loss_me0/1/2 base=77/0/2 cand=29/0/12; draw delta -0.085, REN starts ratio 0.895
- [openren] PASS_TIE_OR_TREND base=164/21/15 cand=188/4/8 (dL=-7 b=14 c=7 p_one=0.0946 p_worse=1) RENL 5->5 st 1.87->1.40; loss_me0/1/2 base=14/0/1 cand=7/0/1; draw delta -0.085, REN starts ratio 0.749
- DEDUP_CHECK distinct=True
- AGG ALL6 (n=1200): L 209->116 (b=161 c=68 p_one=3.5e-10) RENL 93->63 me1 0->0 me2 14->27
- Fact: losses while our own mode was REN (me2) vs switch120 went 2 -> 12 (total losses 79 -> 41).

## Other facts since check 15 (not part of the runs)
- The browser simulator's REN AI now runs Arm C (V3_VNET_SCOPE=mode, lambda 10, eps 0.15, max_dloss 0, weights embedded; commits 5fddd99, 99a7196, pushed at the user's request). While doing that: (a) the browser build never filled PlayerState.last_base_ms (used since 9941845 by build_plan / survival horizon / opponent speed scale / encode), so the browser used the 250 ms fallback; fixed (with the chooser off the corpus moves hash is back to the 12-17 value). (b) Switch::pre_stack: stack_step_finish hands the stepped Stack search tree to the chooser path; with finish-to-target it plays the same moves as the blocking path (new test). Native gates/collection binaries do not use these paths; fixed20 f83d975e9f8678d9 unchanged.

## The user's own words (asked to me; forwarded verbatim, I gave no proposals)
- 「REN型に勝てるようになったのはわかったんだけど、これ待ちとかは覚えたの？」 (Fact: Arm C runs with V3_VNET_WAIT=0, POL_W=0, PC=0; placements and waits are still the production rules.)
- 「あと、今後どのくらい強くなりそう？頭打ちになる要素があるのかとか知りたい」
- 「さらにデータを集めればより一層強くなりそう？」

Please decide the next step (your check-15 branches A/B/C or anything else) and, if it needs code, write the DeepSeek brief in a ```markdown fence and the commands in ```bash fences as before.
