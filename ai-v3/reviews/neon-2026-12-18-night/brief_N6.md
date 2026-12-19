# Job N6: Fix `pool:openren` Under `env.sh`, Add `pool:switch120`, and Add `--opp-weights` + Optional On-Policy DAgger (`--policy-vnet`) to `modefork`

## Goal
Resolve four verified infrastructure gaps exposed in Check 12–14 without changing a single move of the production bot (`V3_VNET` unset, `fixed20`, `swfixed`):
1. **Make `pool:openren` genuinely distinct from `pool:switch` even when `runs/long1/env.sh` (`V3_PLAN=1`, `V3_PRED=...`) is sourced**: currently both bots open REN at decision 0 (`V3_PRED` scores the empty board `+5.07 >= 2`) and `V3_PLAN=1` ignores `Switch::target = 8`, making `pool:openren` 100% bit-identical to `pool:switch`. Fix this cleanly by adding `Switch::enforce_target: bool` (default `false`, set `true` ONLY in `pool::make_openren`) so `pool:openren` fires early at `p.hf >= 8` fuel rows under `V3_PLAN=1`, while production `Switch` stays 100% bit-identical.
2. **Add `pool:switch120`** (120k-node production `Switch` with `chooser = None`) to `bench/src/pool.rs` for equal-budget 120k mirror evaluation, without changing `pool::MEMBERS` or `pool:mix:<seed>`.
3. **Add configurable `--opp-weights <spec>` to `bench/src/bin/modefork.rs`** (e.g., `switch=20,openren=15,prod=35,atk=30`) so multi-opponent collections can achieve balanced 45–55% non-REN position share; explicitly REJECT `pc` / `pool:pc` in `--opp-weights` (fixed rule: opponent never PCs in learning). Add `OPP_TAG_STRONG = 5` to `core/src/azdata.rs` and include it in `nonren` in `train/az_eval.py`.
4. **Add optional on-policy / DAgger support (`--policy-vnet`, `--policy-scope`, `--policy-lambda`, `--policy-eps`, `--policy-max-dloss`, `--policy-game-prob`, `--policy-rollout`) to `bench/src/bin/modefork.rs`** so Phase-2A R2 can collect positions along a trained `VNetChooser`'s trajectory and optionally evaluate closed-loop rollouts under that chooser, while preserving exact production `rule_mode` labeling in `Record.chosen` via `BranchInfo::ov`.

**Hard constraint:** Production behavior MUST stay bit-identical when `V3_VNET` is unset (`core/examples/fixed20.rs` hash `f83d975e9f8678d9`; `swfixed` 20/20 identical with `runs/long1/env.sh` sourced). All new `modefork` flags MUST default to exact legacy behavior when omitted. No hand-written situational rules or per-case hacks.

## Files to Read First
- `bench/src/lib.rs` (lines 200-280: `CandScope`, `ModeChooser`; lines 560-650: `Switch` struct and `Switch::fork`; lines 2110-2175: `stack_step_begin`; lines 2700-2740 and 2845-2870: `choose_with_candidates`; lines 3245-3275: `choose_impl_mode`; lines 3510-3545: `make_switch`)
- `bench/src/pool.rs` (full file, ~257 lines)
- `bench/src/chooser.rs` (lines 1-190: `VNetChooser`)
- `core/src/azdata.rs` (lines 1-95: `OPP_TAG_*` and `opp_tag_from_spec`)
- `bench/src/bin/modefork.rs` (lines 105-415: `Args`, `parse_args`; lines 520-615: `RolloutSwitch`; lines 815-920: `ForceCand`; lines 1065-1195: `rollout_one`; lines 1620-1960: `opp_spec_for`, `run_game`; lines 2350-2650: `run_full`, `OPP_COUNTS` / `OPP_EMP_STATS`)
- `train/az_eval.py` (lines 50-90: `OPP_TAG_*`; search for `OPP_TAG_OPENREN` / `by_opp_group` to find opponent grouping)

## Exact Changes Required

