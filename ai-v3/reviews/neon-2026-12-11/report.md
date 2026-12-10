# Adversarial Review: ai-v3 REN Stacking AI

Every finding below is ranked by expected damage to **win rate** or **validity of experimental conclusions** (highest first). Each finding is marked **[Verified in code]** (or **[Verified in code + logs]**) vs **[Suspicion]**.

---

## Ranked Findings

### 1. The "no hollows above garbage" code actually counts **garbage holes themselves** (and well cells) as hollows — breaking both `V3_STRICT` and `V3_SHOLLOW`
- **Status:** **[Verified in code]**
- **Locations:** [features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L230-L242), [features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L277-L285), [cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L290-L312), [cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L331), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L144), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L529-L532)
- **What is wrong:**
  - `hollow_mask` scans **all 10 columns from `y = 39` down to `y = 0`**, ignoring both `gmask` (risen garbage rows) and the 4-wide well.
  - Worse, base `cceval.rs` (`cavity_cells * 5 = -970`, `covered_cells * 5 = -60`) **also** scans `0..hmax` without checking `w.st_holefloor`. The only place `w.st_holefloor` is ever read in `cceval.rs` is inside `if w.st_holecol != 0` ([cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L362-L371)), which is **turned off** (`V3_HOLECOL=0`) in `s1` and `spsa1`.
- **Concrete failure scenario:**
  1. 4 rows of garbage sit at `y = 0..3` with hole at `x = 1` (a side column; well = `3..6`). Nothing is above `x = 1` yet, so `height[1] = 0`.
  2. At the root, `hollow_mask` never sets `seen = true` in column 1, so `st_h0 = 0`.
  3. To build **even one fuel row** at `y = 4`, the stacker must fill all 6 side columns including `(1, 4)`. The instant any cell is placed in column 1 at `y >= 4`, `seen` turns `true` and all 4 garbage-hole cells `(1, 0..3)` light up as new hollows.
  4. Under `V3_STRICT=1`: `strict_bad` flags `m1[0..3] & !m0[0..3] != 0` and rejects **every** move that builds over `x = 1` — forcing the bot to either leave `x = 1` empty forever (zero fuel) or immediately hit `strict_fail` and abort. This directly drives the collapse from 159–35 to 122–72 / 140–56.
  5. Under `V3_SHOLLOW=2000` (`s1`, `spsa1`): covering a 4-line garbage hole incurs **`-2000 * 4 = -8000`** from `st_hollow` plus **`~-4000`** from `cavity_cells * 5` (`-12,000` total vs `+600` for one fuel row). The stacker refuses to cover the garbage hole, building a lopsided tower on the other columns until forced — then once forced over it, `st_h0` jumps to `4` on the next move and the barrier vanishes.
  6. Same bug when placing a 3-cell seed inside the 4-wide well over a garbage hole located inside the well: `hollows` jumps by `+g` even though Rule 2 explicitly exempts holes inside the well.

---

