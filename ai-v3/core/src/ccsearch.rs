//! DAG search in the style of Cold Clear, written from the prose specification
//! (ds-ccsearch-spec/SPEC.md §2-§7). No source code was copied.
//! - nodes per depth are merged by a board key (transpositions)
//! - leaf selection: random descent, child weight ((e - min) + 10)^2 / (rank^2 + 1)
//! - unknown next pieces: chance node averaged over the remaining bag
//! - backup: max over placements (value and spike separately), average at chance nodes
use crate::board::Board;
use crate::cceval::{reward, static_value_cols, StdW};
use crate::game::{Bot, Rng, View};
use crate::movegen::Move;
use crate::movegen_fast::{fast_gen_piece_ctx, BoardCtx};
use crate::piece::{Piece, ALL_PIECES};
use crate::rules::score_lock;
use std::collections::HashMap;

#[derive(Clone)]
pub struct SB { pub board: Board, pub queue: Vec<Piece>, pub hold: Option<Piece>, pub b2b: bool, pub ren: i32, pub bag: u8, pub inc: u32 }

#[derive(Clone, Copy)]
struct Edge { mv: Move, rv: i32, atk: i32, child: u32 }

#[derive(Clone)]
enum Kids { Known(Vec<Edge>), Spec(Vec<(Piece, Vec<Edge>)>) }

/// Compact node: children lists and extra parents live in side arenas (`kids`, `xparents`).
#[derive(Clone)]
struct Node { val: i32, spike: i32, kids: u32, p_first: u32, p_extra: u32, depth: u16, death: bool,
              fire: i32, closed: bool } // StackPlan: stop value here (NO_FIRE = none); solved (nothing left to expand)
const NONE: u32 = u32::MAX;
impl Node {
    #[inline] fn new(val: i32, depth: u16) -> Node { Node { val, spike: 0, kids: NONE, p_first: NONE, p_extra: NONE, depth, death: false, fire: NO_FIRE, closed: false } }
}

#[derive(Clone)]
pub struct NnCtx { pub mlp: std::sync::Arc<crate::nn::Mlp>, pub scale: f32, pub opp: crate::features::SideSummary, pub root_pending: u32 }

/// Identity hasher for keys that already are 64-bit hashes (the SipHash board key).
#[derive(Default, Clone, Copy)]
struct IdHasher(u64);
impl std::hash::Hasher for IdHasher {
    #[inline] fn finish(&self) -> u64 { self.0 }
    #[inline] fn write(&mut self, bytes: &[u8]) { for &b in bytes { self.0 = self.0.rotate_left(8) ^ b as u64; } }
    #[inline] fn write_u64(&mut self, v: u64) { self.0 = v; }
}
type IdBuild = std::hash::BuildHasherDefault<IdHasher>;
type KeyMap = HashMap<u64, u32, IdBuild>;

/// Search-time garbage plan for the REN stacker (V3_PLAN): when and how much garbage rises into our board
/// (exact pending/incoming + forecast opponent attack), and the "fire here" stop value.
/// `ev`: (ply, lines), ply = number of our locks after which it rises (1 = right after the next lock); a clearing
/// lock counts 1 + clear_slots (the 750 ms clear delay). Garbage rises as solid rows (hole column unknown).
#[derive(Clone, Debug)]
pub struct StackPlan {
    pub ev: Vec<(u8, u8)>, pub clear_slots: u8,
    pub well: i32,
    pub knee: i32,          // fuel rows beyond which a row is worth st_hf/3 (2 rows), then 0
    pub cap: i32,           // projected height (board + garbage still to rise) knee
    pub w_overcap: i32,     // * max(0, h_proj - cap)^2
    pub hcx_unk: i32,       // after a rise with no known garbage hole: * sum over sides of (h - min side h)
    pub step_risk: i32,     // added to every move's reward * fuel rows before the move
    pub fire: bool,         // add the "fire here" stop value
    pub fire_hcx: i32,      // stop value: * garbage-hole column excess (known hole)
    pub fire_unk: i32,      // stop value: * unknown-hole excess sum (after a rise, no known hole)
    pub fire_hollow: i32,   // stop value: * new side hollows
    pub fire_danger: i32,   // stop value: * max(0, spawn_h + rise during the first two clears - 15)^2
    pub vuln_slots: u8,     // slots after firing during which the garbage still rises uncancelled
    pub min_hf: i32,        // no stop value below this many fuel rows (unless no move survives)
}
pub const NO_FIRE: i32 = i32::MIN / 4;

/// Maximum queue length handled by the internal fixed-size search board.
const QN: usize = 32;

/// Internal copyable search board (same content as `SB`, queue in a fixed array).
#[derive(Clone, Copy)]
struct S { board: Board, q: [Piece; QN], qlen: u8, hold: Option<Piece>, b2b: bool, ren: i32, bag: u8, inc: u32, clean: bool,
           // StackPlan state (all 0 without a plan): slots elapsed, next event, lines left in it, solid rows risen
           slots: u8, ev_i: u8, ev_rem: u8, vrise: u8 }

impl S {
    fn from_sb(sb: &SB) -> S {
        assert!(sb.queue.len() < QN, "ccsearch: queue longer than {}", QN - 1);
        let mut q = [Piece::I; QN];
        q[..sb.queue.len()].copy_from_slice(&sb.queue);
        S { board: sb.board, q, qlen: sb.queue.len() as u8, hold: sb.hold, b2b: sb.b2b, ren: sb.ren, bag: sb.bag, inc: sb.inc, clean: !sb.board.rows.contains(&crate::board::FULL), slots: 0, ev_i: 0, ev_rem: 0, vrise: 0 }
    }
    #[inline] fn queue(&self) -> &[Piece] { &self.q[..self.qlen as usize] }
    #[inline] fn push(&mut self, p: Piece) { self.q[self.qlen as usize] = p; self.qlen += 1; }
    #[inline] fn pop_front(&mut self) -> Piece {
        // Vec::remove(0) semantics (panics on empty)
        assert!(self.qlen > 0, "removal index (is 0) should be < len (is 0)");
        let p = self.q[0];
        let n = self.qlen as usize;
        self.q.copy_within(1..n, 0);
        self.qlen -= 1;
        p
    }
}

/// Column bitboards (`col[x]` bit y = cell (x, y)) and column heights, scanning rows `0..top`
/// only (all rows at index >= top are assumed empty, as `static_value_top` expects).
pub fn board_cols_heights(b: &Board, top: i32) -> ([u64; 10], [i32; 10]) {
    let mut col = [0u64; 10];
    let t = top.clamp(0, 40) as usize;
    for y in 0..t {
        let mut r = b.rows[y];
        while r != 0 {
            let x = r.trailing_zeros() as usize;
            col[x] |= 1u64 << y;
            r &= r - 1;
        }
    }
    let mut h = [0i32; 10];
    for x in 0..10 { h[x] = if col[x] == 0 { 0 } else { 64 - col[x].leading_zeros() as i32 }; }
    (col, h)
}

/// Reference transposition key (std DefaultHasher, as in the original `key`).
#[cfg_attr(not(test), allow(dead_code))]
fn key_s_ref(s: &S) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.board.hash(&mut h);
    s.hold.hash(&mut h);
    s.queue().hash(&mut h); // same bytes as Vec<Piece>::hash
    s.bag.hash(&mut h);
    s.b2b.hash(&mut h);
    s.ren.min(12).hash(&mut h);
    h.finish()
}

#[inline(always)]
fn key_mix(mut h: u64) -> u64 {
    h ^= h >> 30; h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27; h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

/// Transposition key: a fast 64-bit folding hash (splitmix/wyhash constants) over the same state the old
/// SipHash-1-3 key covered. `self.maps` is never iterated and the key is only used as a map key, so the
/// exact value does not matter - only that equal states collide and different states do not (test below).
/// Board rows are packed four `u16`s to a `u64` (10 words); the queue, hold discriminant, bag, b2b, ren and
/// the StackPlan clock are folded in one after another. ~10 multiply/xor rounds instead of a 120-byte copy
/// plus 16 SipHash rounds.
#[inline]
fn key_s(s: &S) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    const KB: u64 = 0xA24B_AED4_963E_E407;
    let mut h = 0xA076_1D64_78BD_642F_u64;
    for c in 0..10 {
        let r = &s.board.rows[c * 4..c * 4 + 4];
        let w = r[0] as u64 | (r[1] as u64) << 16 | (r[2] as u64) << 32 | (r[3] as u64) << 48;
        h = (h ^ w).wrapping_mul(KB);
        h ^= h >> 29;
    }
    h = (h ^ s.hold.map_or(0, |p| p as u64 + 1)).wrapping_mul(K);
    h = (h ^ (s.qlen as u64 + 1)).wrapping_mul(K);
    for i in 0..s.qlen as usize { h = (h ^ (s.q[i] as u64 + 1)).wrapping_mul(K); }
    h = (h ^ (s.bag as u64 + 1)).wrapping_mul(K);
    h = (h ^ (s.b2b as u64 + 1)).wrapping_mul(K);
    h = (h ^ ((s.ren.min(12) + 2) as u64)).wrapping_mul(K);
    h = (h ^ (s.slots as u64 + 1)).wrapping_mul(K);
    h = (h ^ (s.ev_i as u64 + 1)).wrapping_mul(K);
    h = (h ^ (s.ev_rem as u64 + 1)).wrapping_mul(K);
    h = (h ^ (s.vrise as u64 + 1)).wrapping_mul(K);
    key_mix(h)
}