### 1. `bench/src/lib.rs` & `bench/src/pool.rs`: Distinct `pool:openren` under `V3_PLAN=1` and new `pool:switch120`
1. In `bench/src/lib.rs`:
   - Add `pub enforce_target: bool` to `pub struct Switch`.
   - Initialize `enforce_target: false` in `make_switch`, and copy `enforce_target: self.enforce_target` in `Switch::fork`.
   - In `Switch::choose_with_candidates` (around line 2714) AND in `Switch::choose_impl_mode` (around line 3259), update the `plan_on` stop-reason filter from:
     ```rust
     reason = if plan_on { if reason == 3 || reason == 12 { reason } else { 0 } } else { reason };
     ```
     to:
     ```rust
     reason = if plan_on {
         if reason == 3 || reason == 12 || (self.enforce_target && reason == 1) { reason } else { 0 }
     } else {
         reason
     };
     ```
   - In `Switch::stack_step_begin` (around line 2120, right after computing `p = plan_floor(&me.board, 4, Some(well))`), add:
     ```rust
     if self.enforce_target && p.hf >= self.target { return None; }
     ```
   - Because `make_switch` sets `enforce_target: false`, NO existing `Switch` (including production, `swfixed`, `pool:switch`, `abortfork`, `modefork`) changes behavior by even one bit.
2. In `bench/src/pool.rs`:
   - Add `pub fn make_prod_switch_nodes(nodes_k: u32) -> crate::switch::Switch`:
     ```rust
     pub fn make_prod_switch_nodes(nodes_k: u32) -> crate::switch::Switch {
         let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
         let spec = format!("own{}", prod_body(nodes_k));
         let (mut sw, _info) = crate::switch::make_switch(&spec, 600, 99, None, max_h);
         sw.chooser = None;
         sw
     }
     pub fn make_prod_switch() -> crate::switch::Switch { make_prod_switch_nodes(30) }
     ```
   - In `make_openren()`: set `sw.enforce_target = true;` (keep `target = 8`, `at = Some(0)`, `sw.pred_thr = None`, `sw.skip_at.clear()`, `sw.chooser = None`). Update its doc comment to explain that `enforce_target = true` makes it fire early at `target = 8` fuel rows even under `V3_PLAN=1`, distinguishing it from `pool:switch`.
   - In `pool::make(tail: &str)`: add `"switch120" => Box::new(make_prod_switch_nodes(120)),` alongside `"switch"`. Keep `MEMBERS` completely unchanged so `pool:mix:<seed>` stays 100% deterministic and unchanged.

### 2. `core/src/azdata.rs` & `train/az_eval.py`: Add `OPP_TAG_STRONG = 5`
1. In `core/src/azdata.rs`:
   - Add `pub const OPP_TAG_STRONG: u32 = 5;`.
   - In `opp_tag_from_spec`, map `"pool:strong" => OPP_TAG_STRONG`.
2. In `train/az_eval.py`:
   - Add `OPP_TAG_STRONG = 5` alongside `OPP_TAG_SWITCH..OPP_TAG_OPENREN`.
   - Include `OPP_TAG_STRONG` in the `"nonren"` opponent group (`{OPP_TAG_PROD, OPP_TAG_ATK, OPP_TAG_STRONG}`). Keep `"ren"` as `{OPP_TAG_SWITCH, OPP_TAG_OPENREN}`.

### 3. `bench/src/bin/modefork.rs`: Configurable `--opp-weights` (forbidding `pc`) & Optional On-Policy DAgger (`--policy-vnet`)
#### 3a. `--opp-weights <spec>`
- Add `opp_weights: Option<Vec<(String, u32)>>` to `Args` (default `None`).
- Parse `--opp-weights <spec>` as comma-separated `name=weight` entries (whitespace-trimmed):
  - Allowed names (accept with or without `pool:` prefix, normalize to `"pool:<name>"`): `"switch"`, `"openren"`, `"prod"`, `"atk"`, `"strong"`.
  - **Explicitly reject `"pc"` / `"pool:pc"`** with a clear error message stating that PC opponents are forbidden in ai-v3 learning.
  - Reject unknown names, non-integer weights, zero total weight, or duplicate entries.
  - Ignore entries with weight `0` (as long as total weight > 0).
