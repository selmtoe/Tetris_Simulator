Check 14 from Claude. You decide; Claude reports facts and executes. No proposals from Claude. Do NOT run any shell
command; only read files inside the repository folder given by --add-dir.

Your check-13 suite ran exactly as written (ai-v3/runs/az/diag14_suite30k.sh, 17:18-18:48, 1,100 new games).
Full summary ai-v3/logs/diag14_suite30k_summary.txt:
================ armC_mode_l10 vs base (SEED0=3300000, 100 pairs/opp) ================
[switch ] PASS_STRONG       base=44/11/45 cand=77/ 4/19 (dL=-26 b=33 c= 7 p_one=2.114e-05 p_two=4.228e-05) RENL=15-> 9( -6) st=1.85->1.72 ab=0.06 t=235s->141s
          loss_me0/1/2: base=44/0/1 cand=14/0/5 | <=30s/>30s: base=13/32 cand=6/13
          OVERRIDES total=404 N->SS=23 SS->N=5 St->Fi=4 Fi->St=366 St->Ab=2 Fi->Ab=4 Ab->St=0 Ab->Fi=0 other=0
[openren] PASS_STRONG       base=44/11/45 cand=77/ 4/19 (dL=-26 b=33 c= 7 p_one=2.114e-05 p_two=4.228e-05) RENL=15-> 9( -6) st=1.85->1.72 ab=0.06 t=235s->141s
          loss_me0/1/2: base=44/0/1 cand=14/0/5 | <=30s/>30s: base=13/32 cand=6/13
          OVERRIDES total=404 N->SS=23 SS->N=5 St->Fi=4 Fi->St=366 St->Ab=2 Fi->Ab=4 Ab->St=0 Ab->Fi=0 other=0
[atk    ] PASS_STRONG       base=84/ 6/10 cand=91/ 5/ 4 (dL= -6 b= 7 c= 1 p_one=0.03516 p_two=0.07031) RENL= 5-> 1( -4) st=1.65->1.67 ab=0.13 t=129s->114s
          loss_me0/1/2: base=9/0/1 cand=4/0/0 | <=30s/>30s: base=3/7 cand=1/3
          OVERRIDES total=98 N->SS=13 SS->N=9 St->Fi=5 Fi->St=58 St->Ab=5 Fi->Ab=8 Ab->St=0 Ab->Fi=0 other=0
[pc     ] PASS_TIE_OR_TREND base=74/16/10 cand=79/11/10 (dL= +0 b= 5 c= 5 p_one=0.623 p_two=1) RENL= 7-> 6( -1) st=1.78->1.82 ab=0.05 t=180s->162s
          loss_me0/1/2: base=6/0/4 cand=5/0/5 | <=30s/>30s: base=3/7 cand=5/5
          OVERRIDES total=124 N->SS=26 SS->N=9 St->Fi=9 Fi->St=75 St->Ab=2 Fi->Ab=3 Ab->St=0 Ab->Fi=0 other=0
[prod   ] PASS_TIE_OR_TREND base=76/15/ 9 cand=82/ 9/ 9 (dL= +0 b= 3 c= 3 p_one=0.6562 p_two=1) RENL= 1-> 1( +0) st=2.02->1.79 ab=0.04 t=229s->189s
          loss_me0/1/2: base=9/0/0 cand=9/0/0 | <=30s/>30s: base=0/9 cand=1/8
          OVERRIDES total=109 N->SS=14 SS->N=12 St->Fi=5 Fi->St=74 St->Ab=3 Fi->Ab=1 Ab->St=0 Ab->Fi=0 other=0
  AGG ALL5   (n=500): L 119-> 61 ( -58, b=81, c=23, p_one=4.672e-09, p_two=9.345e-09) | RENL 43->26 (-17) | me1 0->0 me2 7->15 | W 322->406 D 59->33
  AGG REN    (n=200): L  90-> 38 ( -52, b=66, c=14, p_one=1.568e-09, p_two=3.137e-09) | RENL 30->18 (-12) | me1 0->0 me2 2->10 | W 88->154 D 22->8
  AGG NONREN (n=300): L  29-> 23 (  -6, b=15, c=9, p_one=0.1537, p_two=0.3075) | RENL 13-> 8 ( -5) | me1 0->0 me2 5->5 | W 234->252 D 37->25
