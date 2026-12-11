# Round 2 (design partner; you cannot read files — excerpts below)

Thank you for round 1 (your answer is quoted back to you at the end). Corrections and pushback, then the task.

## Corrections of facts
1. **Garbage rising after a clearing lock is the real PPT rule** (the project owner confirmed it). My brief was wrong:
   during a REN, whatever pending is not cancelled by that lock's attack rises after the 750 ms clear delay. So
   firing with large pending/incoming is genuinely dangerous; the fire decision must include that. The sim is correct.
2. `total_incoming()` = `pending + sum(incoming)` (pending included). So `V3_FIRE` was NOT blind to pending; the options
   that add `+ me.pending` again (SABORT, STOP_INC, FLOORMAX, ELOG) double-count — none of those are in production.
   Production b6 stop: `height_max + pending >= 20`.
3. Opponent spec `own30#theta=...;ren=20;pc=0`: `ren=20` is just the eval weight `ren_root` (same CcSearch, no separate
   REN executor); `pc=0` sets perfect_clear weight 0. The forecaster currently uses `2#theta=...` (2k nodes, without
   ren/pc) — a mismatch we can fix by using the exact opponent spec.
4. Piece time = inputs*50 ms + soft-drop rows*50 ms (time per move varies; often 150–400 ms). Both bots use this.
5. `garbage_hole` uses the topmost garbage row (63-leading_zeros of gmask) and requires exactly one empty cell there.

## Pushback / open issues for you to resolve
a. **Solid sentinel rows and the 下穴 rule after a rise.** After new garbage rises, the "latest garbage hole" becomes
   the NEW garbage's hole (unknown column), not the old one. Your text said shifting gmask preserves the real hc — that
   keeps the wrong column. Please specify exactly: before the predicted rise ply the rule uses the known hc; after it, the
   expected excess over the unknown hole (uniform over 10 columns; 4/10 in the well = no constraint). Also: within one
   chunk the hole changes per row only with p=0.3, so a chunk is mostly a single hole column. Is the uniform expectation
   right, and is "expected excess" the right objective vs. e.g. "max side minus min side" (any column could be the hole)?
   Note the owner's view: there are rule-satisfying states and non-satisfying ones; temporarily breaking the rule to reach
   a satisfying state later is fine, and the forecast decides how much of that is affordable.
b. **Why the 下穴 rule matters** in the owner's game model: during stacking and during the REN, garbage keeps rising
   (PPT rule above); if the column above the newest hole is lowest, the risen garbage leaves the sides fillable and the
   REN can continue / the stack stays clean. Your "post-REN digging" story is one reason; rising mid-REN is another.
   Re-check your loophole #1 with this.
c. **Post-REN continuation.** The owner said earlier that "dying after the REN while being ahead on lines sent" is a
   normal REN outcome, not an anomaly. So a heavy penalty for post-REN death may punish the right play. Propose how to
   score the post-REN phase (or a principled alternative: e.g. continue until one side dies or a cap, score = win/loss with
   REN length as dense shaping?) Keep in mind the owner wants this drill to teach STACKING under pressure; full games are
   the final check.
d. **Death penalty.** Owner: death must be worse than 0 REN ("more negative than zero"). Your convex reward + D≈12 fits.
   Confirm the opponent-kill credit and how to handle the episode when the opponent dies mid-stack (rare).
e. **Start distribution.** Owner specified: opening, or 2 garbage rows with scattered holes. Mid-game snapshots could be
   an extra validation set. Keep the owner's two kinds as the training set unless you have a strong reason.
f. **V_fire inside the CC tree.** I like the optimal-stopping idea (it unifies fire timing and "repair before the rise").
   But the stacker's leaf eval is in integer eval units (st_hf +600/fuel row, clears −1800 etc.), while V_fire needs to be
   comparable. Specify V_fire concretely in these units, how it is backed up in this DAG (node val = max over edges of
   rv + child val, best-first expansion by val; leaves at different depths), and how the root then decides fire (is it
   just "V_fire(root) >= best child"?) vs. your separate root F(s0). I would prefer ONE mechanism if possible; tell me
   if two are really needed and why.
g. **Search horizon vs forecast horizon.** The tree mostly covers the known queue (current + 5 preview + hold), i.e.
   ~6 plies ≈ 1.2–2 s. Incoming (≤1 s) is inside it; the opponent's visible-preview attacks (1–2.5 s) are at the edge;
   anything later is beyond the tree. How to account for beyond-horizon forecast (leaf penalty on projected headroom?)
h. **Optimizer.** OK with staging and CMA-ES. Owner wants many parameters tuned; give the concrete list (which of the
   40 StdW weights are active during stacking, plus the new ones) and the episode count/time budget per generation with
   12 threads (~0.5–1 s per episode). Also: the forecaster cost (opponent search per our move) multiplies episode time —
   estimate and budget it.

## Task
Produce a refined, concrete design (v2) that a programmer can implement in this codebase, in phases with go/no-go gates,
resolving a–h. Be explicit about data structures (what the forecast schedule looks like, where it lives in SB/S, how
virtual rise is applied in advance_s / make_children, how eval reads it), the reward formula with numbers, and the
experiments (seed sets, sizes, stats). Flag anything you are unsure about. Markdown output.