- Update `opp_spec_for(opp: &str, opp_weights: Option<&[(String, u32)]>, seed: u64) -> String`:
  - If `opp_weights` is `Some(ws)`: draw `let mut r = Rng::new(seed ^ 0x4d46_4d49_5800_0001).below(total as u64) as u32;` and pick the corresponding weighted opponent spec. (Ignore `opp` or require `--opp mix` when `--opp-weights` is passed; validate in `parse_args` that if `--opp-weights` is set and `--opp` is explicitly set to something other than `"mix"`, return an error — note default `a.opp` is `"pool:switch"`, so allow `--opp-weights` with default `--opp` OR `--opp mix`, and only reject if both `--opp <non-mix>` and `--opp-weights` were explicitly passed.)
  - If `opp_weights` is `None`: keep the EXACT existing `opp_spec_for` behavior (default `"pool:switch"`, `"mix"` -> 40/20/25/15).
- Update `OPP_COUNTS` / `OPP_EMP_STATS` / `OPP_PAIR_STATS` in `modefork.rs`:
  - Treat `OPP_TAG_STRONG` as part of `nonren` (`OPP_TAG_PROD | OPP_TAG_ATK | OPP_TAG_STRONG`).
  - Include `strong=<n>` in `OPP_COUNTS` when `strong > 0` (or always print `switch=.. prod=.. atk=.. openren=.. strong=.. unknown=..` — wait: keep existing `OPP_COUNTS` keys intact and append `strong=<n>` only if `strong > 0` or include `strong=` cleanly and update any unit test asserting `OPP_COUNTS` format).

#### 3b. Optional On-Policy / DAgger support (`--policy-vnet`)
Add to `Args` (all optional; when `--policy-vnet` is `None`, 100% legacy behavior):
- `--policy-vnet <path>` (`Option<PathBuf>`, default `None`): weights `.az` file for on-policy main games and/or rollouts.
- `--policy-scope <scope>` (`CandScope`, default `CandScope::Mode`): parsed with `CandScope::parse`.
- `--policy-lambda <f32>` (default `10.0`, validate finite).
- `--policy-eps <f32>` (default `0.15`, validate finite).
- `--policy-max-dloss <f32>` (default `0.0`, validate finite).
- `--policy-game-prob <f32>` (default `1.0`, validate finite in `[0.0, 1.0]`): per-game probability that the main game installs the policy `VNetChooser` on `bots[side]` (deterministic from `Rng::new(seed ^ 0xDA66_E200_0000_0001).chance(prob as f64)`).
- `--policy-rollout` (bool flag, default `false`): when set, rollouts ALSO use the policy `VNetChooser` after the forced decision `n > sb.dec` (closed-loop rollout evaluation). Validate in `parse_args`: if `--policy-rollout` is set without `--policy-vnet`, return an error.

Implementation details (keep clean and exact):
1. Helper `make_policy_chooser(net: &VNet, a: &Args) -> bench::chooser::VNetChooser`:
   ```rust
   fn make_policy_chooser(net: &VNet, a: &Args) -> bench::chooser::VNetChooser {
       let mut ch = bench::chooser::VNetChooser::new(net.clone(), a.policy_lambda, a.policy_eps);
       ch.scope = a.policy_scope;
       ch.max_dloss = a.policy_max_dloss;
       ch.pol_w = 0.0;
       ch.allow_pc = false;
       ch
   }
   ```
   Load `policy_net: Option<Arc<VNet>>` once in `run_full` via `VNet::load`, and pass `&policy_net` into `run_game` -> `evaluate_sample` -> `rollout_one`.