### 2. The simulator violates the stated PPT2 garbage rule (`HOLE_CHANGE = 0.3`), invalidating every experiment and SPSA run on the 下穴 rule
- **Status:** **[Verified in code]**
- **Locations:** [rules.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L7), [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L90-L101), [board.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/board.rs#L155-L168)
- **What is wrong:**
  - The brief states: *"Garbage that rises together shares one hole column (PPT2 rule)."*
  - The simulator actually sets `pub const HOLE_CHANGE: f64 = 0.3` and re-rolls the hole column with probability 30% on **each row** of a single `rise()` call (`for k in 0..n { if k > 0 && rng.chance(rules::HOLE_CHANGE) ... }`).
- **Concrete failure scenario:**
  - A 4-line rise has a `1 - 0.7^3 = 65.7%` chance of changing hole columns mid-packet (83.2% for 6 lines).
  - Keeping the topmost garbage hole column lowest (`st_hcx` / strict hole-col) sacrifices stacking speed, flatness, and fuel height during stacking in exchange for digging cleanly through the garbage during the REN. Under 30%-cheese garbage, the topmost hole is usually only 1–2 rows deep before shifting to a random column, so every experiment in the table and the entire SPSA run **systematically under-rewards Rule 2** relative to real PPT2.

---

### 3. The SPSA "77.5% → 83% win rate gain" is a peeking illusion that already collapsed, and the SPSA setup is fundamentally broken
- **Status:** **[Verified in code + logs]**
- **Locations:** [spsa.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/spsa1/spsa.py#L14-L85), [log.jsonl](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/spsa1/log.jsonl#L1-L50), [tmp-p.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/spsa1/tmp-p.csv#L1-L14), [oracle.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/oracle.rs#L107-L108)
- **What is wrong (six compounded defects):**
  1. **The win-rate rise never happened — it was cherry-picking a 5-iteration noise spike (`k = 38..42`):**
     Computing exact totals (`wp + wm` over 96 games/iter) across all 50 logged iterations in `runs/spsa1/log.jsonl`:
     - `k = 0..9`: **726 / 960 = 75.6%**, mean fitness `1.088`
     - `k = 10..19`: **762 / 960 = 79.4%**, mean fitness `1.124`
     - `k = 20..29`: **759 / 960 = 79.1%**, mean fitness `1.099`
     - `k = 30..39`: **773 / 960 = 80.5%**, mean fitness `1.126`
     - `k = 38..42` (the exact peak where the brief stopped reading at 43 iters): **400 / 480 = 83.3%**
     - `k = 43..49` (immediately after!): **510 / 672 = 75.9%** (`k = 49` is **66 / 96 = 68.8%**), mean fitness **`1.014`** (worse than `k = 0..9`).
  2. **SPSA is cheating by avoiding stacking (`V3_PRED_THR`: `2.00 → 3.04`, peak `3.09`):**
     `V3_PRED_THR` is tuned alongside the stacker weights while `V3_SHOLLOW=2000` is fixed. Because `V3_SHOLLOW=2000` hurts the stacker (Finding 1), raising `V3_PRED_THR` reduces how often the bot enters Stack mode against a handicapped opponent (`SPEC + ";pc=0"` — opponent PC disabled while our Normal mode has `pc = 999`!).
  3. **Most SPSA games are opening 4-wides with zero garbage (`gmask == 0`), giving zero gradient for `V3_SHCX`:**
     `BASE_ENV` sets `V3_CAND_MIN="0"`, `V3_CANDTHR="99"`, `V3_CAND_INC="999"`, `V3_CAND_GAP="0"`. In `tmp-p.csv`, **10 of 14 games end in 17.1–22.8 seconds** via an immediate opening 4-wide REN on an empty board. Whenever no garbage has risen, `hole_col_excess == 0` identically, so `V3_SHCX`'s trajectory (`800 → 527 → 1222`) is driven mostly by random-walk noise.
  4. **Fitness `result + 0.02 * sent_diff` is dominated by overkill margin, not wins:**
     In `tmp-p.csv`, winning `sent_diff` is `+23` to `+51`, so `0.02 * sent_diff` contributes `+0.5` to `+1.02` — larger than the win/loss signal itself. `log.jsonl` contains repeated sign inversions where SPSA steps **toward the lower-win-rate arm**, e.g. `k = 2` (`wp = 34 < wm = 35`, yet `fp = 1.225 > fm = 0.944`), `k = 22` (`wp = 40 > wm = 38`, yet `fp = 1.176 < fm = 1.298`).
  5. **Broken SPSA math (non-decaying `C = 1.0`, huge `a_k`, asymmetric boundary clipping, no validation):**
     - `C = 1.0` never decays ([spsa.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/spsa1/spsa.py#L18)), so even at `k = 49` every evaluation is perturbed by a full scale unit (`V3_MAXH ± 1`, `V3_PRED_THR ± 0.75`, `V3_TOPDIV ± 4`).
     - `values(u)` clips to `[lo, hi]` ([spsa.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/spsa1/spsa.py#L42)) while line 78 always divides by `2 * C`. For `V3_BALANCE` (starts at `lo = 0`) and `V3_DEFICIT` (once `< 75`), the `-` arm clips at `0` while the `+` arm moves `+75`, biasing the gradient estimate.
     - `a = A0 / (k + 21)^0.602 * 21^0.602` ([spsa.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/spsa1/spsa.py#L77)) decays only from `2.0` to `0.97` over 50 iterations; combined with `|fp - fm| ≈ 0.3–0.58` from 48-game noise, `u` jumps by `±0.25–0.45` scale units per step and never converges.
     - Neither `pp.returncode` nor `pm.returncode` is checked ([spsa.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/spsa1/spsa.py#L75)).
     - **[Suspicion]:** `EXE` points to a frozen binary `run/oracle-4bf840d4e1f2.exe` ([spsa.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/spsa1/spsa.py#L14)); without running/inspecting the binary, it is unverified whether it even matches the current source tree.
  6. **10k vs 30k node mismatch:**
     At 10k nodes (`own10`), the opponent defends far worse (dying to shallow 18s opening RENs instead of the 10-minute stalemates seen at 30k in [never.csv](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/data/predbench/never.csv#L1-L100)), shallow search resolves fewer multi-ply overhangs, and `oracle_pred_r1.txt` (trained on 30k games) is miscalibrated. That pushes 10k SPSA to crank up noisy root reranking (`V3_STREN: 300 → 474–521`) and raise `V3_PRED_THR` in ways that do not transfer to 30k.

---

### 4. Root `st_ren` reranking injects ±700–1200 points of pure Monte Carlo noise into the top 6 moves **and silently bypasses `V3_STRICT`**
- **Status:** **[Verified in code]**
- **Locations:** [ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L731-L749), [ren.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ren.rs#L352-L395)
- **What is wrong:**
  1. `V3_STREN` is **on by default (`300`)** in `stacker()` ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L148)) and tuned up to `474–521` in SPSA.
  2. Line 742 calls `start_best(..., 6, 0x5eed ^ i as u64)` — giving each of the top 6 candidates a **different random seed** (`0x5eed ^ i`) with only **6 rollout samples** (and inside `start_best`, `rng` is not even reset per child!).
  3. On 6 samples, expected REN length has a standard error of ~1.5–2.5 clears. Multiplied by `300` (or `474`), that adds **±500 to ±1200 points of pure RNG noise** on top of the 30k-node search score — overriding `st_step` (`-300`), `st_hcx` (`-800`), and entire fuel rows (`+600`)!
  4. Even without noise, `start_best` rewards *"REN length if fired right now"*, not *"how clean the board is for 10 more pieces of stacking"*.
  5. **Hard `V3_STRICT` bypass ([ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L731-L735)):** Line 731 sorts by `(sbad(c), fills(&c.4), bad(&c.4))`, line 732 sets `strict_fail = sbad(cands[0])`, and then line 735 takes `take_while(|c| !bad(&c.4))` — **forgetting `!sbad(c)`**!
- **Concrete failure scenario:**
  - `V3_STRICT=1`. Only `cands[0]` satisfies `sbad == false`. `cands[1]` violates Rule 2 (`hole_col_excess` increased) or creates a ply-2 hollow, so `sbad(cands[1]) == true`, **but** `bad(&cands[1].4) == false` (since `bad` only checks 1-ply `holes` and `intrude`).
  - `strict_fail` is set to `false` (because `cands[0]` passed).
  - `st_ren` includes `cands[1]` in `0..k`, rolls a lucky 6-sample seed on `cands[1]`, swaps `cands[1]` to index 0, and **plays a `V3_STRICT`-violating move with `strict_fail == false`**.
  - Similarly, lines 755–764 (incoming safety filter) can skip past `cands[0]` to a later `sbad == true` candidate while `strict_fail` stays `false`, AND line 761 only checks columns `3..=5` (forgetting column `6` of the I-piece spawn area checked at [ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L262)), AND on edge wells (`0, 1, 5, 6`) any `incoming >= 4` fails `incoming + h[3..=5] <= 20` for every clean stacking move and falls back to `backup` (max spike, blowing up the stack).

---

### 5. The 1-ply `bad(&c.4)` root filter unconditionally bans temporary overhangs in **every** arm — directly contradicting the spec
- **Status:** **[Verified in code]**
- **Locations:** [ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L711-L731), [features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L212-L223)
- **What is wrong:**
  - The user's rule says: *"Temporary overhangs (e.g. S/Z stood up) are OK if the search finds the board gets clean before the attack arrives."*
  - Yet line 731 sorts all root moves by `(sbad(c), fills(&c.4), bad(&c.4))`, where `bad(&c.4)` checks `side_holes_above_floor(&c.4, wl) > h0` on the **immediate 1-ply board `c.4`** — NOT on `pv_board`!
  - Even inside `CcSearch`, `st_hollow = -2000` + `overhang_cells * 5 = -200` drops an immediate overhang to the bottom of `install()`'s rank order, and best-first selection `((d)^2 / (rank^2 + 1))` ([ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L474)) starves it of expansions so the search rarely discovers ply-2 cleanup.
- **Concrete failure scenario:**
  - Left side is `[8, 8, 7]` and current/next are `S, J`. Standing `S` up on cols `1–2` creates 1 temporary overhang that `J` cleanly tucks/fills on the next move (leaving `[10, 10, 10]`, `sbad == false`, top search score).
  - Because `side_holes_above_floor(&c.4, wl)` is `h0 + 1`, `bad(&c.4)` is `true`. Line 731 demotes the clean `S` move behind **every** 1-ply non-overhang move — including moves that build a 4-row vertical cliff, spike `hc`, or burn a line clear.

---

### 6. `V3_FIRE` has six stacked bugs: it ignores `下穴` whenever `V3_STRICT=0`, breaks flatness with `bumpiness_sq * 4`, fires on 11-row pits, and refuses to fire into lethal attacks
- **Status:** **[Verified in code]**
- **Locations:** [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L482-L506), [features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L266-L272), [cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L261-L288)
- **What is wrong:**
  1. **`hc` is hardcoded to `None` when `V3_STRICT != 1` ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L494)):**
     In `forecast flatten-then-fire` and `s1 + fire`, `V3_STRICT` is off, so `sides_flat_rule_kept(&me.board, wl, None)` is called. In `s1 + fire`, `st_hcx = -800` intentionally keeps `hc` lower than its neighbours, which causes `sides_flat_rule_kept(..., None)` to return **`false`** — **blocking `V3_FIRE` from firing whenever `hc` is lower!** This explains why `s1 + fire` dropped from 154–43 (`s1`) to 150–47.
  2. **The flatten phase actively *destroys* flatness via base `bumpiness_sq`:**
     Base `cceval.rs` ([cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L261-L288)) excludes only **one** column (`well`), not the 4-wide well. So the two walls of the 4-wide well pay `bumpiness_sq * (H_left^2 + H_right^2)`. When `V3_FIRE` multiplies `bumpiness` and `bumpiness_sq` by `V3_FLATW = 4` ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L500)), stepping down toward the well (`[14, 12, 10, 0]` instead of `[12, 12, 12, 0]`) drops `bs` from `144` to `108` (`+144` reward vs `-40` from `bb` = **`+104` net reward for a staircase instead of a flat top**).
  3. **Flatten mode never unlatches:** Once `flatten` triggers on a single noisy 2-sample `opp_forecast` spike (`V3_FIREGAP = 3`, `samples = 2`, `2k` nodes), `flat_save` stays `Some(...)` until the stack ends, even if `proj` drops back down.
  4. **`sides_flat_rule_kept` considers massive pits and 10-row side imbalances "flat" ([features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L266-L272)):**
     Because it filters out `hc` completely and checks `0..well` and `well+4..10` separately, `[16, 4, 16 | well | 16, 16, 16]` (a 12-row trench at `hc`) and `[18, 18, 18 | well | 8, 8, 8]` (10-row left/right imbalance) both return `true`.
  5. **Lethal-attack deadlock ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L504)):** `fire = p.hf >= 1 && flat && proj >= max_h`. If an attack makes `proj = 26` while `flat == false`, it **refuses to fire**, waiting until `h >= max_h` (after the attack lands and kills us). Conversely, if `proj >= max_h` when `p.hf == 1` and flat, it fires a useless 1-fuel REN instead of aborting to Normal.
  6. **3-piece forecast horizon is too short:** `V3_FIREGAP = 3.0` cannot see a 4–6 piece T-spin/Tetris setup coming in time to enter the 3-row flatten margin before the attack spikes `proj` past `max_h`.

---

### 7. `stacker()` leaves Cold Clear's T-slot simulator, `wasted_t`, `mini` clears, and `perfect_clear` active — rewarding overhangs and line clears during stacking
- **Status:** **[Verified in code]**
- **Locations:** [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L134-L160), [cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L103-L123), [cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L248-L257)
- **What is wrong:**
  1. **`w.tslot = [8, 119, 166, 291]` is still on:** In `static_value_top`, `find_slot` simulates up to 3 phantom T-spins and **replaces `b = c` (clearing 2–3 lines!) before computing `hmax`, `bumpiness`, `cavity_cells`, `overhang_cells`, and `covered_cells`** ([cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L248-L257)). Building a T-slot overhang on the side earns `+166` to `+291` **and erases its own overhang/cavity/height penalties from the base evaluator**.
  2. **`w.wasted_t = -163` is still on:** Every non-T-spin T placement pays `-163` ([cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L118)), causing the stacker to hoard T-pieces in Hold instead of using T to fix parity and flatten 3-wide sides.
  3. **`w.mini = [0, -158, -93]` was omitted from the `-3 * k` clear penalty:** Line 138–139 penalizes `clear[1..5]` and `tspin[1..4]` by `-1800`, but forgets `mini`. A T-spin Mini Single costs only `-158` (`-321` with `wasted_t`) vs `-1943` for a normal single — a 1600-point loophole for sneaking clears during stacking.
  4. **`w.perfect_clear = 999` is still on:** Line 107 skips `w.clear` on a PC, giving `+999` for clearing the board early in a stack.
  5. **`w.kill = -9` from `theta_snap_0850.json` ([theta_snap_0850.json](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/tune5/theta_snap_0850.json#L1)) is negative** (penalizing attack when the opponent is in danger in Normal/Ren modes too), and `w.st_hf = -2, w.st_seed3 = 12` in Normal mode runs `plan(b0, 4)` on every search node for near-zero weight.

---

### 8. `self.max_h` is permanently mutated down to `18` whenever an edge well is chosen — breaking `V3_RETRIG`, `reset()`, and SPSA's `V3_MAXH` tuning
- **Status:** **[Verified in code]**
- **Locations:** [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L274), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L420-L423)
- **What is wrong:**
  - When `st_well` is an edge well (`0, 1, 5, 6`), line 422 executes `self.max_h = self.max_h.min(edge_cap);` (default `18`).
  - `self.max_h` is **never saved or restored** — not on the next `Mode::Normal → Mode::Stack` cycle (`V3_RETRIG=1`) and not even in `Switch::reset()`.
- **Concrete failure scenario:**
  - With `V3_WELLS="0,1,2,3,4,5,6"`, `V3_RETRIG="1"`, `V3_MAXH="20"` (or `21` in SPSA): Stack #1 picks well `0` → `self.max_h` becomes `18`. Stack #2 picks centre well `3` → still capped at `18` instead of `20`/`21`, cutting 2–3 fuel rows off every subsequent REN in the game (and erasing the difference between `V3_MAXH = 19, 20, 21, 22` during SPSA).

---

### 9. `strict_bad` + `pv_board` has three additional bugs: broken line-clear detection, search-depth bias, and objective mismatch
- **Status:** **[Verified in code]**
- **Locations:** [features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L277-L285), [ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L597-L613)
- **What is wrong:**
  1. **Modulo-4 line-clear bug ([features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L280)):** `(cells(b) - cells(b0)) % 4 == 0 && cells(b) >= cells(b0)` assumes any line clear breaks divisibility by 4. **Clearing 2 lines (`-20` cells) or 4 lines (`-40` cells) is divisible by 4!** If a 6-piece PV clears 2 lines (`+24 - 20 = +4`), `strict_bad` compares `m1[y] & !m0[y]` by row index even though every pre-existing hollow shifted down by 2 rows → false positive `new_hollow = true`. Conversely, clearing 1 line (`-10 ≡ 2 mod 4`) falls into `hollows(b) > hollows(b0)`, which misses a brand-new hollow whenever the clear eliminated 1 old hollow.
  2. **Unequal-depth bias in `pv_board` ([ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L597-L613)):** Best-first search expands the top 1–3 root moves 5–6 plies deep while leaving rank 15–40 root moves at depth 1 (`kids == NONE`). If a good move's 6-ply PV happens to end with a temporary overhang at ply 6 (where `Kids::Spec` stops `pv_board`), `strict_bad` rejects it, while an unexpanded bad move at rank 30 only checks ply 1 and passes.
  3. **Objective mismatch:** `pv_board` follows `max edge_val`, not "exists a clean continuation". Without a matching inside-search constraint, a root move that *has* a clean line gets condemned whenever a slightly higher-scoring PV leaf raises `hc` by 1 or leaves an overhang at the horizon.

---

### 10. `plan_floor` collapses fuel count catastrophically above a single hollow, and `st_deficit` / `st_step` / `st_hcx` fight each other
- **Status:** **[Verified in code]**
- **Locations:** [features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L52-L82), [cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L334-L361)
- **What is wrong:**
  1. **Top-down cliff in `plan_floor` ([features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L60-L63)):** `plan_floor` scans down from `top - 1`, skips incomplete rows, counts full-outside rows, and **stops at the first non-full row**.
     - **Concrete failure scenario:** You have 10 clean fuel rows (`y = 0..9`) and one hollow at `(0, 10)`. While row 11 is incomplete, `plan_floor` skips `y = 11, 10` and reports `hf = 10` (`+6000`). The moment you complete row 11, loop 1 stops at `y = 11`, loop 2 counts only `y = 11` and stops at `y = 10` → **`hf` collapses from `10` to `1` (`-5400` penalty!)**. The stacker is actively incentivized to leave row 11 incomplete forever (building towers) to avoid completing a row above a hollow.
  2. **`st_hcx` creates a 1-wide canyon at `hc` every row:**
     - If `hc = 1` (middle of left side `0, 1, 2`) and all 6 side columns are flat at `h = 8`, placing **any** horizontal piece touching column 1 raises `h[1]` to `9` while the right side is still at `8`, paying `st_hcx = -800` (or `-1200` in SPSA). To avoid `st_hcx`, the bot must build the entire right side to `10` and columns `0, 2` to `10` first — creating a 2-deep 1-wide pit `[10, 8, 10]` that almost no piece except vertical `I` can fill without an overhang.
  3. **`st_step` skips `hc`, leaving trenches unpenalized, while `st_deficit` does *not* skip `hc`, fighting `st_hcx`:**
     - `st_step` filters `x != hc` ([cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L336)): `[12, 0, 12]` pays `0` step penalty! Meanwhile `st_deficit` ([cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L350-L361)) includes `hc`, penalizing keeping `hc` 1–2 rows lower than its side neighbours (`-150`/row). That is why SPSA immediately drove `V3_DEFICIT` from `150` down to `0–37`.
     - Neither `st_step` nor `st_deficit` penalizes left-vs-right side imbalance, and `st_balance` is `0` in `base`, `s1`, `s2` (and ignored on wells `0` and `6` at [cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L342)).

---

### 11. `ds-v3wasm` `gmask` path is dead weight (actually *hurts* WASM), and WASM has four state-sync bugs
- **Status:** **[Verified in code]** (plus one **[Suspicion]** noted explicitly)
- **Locations:** [ds-v3wasm/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/lib.rs#L49-L71), [ds-v3wasm/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/lib.rs#L326-L335), [ds-v3wasm/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/lib.rs#L518-L559), [v3-wasm.js](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/v3-wasm.js#L60), [fixtures.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/fixtures.rs#L51), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L529-L532)
- **What is wrong:**
  1. **Zero active consumers in WASM + needless tree wipes:** `SETTINGS` ([ds-v3wasm/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/lib.rs#L49-L71)) enables **none** of `V3_SHOLLOW`, `V3_SSTEP`, `V3_SHCX`, `V3_STRICT`, or `V3_FIRE`. So `gmask` never affects a single eval weight in the browser — yet [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L529-L532) unconditionally clears `self.stack.keep = None` whenever `h0` or `hc` changes, throwing away reused search trees for nothing (this also hits the native `base` arm whenever `h0` changes without garbage rising).
  2. **Zero test coverage for `gmask != 0` and fragile `'G'` check:** Every fixture in `fixtures.rs` hardcodes `gmask: 0`, and `SNAP_VERSION` remained `1`. **[Suspicion]:** `v3-wasm.js:60` detects garbage solely by `row.indexOf('G') >= 0`; if the host simulator ever encodes garbage cells as anything other than uppercase `'G'` (e.g. `'garbage'`, `'X'`, `8`), `gmask` silently becomes `0` with no error.
  3. **Opponent 7-bag is corrupted on every turn ([ds-v3wasm/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/lib.rs#L520-L524)):** `opp` does not track `seen`; it calls `initial_seen(o)` every move (`len = 6` or `1` if `opp.queue` is empty like in `fixtures.rs:85`), so `root_from_view(&ov).bag` thinks the visible window is always the first 6 pieces of a fresh 7-bag, corrupting `opp_forecast` inside `V3_PRED` and `V3_FIRE`.
  4. **Unconfirmed incoming treated as confirmed `pending` ([ds-v3wasm/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/lib.rs#L548-L549)):** Setting `ps.pending = p.incoming` makes `h = height_max + pending` ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L435)) fire earlier in WASM than in native matches, and doubles `me.pending + me.total_incoming()` (see Finding 13).
  5. **Fake hold piece when `can_hold == false` ([ds-v3wasm/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/lib.rs#L545)):** Setting `ps.hold = Some(ps.current)` disables hold at ply 1 but tells `CcSearch` and `RenSearch` that the held piece for plies 2–6 is `ps.current` instead of the real `p.hold`.
  6. **Out-of-distribution `V3_PRED` calls + stale comments:** `SETTINGS` runs `oracle_pred_r1.txt` on every piece from `n = 0` with `V3_CAND_INC = 999, V3_CANDTHR = 99` (see Finding 12). Also `v3_commit` ([ds-v3wasm/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/src/lib.rs#L734)) and [v3-worker.js](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/ds-v3wasm/v3-worker.js#L6) falsely claim no tree is retained, while `SETTINGS` enables `V3_REUSE=1`.

---

### 12. Experimental validity failures across the 200-game table and `V3_PRED`
- **Status:** **[Verified in code + logs]**
- **Locations:** [predbench.sh](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/runs/mid3/predbench.sh#L3-L9), [oracle.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/oracle.rs#L129-L165), [oracle_pred.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/oracle_pred.py#L31-L50), [oracle_pred_r1.txt](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/oracle_pred_r1.txt#L1-L8), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L181), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L223-L260)
- **What is wrong:**
  1. **200-game noise + repeated reuse of seeds `190000–190199`:** At 80% win rate, 1 SE on 200 games is `2.83%` (±5.7 wins). `forecast flatten-then-fire` (161–37–2, score `81.0%`) is literally **tied** in score with `base` (159–35–6, score `81.0%`) with 2 *more* losses, and `s2` (157–37–6, `80.0%`) is indistinguishable from `base`. All 11+ arms plus the earlier `predbench.sh` selection were run on the same 200 seeds with no held-out set and no paired significance test.
  2. **Single handicapped opponent that is a clone of `opp_forecast`:** The opponent (`own30#theta=...;ren=20;pc=0`) has Perfect Clear disabled (artificial handicap vs our `pc = 999`) and uses the **exact same `theta_snap_0850.json` weights** as `opp_forecast` ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L181)). Nothing has been tested against Cold Clear (`ccbridge`), a PC-enabled attack bot, or a REN mirror.
  3. **Brief mischaracterizes `V3_PRED` + `V3_PRED` is missing the counterfactual & run out-of-distribution:**
     - `models/oracle_pred_r1.txt` is **not** a ridge model predicting REN-length gain — it is a 3-layer ReLU MLP (`53 → 64 → 64 → 3`) predicting `12 * (p_win - p_loss)` over 30s futures ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L246-L259), [oracle_pred.py](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/train/oracle_pred.py#L43-L49)).
     - `oracle.rs` only rolls out the *"start stacking"* branch, never the *"keep playing normal"* counterfactual ([oracle.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/bin/oracle.rs#L129-L165)), so `V3_PRED` triggers stacking even when normal play is already winning immediately.
     - Its normalization stats ([oracle_pred_r1.txt](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/models/oracle_pred_r1.txt#L3-L4)) show it was trained on midgame candidates (`mean t = 158.7s`, `mean n = 368.7`, `mean incoming = 0.50`, `mean well_floor = 6.58`), matching `predbench.sh`'s `V3_CAND_MIN=20, V3_CAND_INC=4, V3_CANDTHR=10, V3_CAND_GAP=30`. Running it at `n = 0..19` and `incoming = 999` with `gap = 0` feeds out-of-distribution inputs and causes multiple-testing false triggers on every piece.

---

### 13. Double-counting `me.pending`, ignoring unconfirmed `incoming` at stop time, and `pick_well` ignoring `gmask`
- **Status:** **[Verified in code]**
- **Locations:** [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L77), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L291-L304), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L359), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L380), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L435), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L456), [bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L508-L509)
- **What is wrong:**
  1. `total_incoming()` already returns `self.pending + sum(self.incoming)`. Yet `Switch::choose_inner` writes `me.pending + me.total_incoming()` at lines 359, 380, 456, 477, 508, and 509 — **counting confirmed pending garbage twice** in `V3_TMODEL`, `V3_CAND_INC`, `V3_SABORT`, `V3_STOP_INC`, and `V3_FLOORMAX`.
  2. Conversely, the main height stop `h = me.board.height_max() + me.pending` ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L435)) ignores unconfirmed `me.incoming` completely (which confirms in ≤1s = ~3–4 pieces). With 8 unconfirmed lines in flight at height 15, the bot keeps stacking into a top-out.
  3. **`pick_well` ignores `me.gmask` ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L291-L304)):** If a garbage hole sits at `x = 2` or `x = 7` on a flat board, `pick_well` breaks ties toward `w = 3`, placing the garbage hole **outside** the well (triggering Rule 2 and blocking fuel), instead of choosing `w = 2` or `w = 4` (still a centre well with full `max_h = 20`) where the hole is **inside** the well with zero constraint and free REN extension.
  4. **Minor `gmask` / search-state gaps:**
     - `SB` / `S` in [ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L16) do not track `gmask` or `st_h0`/`st_hc` inside the tree: if a search line clears the topmost garbage row or clears an old hollow, `st_hc` points to a dead hole and `st_h0` grants a free budget to create a new hollow.
     - `garbage_hole` ([features.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/features.rs#L246-L254)) inspects only the single topmost garbage row (`63 - leading_zeros()`). If 1 topmost garbage row has its hole inside the well while 6 rows directly underneath have a hole in a side column, `garbage_hole` returns `None` and ignores the 6-row hole.
     - `reroot` ([ccsearch.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/ccsearch.rs#L575)) updates `self.w = w` without rescoring kept nodes (stale `opp_danger` in normal mode), and `static_value_top` recomputes column heights up to 5 times and heap-allocates up to 4 `Vec<i32>`s per node ([cceval.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/cceval.rs#L332-L360)).
     - When `strict_fail` aborts stacking ([bench/src/lib.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/bench/src/lib.rs#L526-L556)), `stack_pieces`/`sp` was already incremented, `flat_save` is not restored on transition to `Mode::Ren`, and `me.clone()` + `apply_move` runs unconditionally even with `V3_DUMP` off.

---

## Why the Stacker Eval Cannot Produce What You Want (and Why Fewer Hollows Didn't Increase REN Length)

1. **You patched a Cold Clear attack evaluator instead of writing a 4-wide stacker evaluator.**
   Base `cceval.rs` still simulates T-spin slots (rewarding overhangs and hiding their holes), penalizes placing T pieces (`wasted_t = -163`), penalizes the 4-wide well walls via single-column `bumpiness_sq`, leaves `mini` clears unpenalized, and penalizes garbage holes from `y = 0` via `cavity_cells * 5`. Adding `st_hollow`, `st_step`, and `st_hcx` on top creates a tug-of-war of contradictory gradients.
2. **Why `30/70 → 10/58` hollows gave *less* fuel (`8.7 → 8.6`), *shorter* REN (`10.8 → 10.4`), and *fewer* wins (`159 → 154`):**
   - Every stack in `base` ended at the fixed height cap `max_h = 20`. Fuel height is `max_h - well_floor - (max_side_height - ftop)`.
   - A hollow **above `ftop`** does not hurt REN length (the REN clears bottom-up from `well_floor`), whereas **left-right height imbalance**, **leaving `hc` uncovered** (due to Finding 1's `-12,000` barrier), **banning temporary overhangs** (Finding 5), and **noise from `st_ren`** (Finding 4) all push the tall side to `max_h = 20` sooner with *less* completed fuel `ftop` and *slower* stacking speed (giving the attack opponent more time to kill us: losses rose `35 → 43`).
   - Meanwhile, the simulator's `HOLE_CHANGE = 0.3` (Finding 2) destroys the actual payoff of protecting `下穴`.

---

## What Is Missing & What to Do Instead (Concretely)

### 1. Fix the simulator and evaluation harness first (before tuning a single weight)
- **Fix PPT2 garbage rule:** Set `HOLE_CHANGE = 0.0` within a single rise packet (new random hole only between distinct attack packets, matching PPT2) in [rules.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/rules.rs#L7) / [game.rs](file:///C:/Users/hirom/Documents/tetris%20ai/ai-v3/core/src/game.rs#L90-L101).
- **Stop evaluating on 200 reused seeds against one handicapped clone:**
  - Remove the `;pc=0` handicap from the opponent.
  - Evaluate on a **held-out** suite of ≥500 seeds (paired both sides = 1000 games) against a **diverse opponent pool**: `own30` (with PC), `cc` (Cold Clear via `ccbridge`), and a REN mirror. Report paired win/loss deltas (McNemar / bootstrap CI), average fuel, hollow-above-garbage rate, `下穴`-buried rate, and death-while-stacking rate.
- **Fix SPSA (or replace it):**
  - Tune at **30k nodes** (or validate every N iters at 30k on held-out seeds).
  - Do **not** co-tune `V3_PRED_THR` with stacker weights; freeze the trigger when tuning the stacker, or tune on forced midgame-with-garbage start positions so `下穴` actually occurs.
  - Drop `ATT = 0.02 * sent_diff` (or cap `sent_diff` / set `ATT <= 0.002` so overkill never outweighs winning).
  - Use decaying `c_k = c0 / (k+1)^0.101`, smaller `a_k`, symmetric clamping (project `u` or divide by actual `u_plus - u_minus`), and assert child process exit codes.

### 2. Replace the patched `stacker()` eval with a dedicated 4-wide stacking evaluator
When `w.st_floor` is true, **bypass** Cold Clear's normal static terms (`tslot`, `wasted_t`, `perfect_clear`, single-column `well_depth`, single-column `bumpiness`/`bumpiness_sq`, `cavity_cells` below garbage) and compute only stacking-specific terms in one stack-allocated pass (no heap `Vec`s):
- **Define "above garbage" cleanly:** Let `g_top = if gmask != 0 { 64 - gmask.leading_zeros() as i32 } else { 0 }`. Track `gmask` inside `S` (`CcSearch` state, updated on line clears via `compact_mask`, 8 bytes per `S`).
  - **Rule 1 (hollows above garbage):** Count covered empty cells **strictly in side columns** (`x < wl || x >= wl + 4`) at **`y >= g_top`** (never counting garbage holes at `y < g_top` and never counting well cells!).
  - **Rule 2 (`下穴` height):** Let `hc` be the hole column of the topmost garbage row (or, if its hole is inside the well, scan down to the highest garbage row whose hole is outside the well if within ~2 rows of `g_top`). Define `h_above_g[x] = (h[x] - g_top).max(0)` (so uncovered `hc` has height `0`, and placing 1 row at `y = g_top` gives `1`). Measure `excess = (h_above_g[hc] - min_{other side cols} h_above_g[x]).max(0)`.
- **Smooth fuel & shape terms (no cliffs, no conflicts):**
  - Count **clean side cells below `max_side_h`** plus full fuel rows **bottom-up from `g_top`** (so a single high hollow never erases 10 clean fuel rows underneath!).
  - Penalize `max(side_heights) - min(side_heights)` (directly enforces **both** left-right balance and flat sides, and keeps `hc` from turning into a deep trench!).
  - Penalize steps `((h[x] - h[x+1]).abs() - 1).max(0)` on **all** side-column pairs (including `hc`'s neighbours, allowing `hc` to sit 0–1 rows below them without creating a 1-wide canyon).
  - Penalize **all** clears equally (`clear`, `tspin`, `mini`, and `pc`).
  - Keep a modest 3-cell seed bonus inside the well, **and** prefer `pick_well` positions that put `hc` inside the 4-wide well (`w` containing `hc`, especially `w ∈ {2, 3, 4}`).
- **Delete the 1-ply `bad(&c.4)` ban and fix/remove noisy `st_ren`:**
  - Remove `bad(&c.4)`'s 1-ply overhang demotion so temporary overhangs (stood-up S/Z) can actually be searched to ply 2–6. Enforce Rule 1 inside the search on **leaves** (depth ≥ 2 or `pv_board` at equal depth) — not at ply 1.
  - Either disable `V3_STREN` during stacking (only seed/REN-readiness matters near fire time, not on piece #3 of a 15-piece stack) or use **common random numbers** (identical seed across candidates with ≥32 samples).

### 3. Build a real forecast-and-fire state machine (Rules 3 & 4)
- Fix `self.max_h` to be computed per-stack (never mutate `Switch::max_h`), fix all `me.pending + me.total_incoming()` double-counts, and include **both** `pending` and `incoming` in danger checks.
- **Opponent forecast (Rule 3):** Simulate opponent forward over a realistic horizon (`8–12` pieces, ≥6–8 samples, tracking opponent `seen` properly in WASM) to produce a **time-indexed attack curve** (or worst-case / 75th-percentile incoming lines over the next 2–4 seconds), not a 2-sample 3-piece coin flip.
- **Three-stage Stack lifecycle (Rule 4):**
  1. **Build phase** (margin > 4 rows): stack fuel cleanly, allow temporary overhangs that clear within the known preview, keep `hc` ≤ other side cols (ties preferred; allow temporary `+1` inside search if resolved by PV end so `hc` doesn't become a 1-wide pit).
  2. **Flatten + Seed-prep phase** (margin ≤ 4 rows, reversible if threat drops): strongly increase cross-side flatness (`max_side - min_side`), enforce `excess == 0` strictly (with `hc` properly passed regardless of `V3_STRICT`!), and allow preparing a clean 3-cell seed in the well.
  3. **Fire / Emergency-fire phase:** Fire immediately when **either** (a) margin ≤ 1–2 rows and sides are flat (including `hc` within 0–1 of `min_other` and `left_top ≈ right_top`) with `fuel >= min_fuel`, **or** (b) projected incoming + stack height will top us out regardless of flatness (emergency fire if `ren_exec_best >= 4`, else abort to Normal to downstack/cancel).
- **WASM parity:** Wire the validated stacker settings into `ds-v3wasm/src/lib.rs::SETTINGS`, fix `opp` `seen` tracking, stop faking `hold = Some(current)` when `can_hold == false` (pass `can_hold` explicitly into root movegen), distinguish confirmed vs unconfirmed incoming if the simulator exposes it, add `gmask != 0` fixtures/tests, and bump `SNAP_VERSION` if wire semantics change.