## ccsearch excerpts
```rust

#[derive(Clone)]
pub struct SB { pub board: Board, pub queue: Vec<Piece>, pub hold: Option<Piece>, pub b2b: bool, pub ren: i32, pub bag: u8, pub inc: u32 }

#[derive(Clone, Copy)]
struct Edge { mv: Move, rv: i32, atk: i32, child: u32 }

/// Internal copyable search board (same content as `SB`, queue in a fixed array).
#[derive(Clone, Copy)]
struct S { board: Board, q: [Piece; QN], qlen: u8, hold: Option<Piece>, b2b: bool, ren: i32, bag: u8, inc: u32, clean: bool }

impl S {
    fn from_sb(sb: &SB) -> S {
        assert!(sb.queue.len() < QN, "ccsearch: queue longer than {}", QN - 1);
        let mut q = [Piece::I; QN];
        q[..sb.queue.len()].copy_from_slice(&sb.queue);
        S { board: sb.board, q, qlen: sb.queue.len() as u8, hold: sb.hold, b2b: sb.b2b, ren: sb.ren, bag: sb.bag, inc: sb.inc, clean: !sb.board.rows.contains(&crate::board::FULL) }
    }
    #[inline] fn queue(&self) -> &[Piece] { &self.q[..self.qlen as usize] }
fn advance_s(sb: &mut S, mv: &Move) -> (u32, u32, bool, bool) {
    let cur = sb.pop_front();
    if mv.hold {
        match sb.hold { Some(_) => { sb.hold = Some(cur); } None => { sb.hold = Some(cur); sb.pop_front(); } }
    }
    let p = mv.pl;
    // a board produced by a placement never holds a full row, so only rows touched
    // by the piece need checking (same result as Board::place)
    let lines = if sb.clean { sb.board.place_clean(p.piece, p.rot, p.x as i32, p.y as i32) } else { sb.board.place(p.piece, p.rot, p.x as i32, p.y as i32) };
    sb.clean = true;
    let info = score_lock(lines, p.spin, &sb.board, &mut sb.b2b, &mut sb.ren);
    sb.inc = sb.inc.saturating_sub(info.attack);
    (lines, info.attack, info.b2b_bonus, info.pc)
}

#[derive(Clone)]
pub fn advance(sb: &mut SB, mv: &Move) -> (u32, u32, bool, bool) {
    let cur = sb.queue.remove(0);
    if mv.hold {
        match sb.hold { Some(_) => { sb.hold = Some(cur); } None => { sb.hold = Some(cur); sb.queue.remove(0); } }
    }
    let p = mv.pl;
    let lines = sb.board.place(p.piece, p.rot, p.x as i32, p.y as i32);
    let info = score_lock(lines, p.spin, &sb.board, &mut sb.b2b, &mut sb.ren);
    sb.inc = sb.inc.saturating_sub(info.attack);
    (lines, info.attack, info.b2b_bonus, info.pc)
}

#[inline]
    fn make_children(&self, sb: &S, moves: &mut Vec<Move>, gc: &mut GenCache, out: &mut Vec<Child>) {
        out.clear();
        if sb.qlen == 0 { return; }
        let cur = sb.q[0];
        if crate::movegen::spawn(&sb.board, cur).is_none() { return; }
        moves.clear();
        moves.extend_from_slice(gc.get(&sb.board, cur));
        let alt = match sb.hold { Some(h) => Some(h), None => sb.queue().get(1).copied() };
        if let Some(a) = alt { if a != cur {
            // The hold variant of a move list equals the plain one with one more input
            // (+INPUT_MS) on every move: dedup comparisons shift by a constant, so the
            // order and the kept moves are the same. Fall back if inputs could wrap.
            let base = moves.len();
            let plain = gc.get(&sb.board, a);
            if plain.iter().all(|m| m.inputs <= 250) {
                moves.extend(plain.iter().map(|m| Move { hold: true, inputs: m.inputs + 1, time_ms: m.time_ms + crate::movegen::INPUT_MS, ..*m }));
            } else {
                moves.truncate(base);
                gen_piece(&sb.board, a, true, moves);
            }
        } }
        let mut h0: Option<[i32; 10]> = None;
        let parent_top = sb.board.height_max();
        for m in moves.iter() {
            if crate::rules::lock_out(&m.pl) { continue; } // dead child (lock out)
            let mut c = *sb;
            let (lines, attack, b2b_bonus, pc) = advance_s(&mut c, m);
            if pc && self.w.no_pc { continue; }
            // useless mini t-spin filter: a zero-line mini while floating above a low stack
            if lines == 0 && m.pl.spin == crate::piece::Spin::Mini {
                let h0 = *h0.get_or_insert_with(|| sb.board.heights());
                let above = crate::piece::CELLS.get(m.pl.piece, m.pl.rot).iter()
                    .all(|&(dx, dy)| m.pl.y as i32 + dy as i32 >= h0[(m.pl.x as i32 + dx as i32) as usize] as i32);
                if above && h0.iter().all(|&h| (h as i32) < 18) { continue; }
            }
            // rows above both the parent's top and the piece's top cell are empty
            let ptop = m.pl.y as i32 + crate::piece::CELLS.get(m.pl.piece, m.pl.rot).iter().map(|c| c.1 as i32).max().unwrap() + 1;
            let hmax = c.board.height_max_from(parent_top.max(ptop).min(40));
            // dead child: the sim ends a game only when the spawn area is blocked (movegen::spawn at x=4, y=19..20),
            // so prune on cells in the spawn area (cols 3..=6, rows 19..=21) instead of on the overall height
            // (tall side stacks next to an open 4-wide well are legal)
            if self.w.tall_ok {
                if hmax > 19 && (19..22).any(|y| c.board.rows[y] & 0b0001111000 != 0) { continue; }
                if ptop > 24 { continue; }
            } else if hmax > 22 { continue; } // normal play keeps the old safety margin
            let ticks = m.inputs as i32 + 2 * m.soft_rows as i32;
            let rv = reward(&self.w, lines, m.pl.spin, pc, b2b_bonus, c.ren, ticks, m.pl.piece, hmax);
            let mut sv = static_value_top(&self.w, &c.board, c.b2b, Self::ts_count(&c), hmax);
            if let Some(nn) = &self.nn {
                let mut f = [0f32; crate::features::NF];
                let pend = c.inc.min(nn.root_pending);
                let next = if c.qlen > 1 { &c.queue()[1..] } else { &[][..] };
                // REN slots (43, 44) cost a rollout: only compute them for models that read them
                let ren_cur = if nn.mlp.uses_ren { c.queue().first().copied() } else { None };
                crate::features::features_full(&c.board, ren_cur, next, c.bag, c.b2b, c.ren, c.hold, pend, c.inc - pend, next, &nn.opp, &mut f);
                let v = nn.mlp.forward1(&f[..nn.mlp.input_dim()]);
                sv += (nn.scale * v) as i32;
            }
            out.push(Child { mv: *m, key: key_s(&c), sv, rv, atk: if lines > 0 { attack as i32 } else { -1 } });
        }
    }

    /// Append `parent` to the node's parent list unless present (order preserved).
    #[inline]
    fn expand(&mut self, id: u32, sb: &S) {
        if reuse_check() && id != 0 {
            // V3_REUSE_CHECK: the state reached by the descent must be the one the node was created for
            let d = self.nodes[id as usize].depth as usize;
            assert_eq!(self.maps.get(d).and_then(|m| m.get(&key_s(sb))).copied(), Some(id), "node {id} depth {d}: descent state differs from its key");
        }
        let depth = self.nodes[id as usize].depth + 1;
        let need_spec = sb.qlen == 0 || (sb.hold.is_none() && sb.qlen < 2);
        let mut moves = std::mem::take(&mut self.moves);
        let mut list = std::mem::take(&mut self.kids_buf);
        let mut order = std::mem::take(&mut self.order);
        let mut gc = std::mem::replace(&mut self.gcache, GenCache { v: Default::default(), valid: 0 });
        gc.valid = 0;
        let kids = if need_spec {
            let bag = if sb.bag == 0 { 127u8 } else { sb.bag };
            let mut groups = Vec::with_capacity(bag.count_ones() as usize);
            for p in ALL_PIECES {
                if bag >> p as u8 & 1 == 0 { continue; }
                let mut c = *sb;
                c.push(p);
                c.bag = bag_after_push(sb.bag, p);
                self.make_children(&c, &mut moves, &mut gc, &mut list);
                let e = self.install(id, depth, &list, &mut order);
                groups.push((p, e));
            }
            Kids::Spec(groups)
        } else {
            self.make_children(sb, &mut moves, &mut gc, &mut list);
            Kids::Known(self.install(id, depth, &list, &mut order))
        };
        self.moves = moves; self.gcache = gc; self.kids_buf = list; self.order = order;
        self.nodes[id as usize].kids = self.kids.len() as u32;
        self.kids.push(kids);
        self.backup(id);
    }

    #[inline]
    fn edge_val(&self, e: &Edge) -> Option<(i32, i32)> {
        let c = &self.nodes[e.child as usize];
        if c.death { return None; }
        Some((c.val + e.rv, c.spike + if e.atk >= 0 { e.atk } else { 0 }))
    }

    /// Stable sort of the edges by value (best first, dead last), drop dead edges, return the max.
    fn process(&self, edges: &mut Vec<Edge>, sort_buf: &mut Vec<(Option<(i32, i32)>, Edge)>) -> Option<(i32, i32)> {
        sort_buf.clear();
        let mut sorted = true;
        let mut prev: Option<Option<(i32, i32)>> = None;
        for e in edges.iter() {
            let v = self.edge_val(e);
            if let Some(p) = &prev { if cmp_val(p, &v) == std::cmp::Ordering::Greater { sorted = false; } }
            prev = Some(v);
            sort_buf.push((v, *e));
        }
        if !sorted {
            sort_buf.sort_by(|a, b| cmp_val(&a.0, &b.0));
            for (dst, src) in edges.iter_mut().zip(sort_buf.iter()) { *dst = src.1; }
        }
        let mut n = sort_buf.len();
        while n > 0 && sort_buf[n - 1].0.is_none() { n -= 1; }
        edges.truncate(n);
        let mut best: Option<(i32, i32)> = None;
        for (v, _) in sort_buf[..n].iter() {
            let v = v.unwrap();
            best = Some(match best { None => v, Some(b) => (b.0.max(v.0), b.1.max(v.1)) });
        }
        best
    }

    fn recompute(&mut self, id: u32) -> bool {
        let ki = self.nodes[id as usize].kids;
        if ki == NONE { return false; }
        let kids = std::mem::replace(&mut self.kids[ki as usize], Kids::Known(Vec::new()));
        let mut sort_buf = std::mem::take(&mut self.sort_buf);
        let (newv, kids) = match kids {
            Kids::Known(mut e) => { let v = self.process(&mut e, &mut sort_buf); (v, Kids::Known(e)) }
            Kids::Spec(mut gs) => {
                let n = gs.len() as i32;
                let (mut tot, mut deaths, mut worst): ((i32, i32), i32, Option<(i32, i32)>) = ((0, 0), 0, None);
                for (_, e) in gs.iter_mut() {
                    match self.process(e, &mut sort_buf) {
                        None => deaths += 1,
                        Some(v) => { tot = (tot.0 + v.0, tot.1 + v.1); if worst.map_or(true, |w| v < w) { worst = Some(v); } }
                    }
                }
                let v = worst.map(|w| ((tot.0 + deaths * (w.0 - 1000)) / n.max(1), tot.1 / n.max(1)));
                (v, Kids::Spec(gs))
            }
        };
        self.sort_buf = sort_buf;
        self.kids[ki as usize] = kids;
        let node = &mut self.nodes[id as usize];
        let changed = match newv {
            None => { let c = !node.death; node.death = true; c }
            Some(v) => { let c = node.death || node.val != v.0 || node.spike != v.1; node.death = false; node.val = v.0; node.spike = v.1; c }
        };
        changed
    }

    fn backup(&mut self, start: u32) {
        let mut cur = std::mem::take(&mut self.cur_buf);
        let mut next = std::mem::take(&mut self.next_buf);
        cur.clear();
        cur.push(start);
        while !cur.is_empty() {
            next.clear();
            for &id in cur.iter() {
                if self.recompute(id) {
                    let n = &self.nodes[id as usize];
                    if n.p_first != NONE && !next.contains(&n.p_first) { next.push(n.p_first); }
                    if n.p_extra != NONE {
                        for &p in self.xparents[n.p_extra as usize].iter() { if !next.contains(&p) { next.push(p); } }
                    }
                }
            }
            std::mem::swap(&mut cur, &mut next);
        }
        self.cur_buf = cur;
        self.next_buf = next;
    }

    /// One descent + expansion.
    pub fn think_once(&mut self) -> bool {
        let mut sb = self.root_s;
```