2. In `run_game`:
   - Compute `use_policy_main` from `policy_net.is_some()` and `a.policy_game_prob` (with `Rng::new(seed ^ 0xDA66_E200_0000_0001)`).
   - If `use_policy_main`, set `sw.chooser = Some(Box::new(make_policy_chooser(pnet, a)))` on `bots[side]` (otherwise `sw.chooser = None`, exact legacy behavior).
   - **Exact production `rule_mode` and `surv_fire` tracking in `--boundary-sample`**:
     - Right before executing `step_res = match_run(&mut bots, &cfg, &mut st, Some(t_min.saturating_add(1)))`:
       save `let ov_before = sw_of(&mut bots[side]).info.lock().unwrap().ov;`.
     - Right after that step:
       read `(mode_after, stop_reason_after, stack_end_t_after, ov_after)` from `sw_of(&mut bots[side])`.
     - Check whether `ov_after` incremented over `ov_before` at any `(rm, cm)`:
       ```rust
       fn ov_rule_mode(before: &[[u32; 7]; 7], after: &[[u32; 7]; 7]) -> Option<CandMode> {
           for rm in 0..7 {
               for cm in 0..7 {
                   if after[rm][cm] > before[rm][cm] {
                       return match rm {
                           0 => Some(CandMode::Normal),
                           1 => Some(CandMode::StartStack),
                           2 => Some(CandMode::Stack),
                           3 => Some(CandMode::Fire),
                           4 => Some(CandMode::Ren),
                           5 => Some(CandMode::Abort),
                           6 => Some(CandMode::Pc),
                           _ => None,
                       };
                   }
               }
           }
           None
       }
       ```
     - In `--boundary-sample`:
       - For `mode == Mode::Normal`: `rule_mode = ov_rule_mode(&ov_before, &ov_after).unwrap_or(if mode_after == Mode::Stack { CandMode::StartStack } else { CandMode::Normal })`.
       - For `mode == Mode::Stack`: `rule_mode = ov_rule_mode(&ov_before, &ov_after).unwrap_or(match mode_after { Mode::Ren => CandMode::Fire, Mode::Normal | Mode::Done => CandMode::Abort, Mode::Stack => CandMode::Stack })`.
       - For `fire_stop_reason` / `surv_fire`:
         `let fire_stop_reason: u8 = if mode == Mode::Stack && (mode_after == Mode::Ren || rule_mode == CandMode::Fire) && stack_end_t_after == t_dec { stop_reason_after } else if mode == Mode::Stack && mode_after == Mode::Ren { stop_reason_after } else { 0 };`
         `let surv_fire = fire_stop_reason == 12;`
       - Notice: when `use_policy_main == false`, `ov` is always all-zero (`ov_rule_mode` returns `None`) and this reduces to the exact existing logic! When `use_policy_main == true`, even if `VNetChooser` overrides `Fire -> Stack` or `StartStack -> Normal`, `modefork` STILL detects the exact production rule boundary (`rule_mode == Fire` / `StartStack`) with ZERO extra searches and writes the true production rule index into `Record.chosen`!
   - Also print policy stats in the summary line when `policy_net.is_some()` (e.g., `policy_games=<n> policy_rollout=<0|1>`).
3. In `ForceCand` and `rollout_one`:
   - Add two fields to `ForceCand`:
     - `after_dec: Option<bench::chooser::VNetChooser>` (`None` unless `a.policy_rollout` and `policy_net.is_some()`)
     - `no_new_start: bool` (copied from `a.rollout_no_new_start`)
   - Implement `candidate_scope(&self) -> bench::switch::CandScope`:
     `self.after_dec.as_ref().map_or(bench::switch::CandScope::All, |c| c.candidate_scope())`
   - Implement `wants_candidates_in(&self, mode: Mode, n: u32) -> bool`:
     - If `n == self.dec`: `true`
     - Else if `n > self.dec && n <= self.dec.saturating_add(8) && self.pc_follow_left.load(Ordering::Relaxed) > 0`: `true`
     - Else if `n > self.dec`:
       match `&self.after_dec`:
       - `Some(ch)` => if `self.no_new_start && mode == Mode::Normal` { `false` } else { `ch.wants_candidates_in(mode, n)` }
       - `None` => `false`
     - Else: `false`
   - In `ForceCand::choose_candidate(v, tools, n, cands, rule)`:
     - Keep `n == self.dec` and `pc_follow_left > 0` logic unchanged.
     - For `n > self.dec` when `pc_follow_left == 0`: if `let Some(ch) = self.after_dec.as_mut()` { return `ch.choose_candidate(v, tools, n, cands, rule)`; } else `None`.
   - Clone `after_dec` and `no_new_start` in `ForceCand::box_clone`.
   - In `rollout_one`, construct `after_dec = if a.policy_rollout { policy_net.as_ref().map(|pn| make_policy_chooser(pn, a)) } else { None };` and pass it to `ForceCand`. Note: `bots[1 - sb.side]` (the opponent) NEVER gets a VNet chooser.

