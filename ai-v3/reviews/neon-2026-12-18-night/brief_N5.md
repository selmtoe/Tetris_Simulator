# Job N5: Phase-2A R2 Stratified Multi-Opponent Sampling, Mode Sub-Scopes, Override Telemetry & Stratified Offline Eval

## Goal
Prepare the ai-v3 AlphaZero Phase-2A pipeline for Round 2 multi-opponent, full-game training and diagnostics without changing a single move of the production bot (`V3_VNET` unset). Specifically:
1. Fix `modefork --boundary-sample` so it no longer saturates ~84% of samples in `0-30 s` / Stack #1; tag every `.azd` record with its opponent type in unused `Record.flags` bits (`12..14`), and print clock-stratified and opponent-group-stratified empirical/pair stats.
2. Add two clean diagnostic scopes `V3_VNET_SCOPE=mode_start` and `V3_VNET_SCOPE=mode_stack` alongside existing `all|mode|normal`.
3. Add per-transition override counters (`BranchInfo::ov`) in `Switch::choose_with_candidates` and print a single stderr summary line in `abortfork` ONLY when overrides occurred (`total > 0`).
4. Extend `train/az_eval.py` section 7 (`fork_lift` / `rule_override`) to report per-transition override counts and stratified breakdowns by opponent group (`ren` vs `nonren`) and match clock (`0-30s` vs `30s+`).

**Hard constraint:** Production behavior MUST stay bit-identical when `V3_VNET` is unset (`core/examples/fixed20.rs` hash `f83d975e9f8678d9`; `swfixed` 20/20 identical; `abortfork` `games.csv` format unchanged and stderr unchanged when `V3_VNET` is unset). No hand-written situational rules or per-case hacks.

## Files to Read First
- `core/src/azdata.rs` (lines 1-90: flag constants and v2 record format)
- `bench/src/bin/modefork.rs` (lines 110-410: `Args`, `parse_args`, `GameSamplePlan`; lines 1130-1410: `PosStat`, `evaluate_sample`; lines 1560-1860: `opp_spec_for`, `run_game`; lines 2240-2600: `run_full`, `emp_stats_lines`, `pair_stats_lines`)
- `bench/src/lib.rs` (lines 200-270: `CandScope`, `ModeChooser`; lines 340-370: `BranchInfo`; lines 1270-1330: `Switch::candidates`; lines 2425-2890: `Switch::choose_with_candidates`)
- `bench/src/chooser.rs` (lines 1-190: `VNetChooser`, `ModeChooser` impl; lines 400-750: `CandScope` tests)
- `bench/src/bin/abortfork.rs` (full file, ~228 lines)
- `train/az_eval.py` (lines 50-80: flag constants; lines 990-1560: `_simulate_rule_override`, `build_fork_lift`, `run_evaluation`; lines 2000-2260: `render_report` section 7)

## Exact Changes Required

### 1. `core/src/azdata.rs`: Backwards-compatible opponent tag bits in `Record.flags`
Add constants using unused bits `12..14` of `Record.flags` (keeping `FORMAT_VERSION = 2` unchanged so all existing `.azd` files and `az_data.py`/`az_train.py` stay 100% compatible):
```rust
/// Opponent identity tag stored in Record.flags bits 12..14 (0 = unknown/legacy).
pub const FLAG_OPP_SHIFT: u32 = 12;
pub const FLAG_OPP_MASK: u32 = 0b111 << FLAG_OPP_SHIFT;
pub const OPP_TAG_UNKNOWN: u32 = 0;
pub const OPP_TAG_SWITCH: u32 = 1;
pub const OPP_TAG_PROD: u32 = 2;
pub const OPP_TAG_ATK: u32 = 3;
pub const OPP_TAG_OPENREN: u32 = 4;

pub fn opp_tag_from_spec(spec: &str) -> u32 {
    match spec.trim() {
        "pool:switch" => OPP_TAG_SWITCH,
        "pool:prod" => OPP_TAG_PROD,
        "pool:atk" => OPP_TAG_ATK,
        "pool:openren" => OPP_TAG_OPENREN,
        _ => OPP_TAG_UNKNOWN,
    }
}

pub fn opp_tag_flag(tag: u32) -> u32 {
    (tag & 0b111) << FLAG_OPP_SHIFT
}
```
Do not modify `encode_file`, `FORMAT_VERSION`, or any existing flag bit `0..8`.