## Your round-1 answer
# Design Proposal: REN Stacking Under Opponent Pressure (Round 1)

Before diving into the five design areas, three findings from the code excerpts directly constrain everything below and **must be verified first** (Phase 0):

1. **Critical mechanics mismatch in `core/src/game.rs` vs. your REN assumption.**
   Your brief states: *"While clearing every piece, garbage does not rise (every lock clears), but pending accumulates and rises when the REN ends."*
   Look at `game.rs`:
   ```rust
   if info.lines > 0 { rise_at[i] = Some(t_next + LINE_CLEAR_MS); }
   else { st.rise(rng); st.ready_at = t_next; }
   ```
   When `rise_at[i]` fires 750 ms later, it calls `ps[i].rise(rng)` **unconditionally**. That means in the current simulator, any `pending` not canceled by a lock **still rises 750 ms after a line-clearing lock**, right in the middle of your REN (when combo 1–3 only cancels 0, 1, 1 lines!). If you fire "at the last moment" with 8 `pending`, you will top out 750 ms after your first single clear.
   - **You must decide before tuning:** either fix `game.rs` to PPT-accurate "no rise on line clears" (only `ready_at = t_next + LINE_CLEAR_MS`), or keep current `game.rs` and accept that the fire policy must stay far below cap whenever `pending` + imminent `incoming` > early-REN cancel. The design below assumes we clarify this first and shows where it changes the math.