/// Exact reciprocal for the descent weight `d*d / (i*i + 1)`: `M = ceil(2^80 / m)`, `q = (n*M) >> 80`
/// is exact for `n < 2^48` (the error `n*e/(m*2^80)` with `e < m <= 65537` stays below `1/m`).
/// `d*d` can be up to 2^62, so the 64-bit numerator is split in two 32-bit halves and each half is divided
/// with the reciprocal (two 128-bit multiplies instead of one 64-bit integer division).
const DIV_SH: u32 = 80;
const fn div_entry(m: u64) -> (u128, u32) {
    (((1u128 << DIV_SH) + m as u128 - 1) / m as u128, DIV_SH)
}
const DIV_TBL: [(u128, u32); 256] = {
    let mut t = [(0u128, 0u32); 256];
    let mut i = 0usize;
    while i < 256 { t[i] = div_entry(i as u64 * i as u64 + 1); i += 1; }
    t
};

#[inline(always)]
fn div_small(n: u64, m: u128, sh: u32) -> u64 { ((n as u128 * m) >> sh) as u64 }

#[inline]
fn div_rank(d: i64, i: usize) -> u64 {
    let d = d as u64;
    let Some(num) = d.checked_mul(d) else {
        return ((d as u128 * d as u128) / (i as u128 * i as u128 + 1)) as u64;
    };
    if i >= 256 { return num / (i as u64 * i as u64 + 1); }
    let (m, sh) = DIV_TBL[i];
    let md = i as u64 * i as u64 + 1;
    if md == 1 { return num; }
    let hi = num >> 32;
    let q1 = div_small(hi, m, sh);
    let r1 = hi - q1 * md;
    let lo = num & 0xffff_ffff;
    let q2 = div_small((r1 << 32) | lo, m, sh);
    (q1 << 32) + q2
}

/// advance_s plus the StackPlan: cancel scheduled garbage with the attack, move the clock, raise what is due.
/// Returns (lines, attack, b2b_bonus, pc, rose, alive).
#[inline]
fn advance_p(sb: &mut S, mv: &Move, plan: Option<&StackPlan>) -> (u32, u32, bool, bool, u8, bool) {
    let (lines, attack, b2b, pc) = advance_s(sb, mv);
    let Some(pl) = plan else { return (lines, attack, b2b, pc, 0, true) };
    let n = pl.ev.len() as u8;
    // cancel (earliest first)
    let mut a = attack;
    while a > 0 && sb.ev_i < n {
        let rem = if sb.ev_rem > 0 { sb.ev_rem } else { pl.ev[sb.ev_i as usize].1 };
        let c = (a as u8).min(rem);
        a -= c as u32;
        if c == rem { sb.ev_i += 1; sb.ev_rem = 0; } else { sb.ev_rem = rem - c; }
    }
    sb.slots = sb.slots.saturating_add(1 + if lines > 0 { pl.clear_slots } else { 0 });
    let mut rise = 0u8;
    while sb.ev_i < n && pl.ev[sb.ev_i as usize].0 <= sb.slots {
        rise = rise.saturating_add(if sb.ev_rem > 0 { sb.ev_rem } else { pl.ev[sb.ev_i as usize].1 });
        sb.ev_i += 1; sb.ev_rem = 0;
    }
    let alive = sb.board.shift_up_solid(rise as usize);
    sb.vrise = sb.vrise.saturating_add(rise).min(40);
    (lines, attack, b2b, pc, rise, alive)
}

/// Garbage of the plan that has not risen yet at this state (lines), and the part due within `slots` more slots.
fn plan_left(sb: &S, pl: &StackPlan, within: u8) -> (i32, i32) {
    let (mut all, mut soon) = (0i32, 0i32);
    for i in sb.ev_i as usize..pl.ev.len() {
        let l = if i == sb.ev_i as usize && sb.ev_rem > 0 { sb.ev_rem } else { pl.ev[i].1 } as i32;
        all += l;
        if pl.ev[i].0 <= sb.slots.saturating_add(within) { soon += l; }
    }
    (all, soon)
}

#[inline]
fn advance_s(sb: &mut S, mv: &Move) -> (u32, u32, bool, bool) {
    let cur = sb.pop_front();
    if mv.hold {
        match sb.hold { Some(_) => { sb.hold = Some(cur); } None => { sb.hold = Some(cur); sb.pop_front(); } }
    }
    let p = mv.pl;
    // a board produced by a placement never holds a full row, so only rows touched
    // by the piece need checking (same result as Board::place)
    let lines = if sb.clean { sb.board.place_clean_from(p.piece, p.rot, p.x as i32, p.y as i32, sb.vrise as usize) } else { sb.board.place(p.piece, p.rot, p.x as i32, p.y as i32) };
    sb.clean = true;
    let info = score_lock(lines, p.spin, &sb.board, &mut sb.b2b, &mut sb.ren);
    sb.inc = sb.inc.saturating_sub(info.attack);
    (lines, info.attack, info.b2b_bonus, info.pc)
}

#[derive(Clone)]
struct Child { mv: Move, key: u64, sv: i32, rv: i32, atk: i32, fire: i32 }

/// Per-expansion cache of non-hold move lists for one board (chance nodes reuse the
/// same board for every possible next piece). The board context is built once and
/// shared by every piece generated on this board (and by make_children's column bitboards).
#[derive(Clone)]
struct GenCache { v: [Vec<Move>; 7], valid: u8, ctx: Option<BoardCtx> }
impl GenCache {
    fn new() -> GenCache { GenCache { v: Default::default(), valid: 0, ctx: None } }
    #[inline]
    fn get(&mut self, board: &Board, p: Piece) -> &[Move] {
        let i = p as usize;
        if self.valid >> i & 1 == 0 {
            self.v[i].clear();
            let ctx = self.ctx.get_or_insert_with(|| BoardCtx::new(board));
            fast_gen_piece_ctx(ctx, p, false, &mut self.v[i]);
            self.valid |= 1 << i;
        }
        &self.v[i]
    }
}

#[derive(Clone)]
pub struct CcSearch {
    nodes: Vec<Node>, kids: Vec<Kids>, xparents: Vec<Vec<u32>>, maps: Vec<KeyMap>, root: SB, root_s: S, pub w: StdW, rng: Rng, pub nn: Option<NnCtx>,
    // reusable scratch buffers
    moves: Vec<Move>, gcache: GenCache, kids_buf: Vec<Child>, order: Vec<u64>,
    sort_buf: Vec<(Option<(i32, i32)>, Edge)>,
    cur_buf: Vec<u32>, next_buf: Vec<u32>, ws_buf: Vec<u64>,
    pub plan: Option<StackPlan>,
}

fn bag_after_push(bag: u8, p: Piece) -> u8 {
    let full = if bag == 0 { 127u8 } else { bag };
    full & !(1 << p as u8)
}

/// Apply a move to a search board. Returns (lines, attack, b2b_bonus, pc).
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
fn cmp_val(va: &Option<(i32, i32)>, vb: &Option<(i32, i32)>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (va, vb) { (Some(x), Some(y)) => y.cmp(x), (Some(_), None) => Ordering::Less, (None, Some(_)) => Ordering::Greater, _ => Ordering::Equal }
}

impl CcSearch {
    pub fn new(root: SB, w: StdW, seed: u64) -> CcSearch {
        Self::new_with_cap(root, w, seed, 1 << 16)
    }

