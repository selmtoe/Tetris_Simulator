# BRIEF W3: Clean `VNetChooser` Mode-Only Scope (`CandScope::Mode`) + Candidate/Tools Bugfixes

## Goal
Make `V3_VNET_SCOPE=mode` a true, fast, leak-free mode-only chooser for Phase-2A evaluation, and fix two subtle inference bugs found in `bench/src/lib.rs`:
1. `V3_VNET_SCOPE=mode` currently still generates 2 `StartStack` candidates, 4 `Stack` candidates, and runs candidate evaluation + 6k search in `Mode::Ren` / `Mode::Done`.
2. `Switch::candidates(&v)` ignores `V3_VNET_WAIT=0` and always runs `add_turn_waits` (causing `modefork.rs` to waste `stall_routes` CPU and include wait candidates).
3. `choose_with_candidates` passes `pc_plan = None` to `encode_tools_with_pc` during `Stack` and `Ren` turns without calling `pc::plan_now`, mismatching `actor`/`modefork`'s `encode_tools` on low boards.

CRITICAL INVARIANT: Production behavior when `V3_VNET` is unset (`Switch::chooser = None`) MUST NOT CHANGE by a single move (`core/examples/fixed20.rs` hash `f83d975e9f8678d9` and `bench/src/bin/swfixed.rs` identical). Do NOT edit `core/` or the `chooser == None` path of `Switch::choose_impl_mode`.

## Files to Read (relative to `ai-v3/`)
- `bench/src/chooser.rs`
- `bench/src/lib.rs` (focus on `switch` module: `ModeChooser` L220-265, `encode_tools_with_pc` L833-855, `candidates` L1306-1363, `choose_paced` L1875-1906, `choose_with_candidates` L2410-2924, `choose_impl_mode` L2940-2946)
- `bench/src/cands.rs` (read-only reference)
- `bench/src/waitcand.rs` (read-only reference)

## Exact Changes

### 1. `bench/src/lib.rs` (`pub mod switch`)
1. **Add `CandScope` enum**:
   ```rust
   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub enum CandScope { All, Mode, Normal }
   impl CandScope {
       pub fn parse(s: &str) -> Result<CandScope, String> {
           match s.trim().to_ascii_lowercase().as_str() {
               "" | "all" => Ok(CandScope::All),
               "mode" => Ok(CandScope::Mode),
               "normal" => Ok(CandScope::Normal),
               other => Err(format!("V3_VNET_SCOPE: expected all|mode|normal, got {other:?}")),
           }
       }
   }
   ```
2. **Extend `ModeChooser` trait (backwards-compatible defaults)**:
   - `fn candidate_scope(&self) -> CandScope { CandScope::All }`
   - `fn wants_candidates_in(&self, _mode: Mode, n: u32) -> bool { self.wants_candidates_at(n) }`
   - Update the two dispatch sites (`choose_impl_mode` ~L2943 and `choose_paced` ~L1879) to call `c.wants_candidates_in(self.mode, self.n)` instead of `c.wants_candidates_at(self.n)`.
   - Notice: when `self.chooser` is `None`, nothing executes — production path is 100% untouched.
3. **Fix `Switch::candidates(&mut self, v: &View)` (~L1309-1362)**:
   - Parse scope cleanly via `CandScope::parse(&v3core::cfg::var("V3_VNET_SCOPE").unwrap_or_default()).unwrap_or(CandScope::All)`.
   - In `CandScope::Mode`:
     - `Mode::Normal`: keep ONLY top 1 `Normal` move, top 1 `StartStack` move (`k = 1`), and optional `Pc` move.
     - `Mode::Stack`: keep ONLY top 1 `Stack` move (`k = 1`), optional `Fire`, optional `Abort`.
     - `Mode::Done`: keep ONLY top 1 `Normal` move.
   - **Fix `V3_VNET_WAIT=0` leak (~L1353)**:
     - Check `let wait_on = self.wake_ctx.is_some() || v3core::cfg::var("V3_VNET_WAIT").map_or(true, |x| x.trim() != "0");`
     - Only call `add_turn_waits` when `wait_on` is true (always run `restrict_to_r` + `add_wake_waits` when `self.wake_ctx.is_some()`).
     - Preserves legacy behavior when `V3_VNET_WAIT` is unset while making `V3_VNET_WAIT=0` (used by `modefork.rs`) actually disable `add_turn_waits`!