### 2. `bench/src/bin/modefork.rs`: Full-game stratified `--boundary-sample`, opponent tagging & stratified stats
#### 2a. New CLI options (all with legacy defaults so all existing callers and tests stay unchanged)
Add to `Args` and `parse_args`:
- `--max-per-stack <usize>` (default `0` = legacy unlimited per stack cycle): in `--boundary-sample`, allow at most `max_per_stack` `regular_stack` (`rule=Stack`) samples AND at most `max_per_stack` `fire_rule` (`rule=Fire|Abort`) samples per stack cycle.
- `--early-start-prob <f32>` (default `1.0` = legacy always; validate finite and in `[0.0, 1.0]`): in `--boundary-sample`, for `rule_mode == CandMode::StartStack` when `t_dec < a.normal_t_min`, only accept the sample if a deterministic per-game draw `allow_early_start` is true (`let allow_early_start = a.early_start_prob >= 1.0 || (a.early_start_prob > 0.0 && Rng::new(seed ^ 0xEA51_57A7_0000_0001).chance(a.early_start_prob as f64));`). When skipped, do NOT increment `start_rule_count` (preserving the quota for mid/late `t_dec >= normal_t_min` re-starts).
- `--late-normal-min-t <u32>` (default `0` = legacy behavior): pass to `GameSamplePlan::new(seed, normal_limit, t_min, t_max, late_normal_min_t)`. When `late_normal_min_t > t_min` and `normal_limit >= 2`:
  - `early_n = normal_limit / 2` (so for `normal_limit = 3`, `early_n = 1`, `late_n = 2`; for `normal_limit = 2`, `early_n = 1`, `late_n = 1`).
  - Draw `early_n` stratified targets across `[t_min, late_normal_min_t.min(t_max)]` and `late_n` stratified targets across `[late_normal_min_t.min(t_max), t_max]`. Sort ascending.
  - When `late_normal_min_t <= t_min` (including default `0`), preserve the EXACT existing `GameSamplePlan::new` behavior.
- `--rand-stack-sp` (bool flag, default `false` = legacy): in `--boundary-sample`, maintain a per-game `Rng::new(seed ^ 0x57AC_5900_0000_0001)` and draw a per-stack `cur_sp_target = a.stack_min_sp + stack_sp_rng.below(5)` whenever entering a new stack cycle (`cur_starts` changes). When `rand_stack_sp` is true, trigger `regular_stack` on `sp >= cur_sp_target || me_h >= 14 || me_inc >= 4` (instead of `sp >= a.stack_min_sp || hf >= 5 || me_h >= 12 || me_inc >= 4`).

#### 2b. Per-stack cycle tracking in `--boundary-sample`
In `run_game` (`--boundary-sample` branch):
- Read `cur_starts: u32 = sw_of(&mut bots[side]).info.lock().unwrap().starts;` before the step.
- Track `(reg_stack_seq, reg_stack_in_seq)` and `(fire_stack_seq, fire_stack_in_seq)`: whenever `cur_starts != reg_stack_seq`, reset `reg_stack_seq = cur_starts; reg_stack_in_seq = 0;` (same for fire). Also reset `cur_sp_target` when `cur_starts` changes.
- Let `reg_stack_ok = regular_stack_count < stack_limit && (a.max_per_stack == 0 || reg_stack_in_seq < a.max_per_stack);`
- Let `fire_rule_ok = fire_rule_count < fire_rule_cap && (a.max_per_stack == 0 || fire_stack_in_seq < a.max_per_stack);`
- Use `reg_stack_ok || fire_rule_ok` inside `stack_snap` AND gate `take` on `fire_rule_ok` (for `Fire|Abort`, incrementing `fire_stack_in_seq += 1` when taken) and `reg_stack_ok` (for `Stack`, incrementing `reg_stack_in_seq += 1` when taken).
- Also in `normal_snap`, do not prematurely disable `start_rule` snap when `allow_early_start` is false and `t_dec < a.normal_t_min` only if `t_dec < a.normal_t_min`: you may skip `start_rule` snap when `!allow_early_start && t_dec < a.normal_t_min` to avoid unneeded clones!