    /// `new` with an explicit node capacity: small opponents (forecasts) no longer reserve a full 1<<16.
    pub fn new_with_cap(root: SB, w: StdW, seed: u64, cap: usize) -> CcSearch {
        let root_s = S::from_sb(&root);
        let cap = cap.max(1);
        let mut s = CcSearch { nodes: Vec::with_capacity(cap), kids: Vec::new(), xparents: Vec::new(), maps: vec![KeyMap::default()], root, root_s, w, rng: Rng::new(seed), nn: None,
            moves: Vec::with_capacity(160), gcache: GenCache::new(), kids_buf: Vec::with_capacity(160), order: Vec::with_capacity(160),
            sort_buf: Vec::new(), cur_buf: Vec::new(), next_buf: Vec::new(), ws_buf: Vec::new(), plan: None };
        s.nodes.push(Node::new(0, 0));
        s
    }

    #[inline]
    fn ts_count(sb: &S) -> u32 {
        // next_bag (spec 8.4): the bag that owns queue[0], including the queued pieces of it
        let mut b: u8 = if sb.bag == 0 { 127 } else { sb.bag };
        for &p in sb.queue().iter().rev() { if b == 127 { b = 0; } b |= 1 << p as u8; }
        (b >> Piece::T as u8 & 1) as u32 + (b.count_ones() <= 3) as u32 + (sb.hold == Some(Piece::T)) as u32
    }

    /// StackPlan terms for a board: (adjustment to its continuation value, its stop value or NO_FIRE).
    /// `h`/`col` are the board's column heights / bitboards; `cached_plan` is the `plan_floor_cols`
    /// already evaluated by `static_value_cols` in Stack mode (reused instead of a second scan).
    fn plan_terms(&self, c: &S, pl: &StackPlan, sv: i32, h: &[i32; 10], col: &[u64; 10],
                  cached_plan: Option<crate::features::Plan>) -> (i32, i32) {
        let wl = pl.well;
        let side = |x: i32| x < wl || x >= wl + 4;
        let (mut side_max, mut side_min) = (0i32, i32::MAX);
        for x in 0..10 {
            if side(x) {
                let hx = h[x as usize];
                if hx > side_max { side_max = hx; }
                if hx < side_min { side_min = hx; }
            }
        }
        if side_min == i32::MAX { side_min = 0; }
        let p = match cached_plan {
            Some(p) if self.w.st_floor && self.w.st_well as i32 == wl => p,
            _ => {
                let hmax = *h.iter().max().unwrap_or(&0);
                crate::features::plan_floor_cols(&c.board, col, hmax, Some(wl))
            }
        };
        let mut adj = 0;
        // fuel value tapers past the knee: rows knee+1, knee+2 are worth st_hf/3, rows above nothing
        if p.hf > pl.knee {
            let over = p.hf - pl.knee;
            adj -= self.w.st_hf * over - (self.w.st_hf / 3) * over.min(2);
        }
        let (left, soon) = plan_left(c, pl, pl.vuln_slots);
        let proj = side_max + left;
        adj += pl.w_overcap * (proj - pl.cap).max(0).pow(2);
        // no known garbage hole and garbage has risen (or the root hole is in the well): the new hole is anywhere
        let unk = self.w.st_hc < 0 && c.vrise > 0;
        let unk_sum: i32 = if unk { (0..10).filter(|&x| side(x)).map(|x| h[x as usize] - side_min).sum() } else { 0 };
        adj += pl.hcx_unk * unk_sum;
        if !pl.fire || p.hf < pl.min_hf.max(1) { return (adj, NO_FIRE); }
        let hcx = if unk { 0 } else { crate::features::hole_col_excess_h(h, wl, if self.w.st_hc >= 0 { Some(self.w.st_hc as i32) } else { None }) };
        let hollow = (crate::features::side_holes_from_cols(col, h, wl, self.w.st_g0) - self.w.st_h0).max(0);
        let spawn_h = h[3..=6].iter().copied().max().unwrap_or(0);
        let dz = spawn_h + soon;
        let mut f = sv + adj + pl.fire_hcx * hcx + pl.fire_unk * unk_sum + pl.fire_hollow * hollow + pl.fire_danger * (dz - 15).max(0).pow(2);
        if dz >= 19 { f -= 8000; }
        (adj, f)
    }

    /// Stop value of the root position (NO_FIRE without a firing plan).
    pub fn root_fire(&self) -> i32 {
        let Some(pl) = &self.plan else { return NO_FIRE };
        if !pl.fire { return NO_FIRE; }
        let c = self.root_s;
        let hmax = c.board.height_max();
        let (col, h) = board_cols_heights(&c.board, hmax);
        let mut po = crate::features::Plan::default();
        let sv = static_value_cols(&self.w, &c.board, &h, &col, c.b2b, Self::ts_count(&c), Some(&mut po));
        let cached = if self.w.st_floor && self.w.st_well as i32 == pl.well { Some(po) } else { None };
        self.plan_terms(&c, pl, sv, &h, &col, cached).1
    }

