Here is my honest opinion after reading the current code and logs (read-only; nothing edited, built, or run).

---

## 1. Most Promising Direction for the Next 8 Hours (and Verdict on Your Low-Floor / Dig Idea)

### Verdict on your idea ("start stacking when the garbage floor is low, or dig down before stacking")
**Half right in diagnosis, wrong if implemented as a strict low-floor gate or a passive dig mode.**

- **What is right:** Fuel budget—not hand-tuned stacking shape—is the real bottleneck. Because `REN_BONUS` saturates at +4/+5 lines per clear past 8 REN ([rules.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L8)), going from 10.8 REN (~23 lines, survivable) to 13+ REN (32–37+ lines, lethal) is a cliff. And in `b6`, midgame triggers **are** firing recklessly on high/messy boards because [stackbench6.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/stackbench6.sh#L5-L6) (and [ds-v3wasm/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/lib.rs#L55-L68)) disables every guardrail (`V3_CANDTHR=99`, `V3_CAND_INC=999`, `V3_TRIG_GAP=0`, `V3_CAND_GAP=0`, `V3_CAND_MIN=0`), running `V3_PRED` far outside its training distribution ([oracle8c.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/oracle8c.sh#L3): `V3_CANDTHR=10, V3_CAND_INC=4, V3_CAND_GAP=30, V3_TRIG_GAP=10`).
- **Why a low-floor rule alone fails (already proven by your own data):**
  1. **Look at your own 400-game `predbench` data:** [rule.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/predbench/rule.csv) (`V3_TRIG=2, V3_OSIM_MAX=6, incoming==0`) went **120–83–197** (+37 net), whereas [pred2.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/predbench/pred2.csv) (`V3_PRED_THR=2, V3_CANDTHR=10, V3_CAND_INC=4`) went **111–49–240** (+62 net, **34 fewer losses**). A low empty board with no standing walls takes ~20 pieces (6–8 s of zero attack) to stack—if the opponent is also low and loaded, they dump 8–12 lines onto you mid-stack.
  2. **Half of the garbage at stack end rises *during* stacking, not before.** Even in `b6`'s opening stacks starting from `well_floor = 0` (`n ≈ 30–43` in [stackbench-b6.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/stackbench-b6.log#L1-L120)), fuel is commonly only 6–12 rows because the opponent fires uncontested while we stack silently.
  3. **Normal mode doesn't naturally dig down to floor ≤ 2.** In [oracle_pred_r1.txt](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/oracle_pred_r1.txt#L3-L4), midgame `well_floor` averages **6.58 ± 2.63** because [theta_snap_0850.json](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/tune5/theta_snap_0850.json#L1) optimizes attack trading (`clear[4]=484, tspin[3]=588, well_depth=80, height=-32`). Gating tightly on `well_floor <= 2` without helping Normal mode play lower just stalls into 600 s draws; conversely, a rigid "stop attacking and dig" mode gives the opponent free initiative.
  4. **More than half of `b6`'s losses are self-destructs while ahead, not "1 row too short":** In [b6.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/stackbench/b6.csv), **20 of 36 losses (55.6%)** have **positive `sent_diff`** (up to **+77 lines** ahead!). We are topping out from late/suicidal stacking (unconfirmed `me.incoming` ignored in the stop check + out-of-distribution midgame triggers).

### What to do instead for the next 8 hours
Spend the night on the **four highest-leverage, rule-free levers** that simultaneously **raise effective fuel toward 13+ REN** and **cut the 20/36 positive-`sent_diff` suicide losses** (do **not** spend 8 hours generating new `oracle.exe` rollout data yet—wait until the stacker and opponent are fixed):

1. **Test the two unmeasured stacker cleanups directly on `b6` (`V3_PURESTACK=1` + `V3_STREN=0`):**
   - `V3_PURESTACK=1` was only ever tested on broken `n1`, where it immediately jumped **+15 wins** (`108–91–1` in [n1.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/stackbench/n1.csv) → **123–72–5** in [n2.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/stackbench/n2.csv)), and `V3_STREN=0` kept the wins (**124–76–0** in [n3.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/stackbench/n3.csv)) while removing ±600–1000 points of 6-sample RNG rerank noise ([ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L743)). Neither has ever been tested on `b6`!
2. **Reclaim +2–4 rows of effective fuel without hand-written stacking rules:**
   - **Raise centre-well `V3_MAXH` from `20` to `21–22` (and test `V3_WELLS=2,3,4`):** `CcSearch` already enforces PPT2 `lock_out` and open spawn columns `3..=6` ([ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L244-L263)). Stopping at `height_max >= 20` aborts the instant *one* side column hits 20 while the other five sit at 17–18—throwing away those 2.4 "wasted" rows! Allowing side columns to reach 21–22 recovers ~1.5–2.0 fuel rows (+6–10 REN attack) on every stack.
   - **Make `pick_well` prefer centre wells (`2, 3, 4`) containing `下穴`** ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L302-L315)): puts the garbage hole *inside* a full-cap 4-wide well **60% of the time instead of 40%**, turning garbage rows underneath into **free REN extension** while trivially satisfying Rule 2.