#### 2c. Opponent tagging and stratified stats
- In `run_game`, compute `let opp_tag = azdata::opp_tag_from_spec(&opp_spec);` and pass `opp_tag` into `evaluate_sample` (or set on `ev.stat.opp_tag` and OR `azdata::opp_tag_flag(opp_tag)` into every `rec.flags` emitted by `run_game`).
- Add `opp_tag: u32` to `PosStat`.
- In `run_full`, right after `print_pair_stats(&log)`, print:
  1. `CLOCK_STATS` lines summarizing counts and percentages of `t < 30_000` vs `t >= 30_000` for `all`, `normal_start`, `stack_step`, plus `StartStack` `<5s` vs `>=5s`:
     - `CLOCK_STATS kind=all total=<N> lt30=<n1> ge30=<n2> ge30_pct=<p:.1>`
     - `CLOCK_STATS kind=normal_start total=<N> lt30=<n1> ge30=<n2> ge30_pct=<p:.1> start_rule_lt5=<a1> start_rule_ge5=<a2>`
     - `CLOCK_STATS kind=stack_step total=<N> lt30=<n1> ge30=<n2> ge30_pct=<p:.1>`
  2. Opponent-group stats (`opp_group=ren` for `OPP_TAG_SWITCH | OPP_TAG_OPENREN`, `opp_group=nonren` for `OPP_TAG_PROD | OPP_TAG_ATK`): for each non-empty group, print `OPP_EMP_STATS opp_group=<ren|nonren> ...` and `OPP_PAIR_STATS opp_group=<ren|nonren> ...` reusing the exact helper logic of `emp_stats_lines` / `pair_stats_lines` on the filtered slice, plus a summary line `OPP_COUNTS switch=<n> prod=<n> atk=<n> openren=<n> unknown=<n> ren_pct=<p:.1> nonren_pct=<p:.1>`.

### 3. `bench/src/lib.rs`, `bench/src/chooser.rs`, `bench/src/bin/abortfork.rs`: Mode sub-scopes & override counters
#### 3a. `CandScope::ModeStart` and `CandScope::ModeStack`
- In `bench/src/lib.rs`:
  - Extend `pub enum CandScope { All, Mode, ModeStart, ModeStack, Normal }`.
  - Extend `CandScope::parse`: accept `"mode_start"` -> `CandScope::ModeStart`, `"mode_stack"` -> `CandScope::ModeStack` (case-insensitive, trimmed). Update error message to `"V3_VNET_SCOPE: expected all|mode|mode_start|mode_stack|normal, got ..."`.
  - Add `pub fn is_mode_like(self) -> bool { matches!(self, CandScope::Mode | CandScope::ModeStart | CandScope::ModeStack) }`.
  - In `Switch::candidates` and `Switch::choose_with_candidates`, replace every `scope == CandScope::Mode` check with `scope.is_mode_like()` so `ModeStart` and `ModeStack` construct the exact same minimal mode candidate lists as `Mode`.
- In `bench/src/chooser.rs`:
  - Update `VNetChooser::wants_candidates_in(&self, mode: Mode, _n: u32) -> bool`:
    - `CandScope::All => true`
    - `CandScope::Mode => matches!(mode, Mode::Normal | Mode::Stack)`
    - `CandScope::ModeStart => mode == Mode::Normal`
    - `CandScope::ModeStack => mode == Mode::Stack`
    - `CandScope::Normal => matches!(mode, Mode::Normal | Mode::Done)`
  - Update `Spy::wants_candidates_in` in `chooser.rs` tests to match.