    /// Children of a board whose queue[0] is the piece to play (and queue[1] known if hold empty).
    /// Appends to `out` (cleared first).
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
                let ctx = gc.ctx.as_ref().unwrap();
                fast_gen_piece_ctx(ctx, a, true, moves);
            }
        } }
        // Reuse the column bitboards and top height already computed by `BoardCtx` for this expanded board.
        let (col_p, h_p, parent_top) = match gc.ctx.as_ref() {
            Some(ctx) => (*ctx.cols(), ctx.heights(), ctx.top()),
            None => {
                let top = sb.board.height_max();
                let (c, h) = board_cols_heights(&sb.board, top);
                (c, h, top)
            }
        };
        let plan = self.plan.as_ref();
        // fuel rows before the move (holding a big stack one more piece costs plan.step_risk per row)
        let hf_parent = plan.map_or(0, |pl| crate::features::plan_floor_cols(&sb.board, &col_p, parent_top, Some(pl.well)).hf);
        for m in moves.iter() {
            if crate::rules::lock_out(&m.pl) { continue; } // dead child (lock out)
            let mut c = *sb;
            let (lines, attack, b2b_bonus, pc, rose, alive) = advance_p(&mut c, m, plan);
            if !alive { continue; } // pushed out by rising garbage
            if pc && self.w.no_pc { continue; }
            // useless mini t-spin filter: a zero-line mini while floating above a low stack
            if lines == 0 && m.pl.spin == crate::piece::Spin::Mini {
                let above = crate::piece::CELLS.get(m.pl.piece, m.pl.rot).iter()
                    .all(|&(dx, dy)| m.pl.y as i32 + dy as i32 >= h_p[(m.pl.x as i32 + dx as i32) as usize] as i32);
                if above && h_p.iter().all(|&h| (h as i32) < 18) { continue; }
            }
            // rows above both the parent's top and the piece's top cell are empty
            let ptop = m.pl.y as i32 + crate::piece::CELLS.get(m.pl.piece, m.pl.rot).iter().map(|c| c.1 as i32).max().unwrap() + 1;
            // incremental column bitboards: no line clear and no garbage rise only adds the 4 piece cells
            let (col, h, hmax);
            if lines == 0 && rose == 0 {
                let mut cc = col_p;
                let mut hh = h_p;
                for &(dx, dy) in crate::piece::CELLS.get(m.pl.piece, m.pl.rot) {
                    let cx = m.pl.x as i32 + dx as i32;
                    let cy = m.pl.y as i32 + dy as i32;
                    if cx >= 0 && cx < 10 && cy >= 0 && cy < 40 {
                        cc[cx as usize] |= 1u64 << cy;
                        if hh[cx as usize] < cy + 1 { hh[cx as usize] = cy + 1; }
                    }
                }
                col = cc; h = hh;
                hmax = parent_top.max(ptop).min(40);
            } else {
                hmax = c.board.height_max_from((parent_top.max(ptop) + rose as i32).min(40));
                let (cc, hh) = board_cols_heights(&c.board, hmax);
                col = cc; h = hh;
            }
            // dead child: the sim ends a game only when the spawn area is blocked (movegen::spawn at x=4, y=19..20),
            // so prune on cells in the spawn area (cols 3..=6, rows 19..=21) instead of on the overall height
            // (tall side stacks next to an open 4-wide well are legal)
            if self.w.tall_ok {
                if hmax > 19 && (19..22).any(|y| c.board.rows[y] & 0b0001111000 != 0) { continue; }
                if ptop > 24 { continue; }
            } else if hmax > 22 { continue; } // normal play keeps the old safety margin
            let ticks = m.inputs as i32 + 2 * m.soft_rows as i32;
            let rv = reward(&self.w, lines, m.pl.spin, pc, b2b_bonus, c.ren, ticks, m.pl.piece, hmax);
            let mut plan_slot = crate::features::Plan::default();
            let mut sv = static_value_cols(&self.w, &c.board, &h, &col, c.b2b, Self::ts_count(&c), Some(&mut plan_slot));
            let mut rv = rv;
            let mut fire = NO_FIRE;
            if let Some(pl) = plan {
                rv += pl.step_risk * hf_parent;
                let cached = if self.w.st_floor && self.w.st_well as i32 == pl.well { Some(plan_slot) } else { None };
                let (adj, f) = self.plan_terms(&c, pl, sv, &h, &col, cached);
                sv += adj;
                fire = f;
            }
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
            out.push(Child { mv: *m, key: key_s(&c), sv: sv.max(fire), rv, atk: if lines > 0 { attack as i32 } else { -1 }, fire });
        }
    }

    /// Append `parent` to the node's parent list unless present (order preserved).
    #[inline]
    fn add_parent(&mut self, id: u32, parent: u32) {
        let n = &mut self.nodes[id as usize];
        if n.p_first == NONE { n.p_first = parent; return; }
        if n.p_first == parent { return; }
        if n.p_extra == NONE {
            n.p_extra = self.xparents.len() as u32;
            self.xparents.push(vec![parent]);
            return;
        }
        let x = &mut self.xparents[n.p_extra as usize];
        if !x.contains(&parent) { x.push(parent); }
    }

    fn install(&mut self, parent: u32, depth: u16, list: &[Child], order: &mut Vec<u64>) -> Vec<Edge> {
        // stable sort by (sv + rv) descending == unstable sort by the packed (desc key, original index).
        // The value is mapped with ^ 0x8000_0000 so unsigned order equals signed order, then inverted for
        // descending; the low 32 bits keep the original index, so ties stay in list order exactly.
        order.clear();
        order.extend(list.iter().enumerate().map(|(i, c)| {
            let v = c.sv + c.rv;
            ((!(v as u32 ^ 0x8000_0000)) as u64) << 32 | i as u64
        }));
        order.sort_unstable();
        if self.maps.len() <= depth as usize {
            let cap = if self.nodes.capacity() >= 16384 { 4096 } else { 256 };
            self.maps.push(KeyMap::with_capacity_and_hasher(cap, IdBuild::default()));
        }
        let mut edges = Vec::with_capacity(list.len());
        for &p in order.iter() {
            let c = &list[(p & 0xffff_ffff) as usize];
            let k = c.key;
            let id = match self.maps[depth as usize].entry(k) {
                std::collections::hash_map::Entry::Occupied(o) => *o.get(),
                std::collections::hash_map::Entry::Vacant(v) => {
                    let id = self.nodes.len() as u32;
                    v.insert(id);
                    let mut nd = Node::new(c.sv, depth);
                    nd.fire = c.fire;
                    self.nodes.push(nd);
                    id
                }
            };
            self.add_parent(id, parent);
            edges.push(Edge { mv: c.mv, rv: c.rv, atk: c.atk, child: id });
        }
        edges
    }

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
        let mut gc = std::mem::replace(&mut self.gcache, GenCache { v: Default::default(), valid: 0, ctx: None });
        gc.valid = 0;
        gc.ctx = None;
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
    /// Fast path: `process` is usually called on an edge list the previous backup already left sorted and
    /// without dead edges; then just scan it and compute the max, touching neither `sort_buf` nor the edges.
    fn process(&self, edges: &mut Vec<Edge>, sort_buf: &mut Vec<(Option<(i32, i32)>, Edge)>) -> Option<(i32, i32)> {
        let mut fast = true;
        let mut prev: Option<Option<(i32, i32)>> = None;
        let mut best: Option<(i32, i32)> = None;
        for e in edges.iter() {
            let v = self.edge_val(e);
            if v.is_none() { fast = false; break; }
            if let Some(p) = &prev { if cmp_val(p, &v) == std::cmp::Ordering::Greater { fast = false; break; } }
            prev = Some(v);
            let v = v.unwrap();
            best = Some(match best { None => v, Some(b) => (b.0.max(v.0), b.1.max(v.1)) });
        }
        if fast { return best; }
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
        // StackPlan: the stop value competes with the children; a node whose children are all solved (or dead) is solved
        let fire = self.nodes[id as usize].fire;
        let mut closed = false;
        if self.plan.is_some() && (fire > NO_FIRE || newv.is_some()) {
            closed = match &kids {
                Kids::Known(e) => e.iter().all(|e| self.nodes[e.child as usize].closed),
                Kids::Spec(gs) => gs.iter().all(|(_, e)| e.iter().all(|e| self.nodes[e.child as usize].closed)),
            };
        }
        let newv = if fire > NO_FIRE { Some(match newv { None => (fire, 0), Some(v) => (v.0.max(fire), v.1) }) } else { newv };
        self.sort_buf = sort_buf;
        self.kids[ki as usize] = kids;
        let node = &mut self.nodes[id as usize];
        let cchg = node.closed != closed;
        node.closed = closed;
        let changed = cchg || match newv {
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
        let mut id = 0u32;
        let mut ws = std::mem::take(&mut self.ws_buf);
        let res = loop {
            let node = &self.nodes[id as usize];
            if node.death { break false; }
            if node.kids == NONE { break true; }
            let kids = &self.kids[node.kids as usize];
            let edges: &Vec<Edge> = match kids {
                Kids::Known(e) => e,
                Kids::Spec(gs) => {
                    if gs.is_empty() { break false; }
                    let g = self.rng.below(gs.len() as u32) as usize;
                    let p = gs[g].0;
                    sb.push(p);
                    sb.bag = bag_after_push(sb.bag, p);
                    &gs[g].1
                }
            };
            if edges.is_empty() { break false; }
            // `process` keeps the edges sorted (dead ones dropped), so the minimum is the last live value:
            // no vals copy is needed, and the weights are filled in one pass.
            let minv = edges.iter().rev().find_map(|e| self.edge_val(e)).map(|v| v.0);
            let Some(minv) = minv else { break false };
            ws.clear();
            ws.extend(edges.iter().enumerate().map(|(i, e)| match self.edge_val(e) {
                None => 0,
                Some(_) if self.nodes[e.child as usize].closed => 0,
                Some(v) => div_rank((v.0 - minv) as i64 + 10, i),
            }));
            let tot: u64 = ws.iter().sum();
            if tot == 0 { break false; }
            let mut r = self.rng.next_u64() % tot;
            let mut k = 0;
            for (i, wv) in ws.iter().enumerate() { if r < *wv { k = i; break; } r -= wv; }
            let e = edges[k];
            advance_p(&mut sb, &e.mv, self.plan.as_ref());
            id = e.child;
        };
        self.ws_buf = ws;
        if res { self.expand(id, &sb); }
        res
    }

    pub fn node_count(&self) -> usize { self.nodes.len() }

    /// Keep the tree for the next decision: the move `mv` was played from the root and `new_root` is the real
    /// position now (one more piece revealed at the end of the queue). Keeps the subtree under that move;
    /// chance nodes whose piece is now known become plain nodes for it; values, keys and parent links are
    /// rebuilt for the new root. Returns false (tree unusable, caller searches fresh) when the real position
    /// is not the one this move leads to (garbage rose, another bot played, ...).
    pub fn reroot(&mut self, mv: &Move, new_root: SB, w: StdW) -> bool {
        if self.plan.is_some() { return false; } // the garbage schedule changes every move: search fresh
        let k0 = self.nodes[0].kids;
        if k0 == NONE { return false; }
        let child = match &self.kids[k0 as usize] {
            Kids::Known(edges) => match edges.iter().find(|e| e.mv == *mv) { Some(e) => e.child, None => return false },
            Kids::Spec(_) => return false,
        };
        if self.nodes[child as usize].death { return false; }
        let mut pred = self.root.clone();
        advance(&mut pred, mv);
        let nq = pred.queue.len();
        if new_root.board != pred.board || new_root.hold != pred.hold || new_root.b2b != pred.b2b || new_root.ren != pred.ren
            || new_root.queue.len() != nq + 1 || new_root.queue[..nq] != pred.queue[..]
            || new_root.bag != bag_after_push(pred.bag, new_root.queue[nq]) || new_root.queue.len() >= QN { return false; }
        // breadth-first from the child with the real states (depth grows by one per edge, so parents come first)
        let need_spec = |s: &S| s.qlen == 0 || (s.hold.is_none() && s.qlen < 2);
        let n_old = self.nodes.len();
        let mut remap = vec![NONE; n_old];
        let mut order: Vec<u32> = vec![child];
        let mut states: Vec<S> = vec![S::from_sb(&new_root)];
        remap[child as usize] = 0;
        let mut new_kids: Vec<Option<Kids>> = Vec::new();
        let mut i = 0;
        while i < order.len() {
            let old = order[i];
            let s = states[i];
            let ki = self.nodes[old as usize].kids;
            let mut visit = |cid: u32, c: S, order: &mut Vec<u32>, states: &mut Vec<S>| -> u32 {
                if remap[cid as usize] == NONE { remap[cid as usize] = order.len() as u32; order.push(cid); states.push(c); }
                remap[cid as usize]
            };
            let nk = if ki == NONE { None } else {
                match &self.kids[ki as usize] {
                    Kids::Known(es) => Some(Kids::Known(es.iter().map(|e| { let mut c = s; advance_s(&mut c, &e.mv); Edge { child: visit(e.child, c, &mut order, &mut states), ..*e } }).collect())),
                    Kids::Spec(gs) if need_spec(&s) => Some(Kids::Spec(gs.iter().map(|(p, es)| {
                        let mut c0 = s; c0.push(*p); c0.bag = bag_after_push(s.bag, *p);
                        (*p, es.iter().map(|e| { let mut c = c0; advance_s(&mut c, &e.mv); Edge { child: visit(e.child, c, &mut order, &mut states), ..*e } }).collect())
                    }).collect())),
                    Kids::Spec(gs) => {
                        // the piece this chance node guessed is now known: keep only its group
                        let known = s.q[s.qlen as usize - 1];
                        gs.iter().find(|(p, _)| *p == known).map(|(_, es)| Kids::Known(es.iter().map(|e| {
                            let mut c = s; advance_s(&mut c, &e.mv); Edge { child: visit(e.child, c, &mut order, &mut states), ..*e } }).collect()))
                    }
                }
            };
            new_kids.push(nk);
            i += 1;
        }
        let cd = self.nodes[child as usize].depth;
        let mut nodes: Vec<Node> = Vec::with_capacity(order.len().max(1 << 16));
        let mut kids: Vec<Kids> = Vec::with_capacity(order.len());
        let mut depth_counts: Vec<u32> = Vec::new();
        for (j, &old) in order.iter().enumerate() {
            let o = &self.nodes[old as usize];
            let mut n = Node::new(o.val, o.depth - cd);
            n.spike = o.spike; n.death = o.death;
            if let Some(k) = new_kids[j].take() { n.kids = kids.len() as u32; kids.push(k); }
            let d = n.depth as usize;
            if depth_counts.len() <= d { depth_counts.resize(d + 1, 0); }
            depth_counts[d] += 1;
            nodes.push(n);
        }
        // exact per-depth capacity: rebuilding the key maps never rehashes
        let mut maps: Vec<KeyMap> = (0..depth_counts.len()).map(|d| {
            if d == 0 { KeyMap::default() } else { KeyMap::with_capacity_and_hasher(depth_counts[d] as usize, IdBuild::default()) }
        }).collect();
        for j in 1..nodes.len() {
            let d = nodes[j].depth as usize;
            maps[d].insert(key_s(&states[j]), j as u32);
        }
        self.nodes = nodes; self.kids = kids; self.maps = maps; self.xparents.clear();
        // parent links straight from the new kids lists (no temporary Vec<(child, parent)>)
        let kids_local = std::mem::take(&mut self.kids);
        for j in 0..self.nodes.len() {
            let ki = self.nodes[j].kids;
            if ki == NONE { continue; }
            match &kids_local[ki as usize] {
                Kids::Known(es) => for e in es { self.add_parent(e.child, j as u32); },
                Kids::Spec(gs) => for (_, es) in gs { for e in es { self.add_parent(e.child, j as u32); } },
            }
        }
        self.kids = kids_local;
        // values bottom-up (children before parents), with the known pieces; leaves have no value to derive
        for j in (0..self.nodes.len()).rev() {
            if self.nodes[j].kids != NONE { self.recompute(j as u32); }
        }
        self.root_s = S::from_sb(&new_root);
        self.root = new_root;
        self.w = w;
        true
    }

    /// Non-destructive [`CcSearch::reroot`]: constructs the re-rooted search directly from `&self`
    /// without cloning the full retained DAG (zero clone of `self.nodes`/`self.kids`/`self.maps`).
    /// Preserves `self.rng` and `self.nn` identically to [`CcSearch::reroot`].
    pub fn reroot_cloned(&self, mv: &Move, new_root: SB, w: StdW) -> Option<CcSearch> {
        if self.plan.is_some() { return None; }
        let k0 = self.nodes[0].kids;
        if k0 == NONE { return None; }
        let child = match &self.kids[k0 as usize] {
            Kids::Known(edges) => match edges.iter().find(|e| e.mv == *mv) { Some(e) => e.child, None => return None },
            Kids::Spec(_) => return None,
        };
        if self.nodes[child as usize].death { return None; }
        let mut pred = self.root.clone();
        advance(&mut pred, mv);
        let nq = pred.queue.len();
        if new_root.board != pred.board || new_root.hold != pred.hold || new_root.b2b != pred.b2b || new_root.ren != pred.ren
            || new_root.queue.len() != nq + 1 || new_root.queue[..nq] != pred.queue[..]
            || new_root.bag != bag_after_push(pred.bag, new_root.queue[nq]) || new_root.queue.len() >= QN { return None; }
        let need_spec = |s: &S| s.qlen == 0 || (s.hold.is_none() && s.qlen < 2);
        let n_old = self.nodes.len();
        let mut remap = vec![NONE; n_old];
        let mut order: Vec<u32> = vec![child];
        let mut states: Vec<S> = vec![S::from_sb(&new_root)];
        remap[child as usize] = 0;
        let mut new_kids: Vec<Option<Kids>> = Vec::new();
        let mut i = 0;
        while i < order.len() {
            let old = order[i];
            let s = states[i];
            let ki = self.nodes[old as usize].kids;
            let mut visit = |cid: u32, c: S, order: &mut Vec<u32>, states: &mut Vec<S>| -> u32 {
                if remap[cid as usize] == NONE { remap[cid as usize] = order.len() as u32; order.push(cid); states.push(c); }
                remap[cid as usize]
            };
            let nk = if ki == NONE { None } else {
                match &self.kids[ki as usize] {
                    Kids::Known(es) => Some(Kids::Known(es.iter().map(|e| { let mut c = s; advance_s(&mut c, &e.mv); Edge { child: visit(e.child, c, &mut order, &mut states), ..*e } }).collect())),
                    Kids::Spec(gs) if need_spec(&s) => Some(Kids::Spec(gs.iter().map(|(p, es)| {
                        let mut c0 = s; c0.push(*p); c0.bag = bag_after_push(s.bag, *p);
                        (*p, es.iter().map(|e| { let mut c = c0; advance_s(&mut c, &e.mv); Edge { child: visit(e.child, c, &mut order, &mut states), ..*e } }).collect())
                    }).collect())),
                    Kids::Spec(gs) => {
                        let known = s.q[s.qlen as usize - 1];
                        gs.iter().find(|(p, _)| *p == known).map(|(_, es)| Kids::Known(es.iter().map(|e| {
                            let mut c = s; advance_s(&mut c, &e.mv); Edge { child: visit(e.child, c, &mut order, &mut states), ..*e } }).collect()))
                    }
                }
            };
            new_kids.push(nk);
            i += 1;
        }
        let cd = self.nodes[child as usize].depth;
        let mut nodes: Vec<Node> = Vec::with_capacity(order.len().max(1 << 16));
        let mut kids: Vec<Kids> = Vec::with_capacity(order.len());
        let mut depth_counts: Vec<u32> = Vec::new();
        for (j, &old) in order.iter().enumerate() {
            let o = &self.nodes[old as usize];
            let mut n = Node::new(o.val, o.depth - cd);
            n.spike = o.spike; n.death = o.death;
            if let Some(k) = new_kids[j].take() { n.kids = kids.len() as u32; kids.push(k); }
            let d = n.depth as usize;
            if depth_counts.len() <= d { depth_counts.resize(d + 1, 0); }
            depth_counts[d] += 1;
            nodes.push(n);
        }
        let mut maps: Vec<KeyMap> = (0..depth_counts.len()).map(|d| {
            if d == 0 { KeyMap::default() } else { KeyMap::with_capacity_and_hasher(depth_counts[d] as usize, IdBuild::default()) }
        }).collect();
        for j in 1..nodes.len() {
            let d = nodes[j].depth as usize;
            maps[d].insert(key_s(&states[j]), j as u32);
        }
        let root_s = S::from_sb(&new_root);
        let mut built = CcSearch {
            nodes,
            kids: Vec::new(),
            xparents: Vec::new(),
            maps,
            root: new_root,
            root_s,
            w,
            rng: self.rng.clone(),
            nn: self.nn.clone(),
            moves: Vec::with_capacity(160),
            gcache: GenCache::new(),
            kids_buf: Vec::with_capacity(160),
            order: Vec::with_capacity(160),
            sort_buf: Vec::new(),
            cur_buf: Vec::new(),
            next_buf: Vec::new(),
            ws_buf: Vec::new(),
            plan: None,
        };
        for j in 0..built.nodes.len() {
            let ki = built.nodes[j].kids;
            if ki == NONE { continue; }
            match &kids[ki as usize] {
                Kids::Known(es) => for e in es { built.add_parent(e.child, j as u32); },
                Kids::Spec(gs) => for (_, es) in gs { for e in es { built.add_parent(e.child, j as u32); } },
            }
        }
        built.kids = kids;
        for j in (0..built.nodes.len()).rev() {
            if built.nodes[j].kids != NONE { built.recompute(j as u32); }
        }
        Some(built)
    }

    /// Candidates best-first: (move, value, spike, attack, board after).
    pub fn candidates(&self) -> Vec<(Move, i32, i32, i32, Board)> {
        let mut out = Vec::new();
        let k0 = self.nodes[0].kids;
        if let Some(Kids::Known(edges)) = if k0 == NONE { None } else { Some(&self.kids[k0 as usize]) } {
            for e in edges {
                if let Some(v) = self.edge_val(e) {
                    let mut sb = self.root.clone();
                    advance(&mut sb, &e.mv);
                    out.push((e.mv, v.0, v.1, e.atk, sb.board));
                }
            }
        }
        out
    }

    /// The principal line: best live root move, then the best known child while the pieces are known.
    pub fn pv_moves(&self) -> Vec<Move> {
        let mut out = Vec::new();
        let mut node = 0u32;
        loop {
            let k = self.nodes[node as usize].kids;
            if k == NONE { break; }
            let Kids::Known(es) = &self.kids[k as usize] else { break };
            let Some(b) = es.iter().filter(|e| self.edge_val(e).is_some()).max_by_key(|e| self.edge_val(e).unwrap().0) else { break };
            out.push(b.mv);
            node = b.child;
        }
        out
    }

    /// The board at the end of the best line after root move `mv`, following the best known child while the
    /// pieces are known (stops at the first unknown piece). None = `mv` is not a live root edge.
    pub fn pv_board(&self, mv: &Move) -> Option<Board> {
        let k0 = self.nodes[0].kids;
        let Some(Kids::Known(edges)) = (if k0 == NONE { None } else { Some(&self.kids[k0 as usize]) }) else { return None };
        let e = edges.iter().find(|e| e.mv == *mv && self.edge_val(e).is_some())?;
        let mut sb = self.root.clone();
        advance(&mut sb, &e.mv);
        let mut node = e.child;
        loop {
            let k = self.nodes[node as usize].kids;
            if k == NONE { break; }
            let Kids::Known(es) = &self.kids[k as usize] else { break };
            let Some(b) = es.iter().filter(|e| self.edge_val(e).is_some()).max_by_key(|e| self.edge_val(e).unwrap().0) else { break };
            advance(&mut sb, &b.mv);
            node = b.child;
        }
        Some(sb.board)
    }
}