2. **Likely double-counting or omission of `me.pending` in `bench/src/lib.rs`.**
   - `V3_STOPALL` swaps `me.pending` for `me.total_incoming()`, and `V3_FIRE` computes `side_max + me.total_incoming() + fc` (no `+ me.pending`).
   - `V3_SABORT`, `V3_STOP_INC`, `V3_FLOORMAX`, and `V3_ELOG` compute `me.total_incoming() + me.pending`.
   - One of these two sets is wrong. If `total_incoming()` excludes `pending`, **`V3_FIRE` was blind to confirmed `pending` garbage**.
3. **Why `V3_FIRE`'s 150-47 vs 154-43 result proves nothing yet.**
   - On $N = 200$ unpaired games at ~76% win rate, $1\sigma \approx \pm 6$ games; a 4-game gap is ~$0.5\sigma$ noise.
   - Structurally, `V3_FIRE` also had a timing bug (`gap = 3` pieces $\approx 750\text{ ms} < 1000\text{ ms}$ confirm grace, so forecasted attacks over 3 pieces could not even confirm within 3 pieces!), wiped `self.stack.keep = None` right when entering danger, and gated `fire = flat && proj >= cap` (refusing to fire when not flat even past cap).

---

## 1. Representing the Opponent Forecast

### Separate what is exact from what is uncertain
At ~250 ms/piece (4 PPS), the `1000 ms` confirm grace period (`GARBAGE_GRACE_MS`) is **4 full pieces of ours**. That creates three sharply separated horizons:

| Horizon (our plies) | Source of garbage | Amount & timing | Hole column |
| :--- | :--- | :--- | :--- |
| **Ply 1** | `me.pending` | **100% exact** (rises on next non-clearing lock) | Unknown ($U(0..9)$, $p=0.3$ change) |
| **Plies 1–4** ($\le 1000\text{ ms}$) | `me.incoming` | **100% exact** `(lines, confirm_at)` | Unknown |
| **Plies 5–10** ($1.0\text{–}2.5\text{ s}$) | Opponent's **visible preview** (current + 5 preview + hold = 6–7 known pieces) | **Queue is deterministic**; uncertainty is only opponent search mismatch & exact timing | Unknown |
| **Ply 11+** ($>2.5\text{ s}$) | Opponent beyond preview | Random 7-bag + search uncertainty | Unknown |

**Two major consequences:**
1. **Your current `opp_forecast` is spending budget in the wrong place.**
   Running `k` cold 2k-node searches × `samples` random bags wastes compute on bag randomness beyond the visible preview while **under-searching the 6 deterministic preview pieces** (a 2k-node bot misses 2–3-piece T-spin setups and B2B chains that your real 30k-node `own30` opponent finds).