#### 3b. Override telemetry (`BranchInfo::ov` + `abortfork.rs` stderr summary)
- In `bench/src/lib.rs`:
  - Add `pub ov: [[u32; 7]; 7]` to `BranchInfo` (derived `Default` initializes to all zeros).
  - In `Switch::choose_with_candidates`, right after `idx` is chosen (before `apply_candidate`), when `forced.is_none() && idx != rule && rule < out.len() && idx < out.len()`:
    ```rust
    let rm = out[rule].1.mode as usize;
    let cm = chosen_mode as usize;
    if rm < 7 && cm < 7 {
        self.info.lock().unwrap().ov[rm][cm] += 1;
    }
    ```
  - Note: when `V3_VNET` is unset (`sw.chooser.is_none()`), `choose_with_candidates` is NEVER called, so `ov` remains all zero with zero runtime overhead.
- In `bench/src/bin/abortfork.rs`:
  - Add `let ov_tot = Arc::new(Mutex::new([[0u64; 7]; 7]));` and accumulate `info.ov[r][c] as u64` after each game finishes.
  - After all worker threads join, compute `total: u64 = sum of ov_tot`. ONLY if `total > 0`, print one line to stderr:
    ```rust
    eprintln!(
        "OVERRIDES total={total} N->SS={} SS->N={} St->Fi={} Fi->St={} St->Ab={} Fi->Ab={} Ab->St={} Ab->Fi={} other={}",
        ov[0][1], ov[1][0], ov[2][3], ov[3][2], ov[2][5], ov[3][5], ov[5][2], ov[5][3], other
    );
    ```
    where `other = total - (sum of the 8 named transitions)` (mode indices: `0=Normal, 1=StartStack, 2=Stack, 3=Fire, 4=Ren, 5=Abort, 6=Pc`).
  - Do NOT change `games.csv`, `rows.csv`, or stderr when `total == 0` (production baseline runs remain byte-identical).

### 4. `train/az_eval.py`: Stratified `fork_lift` / `rule_override` diagnostics
- Add constants matching `core/src/azdata.rs`:
  ```python
  FLAG_OPP_SHIFT = 12
  FLAG_OPP_MASK = 0b111 << FLAG_OPP_SHIFT
  OPP_TAG_SWITCH, OPP_TAG_PROD, OPP_TAG_ATK, OPP_TAG_OPENREN = 1, 2, 3, 4
  ```
- In `_simulate_rule_override(q, cw, dies, rule_idx, lam, max_dloss, eps_grid, opt_names=None)`:
  - Keep existing signature backwards-compatible (`opt_names=None` default; when `opt_names` is given, e.g. `("N", "SS")` for `normal_start` and `("St", "Fi", "Ab")` for `stack_step`, compute a dict `transitions` mapping `f"{opt_names[r]}->{opt_names[b]}"` to count for all `(r != b)` taken overrides at each `eps`).
  - Include `transitions` in each sweep row dict, and append a compact transition string (e.g., `N->SS=12 SS->N=4` or `St->Fi=5 Fi->St=20 Fi->Ab=1`) to each sweep line in `_render_rule_override_lines`.
- In `run_evaluation`:
  - Also collect parallel metadata arrays inside `fl_acc` for every appended `normal_start` and `stack_step` fork position: `normal_opp` (`(flags[i] >> 12) & 7`), `normal_t_ms` (`t_ms_all[idx[i]]`), `stack_opp`, `stack_t_ms`. (Pass `t_ms_all = _meta(ds, "t_ms")` inside `run_evaluation`.)
- In `build_fork_lift`:
  - Keep ALL existing JSON keys and values unchanged.
  - Inside both `out["normal_start"]` and `out["stack_step"]`, add:
    1. `"by_clock"`: dict with keys `"0-30s"` (`t_ms < 30000`) and `"30s+"` (`t_ms >= 30000`), each containing `n`, `per_action`, and `rule_override` (if `n > 0`).
    2. `"by_opp_group"` (only populated when at least one position has `opp_tag != 0`): dict with keys `"ren"` (`opp_tag in {1, 4}`) and `"nonren"` (`opp_tag in {2, 3}`), each containing `n`, `per_action`, and `rule_override` (if `n > 0`).