/// Root-only REN look-ahead: for the top `k` candidates add `wr * expected REN attack` after the move
/// (virtual-next rollouts, deterministic per position) and re-sort them. Others stay behind in order.
pub fn rerank_ren(cands: &mut Vec<(Move, i32, i32, i32, Board)>, root: &SB, wr: i32, k: usize, samples: usize) {
    let k = k.min(cands.len());
    if k < 2 { return; }
    let mut scored: Vec<(i64, usize)> = (0..k).map(|i| {
        let mut sb = root.clone();
        advance(&mut sb, &cands[i].0);
        let bonus = if sb.queue.is_empty() { 0.0 } else {
            crate::ren::ren_expect_det(&sb.board, sb.queue[0], &sb.queue[1..], sb.hold, sb.ren, sb.b2b, sb.bag, samples).1
        };
        (cands[i].1 as i64 + (wr as f32 * bonus).round() as i64, i)
    }).collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let top: Vec<_> = scored.iter().map(|&(_, i)| cands[i].clone()).collect();
    for (i, c) in top.into_iter().enumerate() { cands[i] = c; }
}

#[derive(Clone)]
pub struct CcStyleBot { pub nodes: usize, pub w: StdW, pub seed: u64, pub label: String, pub mlp: Option<std::sync::Arc<crate::nn::Mlp>>, pub nn_scale: f32,
    /// V3_REUSE=1: the tree of the last decision and the move played (kept for the next decision)
    pub keep: Option<Box<(CcSearch, Move)>>, pub reuse: bool,
    /// V3_STRICT stacker: the move just chosen has no clean best line (hollow / garbage-hole column) within the known pieces
    pub strict_fail: bool,
    /// V3_PLAN stacker: garbage schedule + stop value for the next decision (set by the caller before choose),
    /// and the answer: the root's stop value beats every move (or no move survives) -> fire now
    pub plan: Option<StackPlan>, pub fire_now: bool,
    /// V3_PLAN diagnostics of the last decision: (moves that survive, root stop value, best move value)
    pub pdiag: (u32, i32, i32) }

