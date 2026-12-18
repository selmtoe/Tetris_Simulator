# BRIEF W4: Fix Sampling Bias, PC Rollout Continuation, Normal Skip-Window, and Atomic Shards in `bench/src/bin/modefork.rs`

## Goal
Fix four critical data-quality and reliability defects in `bench/src/bin/modefork.rs` before Gate G6 (`modefork --agree`) and Phase-2 fork collection:
1. **Severe early-game sampling bias**: currently `modefork.rs` grabs the first 2 Normal turns (`t >= 5000`, gap 12 -> always `t ≈ 5s, 8s`) and first 2 Stack turns (`sp = 2, 5`) of every game, then stops sampling — yielding 0 midgame/lategame `NormalStart` samples and 0 tall/dangerous `StackStep` (`sp >= 6`) samples.
2. **PC scarcity & broken multi-piece PC rollouts**: PC candidates appear in <0.5% of turns, and when forked, `ForceCand` only forces piece 1 (`pl.first`), so 6k-node `CcSearch` immediately abandons the 2-4 piece PC on piece 2.
3. **`NormalStart` 1-move skip contamination**: `sw.skip_at.push(sb.dec)` only skips stack-start for 1 decision; on trigger turns `V3_PRED` immediately starts stacking on `sb.dec + 1`, collapsing the signal difference between `Normal` and `StartStack`.
4. **Defensive wait removal + atomic shard writes + shard resume**: strip any leaked wait candidates in `build_sample`, write shards via `.tmp` + rename, and skip existing complete shards unless `--overwrite`.

Do NOT modify `core/`, `bench/src/lib.rs`, or any production code. Only edit `bench/src/bin/modefork.rs`.

## Files to Read (relative to `ai-v3/`)
- `bench/src/bin/modefork.rs`
- `bench/src/pc.rs` (read-only reference for `crate::pc::plan_now`)
- `bench/src/lib.rs` (read-only reference for `Switch::candidates`, `ModeChooser`, `skip_at`)
- `core/src/azdata.rs` (read-only reference)

## Exact Changes in `bench/src/bin/modefork.rs`

### 1. New CLI Options (backwards-compatible defaults)
Add to `Args` and `parse_args()`:
- `--normal-skip-n <u32>` (default `6`): on the `Normal` branch of `Kind::NormalStart`, push `sb.dec .. sb.dec.saturating_add(a.normal_skip_n)` into `sw.skip_at` (when `0`, pushes nothing; when `1`, old behavior).
- `--max-pc-per-game <usize>` (default `1`): opportunistic bonus `NormalStart` samples whenever `mode == Mode::Normal && bench::pc::plan_now(&st.ps[side], t_dec).is_some()` (min spacing 6 decisions from prior PC sample), without consuming `normal_limit`. (Set to `0` if `a.kinds == Kinds::Stack` or `a.max_per_game == 0`.)
- `--normal-t-min <u32>` (default `5_000`) and `--normal-t-max <u32>` (default `150_000`): time range for stratified `NormalStart` target times (validate `t_max >= t_min`).
- `--overwrite` (bool flag, default `false`): rewrite existing shards instead of skipping them.

### 2. Whole-Game Stratified Sampling Plan (Deterministic per Game)
Add a small deterministic helper `struct GameSamplePlan` initialized from `Rng::new(seed ^ 0x5A39_0001_5A39_0001)`:
1. **`NormalStart` target times (`normal_targets: Vec<u32>`)**:
   - Generate `normal_limit` sorted target times:
     - Slot 0: uniform in `[t_min, t_min.saturating_add(30_000).min(t_max)]` (ensures even short 20-35 s games produce a `NormalStart` sample!).
     - Remaining `m = normal_limit - 1` slots (if any): split `[t_min.saturating_add(30_000).min(t_max), t_max]` into `m` equal strata and pick one uniform time per stratum.
   - At runtime, a `Mode::Normal` turn is sampled for regular `NormalStart` when `normal_count < normal_limit && t_dec >= plan.normal_targets[normal_count] && last_normal.map_or(true, |d| n_dec >= d + 12)`.
   - Keep `build_sample` check safe: if a game is shorter than later targets, that's fine (already-sampled slots still produce records).