- In `render_report` (section 7):
  - Render compact stratified tables for `by_clock` and (when present) `by_opp_group` under `normal_start` and `stack_step`, showing `n`, `per_action`, and `rule_override` at the standard `RULE_OVERRIDE_EPS_GRID` (with transition counts).

## Tests That Must Pass
1. **Production invariance (MANDATORY)**:
   - `cargo test --workspace --no-default-features` — ALL existing and new Rust tests pass.
   - `cargo run --release -p v3core --example fixed20` -> hash MUST equal `f83d975e9f8678d9`.
   - `cargo run --release -p bench --bin swfixed --no-default-features` -> MUST pass / match baseline 20/20.
2. **New Rust unit tests**:
   - In `core/src/azdata.rs`: round-trip test verifying `opp_tag_from_spec` / `opp_tag_flag` preserve all existing flags `0..8` and decode cleanly after `encode_file`.
   - In `bench/src/bin/modefork.rs`:
     - Unit test for `GameSamplePlan::new` with `late_normal_min_t > t_min` (`normal_limit = 3` yields 1 target in `[t_min, late_normal_min_t]` and 2 targets in `[late_normal_min_t, t_max]`; `late_normal_min_t = 0` matches legacy).
     - Integration test of `--boundary-sample --opp mix --max-per-stack 1 --early-start-prob 0.5 --late-normal-min-t 30000 --rand-stack-sp` on a small number of games (e.g., 4-6 games with `--allow-bare-env` or minimal env) verifying: `forced_fallback == 0`, `forced_miss == 0`, records carry non-zero `FLAG_OPP_MASK` tags matching `opp_spec`, at most 1 regular stack sample per stack cycle, and `CLOCK_STATS` / `OPP_COUNTS` / `OPP_EMP_STATS` format cleanly.
     - Existing `modefork` tests MUST continue to pass with default arguments.
   - In `bench/src/chooser.rs`:
     - Unit test for `CandScope::parse("mode_start")` and `CandScope::parse("mode_stack")`, verifying `ModeStart` only calls `choose_candidate` in `Mode::Normal` (skips `Mode::Stack`, `Mode::Ren`, `Mode::Done`) and `ModeStack` only calls `choose_candidate` in `Mode::Stack` (skips `Mode::Normal`, `Mode::Ren`, `Mode::Done`), and both match production bit-for-bit at `V3_VNET_EPS=1000000`.
     - Unit test verifying `BranchInfo::ov` stays all-zero at `EPS=1e6` (no overrides) and increments the exact `[rule_mode][chosen_mode]` slot when `EPS=-1e6` forces an override.
3. **Python tests**:
   - Run all existing tests under `train/` (e.g., `py -3.11 -m pytest` or `py -3.11 -m unittest` on `train/test_*.py`).
   - Add unit tests for `az_eval.py`:
     - Synthetic `.azd` v2 records with mixed `opp_tag` (`switch=1`, `prod=2`, `atk=3`, `openren=4`) and mixed `t_ms` (`10000`, `50000`) verifying `fork_lift["normal_start"]["by_opp_group"]["ren"/"nonren"]`, `by_clock["0-30s"/"30s+"]`, and `rule_override["override_sweep"][*]["transitions"]` counts match hand-computed expectations, AND legacy records with `opp_tag == 0` still work without error.

## Measurement & What to Write in `results.md`
Write `results.md` containing:
1. Exact list of modified files and summary of each change.
2. Exact command and output of:
   - `cargo test --workspace --no-default-features`
   - `cargo run --release -p v3core --example fixed20` (confirming hash `f83d975e9f8678d9`)
   - `swfixed` production check
   - Python test suite (`train/test_*.py`)
3. A small smoke run output of `modefork` (e.g., 8 games, `--opp mix --boundary-sample --max-per-stack 1 --early-start-prob 0.25 --late-normal-min-t 30000 --rand-stack-sp --rollout-nodes 1000 --horizon-ms 10000 --allow-bare-env`) showing `CLOCK_STATS`, `OPP_COUNTS`, `OPP_EMP_STATS`, and `az_eval.py` section 7 output on those shards demonstrating the new `by_opp_group`, `by_clock`, and `transitions` tables.
4. Any edge cases or caveats observed.