impl CcStyleBot { pub fn new(nodes: usize) -> CcStyleBot { CcStyleBot { nodes, w: StdW::default(), seed: 7, label: format!("own{}k", nodes / 1000), mlp: None, nn_scale: 100.0, keep: None, reuse: reuse_on(), strict_fail: false, plan: None, fire_now: false, pdiag: (0, 0, 0) } } }

fn reuse_check() -> bool {
    static R: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *R.get_or_init(|| crate::cfg::var("V3_REUSE_CHECK").is_ok())
}
fn reuse_on() -> bool {
    static R: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *R.get_or_init(|| crate::cfg::var("V3_REUSE").map_or(false, |x| x == "1"))
}

pub fn root_from_view(v: &View) -> SB {
    let me = v.me;
    let mut queue = vec![me.current];
    queue.extend_from_slice(&me.queue);
    // remaining pieces of the current bag after the last known piece
    let k = me.seen.len() % 7;
    let bag = if k == 0 { 0 } else {
        let mut m = 127u8;
        for p in &me.seen[me.seen.len() - k..] { m &= !(1 << *p as u8); }
        m
    };
    SB { board: me.board, queue, hold: me.hold, b2b: me.b2b, ren: me.ren, bag, inc: me.total_incoming() }
}

impl Bot for CcStyleBot {
    fn box_clone(&self) -> Box<dyn Bot> { Box::new(self.clone()) }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> { Some(self) }
    fn name(&self) -> String { self.label.clone() }
    fn seed_game(&mut self, seed: u64) { self.seed = seed; self.keep = None; }
    fn reset(&mut self) { self.keep = None; }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let m = self.choose_inner(v);
        match (m, self.keep.as_mut()) { (Some(mv), Some(k)) => k.1 = mv, _ => self.keep = None }
        m
    }
}

/// A Normal-play search prepared, but not started, for the speculative multi-worker path.
pub struct NormalSpec {
    pub s: CcSearch,
    pub fails: u32,
    pub target_nodes: usize,
    pub next_seed: u64,
    pub w: StdW,
    pub plan: Option<StackPlan>,
}

impl CcStyleBot {
    /// Setup half of `choose_inner`, without mutating `self` (uses zero-clone `reroot_cloned`).
    fn prepare_search_nonmut(&self, v: &View) -> CcSearch {
        let next_seed = self.seed.wrapping_add(1);
        let mut w = self.w.clone();
        let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
        w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
        let root = root_from_view(v);
        let plan = self.plan.clone();
        let kept = if plan.is_some() { None } else {
            self.keep.as_ref().and_then(|b| { let (s, mv) = &**b; s.reroot_cloned(mv, root.clone(), w.clone()) })
        };
        if crate::cfg::var("V3_REUSE_DBG").is_ok() { eprintln!("REUSE {} kept {}", self.label, kept.as_ref().map_or(0, |s| s.node_count())); }
        let mut s = kept.unwrap_or_else(|| CcSearch::new_with_cap(root, w, next_seed, self.nodes.min(1 << 17)));
        s.plan = plan;
        if let Some(m) = &self.mlp {
            let opp = crate::features::side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
            s.nn = Some(NnCtx { mlp: m.clone(), scale: self.nn_scale, opp, root_pending: v.me.pending });
        }
        s
    }