2. **Replace `opp_forecast` with a timed schedule from one stronger, reused opponent search:**
   - Run **one** `CcSearch` on `v.opp` at **10k–20k nodes** (closer to `own30`), **persisting/reusing its DAG across our moves** (whenever the opponent hasn't locked—e.g. during their 750 ms clear delays—re-forecasting is free; when they lock along our predicted PV, advance the child subtree!).
   - *Watch out for `ren=20` on the opponent:* if `own30#...;ren=20` uses a separate REN executor wrapper when the opponent enters combo mode, plain `CcSearch` will mispredict opponent RENs. Mirror the opponent's actual mode/weights in the forecaster (or add a cheap REN-mode check when `opp.ren >= 1`).
   - Trace the opponent's PV (6–8 plies deep, already covering ~10–14 of our pieces once `+1000 ms` grace is added!) and track **exact simulated opponent time**:
     $$t_{\text{lock}, j} = t_{\text{ready}, j} + m_j.\text{time\_ms}, \qquad t_{\text{ready}, j+1} = t_{\text{lock}, j} + \mathbf{1}[\text{lines}_j > 0] \cdot 750$$
     Whenever opponent lock $j$ sends $a_j > 0$ (after subtracting opponent's `sb.inc`), emit an event:
     $$(t_{\text{confirm}} = t_{\text{lock}, j} + 1000,\; \text{lines} = a_j)$$
   - Notice why tracking `750 ms` line-clear delay is critical: two opponent clears take ~2000 ms (8 of our non-clearing stack pieces), not 500 ms (2 pieces). Piece-count ratio `avg(me)/avg(opp)` badly mis-times burst clears.

### Distribution vs. point estimate
A **mean** across rollouts is the wrong summary for survival because Tetris attacks are bimodal (0 lines vs. 9-line TSD+Tetris) and death is an asymmetric cliff. On the other hand, branching inside our own search tree across many forecast scenarios blows up search cost.

**Recommended representation:** a **single conservative timed schedule** (plus an optional high-threat summary for the root Fire Policy):
- Merge three sources into one sorted list `events: Vec<(confirm_at_ms: u32, lines: u8)>`:
  1. `pending` at `confirm_at_ms = v.now` (exact, unscaled).
  2. Each `g` in `me.incoming` at `g.confirm_at` (exact, unscaled).
  3. Forecasted opponent attacks, transformed by **two tunable risk parameters**:
     - `fc_scale` (e.g., `0.8–1.5`): scales predicted lines (`round(fc_scale * lines)`) to capture burst/under-prediction risk.
     - `fc_lead_ms` (e.g., `0–600 ms`): shifts predicted `confirm_at_ms` earlier to hedge against timing error or opponent speedups (clamped to `>= v.now + 1000`, since un-sent attacks physically cannot confirm sooner!).
- **Zero-extra-search burst proxy (optional 3rd param `fc_branch_mix`):** At the root of the opponent's 15k-node DAG, look at the top-3 candidate moves within a small score margin of best; blend PV attack with max-top-3 attack via `fc_branch_mix`. That captures "opponent picks the aggressive line instead of the quiet line" without running multiple rollouts.
- **Mapping `confirm_at_ms` to our search ply $d$:**
  - While stacking (no line clears), `t_my_lock(d) = t_ready + d * my_avg_ms` maps each event to a deterministic ply $d = \lceil (\text{confirm\_at} - t_{\text{ready}}) / \text{my\_avg\_ms} \rceil \ge 1$.
  - Better yet, store `t_ms: u32` on each `SB` node (`t_ms += mv.time_ms + 750 * (lines > 0)`), triggering all events with `confirm_at <= sb.t_ms` on that lock. That stays exact even if a search branch clears a line (preventing the search from doing dummy clears to "dodge" a rise ply). If a branch deals attack `atk > 0`, decrement the earliest un-risen events (`pending` first, then `incoming`, then forecast), matching `game.rs`.

### Modeling unknown hole columns of rising garbage (critical critique of Idea C)
**Do NOT sample random hole columns (nor worst-case hole columns) inside `CcSearch`.** Here is why:
1. When stacking, newly risen garbage enters at the **bottom** (`y = 0..n-1`), buried underneath your stack. **Movegen at the top of the stack cannot see bottom hole columns at all**—the only geometric effect on legal placements is shifting the board up by `n` rows.
2. Putting a fake hole in column $h$ **actively poisons the evaluator**:
   - Generic `holes` / `covered_cells` (weighted $\times 5$!) will penalize every piece placed over fake column $h$, warping your stack to dodge a hole that is wrong 90% of the time.
   - If `garbage_hole` sees the fake hole, `st_hcx` enforces the 下穴 rule on a hallucinated column.
3. Sampling multiple hole columns inside the tree multiplies branching factor by 6–10× for zero benefit.

**Instead, use solid masked riser rows (`shift_up_solid(n)` + `virtual_rise: u8`):**
- Push `n` **completely full (`0x3FF`) sentinel rows** at the bottom, shift `gmask` up by `n` (without marking the new sentinel rows as real holes), and increment `sb.virtual_rise += n`.
- Check every interaction:
  - **Movegen:** Unchanged! Pieces spawn at the normal spawn row, collide with the shifted stack (exact spawn top-out!), and **fail to cross tall side columns or rotate near the ceiling**—100% capturing the physical reachability loss you want in Requirement C.
  - **`holes` / `covered_cells`:** All 10 bits are filled in `y < virtual_rise`, so **0 fake holes** are created.
  - **`plan_floor` / `well_floor` / `side_holes_from` / `place`:** Simply start scanning at `y = virtual_rise` (and `place_clean` only checks rows touched by the placed piece, which are always $\ge \text{virtual\_rise}$, so sentinel rows are never accidentally cleared).
  - **Existing `下穴` hole (`gmask != 0`):** Assuming `garbage_hole` reads the **topmost** garbage row (immediately beneath your stack—verify in `features.rs`!), shifting `gmask` up by `n` preserves the exact real `hc`.
  - **Opening with no garbage yet (`gmask == 0`):** Once `virtual_rise > 0`, the real risen garbage will have a random hole $h \sim U(0..9)$ (side col with prob $6/10$, well with prob $4/10$). You don't need Monte Carlo to score that—the exact expected `hole_col_excess` over a uniform hole is a closed-form $O(6)$ integer sum:
    $$\mathbb{E}[\text{excess}] = \frac{1}{10}\sum_{x \in \text{sides}} \big(h_x - \min_{s \in \text{sides}} h_s\big)$$
    Use that as the compliance violation metric whenever `hc == None` and garbage is rising/imminent.

---

## 2. Where It Enters the Search & Unifying the 下穴 Rule (Requirements B & C)

### Inside-tree rise vs. leaf-only rise vs. eval term
| Approach | Sees ceiling-blocked moves & spawn top-out? | Sees whether a temp 下穴 violation can be repaired before rise? | Cost | Verdict |
| :--- | :--- | :--- | :--- | :--- |
| **Eval scalar only** | No | No | Lowest | Insufficient (misses geometry) |
| **Leaf-only rise** | **No** (allows illegal placements at plies 2–6 before shifting at leaf!) | Partially (misses intermediate rise at ply 2) | Low | Broken for near-term rises |
| **Inside-tree `shift_up_solid(n)` at predicted ply $d$** | **Yes (exact)** | **Yes (with optimal-stopping backup below)** | **~1× search cost** | **Recommended** |
| **Multi-scenario branching inside tree** | Yes | Yes | 2–5× cost, breaks DAG sharing | Overkill; avoid |

### Solving Requirement B (temporary 下穴 violations without a separate flatten mode)
Think about why standard CC search gets Requirement B wrong:
- In Cold Clear, board-shape eval $V_{\text{leaf}}(s_L)$ is only scored at **leaves** (ply 7–10), while intermediate transitions only get edge reward `rv`.
- If `st_hcx` is only in $V_{\text{leaf}}$, the search happily violates the 下穴 rule at plies 1–6 even when 8 lines hit at ply 2 and force you to fire in a broken state.
- Conversely, if you penalize `st_hcx` on *every* edge unconditionally, the search can never temporarily violate the rule even when safe.

**The unified fix: Optimal-Stopping `V_fire` inside `CcSearch`.**
At every node $s_d$ (ply $d$), give the search one implicit terminal action—**`FIRE` right now**—with fast static stop value $V_{\text{fire}}(s_d)$:
$$V(s_d) = \max\Big(\; V_{\text{fire}}(s_d),\; \max_{m \in \text{moves}(s_d)} \big[\, rv(m) + V(s_{d+1}) \,\big] \;\Big)$$
where:
- $V_{\text{fire}}(s)$ uses the **same base scale** as $V_{\text{leaf}}(s)$ (so no scale-mismatch gaming!), plus:
  - A **strong penalty** on `viol(s)` (`hole_col_excess` when `hc` is on sides; $\mathbb{E}[\text{excess}]$ when `hc == None` and garbage is imminent; `0` when `hc` is in the well) and unresolved side hollows (`side_holes_from` / `st_hollow`).
  - A tunable `w_fire_bias` (and optional penalty if `height_max(s) + uncancelled_pending` is lethal during REN start, if `game.rs` rises on clears).
- Any node that tops out after `shift_up_solid(n)` gets $V = -\text{DEATH}$.

**Trace how this single equation behaves across every regime—with zero mode switches:**
1. **Safe (no rise for 8+ plies, low stack):** Continuing builds more fuel, so $\max_m [rv + V(s_{d+1})] \gg V_{\text{fire}}(s_d)$. Intermediate nodes don't take `FIRE`, so **temporary 下穴 violations and S/Z overhangs at plies 1–3 are completely free** as long as they resolve before the leaf (or before the rise).
2. **8 lines predicted at ply 3 (pushing height past cap):** Continuing to ply 3 tops out ($-\text{DEATH}$) or loses reachability, so ply 2 chooses $V_{\text{fire}}(s_2)$. That forces plies 1–2 to **automatically plan into a rule-compliant, hollow-free state by ply 2**! A temporary violation at ply 1 is allowed *if and only if* ply 2 repairs it; a violation that takes 3 pieces to repair is automatically rejected.
3. **8 `pending` lines hitting at ply 1:** Continuing on ply 1 immediately faces the risen ceiling, so either ply 1 must stay compliant & alive, or $V_{\text{fire}}(s_0)$ wins right at the root!

**Two subtle CC-search pitfalls to guard against:**
1. **Horizon discontinuity across the rise ply $d^*$:**
   In Cold Clear's best-first DAG search, leaves exist at different depths simultaneously. If height jumps by `+8` at ply 3, an unexpanded leaf at depth 2 looks artificially better than an expanded node at depth 3 (whose height jumped by `+8`).
   - *Fix:* In $V_{\text{leaf}}(s_d)$ (used for non-terminal leaf estimates), evaluate the height penalty using `height + total_horizon_rise` (all remaining scheduled rises within the search horizon), while **movegen** applies `shift_up_solid(n)` strictly at the exact arrival ply $d$. Now there is **no artificial eval cliff at ply $d^*$**, while movegen still enforces exact timing of blocked placements and death!
2. **Forecast uncertainty near the razor's edge:**
   If the point forecast says "rise at ply 4", pure optimal stopping may wait until ply 3 to fix a 下穴 violation—and get caught if the opponent fires 1 ply early.
   - *Fix:* Add a tiny smooth urgency-weighted edge penalty `-w_early_viol * risk(s_d) * viol(s_d)` where `risk(s_d)` ramps smoothly only once `side_max(s_d) + cum_rise(d)` is within a few rows of cap, *or* tune `fc_lead_ms > 0` so the rise inside the tree already lands 1–2 plies early.
3. **Tree reuse (`self.stack.keep`) and DAG sharing:**
   - Because all non-clearing paths at ply $d$ experience the same rise at ply $d$, **DAG transpositions still merge cleanly**.
   - Keep `self.stack.keep` across moves whenever the opponent didn't change the schedule (e.g., opponent is in clear delay or followed our predicted PV!). Only invalidate `keep` (or nodes past the first changed rise ply) when actual garbage rises or the forecast schedule meaningfully changes (`|Δlines| >= 2` or `|Δply| >= 1`). Measure `keep` hit rate during Phase 2!

---

## 3. Fire Decision (Requirement D)

### Why not rely solely on `V_fire(s_0) >= best_stack_val`?
Because `V_fire` inside the 600k-node tree must run in nanoseconds and cannot invoke the REN executor (`ren_exec_best`). At the root, **only `ren_exec_best` knows two decisive facts**:
1. **Kill-shot detection:** If `e_now = ren_exec_best(s_0) >= 13`, you already hold a lethal REN—taking even 5% extra stacking risk is negative EV.
2. **Immediate startability (queue lookahead):** Sometimes `fuel = 10` looks great statically, yet the current piece order gives `e_now = 3.5` (awkward seed/starter), whereas stacking 1 more piece to `s_1` gives `e_next = 11.5`! Conversely, if `e_now = 11.0` and `e_next = 7.0`, firing *before* the drop is huge.
   - Notice: **lookahead `e_now - e_next`** (evaluating `ren_exec_best` on `s_0` and on the stacker's chosen next state `s_1` after any ply-1 rise) is strictly superior to the old hindsight `V3_EDROP` (`e_max - e`), which only fired *after* the good REN was already gone.

### Recommended Root Fire Policy
Keep **one hard safety guard** and **one smooth, tunable decision boundary** (replacing the old 8 overlapping `V3_*` flags):

1. **Hard survival guard (not tuned):**
   - If the stacker finds no surviving move (or best PV tops out within 1–2 plies because of confirmed `pending`/`incoming`), **FIRE NOW** (as long as `hf >= 1` and `e_now > 0`; in full games with `hf < min_fuel`, abort to `Normal`).
   - *Note on `game.rs` & seeds:* If `ren_exec_best` requires $k_{\text{seed}}$ non-clearing pieces before the first combo clear (or if `game.rs` still rises on clears), test `ren_exec_best` on `s_0` **after** any garbage that confirms before the first canceling clear!

2. **Tunable continuous Fire Score `F(s_0)` (fire if `hf >= 1 && (e_now >= e_kill || F(s_0) > 0)`):**
   Compute 6 interpretable features at the root:
   - `e_now`: `ren_exec_best(s_0)` (and `e_kill` threshold, e.g. tuned around 12–15).
   - `e_diff = e_now - e_next`: lookahead drop if we stack 1 more piece (`s_1` includes ply-1 `pending` rise).
   - `press_imm = max(0, side_max + pending - h_knee)`: immediate ceiling pressure.
   - `press_near = max_{d=1..H} max(0, side_max + 0.67*d + cum_rise(d) - h_knee)`: worst-case timed pressure over the forecast horizon (using the **timed** schedule, not raw `fc(3)`!).
   - `viol_now`: current rule violation (`hole_col_excess` + side hollows; $\mathbb{E}[\text{excess}]$ if `hc == None`).
   - `search_diff = V_fire(s_0) - best_stack_val`: normalized signal from the rise-aware CC search.

   Combine smoothly:
   $$F(s_0) = \theta_0 + \theta_e\, e_{\text{now}} + \theta_{\Delta e}\, e_{\text{diff}} + \theta_{\text{imm}}\, \text{press}_{\text{imm}} + \theta_{\text{near}}\, \text{press}_{\text{near}} + \theta_s\, \text{search\_diff} - \theta_v\, \text{viol}_{\text{now}}$$
   Look at how `viol_now` naturally interacts with `press_near` / `press_imm` **without `V3_FIRE`'s stalling bug**:
   - At moderate pressure (2–3 pieces left): if `viol_now == 0` (clean, rule-compliant board!), `F > 0` → **fire cleanly right now**. If `viol_now > 0`, `-\theta_v \cdot \text{viol\_now}` holds fire for 1–2 pieces while the rise-aware search repairs the violation.
   - At critical pressure (0–1 pieces left): `press_imm` / `press_near` / `search_diff` overwhelm `\theta_v \cdot \text{viol\_now}` → **fire immediately rather than die**.

### Complete list of Forecast + `V_fire` + Fire parameters to tune (~12 total)
- **Forecast (2–3):** `fc_scale`, `fc_lead_ms`, (optional `fc_branch_mix`).
- **In-search `V_fire` (3–4):** `w_fire_bias`, `w_fire_hcx`, `w_fire_hollow`, `w_fire_unflat_nog`.
- **Root Fire (7–8):** `e_kill`, `h_knee`, `theta_0`, `theta_e`, `theta_de`, `theta_imm`, `theta_near`, `theta_s`, `theta_v`.

*(Note: verify `ren_exec_best` latency first; if calling it twice per move is too slow, only call `ren_exec_best` when `hf >= 5` or `press_near > 0`.)*

---

## 4. Training Score & Optimizer Design (Requirements A & E)

### Critical gaming loopholes in the proposed drill (and how to close them)

1. **Loophole #1 — Stopping the episode when the REN ends kills Priority #1 & #2!**
   Think carefully: *when does breaking the 下穴 rule actually lose you the game?* Mostly **right after your REN ends**, when accumulated garbage rises and you must downstack through the leftover crown sitting on top of the garbage hole!
   If `drill.rs` stops the exact frame your REN breaks, the bot gets full REN credit for a messy crown that kills it 2 pieces later—so the optimizer will **drive `st_hcx` and `st_hollow` toward zero** to squeeze out extra short-term height!
   - **Fix (strongly recommended):** After the REN ends (if the opponent is still alive), **continue the drill for `K_post = 10–15` pieces in `Mode::Normal`** so post-REN pending garbage actually rises and the bot has to survive digesting it. Dying during those recovery pieces counts as death (or a heavy fraction of it).
   - *(Lightweight alternative if you need faster episodes: apply the post-REN rise and penalize post-REN death + `normal_eval` board health / covered garbage hole—but real 10-piece continuation is much harder to game.)*

2. **Loophole #2 — Linear `score = ren_len` encourages cowardly 5–6 RENs.**
   In PPT's combo table, a 5-REN sends only ~6 lines (rarely wins), whereas a 13-REN sends ~34 lines (almost always kills). Under linear scoring with death penalty `-D`:
   - If `D = 20`, a cowardly 0%-death 6-REN (`+6.0`) beats a lethal 13-REN with 25% death risk (`0.75*13 - 0.25*20 = +4.75`), even though the 13-REN crushes in real matches!
   - **Fix — Convex, capped REN reward calibrated to win-rate equivalence:**
     Let `r = min(ren_len, 15)` (cap at ~14–15 so the bot doesn't over-stack for useless 18-RENs):
     $$R_{\text{ren}}(r) = 0.4\, r + 0.35\, \text{combo\_lines\_total}(r)$$
     Check the curve: $R(0)=0$, $R(4) \approx 2.3$, $R(6) \approx 4.5$, $R(10) \approx 11.0$, $R(13) \approx 17.1$, $R(15) \approx 21.4$.
     - Smooth gradient at low $r$ (no flat plateau for early learning), steep payoff in the winning 9–14 range, flat above 15.

3. **Loophole #3 — Killing the opponent early!**
   If your opponent dies on your 9th combo clear, the episode ends with `ren_len = 9`. If `drill.rs` scores raw `ren_len`, it **punishes killing the opponent fast!**
   - **Fix:** If `!opp.alive` while we are alive, award `max(R_ren(ren_len), R_ren(14))` (and skip post-REN continuation).

4. **Death penalty sizing (`D`):**
   Calibrate `D` to real-game win-rate shift (death $\approx 0\%$ WR, alive 0-REN $\approx 40\%$, lethal 13-REN $\approx 95\%$ $\Rightarrow |D| / R(13) \approx 40/55 \approx 0.73$).
   - With $R(13) \approx 17$, set **$D \approx 12$** (range `10–14`):
     - Alive 0-REN = `0` (strictly better than death = `-12`).
     - Safe 6-REN (`+4.5`) loses to 13-REN with 20% death (`0.8*17.1 - 0.2*12 = +11.3`), but beats reckless 13-REN with 50% death (`0.5*17.1 - 0.5*12 = +2.55`).
   - Add at most a **tiny** gradient tie-breaker on death (e.g., `-12 + 0.05 * min(fuel_reached, 10)` if dead in stack, or `-12 + 0.1 * ren_len` if dead in REN—strictly $< -10$, never approaching `0`) purely to escape 100%-death regions.
   - **Do NOT add stack-phase attack/cancel bonuses.** Rewarding clears/cancels during stacking teaches the stacker to farm singles/T-spins instead of building 4-wide.

5. **Critique of Requirement E (tuning all ~40 stacker weights + fire/forecast at once with GA/SPSA):**
   Do the CPU math: 12 threads × ~0.75 s/episode $\approx 16$ eps/s. Because single-episode death cliffs jump by ~29 points (`+17` vs `-12`), even with **Common Random Numbers (CRN / paired seeds)** you need **64–128 episodes per evaluation** (~4–8 s wall-clock).
   - **52 parameters simultaneously is a trap:**
     - ~20 of the 40 `StdW` weights barely fire during stacking (T-spin slots, B2B, clear1/2/3/4, PC, downstacking). Including them adds pure noise and overfits.
     - SPSA's 1-direction gradient in 52-D has severe variance on discontinuous death cliffs and breaks across 4 orders of magnitude of parameter scales (`+600` vs `1.0`).
     - Randomizing stacker + fire params together causes mutual corruption (bad fire kills good stackers; bad stackers teach instant-fire).
   - **Recommended optimizer protocol:**
     1. **Prune** to ~15 active stacker shape weights + ~12 forecast/fire params ($\le 27$ active params total), warm-started from `b6`, in **normalized log/relative coordinates**.
     2. **Stage 1 (~10–15 min):** Freeze stacker at `b6`; tune **only the ~12 forecast/`V_fire`/fire params** with **CMA-ES** + CRN (pop ~12–16, 64–128 paired episodes/eval, rotating seed batches every few generations). CMA-ES handles death-cliff discontinuities and learns parameter correlations (`fc_scale` $\leftrightarrow$ `theta_near` $\leftrightarrow$ `w_fire_hcx`) far better than vanilla GA or SPSA.
     3. **Stage 2 (~30–60 min):** Unfreeze the ~15 active stacker weights and jointly refine all ~27 params with CMA-ES (small initial $\sigma$ around Stage-1 + `b6`).
     4. **Fix drill distribution mismatch:** Don't train *only* on clean opening + 2 garbage rows, or you will overfit to low starting heights. Mix: **35% opening, 35% 2–4 garbage rows (side holes + well holes), 30% real mid-game Stack-entry snapshots** extracted from `b6` vs `own30` games.
     5. **Mandatory held-out validation:** Keep a **fixed 300-seed validation drill** never seen by CMA-ES, plus **400–600 paired full `Switch`-bot games** at every stage gate.

---

## 5. Order of Work, Checks, Risks, and What NOT to Do

### Recommended Order of Work (with Go/No-Go Gates)

1. **Phase 0 — Ground-Truth Audits & Drill Verification (no algorithm changes yet)**
   - Audit `game.rs` (rise on line clears during REN), `total_incoming()` vs `pending`, and `garbage_hole()` (topmost vs bottommost row). Fix confirmed bugs.
   - Audit `drill.rs` (early opponent-kill scoring + add 10–15 piece post-REN `Normal` continuation + convex score / death penalty).
   - Run baseline `b6` on 300 fixed drill seeds; log breakdown: `% dead in stack`, `% dead in REN`, `% dead in post-REN`, `% opp killed`, REN histogram, and ms/move.

2. **Phase 1 — Timed `opp_forecast` & Offline Calibration**
   - Implement single-DAG reused opponent search (10k–20k nodes) emitting timed `(confirm_at_ms, lines)` with `750 ms` clear delays.
   - **Gate:** Measure calibration offline on 200+ recorded game states at horizons `1.0s, 1.5s, 2.0s, 2.5s, 3.0s`: MAE, bias, **surprise-spike rate** (`actual - pred >= 4` lines), timing error (ms), and CPU ms/move. Do not proceed until forecast is demonstrably calibrated and fast.

3. **Phase 2 — Inside-Tree Virtual Rise & Unified `V_fire` (Ablated in 2 Steps)**
   - **2a (Exact `pending` + `incoming` only, no forecast):** Add `shift_up_solid(n)` + `virtual_rise` + `V_fire` optimal-stopping backup to `CcSearch`. Verify with unit tests (no fake holes, reachability blocking, temporary 下穴 violation allowed when safe & resolved before ply-3 rise). Benchmark on drill + full games vs `b6`.
   - **2b (Add calibrated timed forecast):** Append forecast events to the rise schedule. Measure `self.stack.keep` hit rate and ms/move; verify gain over 2a on drill.

4. **Phase 3 — Unified Root Fire Policy**
   - Benchmark `ren_exec_best` latency; wire in the smooth `F(s_0)` policy (with `e_now`, `e_now - e_next`, timed headroom, `viol_now`, `search_diff`). Sanity-check with hand-set weights on drill before optimizing.

5. **Phase 4 — Staged Tuning & Full-Match Verification**
   - **4a:** Tune ~12 forecast/`V_fire`/fire params with CMA-ES (stacker frozen at `b6`). Check held-out 300-seed drill AND 500 paired full matches vs `b6`.
   - **4b:** Jointly tune ~27 active stacker + fire params with CMA-ES. Check held-out drill, 500–1000 paired full matches vs `b6`, **and** a robustness match against a slightly different opponent (`theta` / speed) to rule out overfitting to `theta_snap_0850`.

### What Can Go Wrong
- **Hidden `keep` cache thrashing:** If the forecast jitters every move and invalidates `self.stack.keep`, your effective search depth drops sharply (potentially losing more strength than the forecast gains). *Mitigation:* hysteresis on forecast updates (ignore tiny changes when resetting `keep`).
- **Horizon bias in `CcSearch`:** Unexpanded pre-rise leaves beating expanded post-rise nodes if height penalty jumps discontinuously at ply $d^*$. *Mitigation:* evaluate leaf height with total horizon rise; let movegen enforce ply-specific rise.
- **Opponent `ren=20` blind spot:** If `own30` triggers a REN itself, a non-REN `opp_forecast` will severely under-predict the incoming wave. *Mitigation:* detect `opp.ren >= 1` or mirror opponent's REN mode in forecaster.
- **Drill-to-full-game mismatch:** Forcing stack from piece 1 in the drill can tune `F(s_0)` to fire tiny 3-RENs under rush instead of letting `Switch` abort to `Normal`. *Mitigation:* test full `Switch` games after Stage 4a before investing CPU in Stage 4b.

### What I Would NOT Do
1. **Do NOT simulate random or sampled garbage holes inside `CcSearch`**—it pollutes `holes`/`st_hcx` with fake geometry and burns search budget.
2. **Do NOT keep `opp_forecast`'s `k * samples` cold 2k-node loop**—use one stronger reused DAG over the already-visible 6-piece preview.
3. **Do NOT run unconstrained 50-parameter SPSA/GA from scratch**—prune inactive weights, normalize scales, stage fire/forecast first, and use CMA-ES with CRN.
4. **Do NOT score the drill with raw linear `ren_len` or stop the episode on the exact frame the REN ends**—both actively teach the optimizer the wrong game (cowardly mini-RENs and ignoring the 下穴 rule).
5. **Do NOT call `ren_exec_best` inside the `CcSearch` inner loop**—keep `V_fire` fast inside the tree and reserve `ren_exec_best` for the root (`s_0`, `s_1`).
6. **Do NOT judge full-match upgrades on 200 unpaired games**—use paired seeds and $\ge 400\text{–}600$ games.