4. **Fix `Switch::choose_with_candidates` (~L2413-2923)**:
   - Read effective scope from the chooser:
     `let scope = self.chooser.as_ref().map_or(CandScope::All, |c| c.candidate_scope());`
   - Track `let mut pc_checked = false;` (set `true` whenever `crate::pc::plan_now` is called in `Br::Normal`).
   - In **`Br::Normal`**:
     - When `scope == CandScope::Mode`:
       - Fast 1-candidate path: when `rule_start == false`, build ONLY the single production Normal candidate via `normal_single_cand` (using `normal_keep` tree for its PV line) instead of `normal_list_from_tree(..., CAND_K)` (avoids ~8-12 wasted `pv_line_filled` calls!). When `rule_start == true`, similarly keep only the top 1 Normal candidate (`cand_normal_list_tree` truncated to 1 or single move from clone).
       - For `StartStack` and `Pc`: only add when `self.mode == Mode::Normal && allow_trigger` (do NOT offer `StartStack`/`Pc` on a forced fallback turn from `V3_DEADMAX`/`V3_SABORT`/`Mode::Done`!). Use `k = 1` (NOT `V3_CAND_STACK_K`) when `scope == CandScope::Mode`.
   - In **`Br::Stack`**:
     - When `self.sp >= self.max_pieces` transitions to `Mode::Ren` (~L2534-2542): if `scope == CandScope::Mode`, increment `self.n += 1` and immediately return `self.ren_move(v, spec)` (matching production L3113 + L3265, without entering `Br::Ren` candidate evaluation!).
     - Use `let stack_k = if scope == CandScope::Mode { 1 } else { cand_env_usize("V3_CAND_STACK_K", 4) };` in BOTH the `reason != 0` (~L2656) and `reason == 0` (~L2716) blocks!
     - Keep `if surv_fire { for c in stack_cands.iter_mut() { c.1.dies = true; } }` strictly intact so `V3_SURV=2` safety gate is NEVER bypassed!
   - **Skip unnecessary `encode_tools` + chooser call when trivial**:
     - If `forced.is_none()` and `out.len() == 1` and `rule == 0`: skip `encode_tools` and `choose_candidate`, set `idx = 0` directly!
   - **Fix `encode_tools` PC mismatch (~L2879)**:
     - Replace `self.encode_tools_with_pc(v, wake_feat, pc_plan.as_ref())` with:
       `let tools = if pc_checked { self.encode_tools_with_pc(v, wake_feat, pc_plan.as_ref()) } else { self.encode_tools(v, wake_feat) };`

### 2. `bench/src/chooser.rs`
1. Re-export `pub use crate::switch::CandScope;` (and alias `pub type VNetScope = CandScope;`).
2. Add `pub scope: CandScope` field to `VNetChooser`:
   - `VNetChooser::new(...)` initializes `scope: CandScope::All`.
   - `VNetChooser::from_env()` parses `V3_VNET_SCOPE` (default `"all"`) via `CandScope::parse`, panicking clearly on invalid values.
   - `Clone` copies `self.scope`.
3. In `VNetChooser::pick(...)`:
   - Early return `if cands.len() <= 1 || rule >= cands.len() { return rule; }` before calling `eval_cands` (avoids redundant encoding/inference on 1-candidate lists).
4. In `impl ModeChooser for VNetChooser`:
   - `fn candidate_scope(&self) -> CandScope { self.scope }`
   - `fn wants_candidates_in(&self, mode: Mode, _n: u32) -> bool`:
     ```rust
     match self.scope {
         CandScope::All => true,
         CandScope::Mode => matches!(mode, Mode::Normal | Mode::Stack),
         CandScope::Normal => matches!(mode, Mode::Normal | Mode::Done),
     }
     ```

## Tests That Must Pass
Add comprehensive unit tests in `bench/src/chooser.rs` (under `mod tests`):
1. `mode_scope_normal_and_stack_candidate_sets`:
   - Using a Spy chooser with `candidate_scope() == CandScope::Mode` (and `VNetChooser` with `scope = CandScope::Mode`), verify:
     - In `Mode::Normal` (with `V3_VNET_WAIT=0`): candidates have `count(Normal) == 1`, `count(StartStack) <= 1`, `count(Pc) <= 1`, `count(wait) == 0`.
     - In `Mode::Stack`: candidates have `count(Stack) <= 1`, `count(Fire) <= 1`, `count(Abort) <= 1`, `count(Normal) == 0`.
     - In `Mode::Stack` under `V3_SURV=2` on the tall-danger test board: `Stack` has `dies == true`, `rule` is `Fire`, and `VNetChooser` with `scope = Mode`, `eps = -1e6`, `max_dloss = 1e9` still selects `Fire` (transitions to `Mode::Ren`).
2. `mode_scope_skips_ren_and_done_and_eps_huge_matches_production`:
   - Verify `VNetChooser { scope: CandScope::Mode, .. }` returns `wants_candidates_in(Mode::Ren, 0) == false` and `wants_candidates_in(Mode::Done, 0) == false`.
   - Run Normal, Stack, and Ren sequences with `V3_VNET_SCOPE=mode` and `V3_VNET_EPS=1000000` vs production (`V3_VNET` unset): assert move-for-move and mode-for-mode bit-identity!
   - Verify `CandScope::parse` accepts `"all"`, `"mode"`, `"normal"` and rejects `"typo"`.
3. `vnet_wait_zero_disables_waits_in_switch_candidates`:
   - Verify that with `V3_VNET_WAIT=0`, `sw.candidates(&v)` returns zero candidates with `c.1.plan.is_some()`.
4. Run:
   - `cargo test -p bench --lib --no-default-features`
   - `cargo run --release -p v3core --example fixed20` (verify hash is STILL `f83d975e9f8678d9`).
   - Do NOT run heavy multi-game benchmarks (`swfixed` will be verified by Claude after collection stops).

## What to Write in `results.md`
1. Exact list of changes in `bench/src/lib.rs` and `bench/src/chooser.rs`.
2. Unit test counts and pass/fail results (`cargo test -p bench --lib --no-default-features`), including `fixed20` hash confirmation.
3. Confirmation that the production path (`Switch::chooser == None`) is untouched.
4. Any edge cases encountered (e.g., `Br::Stack` piece-cap transition to `Mode::Ren` under `CandScope::Mode`, `allow_trigger == false` fallback turns).