## Tests That Must Pass
1. **Production invariance (MANDATORY)**:
   - `cargo test --workspace --no-default-features` — ALL existing and new Rust tests pass.
   - `cargo run --release -p v3core --example fixed20` -> hash MUST equal `f83d975e9f8678d9`.
   - With `runs/long1/env.sh` sourced: `cargo run --release -p bench --bin swfixed --no-default-features` -> MUST match the existing production reference 20/20 (verify before and after your changes, or against git HEAD).
   - `cargo run --release -p bench --bin poolcheck --no-default-features` (both with and without `runs/long1/env.sh`) -> MUST pass (`openren first REN <= 15s`, easy PC ok).
2. **New Rust unit tests**:
   - In `bench/src/pool.rs`:
     - `openren_differs_from_switch_under_v3_plan`: with `V3_PLAN=1` (and zero/inline theta under `cfg_lock()`), verify on a `Mode::Stack` board that has `hf >= 8` fuel rows (e.g., 8 rows filled on sides `0..3` and `7..10`, empty 4-wide well `3..7`) that `pool:openren` (`enforce_target == true`, `target == 8`) immediately transitions to `Mode::Ren`, whereas `pool:switch` (`enforce_target == false`, `target == 99`) stays in `Mode::Stack` (or does NOT stop with `stop_reason == 1`)!
     - `pool_switch120_config_and_ignores_vnet`: verify `pool:switch120` is a `Switch` whose `normal` / `stack` / `renner` have `nodes == 120_000`, `enforce_target == false`, and `chooser.is_none()` even when `V3_VNET` is set.
   - In `core/src/azdata.rs`:
     - Verify `opp_tag_from_spec("pool:strong") == OPP_TAG_STRONG` round-trips cleanly through `encode_file` / `decode_file`.
   - In `bench/src/bin/modefork.rs`:
     - Unit test for `--opp-weights`: parses `"switch=20,openren=15,prod=35,atk=30"` and `"strong=50,switch=50"` cleanly, distributes across seeds matching weights, AND **rejects `"pc=10,switch=90"` and `"pool:pc=10"` with `Err`**.
     - Integration test for `--policy-vnet` + `--policy-rollout` using a temp random-weights `.az` file (`bench::chooser::random_weights_bytes(19)`) on 4 short games (`--boundary-sample --rollout-nodes 1000 --horizon-ms 8000 --k 1 --allow-bare-env --policy-eps -1000 --policy-game-prob 1.0 --policy-rollout`): verify `forced_fallback == 0`, `forced_miss == 0`, valid `.azd` records emitted, and `ov_rule_mode` preserves exact production rule mode when `VNetChooser` overrides.
3. **Python tests**:
   - All existing `train/test_*.py` tests pass (`py -3.11 -m unittest discover -s train -p "test_*.py"` or pytest).
   - Add test verifying `OPP_TAG_STRONG = 5` is grouped into `by_opp_group["nonren"]` in `train/az_eval.py`.

## Measurement & What to Write in `results.md`
Write `results.md` containing:
1. Exact list of modified files and summary of each change.
2. Exact command and output of:
   - `cargo test --workspace --no-default-features`
   - `cargo run --release -p v3core --example fixed20` (confirming hash `f83d975e9f8678d9`)
   - `swfixed` before/after comparison with `runs/long1/env.sh` sourced (confirming 20/20 bit-identical)
   - `poolcheck` output with `runs/long1/env.sh` sourced
   - Python test suite
3. A 4-game verification with `runs/long1/env.sh` sourced comparing `abortfork` against `pool:switch` vs `pool:openren` (same seeds) confirming their `games.csv` rows now genuinely differ (no longer identical md5!).
4. A small `modefork` smoke run (e.g. 8 games, `--opp-weights "switch=20,openren=15,prod=35,atk=30" --boundary-sample --rollout-nodes 1000 --horizon-ms 10000 --k 1 --allow-bare-env`, and a 4-game smoke with `--policy-vnet <rand.az> --policy-rollout`) showing `OPP_COUNTS`, `forced_fallback=0`, `forced_miss=0`.
