# BRIEF W5: Phase-2B Prep — `waitfork` Binary with 1-Step V(s') Wake Policy (`bench/src/bin/waitfork/`)

## Goal
Build a standalone, zero-conflict Rust binary `bench/src/bin/waitfork/` (`main.rs` + `wake_policy.rs`) for Phase-2B wait-vs-lock training data generation and `--agree` reproducibility measurement:
1. Implement a **hidden-bag-leak-free 1-step $V(s')$ wake policy** (`WakeVPolicy`) that uses a trained Phase-1 v3 `VNet` (`eval_state`) to choose the best immediate counter-move in the reachable set `R` whenever a waiting piece is woken — eliminating the random-wake poison labels and blind-`cands[0]` underestimation of waits.
2. Implement `waitfork` (following `modefork.rs`'s CRN `redraw_now`, leaf-bootstrapped `V(s_T)` evaluation, soft `cand_wdl`, Boltzmann `policy`, atomic v2 `.azd` shards, and `--agree` statistics) targeting high-leverage Normal positions to compare plain `Lock` vs `Wait(p, δ)`.

CRITICAL CONSTRAINTS:
- **Create ONLY new files under `bench/src/bin/waitfork/`** (`bench/src/bin/waitfork/main.rs` and `bench/src/bin/waitfork/wake_policy.rs`). Cargo automatically discovers `src/bin/<name>/main.rs` — do NOT modify ANY existing file (`bench/src/lib.rs`, `bench/Cargo.toml`, `core/`, `modefork.rs`, etc.).
- **Zero hidden-bag leak**: `WakeVPolicy` MUST NEVER read `v.me.bag` or `v.opp.bag`!
- Keep tests CPU-light (fast smoke tests with `own1`, `rollout_nodes = 500`, `horizon_ms = 2000`).

## Files to Read (relative to `ai-v3/`)
- `bench/src/bin/modefork.rs` (reference for `redraw_now`, `cap_bot_nodes`, `target_arrays`, `ShardSink`, `pearson`/`spearman`/`--agree`)
- `bench/src/waitcand.rs` (`deadlines`, `rise_at_lock`, `dies_at`, `wait_safe`, `add_turn_waits`, `wake_feat`, `reachable`, `restrict_to_r`, `add_wake_waits`, `action_of`, `stall_rules`)
- `bench/src/lib.rs` (`Switch::candidates`, `Switch::wake_candidates`, `Switch::play_wake_candidate`, `Switch::encode_tools`, `forecast_net_cached`, `make_switch`)
- `core/src/game.rs` (`Action`, `WaitPlan`, `WakeInfo`, `MatchState`, `Bag::from_seen`, `Bag::hide_future`, `apply_move_at`, `Incoming`, `match_start`, `match_run`)
- `core/src/encode.rs` (`CandInfo`, `CandMode`, `WaitKind`, `Tools`, `encode_state`, `encode_cand`, `STATE`, `CAND`)
- `core/src/vnet.rs` (`VNet`, `Scratch`, `wdl_probs`, `random_v3_bytes`)
- `core/src/renfeat.rs` (`ren_feat_player`)
- `core/src/azdata.rs` (`Record`, `FLAG_LABEL_VALID`, `FLAG_HAS_CAND_WDL`, `FLAG_OPP_SIDE`, `FLAG_CENSORED_20S`, `FLAG_CENSORED_30S`, `POLICY_MASK`, `write_file`)

## Exact Design

### 1. `bench/src/bin/waitfork/wake_policy.rs`
1. Struct:
   ```rust
   #[derive(Clone)]
   pub struct WakeVPolicy {
       pub net: Option<Arc<VNet>>,
       pub lambda: f32,
       pub max_eval: usize, // default 8
   }
   ```
2. Helper `visible_seed(v: &View) -> u64`:
   - Deterministic hash of ONLY public/visible state (`v.now`, both boards' rows, `current`, `hold`, `queue`, `seen.len()`, `pending`, `incoming`, `b2b`, `ren`, `pieces`). NEVER touches `.bag`.
3. Helper `simulate_one_step_lock(me_visible: &PlayerState, opp: &PlayerState, mv: &Move, lt: u32) -> Option<(PlayerState, PlayerState)>`:
   - Uses `me_visible` whose `.bag` has ALREADY been replaced by `Bag::from_seen(&v.me.seen, 0)` + `bag.hide_future(seed)`.
   - Fast exact death check first: if `bench::waitcand::dies_at(me_visible, mv, lt)` -> return `None`.
   - Clone `me_after = me_visible.clone()`, `opp_after = opp.clone()`.
   - Run `let (info, _) = v3core::game::apply_move_at(&mut me_after, mv, lt, mv.time_ms);`
   - If `!me_after.alive` -> return `None`.
   - Confirm `me_after.incoming` packets with `confirm_at <= lt` into `me_after.pending`.
   - Cancel `me_after.pending` then `me_after.incoming` (earliest confirm first) with `info.attack`; let `sent` be leftover attack.
   - If `sent > 0`, push `Incoming { lines: sent, confirm_at: lt.saturating_add(v3core::rules::rules().garbage_grace_ms) }` onto `opp_after.incoming`.
   - If `info.lines > 0`:
     - `let ell = v3core::rules::rules().line_clear_ms;`
     - `me_after.clear_end = Some(lt.saturating_add(ell));`
     - `me_after.ready_at = lt.saturating_add(ell);`
   - Else (`info.lines == 0`):
     - `me_after.clear_end = None;`
     - `me_after.ready_at = lt;`
     - If `me_after.pending > 0`:
       - Choose deterministic garbage hole: top garbage row hole from `me_after.gmask` if any, else col 0 (matching `bench/src/cands.rs::replay_line_waited`).
       - `let n = me_after.pending.min(40) as usize;`
       - Update `me_after.gmask` and call `me_after.board.rise(&vec![hole; n])`; set `me_after.pending = 0`.
       - If `!alive` or `v3core::movegen::spawn(&me_after.board, me_after.current).is_none()` -> return `None`.
   - Return `Some((me_after, opp_after))`.
4. `pub fn choose_wake_action(&self, sw: &mut Switch, v: &View, w: &WakeInfo, scratch: &mut Scratch) -> (Action, usize)`:
   - `let cands = sw.wake_candidates(v, w);`
   - If `cands.is_empty()` -> return `(Action::Wait(w.plan.clone()), 0)`.
   - If `self.net.is_none()` -> return `(sw.play_wake_candidate(v, &cands[0]), 0)`.
   - Collect plain locking candidate indices (`cands[i].1.plan.is_none()`), deduplicated by `(v3core::movegen::place_key(&c.0.pl), c.0.hold)`, always prioritizing index `0` (first plain move) and `w.plan.mv` if present, up to `self.max_eval`.
   - If `plain_idxs.len() <= 1`: play `cands[plain_idxs.first().copied().unwrap_or(0)]` directly.
   - Precompute ONCE per wake:
     - `let opp_ren = v3core::renfeat::ren_feat_player(v.opp);`
     - `let mut me_vis = v.me.clone();`
     - `let mut bag = v3core::game::Bag::from_seen(&v.me.seen, 0); bag.hide_future(visible_seed(v)); me_vis.bag = bag;`
   - Score every `i` in `plain_idxs`:
     - `let lt = v.now.saturating_add(cands[i].1.time_ms.max(1));`
     - Call `simulate_one_step_lock(&me_vis, v.opp, &cands[i].0, lt)`.
     - If `None` -> mark `dying = true`, `score = f32::NEG_INFINITY`.
     - If `Some((me_after, opp_after))`:
       - Build `v_after = View { me: &me_after, opp: &opp_after, now: lt }`.
       - `fc_net = bench::switch::forecast_net_cached(&v_after, 2500)` (reuses `OppFc` cache with ZERO extra search because `OppFc::key` ignores `opp.incoming` and recomputes net cancels in O(1)!).
       - Compute `fc_lines`, `fc_early` exactly as in `Switch::encode_tools_with_pc`.
       - Compute `me_ren = v3core::renfeat::ren_feat_player(&me_after)` (only 1 side!).
       - Compute `pc = bench::pc::plan_now(&me_after, lt)`.
       - Build `Tools` with `ren_filled: true`, `ren_vis: [me_ren.vis_len as f32, opp_ren.vis_len as f32]`, `ren_exp: [me_ren.exp_len, opp_ren.exp_len]`, `opp_burst: opp_ren.exp_attack`, `pc_ok`, `pc_pieces`, and post-move `mode`/`stacked`/`well1` matching `cands[i].1.mode` (Normal/Pc/Abort -> 0; StartStack -> 1, stacked 1; Stack -> 1, stacked `sp+1`; Fire/Ren -> 2).
       - `encode_state(&me_after, &opp_after, lt, &tools, &mut st_buf)` -> `so = net.eval_state(&st_buf, scratch)` -> `p = wdl_probs(&so.v_wdl)` -> `score = p[0] - self.lambda * p[2]`.
   - Select the best surviving candidate (strict `>` keeps deterministic earlier tie-break; if all die, pick `plain_idxs[0]`).
   - Return `(sw.play_wake_candidate(v, &cands[best]), best)`.

### 2. `bench/src/bin/waitfork/main.rs`
1. CLI:
   `waitfork <games> <threads> <seed0> <out_dir> [options]`
   Options:
   - `--me <spec>` (default env `ME` or `own30#theta=runs/tune5/theta_snap_0850.json;ren=20`)
   - `--opp <spec>` (default `mix`: same 40/20/25/15 mix as `modefork`)
   - `--vnet <path.az>` (optional; used for BOTH `WakeVPolicy` AND horizon leaf evaluation `V(s_T)`!)
   - `--k <u32>` (default `4`), `--horizon-ms <u32>` (default `12000`), `--rollout-nodes <usize>` (default `6000`)
   - `--max-per-game <usize>` (default `3`), `--max-waits <usize>` (default `3`), `--max-wake-eval <usize>` (default `8`)
   - `--lambda <f32>` (default `3.0`), `--tau <f32>` (default `0.15`)
   - `--agree` (flag), `--shard-games <usize>` (default `50`), `--allow-bare-env` (flag), `--overwrite` (flag), `--any-normal` (flag: disable high-leverage filter, useful for smoke tests)
2. **Production env guard**: same 5-var check as `modefork` unless `--allow-bare-env`.
3. **High-leverage Normal sampling** (whole-game stratified target times in `[5_000, 150_000]`, min spacing 12 decisions):
   - Sample when `mode == Mode::Normal && t_dec >= target && spacing_ok` AND (`a.any_normal` OR `me.total_incoming() > 0 || opp.clear_end.is_some() || opp.board.height_max() >= 10 || fc_lines >= 2.0`).
   - Build candidate list WITH waits enabled (`V3_VNET_WAIT=1`, `let cands = sw.candidates(&v);`).
   - Select forked options:
     - `opt 0`: first plain `Normal` candidate (`mode == CandMode::Normal && plan.is_none()`).
     - Wait options (`plan.is_some()`): pick up to `a.max_waits` distinct waits (deduplicated by `(mv.pl, mv.hold, plan.t_b, plan.lt)`), prioritizing waits on `opt 0`'s placement first, preferring diverse `WaitKind` order `[BeforeConfirm, BeforeOppClear, Max, BeforeCap]`.
     - If zero wait candidates exist for this position, skip without consuming a sample slot!
4. **Rollout bot (`WaitForkBot`)**:
   - Wraps `(Switch, WakeVPolicy, Scratch, forced_dec, forced_cand, wakes_counter)`.
   - On `choose_action(v)`: if `sw.n == forced_dec` and not yet fired, mark fired and return `Some(sw.play_wake_candidate(v, &forced_cand))` (works uniformly for BOTH `Action::Lock` and `Action::Wait`, incrementing `sw.n` exactly once!). Otherwise delegate to `sw.choose_action(v)`.
   - On `on_wake(v, w)`: increment `wakes_counter` and call `self.wake_policy.choose_wake_action(&mut self.sw, v, w, &mut self.scratch).0`.
   - Run `redraw_now(&mut st, chance)` BEFORE the forced action so Lock and all Wait branches share identical hidden future bags & garbage holes!
   - Leaf-evaluate survivors at `t + horizon_ms` with `VNet::eval_state` (fallback `(0, 1, 0)` without `--vnet`).
5. **Targets, Shards, and `--agree`**:
   - Compute soft `cand_wdl` and Boltzmann `policy` over the forked candidates ONLY (`-1.0` for all non-forked candidates).
   - Attach main-game timeline labels (`labels_from_timeline_at`), set `FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL` (+ `FLAG_OPP_SIDE` when `side == 1`, plus censor flags).
   - Write atomic `.azd` v2 shards (`.tmp` + rename, skip existing unless `--overwrite`).
   - Print summary including `positions`, `records`, `total_wakes`, `wait_better_pct`, `leaf_eval_pct`, `core_s_per_pos`.
   - Under `--agree`: compute Pearson `r` and Spearman `rho` over `(S(wait) - S(lock))` advantage deltas across pass 0 vs pass 1, plus `top1_agree_pct` and `top1_margin05_agree_pct`.

## Tests That Must Pass
Add unit tests in `bench/src/bin/waitfork/` (`cargo test -p bench --bin waitfork --no-default-features`):
1. **`wake_policy_zero_hidden_bag_leak`**:
   - Build a midgame `View` and a valid `WakeInfo` (via `stall_routes` + `make_waits`, same setup as `chooser.rs::wake_action_passes_real_wake_feat`).
   - Run `WakeVPolicy::choose_wake_action` with `random_v3_bytes(7)` on `(me, opp)`, then redraw `me.bag` and `opp.bag` with completely different seeds and run again: assert the chosen `(Action, usize)` is **bit-identical**!
2. **`wake_policy_avoids_dying_move`**:
   - Construct a high board with incoming/pending garbage where at least one move in `R` dies (`dies_at == true`) and at least one move in `R` survives; assert `WakeVPolicy` picks a surviving move!
3. **`smoke_waitfork_writes_valid_azd_v2_and_wakes`**:
   - Run 2 games with `own1`, `random_v3_bytes(1)`, `k = 2`, `horizon_ms = 2000`, `rollout_nodes = 500`, `max_per_game = 2`, `agree = true`, `allow_bare_env = true`, `any_normal = true`:
     - Assert `positions > 0`, `records == positions`, `leaf_rate > 0.0`, `total_wakes > 0` (at least one wait was actually woken and handled by `WakeVPolicy`!).
     - Assert `.azd` v2 header/flags (`FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL`), masked policy/cand_wdl sums, and byte-identical shards on deterministic re-run.
4. Confirm `cargo run --release -p v3core --example fixed20` hash is STILL `f83d975e9f8678d9`.

## What to Write in `results.md`
1. Design summary of `wake_policy.rs` and `main.rs` (including how hidden-bag leak is prevented and how `OppFc` cache is reused).
2. Test results (`cargo test -p bench --bin waitfork --no-default-features` and `fixed20` hash).
3. Smoke run metrics (`positions`, `total_wakes`, `wait_better_pct`, `leaf_eval_pct`, `core_s_per_pos`).