    /// Prepare a Normal search for the speculative path. `self` is not modified.
    pub fn spec_begin(&self, v: &View) -> NormalSpec {
        let s = self.prepare_search_nonmut(v);
        NormalSpec { target_nodes: self.nodes, next_seed: self.seed.wrapping_add(1), w: s.w.clone(), plan: self.plan.clone(), s, fails: 0 }
    }

    /// Advance a speculative search by at most `max_steps` expansions. Returns true while work remains.
    pub fn spec_step(spec: &mut NormalSpec, max_steps: u32) -> bool {
        let mut steps = 0u32;
        while spec.s.node_count() < spec.target_nodes && spec.fails < 200 {
            if steps >= max_steps { return true; }
            if spec.s.think_once() { spec.fails = 0 } else { spec.fails += 1; }
            steps += 1;
        }
        false
    }

    /// Complete a speculative search and apply the exact `choose` tail.
    pub fn spec_finish(&mut self, v: &View, mut spec: NormalSpec) -> Option<Move> {
        self.seed = spec.next_seed;
        let (target, mut fails) = (spec.target_nodes, spec.fails);
        while spec.s.node_count() < target && fails < 200 { if spec.s.think_once() { fails = 0 } else { fails += 1; } }
        let m = self.finish_search(v, spec.s);
        match (m, self.keep.as_mut()) { (Some(mv), Some(k)) => k.1 = mv, _ => self.keep = None }
        m
    }

    fn choose_inner(&mut self, v: &View) -> Option<Move> {
        self.seed = self.seed.wrapping_add(1);
        let mut w = self.w.clone();
        let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
        w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
        let kept = self.keep.take().and_then(|b| { let (mut s, mv) = *b; if s.reroot(&mv, root_from_view(v), w.clone()) { Some(s) } else { None } });
        if crate::cfg::var("V3_REUSE_DBG").is_ok() { eprintln!("REUSE {} kept {}", self.label, kept.as_ref().map_or(0, |s| s.node_count())); }
        let kept = if self.plan.is_some() { None } else { kept };
        let mut s = kept.unwrap_or_else(|| CcSearch::new_with_cap(root_from_view(v), w, self.seed, self.nodes.min(1 << 17)));
        s.plan = self.plan.clone();
        if let Some(m) = &self.mlp {
            let opp = crate::features::side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
            s.nn = Some(NnCtx { mlp: m.clone(), scale: self.nn_scale, opp, root_pending: v.me.pending });
        }
        let mut fails = 0;
        while s.node_count() < self.nodes && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
        self.finish_search(v, s)
    }

    fn finish_search(&mut self, v: &View, s: CcSearch) -> Option<Move> {
        self.fire_now = false;
        let mut cands = s.candidates();
        if self.plan.as_ref().map_or(false, |p| p.fire) {
            // fire when stopping here is worth at least the best move (dead moves are gone already)
            let rf = s.root_fire();
            self.fire_now = cands.is_empty() || (rf > NO_FIRE && rf >= cands[0].1);
            self.pdiag = (cands.len() as u32, rf, cands.first().map_or(NO_FIRE, |c| c.1));
            if crate::cfg::var("V3_PLANDBG").is_ok() { eprintln!("PLAN root_fire {} best {:?} fire {} ev {:?}", rf, cands.first().map(|c| c.1), self.fire_now, self.plan.as_ref().map(|p| p.ev.clone())); }
        }
        if self.plan.is_some() {
            // the plan's search already saw the garbage rise and the hollows: take its best move as it is
            self.keep = None;
            return cands.first().map(|c| c.0);
        }
        self.strict_fail = false;
        let strict = self.w.st_floor && crate::cfg::var("V3_STRICT").map_or(false, |x| x == "1");
        let pvs: Vec<(Move, Board)> = if strict { cands.iter().map(|c| (c.0, s.pv_board(&c.0).unwrap_or(c.4))).collect() } else { Vec::new() };
        self.keep = if self.reuse { cands.first().map(|c| Box::new((s, c.0))) } else { None };
        if cands.is_empty() && !self.w.tall_ok {
            // every move was pruned by the height-22 safety margin, but the sim only ends the game when the
            // spawn area is blocked: search again with the sim's rule instead of giving up
            let mut b = CcStyleBot { nodes: self.nodes, w: self.w.clone(), seed: self.seed, label: self.label.clone(), mlp: self.mlp.clone(), nn_scale: self.nn_scale, keep: None, reuse: self.reuse, strict_fail: false, plan: None, fire_now: false, pdiag: (0, 0, 0) };
            b.w.tall_ok = true;
            return b.choose(v);
        }
        if cands.is_empty() { return None; }
        if self.w.ren_root != 0 { rerank_ren(&mut cands, &root_from_view(v), self.w.ren_root, self.w.ren_k as usize, 8); }
        if self.w.st_floor {
            // forced stacker: moves that add a hole or put cells in the well above the seed go last
            let well = if self.w.st_well >= 0 { Some(self.w.st_well as i32) } else { None };
            let b0 = v.me.board;
            let hf = crate::cfg::var("V3_HOLEFLOOR").map_or(false, |x| x == "1");
            let wl = well.unwrap_or(3);
            let holes = |b: &Board| if hf { crate::features::side_holes_above_floor(b, wl) } else { crate::eval::board_features(b).holes };
            let (h0, i0) = (holes(&b0), crate::features::plan_floor(&b0, 4, well).intrude);
            let tmp_ok = self.w.st_hollow != 0 && crate::cfg::var("V3_TMPOK").map_or(true, |x| x != "0");
            let bad = |b: &Board| (!tmp_ok && holes(b) > h0) || crate::features::plan_floor(b, 4, well).intrude > i0;
            // V3_WELLFIRST=1: keeping the REN well open comes first: a move that adds cells to the well columns above
            // the root well floor (other than making a clean 3/6-cell seed) is worse than any side hole
            let wellfirst = crate::cfg::var("V3_WELLFIRST").map_or(false, |x| x == "1");
            let wf0 = crate::features::well_floor(&b0, wl) as usize;
            let wmask: u16 = 0b1111 << wl;
            let wc = |b: &Board| (wf0..40).map(|y| (b.rows[y] & wmask).count_ones() as i32).sum::<i32>();
            let wc0 = wc(&b0);
            let fills = |b: &Board| { if !wellfirst { return false; } let c = wc(b); if c <= wc0 { return false; }
                let p = crate::features::plan_floor(b, 4, Some(wl)); !((p.seeds == 3 || p.seeds == 6) && c == p.seeds) };
            let bad = |b: &Board| fills(b) || bad(b);
            // V3_STRICT=1: moves that make a hollow or raise the garbage-hole column above the lowest side column go last
            // judged on the end of each move's best line (temporary overhangs that the search fills again are fine)
            let pv = |m: &Move| pvs.iter().find(|p| p.0 == *m).map(|p| p.1);
            let hc = crate::features::garbage_hole(&b0, v.me.gmask, wl);
            let sbad = |c: &(Move, i32, i32, i32, Board)| strict && crate::features::strict_bad(&b0, &pv(&c.0).unwrap_or(c.4), wl, hc);
            cands.sort_by_key(|c| (sbad(c), fills(&c.4), bad(&c.4)));
            self.strict_fail = strict && cands.first().map_or(false, |c| sbad(c));
            if self.w.st_ren != 0 {
                // rerank the best clean moves by how long a REN started right after them would run
                let k = cands.iter().take(self.w.st_ren_k as usize).take_while(|c| !bad(&c.4)).count();
                if k >= 2 {
                    let root = root_from_view(v);
                    let well = if self.w.st_well >= 0 { Some(self.w.st_well as i32) } else { Some(3) };
                    let mut sc: Vec<(i64, usize)> = (0..k).map(|i| {
                        let mut sb = root.clone();
                        advance(&mut sb, &cands[i].0);
                        let e = crate::ren::start_best(&sb.board, &sb.queue, sb.hold, sb.b2b, -1, sb.bag, well, 0.3, 6, 0x5eed ^ i as u64).map_or(0.0, |b| b.0);
                        (cands[i].1 as i64 + (self.w.st_ren as f32 * e).round() as i64, i)
                    }).collect();
                    sc.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                    let top: Vec<_> = sc.iter().map(|&(_, i)| cands[i].clone()).collect();
                    for (i, c) in top.into_iter().enumerate() { cands[i] = c; }
                }
            }
            if crate::cfg::var("V3_FDBG").is_ok() {
                let nb = cands.iter().filter(|c| bad(&c.4)).count();
                eprintln!("FILTER piece# {} cands {} bad {} holes0 {} intr0 {} first bad? {} well {:?} first {:?} h {} i {}", v.me.pieces + 1, cands.len(), nb, h0, i0, cands.first().map_or(false, |c| bad(&c.4)), well, cands[0].0.pl, crate::eval::board_features(&cands[0].4).holes, crate::features::plan_floor(&cands[0].4, 4, well).intrude);
            }
        }
        let incoming = v.me.total_incoming() as i32;
        let mut backup: Option<&(Move, i32, i32, i32, Board)> = None;
        for c in &cands {
            if incoming == 0 { return Some(c.0); }
            let h = c.4.heights();
            let sent = c.3.max(0);
            if (3..=5).all(|x| incoming - sent + h[x] <= 20) { return Some(c.0); }
            if backup.map_or(true, |b| b.2 < c.2) { backup = Some(c); }
        }
        backup.map(|c| c.0)
    }
}