3. **Fix midgame stack start/stop hygiene (your low-floor idea, done properly with `V3_PRED`):**
   - Bring `V3_PRED` back inside its training regime for midgame: **`V3_CANDTHR=4..6`**, **`V3_CAND_INC=0..2`**, **`V3_TRIG_GAP=10`**, **`V3_CAND_GAP=10`** (keeping `V3_CAND_MIN=0` so opening 4-wide stays active, and using `V3_WELLS=2,3,4` so `V3_CANDTHR` checks full-height centre wells).
   - **Before** launching any games, spend 5 minutes stratifying the **33,498 rows already in [data/oracle8/rows.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/oracle8/rows.csv)** by `(well_floor, opp_forecast, me_inc, standing_hf)` to see the real empirical cutoffs for `P(maxren >= 13)` and `p_loss`—and consider adding a `p_loss` cap (`V3_PRED_MAXL`, already explored in [oracle_pred.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/oracle_pred.py#L137)).
   - Fix the stop-height bug where [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L448) checks `height_max + me.pending` while ignoring unconfirmed `me.incoming` (and fix the 6 `me.pending + me.total_incoming()` double-counts at lines [349](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L349), [370](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L370), [391](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L391), [469](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L469), [521–522](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L521-L522)).
4. **Softly bias Normal mode to play lower and/or keep a 4-wide valley (zero hand-written dig rules):**
   - Already supported via `<me>` CLI weights in [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L20-L22) and [cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L375-L380): stronger `height`/`top_half` makes Normal mode naturally dig lower while still attacking, and a small `valley` / `wcol` weight gives a 3–4 row head start so midgame stacks finish in ~12 pieces instead of ~20 (halving mid-stack garbage). Both are zeroed out automatically in `stacker()` and `renner()`.

---

## 2. Concrete 8-Hour Overnight Experiment Plan

**Budget:** ~17 min per 200 games at 30k nodes → **~445 min (~7.4 h)** total, leaving a ~35 min safety margin.  
**Abandon seeds `190000–190199`** (reused across 15+ arms). Use **three disjoint fresh seed blocks**:
- `S_dev`: **400 seeds `210000–210399`** (~34 min/arm) for screening (~225 long midgame games/arm).
- `S_test`: **600 seeds `220000–220599`** (~51 min/arm) touched **once** to confirm the winner.
- `S_gen`: **200 seeds `230000–230199`** (~17 min/arm) against stronger/non-clone opponents.

### Pre-flight (10–15 min before starting the queue)
1. **5-min offline script on [data/oracle8/rows.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/oracle8/rows.csv):** tabulate `mean(fuel)`, `P(maxren >= 13)`, `p_win`, `p_loss` binned by `well_floor` (0–2, 3–4, 5–6, 7–8, 9+) and `opp_forecast` (<8, 8–11, 11+). Use this to verify the thresholds for Arms 3–4.
2. **Optional 15-min code patch (high ROI; skip if you want pure env-var runs tonight):**
   - Fix `h = height_max + me.total_incoming()` (or `pending + incoming` within 1 s) and remove `me.pending + me.total_incoming()` double-counts in [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L448).
   - Add `hc`-inside-well preference in `pick_well` ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L302-L315)).
   - Fix `plan_floor`'s top-down hollow cliff ([features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L60-L63)) and skip side holes at `y < w.st_g0` inside `cceval.rs`'s hole loop ([cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L297)) so `V3_KEEPHOLES=1` stops penalizing covering `下穴` while preserving well-hole and burial-depth penalties.
   - Log `start_wf`, `end_wf`, `start_grows`, `end_grows`, `stop_reason` in `RENLOG`.

### Stage 1 — Single-factor screening on `S_dev` (`400` seeds, `210000–210399`, ~4.0 h)
All arms keep `V3_CAND_MIN=0` so opening 4-wide regressions are caught alongside midgame gains.