2. **`StackStep` varied-height & high-danger sampling**:
   - Track `prev_sp: u32`, `next_sp_target: u32`, and `stack_rng: Rng`.
   - Whenever entering a fresh stack (`sp <= 1 || sp < prev_sp`), draw `next_sp_target = 2 + stack_rng.below(5)` (`2..=6`).
   - At a `Mode::Stack` decision with `stack_count < stack_limit && sp >= 2`:
     - Sample if:
       - regular target hit: `sp >= next_sp_target && last_stack_sp.map_or(true, |s| sp >= s + 3)` (on hit, advance `next_sp_target = sp + 3 + stack_rng.below(3)`), OR
       - high-danger priority hit: `sp >= 4 && (st.ps[side].board.height_max() >= 12 || st.ps[side].pending + st.ps[side].total_incoming() >= 4) && last_stack_sp.map_or(true, |s| sp >= s + 2)`.
3. **Opportunistic `Pc` sampling**:
   - Whenever `a.kinds != Kinds::Stack && pc_count < max_pc_limit && mode == Mode::Normal && last_pc_dec.map_or(true, |d| n_dec >= d + 6)`:
     - Check `bench::pc::plan_now(&st.ps[side], t_dec).is_some()` (O(1) fast rejection when `height_max > 4`).
     - If `Some`: sample this turn as `Kind::NormalStart` (guaranteed `has_pc == true`!), increment `pc_count`, update `last_pc_dec = Some(n_dec)` (and `last_normal = Some(n_dec)` so it doesn't double-sample the exact same turn!).
4. **Loop termination**:
   - Only jump straight to `match_run(..., None)` when `normal_count >= normal_limit && stack_count >= stack_limit && pc_count >= max_pc_limit` (not when `total >= a.max_per_game` if PC bonus slots remain, or cap total at `a.max_per_game + max_pc_limit`).

### 3. Multi-Piece `Pc` Continuation in `ForceCand` & `rollout_one`
1. In `ForkOpt`, add `pc_pieces: usize` (`0` for non-Pc; for `CandMode::Pc`, capture `pl.pieces` from `bench::pc::plan_now(v.me, v.now)` in `build_sample`).
2. In `ForceCand`:
   - Add `pc_follow_left: Arc<AtomicU64>` (initialized to `opt.pc_pieces.saturating_sub(1) as u64` for `opt.mode == CandMode::Pc`, else `0`), and `pc_follow_hits: Arc<AtomicU64>` on `ForceHit`.
   - `wants_candidates_at(&self, n: u32) -> bool`:
     - Return `true` if `n == self.dec` OR (`n > self.dec && n <= self.dec + 8 && self.pc_follow_left.load(Ordering::Relaxed) > 0`).
   - `force_candidate(&self, n: u32) -> Option<(Move, CandMode)>`:
     - Same as before for `n == self.dec`; returns `None` for `n > self.dec`.
   - `choose_candidate(&mut self, v: &View, _tools: &Tools, n: u32, cands: &[Cand], _rule: usize) -> Option<usize>`:
     - For `n > self.dec`: if `self.pc_follow_left.load(Ordering::Relaxed) > 0`:
       - Look for `CandMode::Pc` in `cands` (`c.1.mode == CandMode::Pc && c.1.plan.is_none()`).
       - If found (`Some(i)`): decrement `pc_follow_left` by 1, increment `hit.pc_follow_hits`, return `Some(i)`!
       - If NOT found (PC completed or interrupted by garbage or mode changed): store `0` into `pc_follow_left` and return `None` (production rules take over cleanly).
   - Ensure `box_clone` clones the `Arc` handles properly.
3. In `rollout_one`:
   - For `sb.kind == Kind::NormalStart && opt.mode == CandMode::Normal`: push every `d` in `sb.dec .. sb.dec.saturating_add(a.normal_skip_n)` into `sw.skip_at` (deduplicated).

### 4. Defensive Wait Stripping, Atomic Shard Writes, Resume & Summary Diagnostics
1. In `build_sample`: right after `let mut cands = sw.candidates(&v);`, retain ONLY non-wait candidates: `cands.retain(|c| c.1.plan.is_none());` (so zero wait candidates ever pollute `modefork` records regardless of `V3_VNET_WAIT`).
2. In `ShardSink`:
   - Add shard path helper `shard_path(out_dir, shard, seed0, first, last)` (keep the exact existing naming `shard{:04}_s{:08x}_g{:06}-{:06}.azd` so existing tests/tools stay compatible!).
   - Write atomically: write bytes to `<path>.tmp`, remove old `<path>` if it exists (Windows rename requirement), then `std::fs::rename(&tmp, &path)`.
   - In `run()`: before spawning workers, inspect all shard ranges `0..n_shards`; if `!a.overwrite && shard_path(...).exists()`, mark that shard skipped (do not run its games!) and track `shards_skipped` / `skipped_games`.
3. Add to `PosStat` and final summary stdout:
   - `sp: u32` (for StackStep), `pc_positions`, `pc_follow_hits`, `shards_skipped`, `normal_t_median_s`, `stack_sp_median`, `stack_sp_max`.

## Tests That Must Pass
Extend `#[cfg(test)] mod tests` in `bench/src/bin/modefork.rs`:
1. **`stratified_sampling_covers_midgame_and_varied_sp`**:
   - Construct `GameSamplePlan` over 50 seeds with `normal_limit = 2, t_min = 5000, t_max = 150000`; assert slot 0 is in `[5000, 35000]`, slot 1 spans `[35000, 150000]` with mean > 60s, and initial stack targets span `2..=6` (not constant 2).
2. **`normal_skip_n_populates_skip_at_window`**:
   - Verify the skip-window helper populates `dec .. dec + normal_skip_n` on `Normal` branch and does NOT push anything on `StartStack` or `Pc`.
3. **`force_cand_continues_multi_piece_pc`**:
   - Set up a 2-piece PC board (e.g., 2 rows with 4-col gap, `O, O`, matching `bench/src/pc.rs` test) and run a short `match_run` with `ForceCand` (`mode = CandMode::Pc`, `pc_pieces = 2`): assert `pc_follow_hits >= 1` and the board empties (PC actually completes!).
4. **`atomic_shard_resume_and_overwrite`**:
   - Run 2 games with `shard_games = 1` (writes 2 shards, no leftover `.tmp`), write a sentinel into shard 0, re-run without `--overwrite` -> shard 0 untouched (`shards_skipped == 1`), re-run with `--overwrite` -> shard 0 rewritten deterministically to original bytes.
5. **Existing `smoke_fork_with_random_vnet_writes_valid_azd_v2`** passes AND assert EVERY candidate row in the written `.azd` has `WaitKind::None` (zero wait leakage!).
6. Run:
   - `cargo test -p bench --bin modefork --no-default-features`
   - `cargo run --release -p v3core --example fixed20` (must remain `f83d975e9f8678d9`).

## What to Write in `results.md`
1. Summary of all 4 fixes and new CLI flags (`--normal-skip-n`, `--max-pc-per-game`, `--normal-t-min`, `--normal-t-max`, `--overwrite`).
2. Complete test output (`cargo test -p bench --bin modefork --no-default-features` and `fixed20` hash).
3. Smoke run diagnostics (`positions`, `pc_positions`, `pc_follow_hits`, `normal_t_median_s`, `stack_sp_median/max`, `forced_miss == 0`).