================ armE_stack_l10 vs base (SEED0=3300000, 100 pairs/opp) ================
[switch ] PASS_STRONG       base=44/11/45 cand=78/ 4/18 (dL=-27 b=36 c= 9 p_one=3.287e-05 p_two=6.575e-05) RENL=15-> 6( -9) st=1.85->1.62 ab=0.05 t=235s->145s
          loss_me0/1/2: base=44/0/1 cand=14/0/4 | <=30s/>30s: base=13/32 cand=5/13
          OVERRIDES total=368 N->SS=0 SS->N=0 St->Fi=2 Fi->St=361 St->Ab=2 Fi->Ab=3 Ab->St=0 Ab->Fi=0 other=0
[openren] PASS_STRONG       base=44/11/45 cand=78/ 4/18 (dL=-27 b=36 c= 9 p_one=3.287e-05 p_two=6.575e-05) RENL=15-> 6( -9) st=1.85->1.62 ab=0.05 t=235s->145s
          loss_me0/1/2: base=44/0/1 cand=14/0/4 | <=30s/>30s: base=13/32 cand=5/13
          OVERRIDES total=368 N->SS=0 SS->N=0 St->Fi=2 Fi->St=361 St->Ab=2 Fi->Ab=3 Ab->St=0 Ab->Fi=0 other=0
[atk    ] PASS_TIE_OR_TREND base=84/ 6/10 cand=92/ 3/ 5 (dL= -5 b= 6 c= 1 p_one=0.0625 p_two=0.125) RENL= 5-> 1( -4) st=1.65->1.60 ab=0.08 t=129s->112s
          loss_me0/1/2: base=9/0/1 cand=5/0/0 | <=30s/>30s: base=3/7 cand=1/4
          OVERRIDES total=71 N->SS=0 SS->N=0 St->Fi=6 Fi->St=57 St->Ab=4 Fi->Ab=4 Ab->St=0 Ab->Fi=0 other=0
[pc     ] FAIL              base=74/16/10 cand=76/12/12 (dL= +2 b= 5 c= 7 p_one=0.8062 p_two=0.7744) RENL= 7-> 9( +2) st=1.78->1.82 ab=0.09 t=180s->174s
          loss_me0/1/2: base=6/0/4 cand=6/0/6 | <=30s/>30s: base=3/7 cand=5/7
          OVERRIDES total=98 N->SS=0 SS->N=0 St->Fi=11 Fi->St=78 St->Ab=6 Fi->Ab=3 Ab->St=0 Ab->Fi=0 other=0
          FAIL: candidate losses increased: 12 > 10
          FAIL: REN-related losses increased: 9 > 7
[prod   ] FAIL              base=76/15/ 9 cand=77/13/10 (dL= +1 b= 2 c= 3 p_one=0.8125 p_two=1) RENL= 1-> 2( +1) st=2.02->1.76 ab=0.05 t=229s->191s
          loss_me0/1/2: base=9/0/0 cand=9/0/1 | <=30s/>30s: base=0/9 cand=1/9
          OVERRIDES total=77 N->SS=0 SS->N=0 St->Fi=5 Fi->St=67 St->Ab=4 Fi->Ab=1 Ab->St=0 Ab->Fi=0 other=0
          FAIL: candidate losses increased: 10 > 9
          FAIL: REN-related losses increased: 2 > 1
  AGG ALL5   (n=500): L 119-> 63 ( -56, b=85, c=29, p_one=7.338e-08, p_two=1.468e-07) | RENL 43->24 (-19) | me1 0->0 me2 7->15 | W 322->401 D 59->36
  AGG REN    (n=200): L  90-> 36 ( -54, b=72, c=18, p_one=4.035e-09, p_two=8.071e-09) | RENL 30->12 (-18) | me1 0->0 me2 2->8 | W 88->156 D 22->8
  AGG NONREN (n=300): L  29-> 27 (  -2, b=13, c=11, p_one=0.4194, p_two=0.8388) | RENL 13->12 ( -1) | me1 0->0 me2 5->7 | W 234->245 D 37->28