| Arm | Settings delta from `b6` | Hypothesis tested | Time |
|---|---|---|---|
| **0. `b6-ref`** | Current `b6` unchanged | Paired baseline on fresh seeds | 34 m |
| **1. `pure`** | `V3_PURESTACK=1 V3_STREN=0` | Clean stacker eval + remove root RNG noise | 34 m |
| **2. `cap22`** | `V3_MAXH=22 V3_WELLS=2,3,4` | Reclaim ~2 wasted top rows on full-cap centre wells | 34 m |
| **3. `gate-5`** | `V3_CANDTHR=5 V3_CAND_INC=2 V3_TRIG_GAP=10 V3_CAND_GAP=10 V3_WELLS=2,3,4` | In-distribution `V3_PRED` + moderate low-floor/incoming gate | 34 m |
| **4. `gate-3`** | `V3_CANDTHR=3 V3_CAND_INC=0 V3_TRIG_GAP=10 V3_CAND_GAP=10 V3_WELLS=2,3,4` | Strict low-floor gate (tests whether ≤3 improves 13+ REN or stalls into draws) | 34 m |
| **5. `dig-norm`** | `gate-5` + `<me>` `height=-55;top_half=-170` | Dig down in Normal mode before stacking without stopping attack | 34 m |
| **6. `val-norm`** | `gate-5` + `<me>` `height=-45;top_half=-140;wcol=15;wcolw=4;wcolcap=6` | Low board + 4-wide valley head-start to shorten stacking time | 34 m |

*(Note on `V3_CAND_INC`: if you don't patch the `pending + total_incoming()` double-count first, `V3_CAND_INC=2` allows ≤2 unconfirmed or ≤1 confirmed lines; `0` is exact either way.)*

### Stage 2 — Automated combination on `S_dev` (`400` seeds, ~1.1 h)
Have the runner script inspect Stage 1's paired scores automatically (no manual wake-up needed):
- **7. `combo-1` (~34 m):** Combine all winning orthogonal toggles from Arms 1 (`pure`), 2 (`cap22`), and the better of 3/4 (`gate-*`).
- **8. `combo-2` (~34 m):** `combo-1` + the better of Arms 5/6 (`dig-norm` / `val-norm`), if either beat `gate-5`.

### Stage 3 — Held-out confirmation + generalization (~2.3 h; total ~7.4 h)
Select `best` = highest paired-score arm from Stages 1–2, then run **only `b6-ref` vs `best`**:
- **Held-out primary (`S_test`, `600` seeds `220000–220599`, ~102 m):** `b6-ref` and `best` vs current opponent.
- **Generalization check (`S_gen`, `200` seeds `230000–230199`, ~34 m):**
  - `100` seeds vs **`own30` WITH PC enabled** (drop `;pc=0`—tests if opening 4-wide and low-floor starts survive opponent PCs).
  - `100` seeds vs **Cold Clear `cc30`** ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L32-L38)—breaks the `opp_forecast`-is-a-clone bias).

### Metrics to log per arm
1. **Primary:** Score `(W + 0.5·D)/N`, `W–L–D`, and **Short (<25 s) vs Long (≥25 s)** splits separately.
2. **Failure modes:**
   - **Positive-`sent_diff` loss rate** (currently `20/36` in `b6`—directly tracks suicidal stacking/late firing).
   - **Draw rate** (catches arms that merely dodge stacking into 600 s timeouts).
3. **REN & fuel decomposition (Opening vs Midgame `n > 50` separately):**
   - **Stacks per long game** and **short-stack abort rate (`fuel <= 5`)**.
   - **True `P(maxren >= 13)`** (matches your lethal-REN goal much better than mean REN) and **mean `maxren`**.
   - If patched: **`start_grows`** (pre-stack garbage) vs **`end_grows - start_grows`** (mid-stack garbage), excluding seed rows.
4. **Rule compliance (on full 400-game set, not 40 games):** side-hollow rate above garbage, `下穴`-in-well rate, and `下穴`-buried rate when outside the well (with `N`).