#[cfg(test)]
mod key_tests {
    use super::*;
    #[test]
    fn fast_key_is_collision_free() {
        // 200,000 random states (boards, queues of every length, hold, bag, b2b, ren, plan clock):
        // the fast 64-bit key must be injective over all of them.
        let mut rng = Rng::new(5);
        let mut seen: std::collections::HashMap<u64, usize> = std::collections::HashMap::with_capacity(200_000);
        let mut states: Vec<S> = Vec::with_capacity(200_000);
        for _ in 0..200_000 {
            let mut st = S { board: Board::default(), q: [Piece::I; QN], qlen: 1 + rng.below(QN as u32 - 1) as u8, hold: None, b2b: rng.below(2) == 1,
                             ren: rng.below(13) as i32 - 1, bag: rng.below(128) as u8, inc: 0, clean: true,
                             slots: 0, ev_i: 0, ev_rem: 0, vrise: 0 };
            for y in 0..1 + rng.below(20) as usize { st.board.rows[y] = rng.next_u64() as u16 & crate::board::FULL; }
            for i in 0..QN { st.q[i] = ALL_PIECES[rng.below(7) as usize]; }
            if rng.below(3) > 0 { st.hold = Some(ALL_PIECES[rng.below(7) as usize]); }
            if rng.below(4) == 0 { st.slots = rng.below(32) as u8; st.ev_i = rng.below(8) as u8; st.ev_rem = rng.below(8) as u8; st.vrise = rng.below(41) as u8; }
            for i in 0..QN { st.q[i] = ALL_PIECES[rng.below(7) as usize]; }
            if rng.below(3) > 0 { st.hold = Some(ALL_PIECES[rng.below(7) as usize]); }
            if rng.below(4) == 0 { st.slots = rng.below(32) as u8; st.ev_i = rng.below(8) as u8; st.ev_rem = rng.below(8) as u8; st.vrise = rng.below(41) as u8; }
            let k = key_s(&st);
            if let Some(&p) = seen.get(&k) {
                let a = &states[p];
                let same = a.board.rows == st.board.rows && a.hold == st.hold && a.qlen == st.qlen
                    && a.q[..a.qlen as usize] == st.q[..st.qlen as usize] && a.bag == st.bag && a.b2b == st.b2b
                    && a.ren.min(12) == st.ren.min(12) && (a.slots, a.ev_i, a.ev_rem, a.vrise) == (st.slots, st.ev_i, st.ev_rem, st.vrise);
                panic!("key_s collision at {}: same_state={} qlen {} vs {} bag {} vs {} b2b {} vs {} ren {} vs {} clock {:?} vs {:?} rows_eq {}",
                    states.len(), same, a.qlen, st.qlen, a.bag, st.bag, a.b2b, st.b2b, a.ren, st.ren,
                    (a.slots, a.ev_i, a.ev_rem, a.vrise), (st.slots, st.ev_i, st.ev_rem, st.vrise), a.board.rows == st.board.rows);
            }
            seen.insert(k, states.len());
            states.push(st);
        }
        assert_eq!(seen.len(), 200_000);
    }

    #[test]
    fn div_tbl_is_exact() {
        // Every rank i < 256 and d from 0 to 2e9: the reciprocal must equal the original integer division.
        let mut rng = Rng::new(9);
        for i in 0..256usize {
            let m = i as i64 * i as i64 + 1;
            for d in [0i64, 1, 2, 10, 11, 100, 1_000, 1 << 20, 1 << 31, 2_000_000_000] {
                assert_eq!(div_rank(d, i), (d * d / m) as u64, "i {i} d {d}");
            }
            for _ in 0..20_000 { let d = (rng.next_u64() % 2_000_000_001) as i64; assert_eq!(div_rank(d, i), (d * d / m) as u64, "i {i} d {d}"); }
        }
        // i >= 256 falls back to the real division
        for i in [256usize, 257, 1000] { let m = i as i64 * i as i64 + 1; for d in [0i64, 12345, 2_000_000_000] { assert_eq!(div_rank(d, i), (d * d / m) as u64); } }
    }

    #[test]
    fn packed_sort_key_matches_reverse_tuple() {
        // The u64 packing inside `install` must order exactly like (Reverse(sv + rv), index).
        let vals = [i32::MIN, i32::MIN + 1, -65536, -1000, -1, 0, 1, 7, 65536, i32::MAX - 1, i32::MAX];
        let pack = |v: i32, i: u32| ((!(v as u32 ^ 0x8000_0000)) as u64) << 32 | i as u64;
        let mut pairs: Vec<(i32, u32)> = Vec::new();
        let mut idx = 0u32;
        for &a in vals.iter() { for &b in vals.iter() { pairs.push((a.wrapping_add(b), idx)); idx += 1; } }
        let mut expect = pairs.clone();
        expect.sort_by_key(|&(v, i)| (std::cmp::Reverse(v), i));
        let key_of: std::collections::HashMap<u64, u64> = pairs.iter().map(|&(v, i)| (pack(v, i), i as u64)).collect();
        let mut packed: Vec<u64> = pairs.iter().map(|&(v, i)| pack(v, i)).collect();
        packed.sort_unstable();
        let got: Vec<u64> = packed.iter().map(|p| key_of[p]).collect();
        let want: Vec<u64> = expect.iter().map(|&(_, i)| i as u64).collect();
        assert_eq!(got, want);
        // spot checks: the packed order is descending by value (i32::MAX sorts first)
        assert!(pack(1, 0) < pack(0, 0));
        assert!(pack(0, 0) < pack(-1, 0));
        assert!(pack(-1, 0) < pack(i32::MIN, 0));
        assert!(pack(5, 0) < pack(5, 1));
    }

    #[test]
    fn key_distinguishes_every_field() {
        // equal states -> equal key; any single differing field -> different key (this also covers
        // hold None vs Some(I), which the old byte stream distinguished by its longer encoding).
        let base = S { board: Board::default(), q: [Piece::I; QN], qlen: 3, hold: None, b2b: false,
                       ren: -1, bag: 0, inc: 0, clean: true, slots: 0, ev_i: 0, ev_rem: 0, vrise: 0 };
        assert_eq!(key_s(&base), key_s(&base));
        let mut m = base;
        m.board.rows[0] = 1;
        assert_ne!(key_s(&base), key_s(&m));
        let mut m = base;
        m.hold = Some(Piece::I);
        assert_ne!(key_s(&base), key_s(&m));
        let mut m = base;
        m.qlen = 4;
        assert_ne!(key_s(&base), key_s(&m));
        let mut m = base;
        m.q[2] = Piece::O;
        assert_ne!(key_s(&base), key_s(&m));
        let mut m = base;
        m.bag = 1;
        assert_ne!(key_s(&base), key_s(&m));
        let mut m = base;
        m.b2b = true;
        assert_ne!(key_s(&base), key_s(&m));
        let mut m = base;
        m.ren = 0;
        assert_ne!(key_s(&base), key_s(&m));
        for f in 0..4 {
            let mut m = base;
            match f { 0 => m.slots = 1, 1 => m.ev_i = 1, 2 => m.ev_rem = 1, _ => m.vrise = 1 }
            assert_ne!(key_s(&base), key_s(&m));
        }
        let _ = key_s_ref(&base);
    }
}