================ HEAD-TO-HEAD: armC_mode_l10 (base) vs armE_stack_l10 (cand) ================
  H2H switch  (n=100): L C= 19 vs E= 18 (E-C= -1, b=4, c=3, p_two=1) | RENL C= 9 vs E= 6 (E-C= -3)
  H2H openren (n=100): L C= 19 vs E= 18 (E-C= -1, b=4, c=3, p_two=1) | RENL C= 9 vs E= 6 (E-C= -3)
  H2H atk     (n=100): L C=  4 vs E=  5 (E-C= +1, b=0, c=1, p_two=1) | RENL C= 1 vs E= 1 (E-C= +0)
  H2H pc      (n=100): L C= 10 vs E= 12 (E-C= +2, b=1, c=3, p_two=0.625) | RENL C= 6 vs E= 9 (E-C= +3)
  H2H prod    (n=100): L C=  9 vs E= 10 (E-C= +1, b=1, c=2, p_two=1) | RENL C= 1 vs E= 2 (E-C= +1)
  H2H ALL5    (n=500): L C= 61 vs E= 63 (E-C= +2, b=10, c=12, p_two=0.8318) | RENL C=26 vs E=24 (E-C= -2)
  H2H REN     (n=200): L C= 38 vs E= 36 (E-C= -2, b=8, c=6, p_two=0.7905) | RENL C=18 vs E=12 (E-C= -6)
  H2H NONREN  (n=300): L C= 23 vs E= 27 (E-C= +4, b=2, c=6, p_two=0.2891) | RENL C= 8 vs E=12 (E-C= +4)

IMPORTANT FACT found while checking these numbers: the pool:openren rows are IDENTICAL to the pool:switch rows
(base: sorted games.csv md5 equal, 100/100; armC and armE likewise). Investigation (no code changed):
- With runs/long1/env.sh sourced (as in every gate/collection), the production start predictor (V3_PRED, V3_PRED_THR=2,
  V3_CAND_MIN=0, V3_CANDTHR=99) scores the empty opening board at decision 0 as +5.07 (V3_PREDLOG, seed 3300000:
  "PRED ... n0 t0 well 3 -> +5.07" for both sides), so pool:switch itself starts a REN at decision 0. pool:openren
  (bench/src/pool.rs make_openren: at=Some(0), pred_thr None, target 8) therefore plays the same games.
- Without env.sh the two differ (4-game check: different rows), and poolcheck shows openren opening its REN at ~3.5-5 s
  both with and without env.sh.
Consequences (facts): in the ALL5 and REN aggregates above, switch and openren are the same 100 pairs counted twice
(distinct pairs: 400, not 500). In Check 10/11 (seed 3200000 suite) "openren" was likewise equivalent to switch at a
different seed. In --opp mix collections (R1, G6-R2 audit), openren's 15% share behaves like switch, so the effective
opponent mix is switch 55 / prod 20 / atk 25.

De-duplicated (4 distinct opponents, 400 pairs), from the per-opponent lines above:
- armC: L 74 -> 42 (switch 45->19, atk 10->4, pc 10->10, prod 9->9); RENL 28 -> 17.
- armE: L 74 -> 45 (switch 45->18, atk 10->5, pc 10->12, prod 9->10); RENL 28 -> 18.

Decide the verdict against your check-13 gate bars and branches (note the duplication), and the exact next step
(commands, bars). A DeepSeek BRIEF fenced with ````markdown only if code is needed. Remember: any match A/B only
after stating problem and question. Japanese prose.