### How to judge significance with paired seeds
For each seed $i \in \{1,\dots,N\}$, score $s_i \in \{+1, 0, -1\}$ (W/D/L) and define the paired difference $d_i = s_i^{(B)} - s_i^{(A)} \in \{-2,-1,0,+1,+2\}$ (so score difference is $\Delta\text{Score} = \bar{d}/2$):
1. **Primary test (captures draws too):** Paired bootstrap 95% CI (10,000 resamples of $\{d_i\}$) + paired $t = \bar{d} / (\text{sd}(d)/\sqrt{N})$. Why better than W/L-only McNemar: gating/digging arms often shift **L → D** or **W → D**, which W/L-only tests miss.
2. **Discordant W/L sanity check (exact two-sided McNemar):** Let $n_{10}$ = seeds $B$ won & $A$ lost, $n_{01}$ = seeds $A$ won & $B$ lost, $D = n_{10} + n_{01}$. Require two-sided exact binomial $p < 0.05$ (roughly $|n_{10} - n_{01}| \ge 1.96\sqrt{D} + 1$).
   - Because discordant rate in `b6` vs `y3` is ~26% of all games (~46% of long games):
     - At **$N = 200$** ($D \approx 50$): need **$\ge +15$ net wins (+7.5%)** → too noisy for tuning.
     - At **$N = 400$** (`S_dev`, $D \approx 100$): need **$\ge +21$ net wins (+5.2%)** → treat `S_dev` as *ranking/screening* (advance anything with $\Delta\text{Score} \ge +2\%$ and better midgame diagnostics, don't claim significance yet).
     - At **$N = 600$** (`S_test`, $D \approx 150$): need **$\ge +25$ net wins (+4.2%)** for $p < 0.05$ on a **single** pre-committed comparison (`best` vs `b6-ref`). Only promote `best` to WASM/production if `S_test` 95% CI excludes 0 **and** `S_gen` shows no regression.

---

## 3. What I Think Is Wrong in the Brief's Reasoning

1. **The "8.9 rows below well floor / 10.0 fuel / 2.4 wasted" sum (`21.3 > 20`) double-counts seed rows and conflates pre-stack garbage with mid-stack garbage.**
   - `well_floor` ([features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L205-L208)) stops at the lowest *empty* well row, so **1–2 seed rows sit below `well_floor`**, while `plan_floor` ([features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L66-L69)) **also** counts those same 1–2 seed rows inside `p.hf`. That double-count is why `8.9 + 10.0 + 2.4 = 21.3` exceeds the cap of 20; actual garbage is ~7.4 rows, not 8.9.
   - More importantly, measuring at **stack end** mixes garbage present at **stack start** with garbage sent **during** the 6–8 s stack. Opening stacks in [stackbench-b6.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/stackbench-b6.log#L1-L120) start at `well_floor = 0` and *still* often end with 6–12 fuel. Lowering the start floor alone cannot recover the ~5–7 rows that rise mid-stack.
2. **Dismissing the 2.4 wasted top rows as "only 2 rows at most" misses REN non-linearity.**
   - At 10.8 REN, +2.2 rows is literally the jump from a survivable 23-line attack to a lethal **13+ REN (32–37 lines)**. And you can reclaim most of those 2.4 rows cheaply via `V3_MAXH=21..22` (instead of stopping when 1 of 6 columns touches 20) + `pick_well` putting `下穴` inside wells `2..4`—without writing complex shape heuristics.
3. **`plan_floor`'s top-down cliff is still corrupting fuel measurements and stacker scoring.**
   - Look at [stackbench-b6.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/stackbench-b6.log#L53) (`fuel 2 maxren 11`), [L62](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/stackbench-b6.log#L62) (`fuel 2 maxren 11`), [L183](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/stackbench-b6.log#L183) (`fuel 1 maxren 11`), [L184](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/stackbench-b6.log#L184) (`fuel 3 maxren 13`), and [stackbench-y3.log](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/stackbench-y3.log#L242) (`n33 fuel 2 maxren 12`—an opening stack!). A single upper side hollow causes `plan_floor` ([features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L60-L63)) to stop early and under-report fuel by 8–10 rows, biasing both the stacker eval and your end-of-stack averages.
4. **Misdiagnosing why `n1`/`y1` collapsed and why `y3` failed to keep rules better.**
   - `n1` (`108–91–1`) and [y1.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/stackbench/y1.csv) (**99–100–1**) did not collapse because of the new hollow term—they collapsed because [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L157-L162) zeroed out `cavity_cells`, `overhang_cells`, and `covered_cells` *globally*, removing all hole/overhang penalties **inside the 4-wide well** (with `V3_SEEDQ=0`!) and all burial-depth penalties on pre-existing holes. That is why `n1` lost 11 *opening* games with zero garbage (`88–0 → 65–11`), and why simply setting `V3_KEEPHOLES=1` in [y2.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/stackbench/y2.csv) jumped **+42 wins** (`99 → 141`).
   - Conversely, turning `V3_KEEPHOLES=1` back on in `y3` **re-enabled Finding 1** (`cavity_cells*5` / `covered_cells*5` scanning down to `y = 0`, charging `-4000..-8000` to cover a side garbage hole), while `y3` *also* turned `V3_HOLECOL=0` off (unlike `b6`), left `V3_STREN=300` and `tslot` on, and made `st_step` include `hc` ([cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L335-L338)) so `st_step` and `st_hcx` directly fight each other. And on the 40-game rule check, `10/20` vs `8/21` is $N=20$ noise ($p \approx 0.54$).
5. **Omitting `n2` (`V3_PURESTACK=1`) and `n3` (`V3_STREN=0`) from the table hid a +15-win signal, and running on 200 reused seeds with `;pc=0` halves statistical power.**
   - `V3_PURESTACK=1` jumped `n1` by +15 wins (`108 → 123`) yet was never tested on `b6`.
   - With ~88–90 games out of 200 being identical <25 s opening-4-wide wins against a `;pc=0` opponent, your 200-game benchmark only has **~112 informative midgame games**—far too small to separate real 3–5% gains from noise, especially on overused seeds `190000–190199`.
