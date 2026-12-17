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

#[derive(Clone)]
pub struct SB { pub board: Board, pub queue: Vec<Piece>, pub hold: Option<Piece>, pub b2b: bool, pub ren: i32, pub bag: u8, pub inc: u32 }

/// Current-piece state for a root-restricted search: the piece is already at `(x, y, rot)` in
/// v3core coordinates instead of at spawn (after an interrupted stall route). The root's first-ply
/// moves are generated with [`crate::movegen::gen_piece_from`]. `already_held` = HOLD was already
/// used for this piece (no hold alternative is generated at the root).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootState { pub x: i32, pub y: i32, pub rot: u8, pub already_held: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edge { mv: Move, rv: i32, atk: i32, child: u32 }

/// Half-open slice of the flat `edge_pool` arena: `edge_pool[start .. start + len]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EdgeRange { start: u32, len: u16 }

/// Children of one node. Nothing is heap-allocated per node: the edges live in the flat `edge_pool`
/// arena, and `Spec` names a run of `len` `(Piece, EdgeRange)` groups in `spec_pool` (one per piece of
/// the bag). `process` only ever shrinks a list (drops dead tail edges) and sorts in place, so a range
/// into an append-only arena is enough for `install`, `process`, `recompute`, `think_once` and `backup`.
#[derive(Clone, Copy)]
enum Kids { Known(EdgeRange), Spec { start: u32, len: u8 } }

const EMPTY_VAL: u32 = u32::MAX;

/// Flat power-of-two linear-probing map `u64 -> u32` for the per-depth transposition tables.
/// Entries are only ever inserted, never removed, so `u32::MAX` is a safe empty sentinel (any key,
/// including 0, is valid). `key_s` already ends with an avalanche mix, so the low bits index well and
/// no extra hashing is needed. Grows at a load factor of 2/3.
#[derive(Clone)]
struct FastKeyMap { keys: Vec<u64>, vals: Vec<u32>, mask: usize, len: usize }

impl FastKeyMap {
    fn new() -> FastKeyMap { FastKeyMap { keys: Vec::new(), vals: Vec::new(), mask: 0, len: 0 } }

    /// Empty map with room for `n` entries at a load factor <= 1/2 (`n == 0` stays allocation-free).
    fn with_capacity(n: usize) -> FastKeyMap {
        if n == 0 { return FastKeyMap::new(); }
        let cap = (n * 2).max(8).next_power_of_two();
        FastKeyMap { keys: vec![0u64; cap], vals: vec![EMPTY_VAL; cap], mask: cap - 1, len: 0 }
    }

    #[inline]
    fn get(&self, k: &u64) -> Option<u32> {
        if self.len == 0 { return None; }
        let mut i = (*k as usize) & self.mask;
        loop {
            let v = self.vals[i];
            if v == EMPTY_VAL { return None; }
            if self.keys[i] == *k { return Some(v); }
            i = (i + 1) & self.mask;
        }
    }

    /// The id stored for `k`, inserting `id` when the key is new. Returns `(id, was_new)`.
    #[inline]
    fn get_or_insert(&mut self, k: u64, id: u32) -> (u32, bool) {
        if (self.len + 1) * 3 >= self.vals.len() * 2 { self.grow(); }
        let mut i = (k as usize) & self.mask;
        loop {
            let v = self.vals[i];
            if v == EMPTY_VAL {
                self.keys[i] = k; self.vals[i] = id; self.len += 1;
                return (id, true);
            }
            if self.keys[i] == k { return (v, false); }
            i = (i + 1) & self.mask;
        }
    }

    /// Insert a known id (the rebuilt maps of `reroot`), overwriting a duplicate key like `HashMap::insert`.
    #[inline]
    fn insert(&mut self, k: u64, id: u32) {
        if (self.len + 1) * 3 >= self.vals.len() * 2 { self.grow(); }
        let mut i = (k as usize) & self.mask;
        while self.vals[i] != EMPTY_VAL {
            if self.keys[i] == k { self.vals[i] = id; return; }
            i = (i + 1) & self.mask;
        }
        self.keys[i] = k; self.vals[i] = id; self.len += 1;
    }

    #[cold]
    fn grow(&mut self) {
        let cap = if self.vals.is_empty() { 8 } else { self.vals.len() * 2 };
        let mut keys = vec![0u64; cap];
        let mut vals = vec![EMPTY_VAL; cap];
        let mask = cap - 1;
        for i in 0..self.vals.len() {
            let v = self.vals[i];
            if v == EMPTY_VAL { continue; }
            let k = self.keys[i];
            let mut j = (k as usize) & mask;
            while vals[j] != EMPTY_VAL { j = (j + 1) & mask; }
            keys[j] = k; vals[j] = v;
        }
        self.keys = keys; self.vals = vals; self.mask = mask;
    }
}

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

type KeyMap = FastKeyMap;

/// Search-time garbage plan for the REN stacker (V3_PLAN): when and how much garbage rises into our board
/// (exact pending/incoming + forecast opponent attack), and the "fire here" stop value.
/// `ev`: (ply, lines), ply = number of our locks after which it rises (1 = right after the next lock); a clearing
/// lock counts 1 + clear_slots (the 750 ms clear delay). Garbage rises as solid rows (hole column unknown).
#[derive(Clone, Debug, PartialEq, Eq)]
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

/// Search-time garbage schedule for the Normal search's cancel-dodge terms (StdW cx_*; built by the bench switch).
/// Same slot clock as `StackPlan`: `ev` = our own garbage (ply = number of our locks after which it rises; pending
/// is ply 1), cancelled earliest first by our attack, rising when due (solid rows, only with `StdW::cx_rise`).
/// `opp` = the opponent's forecast attack (ply of its lock in our slots, lines it has left after cancelling the
/// garbage already on its side): a line we send at slot s is expected to be cancelled on the opponent's side by
/// forecast attack locking in slots s ..= s + vuln_slots (our garbage confirms 1000 ms after our lock and rises at
/// the opponent's next lock), each forecast line used once.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct CancelPlan { pub ev: Vec<(u8, u8)>, pub opp: Vec<(u8, u8)>, pub clear_slots: u8, pub vuln_slots: u8 }

/// Maximum queue length handled by the internal fixed-size search board.
const QN: usize = 32;

/// Internal copyable search board (same content as `SB`, queue in a fixed array).
#[derive(Clone, Copy)]
struct S { board: Board, q: [Piece; QN], qlen: u8, hold: Option<Piece>, b2b: bool, ren: i32, bag: u8, inc: u32, clean: bool,
           // StackPlan state (all 0 without a plan): slots elapsed, next event, lines left in it, solid rows risen
           slots: u8, ev_i: u8, ev_rem: u8, vrise: u8,
           // CancelPlan state (0 without one): next opponent forecast event, lines left in it
           oi: u8, orem: u8 }

impl S {
    fn from_sb(sb: &SB) -> S {
        assert!(sb.queue.len() < QN, "ccsearch: queue longer than {}", QN - 1);
        let mut q = [Piece::I; QN];
        q[..sb.queue.len()].copy_from_slice(&sb.queue);
        S { board: sb.board, q, qlen: sb.queue.len() as u8, hold: sb.hold, b2b: sb.b2b, ren: sb.ren, bag: sb.bag, inc: sb.inc, clean: !sb.board.rows.contains(&crate::board::FULL), slots: 0, ev_i: 0, ev_rem: 0, vrise: 0, oi: 0, orem: 0 }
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
    // CancelPlan state: folded in only when set, so keys without a cancel plan are unchanged
    if s.oi != 0 || s.orem != 0 { h = (h ^ (s.oi as u64 + 1) ^ (s.orem as u64) << 8).wrapping_mul(K); }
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

/// Exact 32-bit quotient used by the wasm32 fast path (`i32.div_u` is one instruction there).
#[inline(always)]
fn div_rank_32(num: u32, md: u32) -> u32 { num / md }

#[inline]
fn div_rank(d: i64, i: usize) -> u64 {
    let d = d as u64;
    let Some(num) = d.checked_mul(d) else {
        return ((d as u128 * d as u128) / (i as u128 * i as u128 + 1)) as u64;
    };
    if i >= 256 { return num / (i as u64 * i as u64 + 1); }
    let md = i as u64 * i as u64 + 1;
    if md == 1 { return num; }
    // On wasm32 a 64-bit or 128-bit multiply is a library call, while `i32.div_u` is a single
    // instruction. Every weight in practice has `d < 65536` (so `num <= u32::MAX`): divide in 32 bits,
    // which is the very same exact integer quotient. Larger numerators are rare and fall back to a
    // plain 64-bit division there.
    if cfg!(target_arch = "wasm32") {
        if num <= u32::MAX as u64 { return div_rank_32(num as u32, md as u32) as u64; }
        return num / md;
    }
    let (m, sh) = DIV_TBL[i];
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

/// advance_s plus the CancelPlan: cancel our scheduled garbage with the attack (earliest first), split what goes on
/// into "reaches" / "expected cancelled on the opponent's side", move the clock, raise what is due (board only with
/// `rise`). Returns (lines, attack, b2b_bonus, pc, rows risen into the board, alive, own cancel, opponent-side cancel).
#[inline]
fn advance_c(sb: &mut S, mv: &Move, cp: &CancelPlan, rise: bool) -> (u32, u32, bool, bool, u8, bool, u32, u32) {
    let (lines, attack, b2b, pc) = advance_s(sb, mv);
    let n = cp.ev.len() as u8;
    let mut a = attack;
    while a > 0 && sb.ev_i < n {
        let rem = if sb.ev_rem > 0 { sb.ev_rem } else { cp.ev[sb.ev_i as usize].1 };
        let c = (a.min(255) as u8).min(rem);
        a -= c as u32;
        if c == rem { sb.ev_i += 1; sb.ev_rem = 0; } else { sb.ev_rem = rem - c; }
    }
    let own = attack - a;
    let s_lock = sb.slots.saturating_add(1);
    let no = cp.opp.len() as u8;
    let mut ocx = 0u32;
    while a > 0 && sb.oi < no {
        let (p, l0) = cp.opp[sb.oi as usize];
        if p < s_lock { sb.oi += 1; sb.orem = 0; continue; } // locked before our send: it hits us, not this send
        if p > s_lock.saturating_add(cp.vuln_slots) { break; }
        let rem = if sb.orem > 0 { sb.orem } else { l0 };
        let c = (a.min(255) as u8).min(rem);
        a -= c as u32; ocx += c as u32;
        if c == rem { sb.oi += 1; sb.orem = 0; } else { sb.orem = rem - c; }
    }
    sb.slots = sb.slots.saturating_add(1 + if lines > 0 { cp.clear_slots } else { 0 });
    let mut due = 0u8;
    while sb.ev_i < n && cp.ev[sb.ev_i as usize].0 <= sb.slots {
        due = due.saturating_add(if sb.ev_rem > 0 { sb.ev_rem } else { cp.ev[sb.ev_i as usize].1 });
        sb.ev_i += 1; sb.ev_rem = 0;
    }
    let rose = if rise { due } else { 0 };
    let alive = sb.board.shift_up_solid(rose as usize);
    sb.vrise = sb.vrise.saturating_add(rose).min(40);
    (lines, attack, b2b, pc, rose, alive, own, ocx)
}

/// Own garbage of the CancelPlan that has not risen (or come due) yet at this state.
fn cancel_left(sb: &S, cp: &CancelPlan) -> i32 {
    let mut all = 0i32;
    for i in sb.ev_i as usize..cp.ev.len() { all += if i == sb.ev_i as usize && sb.ev_rem > 0 { sb.ev_rem } else { cp.ev[i].1 } as i32; }
    all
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

/// Components of a re-rooted tree, produced by [`CcSearch::rebuild_subtree`].
struct Rebuilt {
    nodes: Vec<Node>, kids: Vec<Kids>, maps: Vec<KeyMap>, xparents: Vec<Vec<u32>>,
    edge_pool: Vec<Edge>, spec_pool: Vec<(Piece, EdgeRange)>,
}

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
    /// Flat arenas the `Kids` ranges point into (append-only during a search; rebuilt on reroot).
    edge_pool: Vec<Edge>, spec_pool: Vec<(Piece, EdgeRange)>,
    // reusable scratch buffers
    moves: Vec<Move>, gcache: GenCache, kids_buf: Vec<Child>, order: Vec<u64>,
    sort_buf: Vec<(Option<(i32, i32)>, Edge)>,
    cur_buf: Vec<u32>, next_buf: Vec<u32>, ws_buf: Vec<u64>,
    pub plan: Option<StackPlan>,
    /// Normal search: garbage schedule for the cancel-dodge terms (None = off)
    pub cancel: Option<CancelPlan>,
    /// Root restriction: the current piece starts at this mid-board state instead of spawn
    /// (None = normal spawn-based root; cleared when the tree is re-rooted).
    pub root_state: Option<RootState>,
    /// Root restriction for a woken waiting piece (WAIT-THEORY 8): only root moves whose (`movegen::place_key`, hold)
    /// is listed (the set R reachable from the piece's state). None = no restriction; cleared on re-root.
    pub root_allow: Option<Vec<(u64, bool)>>,
}

fn bag_after_push(bag: u8, p: Piece) -> u8 {
    let full = if bag == 0 { 127u8 } else { bag };
    full & !(1 << p as u8)
}

/// One move from a root position with a garbage schedule (candidate boards): returns (lines, attack,
/// board after, garbage rows risen, alive). `plan` = StackPlan (same model as the stack search); otherwise
/// `cp` = CancelPlan (its due rows rise inside the move). Without a schedule no garbage rises.
pub fn advance_board(root: &SB, mv: &Move, plan: Option<&StackPlan>, cp: Option<&CancelPlan>) -> (u32, u32, Board, u8, bool) {
    let mut sb = S::from_sb(root);
    if let Some(pl) = plan {
        let r = advance_p(&mut sb, mv, Some(pl));
        return (r.0, r.1, sb.board, r.4, r.5);
    }
    if let Some(c) = cp {
        let r = advance_c(&mut sb, mv, c, true);
        return (r.0, r.1, sb.board, r.4, r.5);
    }
    let r = advance_s(&mut sb, mv);
    (r.0, r.1, sb.board, 0, true)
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

#[inline]
fn edge_val_of(nodes: &[Node], e: &Edge) -> Option<(i32, i32)> {
    let c = &nodes[e.child as usize];
    if c.death { return None; }
    Some((c.val + e.rv, c.spike + if e.atk >= 0 { e.atk } else { 0 }))
}

/// `CcSearch::add_parent` on plain slices (the reroot rebuild works without a `CcSearch`).
fn add_parent_to(nodes: &mut [Node], xparents: &mut Vec<Vec<u32>>, id: u32, parent: u32) {
    let n = &mut nodes[id as usize];
    if n.p_first == NONE { n.p_first = parent; return; }
    if n.p_first == parent { return; }
    if n.p_extra == NONE {
        n.p_extra = xparents.len() as u32;
        xparents.push(vec![parent]);
        return;
    }
    let x = &mut xparents[n.p_extra as usize];
    if !x.contains(&parent) { x.push(parent); }
}

/// Stable sort of an edge range by value (best first, dead last), drop dead tail edges, return the
/// max and the number of live edges. Fast path: `recompute` is usually called on a list the previous
/// backup already left sorted and without dead edges; then just scan it and compute the max, touching
/// neither `sort_buf` nor the edges. `edges` is a slice of the flat arena (append-only, so the live
/// length is handed back instead of truncating a `Vec`).
fn process_edges(nodes: &[Node], edges: &mut [Edge], sort_buf: &mut Vec<(Option<(i32, i32)>, Edge)>) -> (Option<(i32, i32)>, usize) {
    let mut fast = true;
    let mut prev: Option<Option<(i32, i32)>> = None;
    let mut best: Option<(i32, i32)> = None;
    for e in edges.iter() {
        let v = edge_val_of(nodes, e);
        if v.is_none() { fast = false; break; }
        if let Some(p) = &prev { if cmp_val(p, &v) == std::cmp::Ordering::Greater { fast = false; break; } }
        prev = Some(v);
        let v = v.unwrap();
        best = Some(match best { None => v, Some(b) => (b.0.max(v.0), b.1.max(v.1)) });
    }
    if fast { return (best, edges.len()); }
    sort_buf.clear();
    let mut sorted = true;
    let mut prev: Option<Option<(i32, i32)>> = None;
    for e in edges.iter() {
        let v = edge_val_of(nodes, e);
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
    let mut best: Option<(i32, i32)> = None;
    for (v, _) in sort_buf[..n].iter() {
        let v = v.unwrap();
        best = Some(match best { None => v, Some(b) => (b.0.max(v.0), b.1.max(v.1)) });
    }
    (best, n)
}

impl CcSearch {
    pub fn new(root: SB, w: StdW, seed: u64) -> CcSearch {
        Self::new_with_cap(root, w, seed, 1 << 16)
    }

    /// `new` with an explicit node capacity: small opponents (forecasts) no longer reserve a full 1<<16.
    pub fn new_with_cap(root: SB, w: StdW, seed: u64, cap: usize) -> CcSearch {
        let root_s = S::from_sb(&root);
        let cap = cap.max(1);
        let mut s = CcSearch { nodes: Vec::with_capacity(cap), kids: Vec::new(), xparents: Vec::new(), maps: vec![KeyMap::new()], root, root_s, w, rng: Rng::new(seed), nn: None,
            // a search expands at most `cap` nodes; two edges per node is a good initial arena size
            edge_pool: Vec::with_capacity(cap.min(1 << 17) * 2), spec_pool: Vec::new(),
            moves: Vec::with_capacity(160), gcache: GenCache::new(), kids_buf: Vec::with_capacity(160), order: Vec::with_capacity(160),
            sort_buf: Vec::new(), cur_buf: Vec::new(), next_buf: Vec::new(), ws_buf: Vec::new(), plan: None, cancel: None, root_state: None, root_allow: None };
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
        let sv = static_value_cols(&self.w, &c.board, &h, &col, c.b2b, Self::ts_count(&c), Some(&mut po), None);
        let cached = if self.w.st_floor && self.w.st_well as i32 == pl.well { Some(po) } else { None };
        self.plan_terms(&c, pl, sv, &h, &col, cached).1
    }

    /// Children of a board whose queue[0] is the piece to play (and queue[1] known if hold empty).
    /// Appends to `out` (cleared first).
    fn make_children(&self, sb: &S, moves: &mut Vec<Move>, gc: &mut GenCache, out: &mut Vec<Child>, root: bool) {
        out.clear();
        if sb.qlen == 0 { return; }
        let cur = sb.q[0];
        let root_state = if root { self.root_state } else { None };
        moves.clear();
        if let Some(st) = root_state {
            // The piece is already at a mid-board state: only placements reachable from there.
            crate::movegen::gen_piece_from(&sb.board, cur, st.x, st.y, st.rot, false, moves);
        } else {
            if crate::movegen::spawn(&sb.board, cur).is_none() { return; }
            moves.extend_from_slice(gc.get(&sb.board, cur));
        }
        let hold_allowed = root_state.map_or(true, |st| !st.already_held);
        let alt = match sb.hold { Some(h) => Some(h), None => sb.queue().get(1).copied() };
        if hold_allowed { if let Some(a) = alt { if a != cur {
            // The hold variant of a move list equals the plain one with one more input
            // (+INPUT_MS) on every move: dedup comparisons shift by a constant, so the
            // order and the kept moves are the same. Fall back if inputs could wrap.
            let base = moves.len();
            let plain = gc.get(&sb.board, a);
            if plain.iter().all(|m| m.inputs <= 250) {
                moves.extend(plain.iter().map(|m| Move { hold: true, inputs: m.inputs + 1, time_ms: m.time_ms + crate::movegen::input_ms(), ..*m }));
            } else {
                moves.truncate(base);
                let ctx = gc.ctx.as_ref().unwrap();
                fast_gen_piece_ctx(ctx, a, true, moves);
            }
        } } }
        if root { if let Some(allow) = self.root_allow.as_ref() {
            moves.retain(|m| allow.contains(&(crate::movegen::place_key(&m.pl), m.hold)));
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
        // row transitions of the parent, computed once for all line-free children below
        let rt_parent = if self.w.row_transitions != 0 { Some(crate::cceval::row_transitions(&sb.board, parent_top)) } else { None };
        for m in moves.iter() {
            if crate::rules::lock_out(&m.pl) { continue; } // dead child (lock out)
            let mut c = *sb;
            let mut cx_rv = 0i32;
            let (lines, attack, b2b_bonus, pc, rose, alive) = match self.cancel.as_ref() {
                None => advance_p(&mut c, m, plan),
                Some(cp) => {
                    let (lines, attack, b2b, pc, rose, alive, own, ocx) = advance_c(&mut c, m, cp, self.w.cx_rise);
                    cx_rv = self.w.cx_own * own as i32 + self.w.cx_reach * (attack - own - ocx) as i32 + self.w.cx_ocan * ocx as i32;
                    if lines == 0 { cx_rv += self.w.cx_wait * cancel_left(&c, cp); }
                    (lines, attack, b2b, pc, rose, alive)
                }
            };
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
            // line-free children only add the piece's cells to the parent's rows: adjust the parent's
            // row-transition total instead of scanning every row of the child again
            let rt_hint = match rt_parent {
                Some(prt) if lines == 0 && rose == 0 => Some(crate::cceval::row_transitions_add_piece(
                    &sb.board, prt, parent_top, hmax, m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32)),
                _ => None,
            };
            let mut sv = static_value_cols(&self.w, &c.board, &h, &col, c.b2b, Self::ts_count(&c), Some(&mut plan_slot), rt_hint);
            let mut rv = rv + cx_rv;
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
        add_parent_to(&mut self.nodes, &mut self.xparents, id, parent);
    }

    fn install(&mut self, parent: u32, depth: u16, list: &[Child], order: &mut Vec<u64>) -> EdgeRange {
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
            self.maps.push(KeyMap::with_capacity(cap));
        }
        let start = self.edge_pool.len() as u32;
        for &p in order.iter() {
            let c = &list[(p & 0xffff_ffff) as usize];
            let k = c.key;
            let next = self.nodes.len() as u32;
            let (id, fresh) = self.maps[depth as usize].get_or_insert(k, next);
            if fresh {
                let mut nd = Node::new(c.sv, depth);
                nd.fire = c.fire;
                self.nodes.push(nd);
            }
            self.add_parent(id, parent);
            self.edge_pool.push(Edge { mv: c.mv, rv: c.rv, atk: c.atk, child: id });
        }
        EdgeRange { start, len: (self.edge_pool.len() as u32 - start) as u16 }
    }

    fn expand(&mut self, id: u32, sb: &S) {
        if reuse_check() && id != 0 {
            // V3_REUSE_CHECK: the state reached by the descent must be the one the node was created for
            let d = self.nodes[id as usize].depth as usize;
            assert_eq!(self.maps.get(d).and_then(|m| m.get(&key_s(sb))), Some(id), "node {id} depth {d}: descent state differs from its key");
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
            let spec_start = self.spec_pool.len() as u32;
            for p in ALL_PIECES {
                if bag >> p as u8 & 1 == 0 { continue; }
                let mut c = *sb;
                c.push(p);
                c.bag = bag_after_push(sb.bag, p);
                self.make_children(&c, &mut moves, &mut gc, &mut list, id == 0);
                let e = self.install(id, depth, &list, &mut order);
                self.spec_pool.push((p, e));
            }
            Kids::Spec { start: spec_start, len: (self.spec_pool.len() as u32 - spec_start) as u8 }
        } else {
            self.make_children(sb, &mut moves, &mut gc, &mut list, id == 0);
            Kids::Known(self.install(id, depth, &list, &mut order))
        };
        self.moves = moves; self.gcache = gc; self.kids_buf = list; self.order = order;
        self.nodes[id as usize].kids = self.kids.len() as u32;
        self.kids.push(kids);
        self.backup(id);
    }

    #[inline]
    fn edge_val(&self, e: &Edge) -> Option<(i32, i32)> {
        edge_val_of(&self.nodes, e)
    }

    fn recompute(&mut self, id: u32) -> bool {
        let ki = self.nodes[id as usize].kids;
        if ki == NONE { return false; }
        let kids = self.kids[ki as usize];
        let mut sort_buf = std::mem::take(&mut self.sort_buf);
        let (newv, kids) = match kids {
            Kids::Known(mut r) => {
                let (v, nl) = {
                    let nodes = &self.nodes;
                    let edges = &mut self.edge_pool[r.start as usize..r.start as usize + r.len as usize];
                    process_edges(nodes, edges, &mut sort_buf)
                };
                r.len = nl as u16;
                (v, Kids::Known(r))
            }
            Kids::Spec { start, len } => {
                let n = len as i32;
                let (mut tot, mut deaths, mut worst): ((i32, i32), i32, Option<(i32, i32)>) = ((0, 0), 0, None);
                for gi in 0..len as usize {
                    let mut r = self.spec_pool[start as usize + gi].1;
                    let (v, nl) = {
                        let nodes = &self.nodes;
                        let edges = &mut self.edge_pool[r.start as usize..r.start as usize + r.len as usize];
                        process_edges(nodes, edges, &mut sort_buf)
                    };
                    r.len = nl as u16;
                    self.spec_pool[start as usize + gi].1 = r;
                    match v {
                        None => deaths += 1,
                        Some(v) => { tot = (tot.0 + v.0, tot.1 + v.1); if worst.map_or(true, |w| v < w) { worst = Some(v); } }
                    }
                }
                let v = worst.map(|w| ((tot.0 + deaths * (w.0 - 1000)) / n.max(1), tot.1 / n.max(1)));
                (v, Kids::Spec { start, len })
            }
        };
        // StackPlan: the stop value competes with the children; a node whose children are all solved (or dead) is solved
        let fire = self.nodes[id as usize].fire;
        let mut closed = false;
        if self.plan.is_some() && (fire > NO_FIRE || newv.is_some()) {
            closed = match kids {
                Kids::Known(r) => self.edge_pool[r.start as usize..r.start as usize + r.len as usize]
                    .iter().all(|e| self.nodes[e.child as usize].closed),
                Kids::Spec { start, len } => (0..len as usize).all(|gi| {
                    let r = self.spec_pool[start as usize + gi].1;
                    self.edge_pool[r.start as usize..r.start as usize + r.len as usize]
                        .iter().all(|e| self.nodes[e.child as usize].closed)
                }),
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
            let kids = self.kids[node.kids as usize];
            let range = match kids {
                Kids::Known(r) => r,
                Kids::Spec { start, len } => {
                    if len == 0 { break false; }
                    let g = self.rng.below(len as u32) as usize;
                    let (p, r) = self.spec_pool[start as usize + g];
                    sb.push(p);
                    sb.bag = bag_after_push(sb.bag, p);
                    r
                }
            };
            let edges = &self.edge_pool[range.start as usize..range.start as usize + range.len as usize];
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
            // the same transition `make_children` used to build this child (CancelPlan or StackPlan)
            match self.cancel.as_ref() {
                Some(cp) => { advance_c(&mut sb, &e.mv, cp, self.w.cx_rise); }
                None => { advance_p(&mut sb, &e.mv, self.plan.as_ref()); }
            }
            id = e.child;
        };
        self.ws_buf = ws;
        if res { self.expand(id, &sb); }
        res
    }

    pub fn node_count(&self) -> usize { self.nodes.len() }

    /// The search root: the position the tree is rooted at (board, queue, hold, bag, incoming).
    /// The deterministic pace emulation (`bench::switch`, `V3_PACE`) reads it to detect a garbage
    /// rise and to derive the piece `addNextPiece` revealed.
    pub fn root(&self) -> &SB { &self.root }

    /// Keep the tree for the next decision: the move `mv` was played from the root and `new_root` is the real
    /// position now (one more piece revealed at the end of the queue). Keeps the subtree under that move;
    /// chance nodes whose piece is now known become plain nodes for it; values, keys and parent links are
    /// rebuilt for the new root. Returns false (tree unusable, caller searches fresh) when the real position
    /// is not the one this move leads to (garbage rose, another bot played, ...).
    pub fn reroot(&mut self, mv: &Move, new_root: SB, w: StdW) -> bool {
        if self.plan.is_some() || self.cancel.is_some() { return false; } // the garbage schedule changes every move: search fresh
        let k0 = self.nodes[0].kids;
        if k0 == NONE { return false; }
        let child = match self.kids[k0 as usize] {
            Kids::Known(r) => match self.edge_pool[r.start as usize..r.start as usize + r.len as usize].iter().find(|e| e.mv == *mv) { Some(e) => e.child, None => return false },
            Kids::Spec { .. } => return false,
        };
        if self.nodes[child as usize].death { return false; }
        let mut pred = self.root.clone();
        advance(&mut pred, mv);
        let nq = pred.queue.len();
        if new_root.board != pred.board || new_root.hold != pred.hold || new_root.b2b != pred.b2b || new_root.ren != pred.ren
            || new_root.queue.len() != nq + 1 || new_root.queue[..nq] != pred.queue[..]
            || new_root.bag != bag_after_push(pred.bag, new_root.queue[nq]) || new_root.queue.len() >= QN { return false; }
        let r = self.rebuild_subtree(child, &new_root);
        self.nodes = r.nodes; self.kids = r.kids; self.maps = r.maps; self.xparents = r.xparents;
        self.edge_pool = r.edge_pool; self.spec_pool = r.spec_pool;
        // values bottom-up (children before parents), with the known pieces; leaves have no value to derive
        for j in (0..self.nodes.len()).rev() {
            if self.nodes[j].kids != NONE { self.recompute(j as u32); }
        }
        self.root_s = S::from_sb(&new_root);
        self.root = new_root;
        self.w = w;
        self.root_state = None;
        self.root_allow = None;
        true
    }

    /// The rebuilt pieces of a rerooted tree (see [`CcSearch::rebuild_subtree`]).
    ///
    /// Works for both Normal (`self.plan.is_none()`) and Stack (`self.plan.is_some()`) trees:
    /// `advance_p` with `plan: None` is exactly `advance_s`, and a Normal node always has
    /// `fire == NO_FIRE`, so the Normal path is bit-identical to the old rebuild.
    fn rebuild_subtree(&self, child: u32, new_root: &SB) -> Rebuilt {
        let need_spec = |s: &S| s.qlen == 0 || (s.hold.is_none() && s.qlen < 2);
        let n_old = self.nodes.len();
        let mut remap = vec![NONE; n_old];
        let mut order: Vec<u32> = vec![child];
        let mut states: Vec<S> = vec![S::from_sb(new_root)];
        remap[child as usize] = 0;
        let mut new_kids: Vec<Option<Kids>> = Vec::new();
        // fresh compact arenas for the surviving subtree (same edge / group order as the old tree)
        let mut pool: Vec<Edge> = Vec::with_capacity(self.edge_pool.len());
        let mut spec: Vec<(Piece, EdgeRange)> = Vec::with_capacity(self.spec_pool.len());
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
                match self.kids[ki as usize] {
                    Kids::Known(r) => {
                        let start = pool.len() as u32;
                        let mut len = 0u16;
                        for e in &self.edge_pool[r.start as usize..r.start as usize + r.len as usize] {
                            let mut c = s; advance_p(&mut c, &e.mv, self.plan.as_ref());
                            pool.push(Edge { child: visit(e.child, c, &mut order, &mut states), ..*e });
                            len += 1;
                        }
                        Some(Kids::Known(EdgeRange { start, len }))
                    }
                    Kids::Spec { start: gs_start, len: gs_len } if need_spec(&s) => {
                        let sstart = spec.len() as u32;
                        for gi in 0..gs_len as usize {
                            let (p, r) = self.spec_pool[gs_start as usize + gi];
                            let mut c0 = s; c0.push(p); c0.bag = bag_after_push(s.bag, p);
                            let estart = pool.len() as u32;
                            let mut elen = 0u16;
                            for e in &self.edge_pool[r.start as usize..r.start as usize + r.len as usize] {
                                let mut c = c0; advance_p(&mut c, &e.mv, self.plan.as_ref());
                                pool.push(Edge { child: visit(e.child, c, &mut order, &mut states), ..*e });
                                elen += 1;
                            }
                            spec.push((p, EdgeRange { start: estart, len: elen }));
                        }
                        Some(Kids::Spec { start: sstart, len: gs_len })
                    }
                    Kids::Spec { start: gs_start, len: gs_len } => {
                        // the piece this chance node guessed is now known: keep only its group
                        let known = s.q[s.qlen as usize - 1];
                        let mut out = None;
                        for gi in 0..gs_len as usize {
                            let (p, r) = self.spec_pool[gs_start as usize + gi];
                            if p != known { continue; }
                            let estart = pool.len() as u32;
                            let mut elen = 0u16;
                            for e in &self.edge_pool[r.start as usize..r.start as usize + r.len as usize] {
                                let mut c = s; advance_p(&mut c, &e.mv, self.plan.as_ref());
                                pool.push(Edge { child: visit(e.child, c, &mut order, &mut states), ..*e });
                                elen += 1;
                            }
                            out = Some(Kids::Known(EdgeRange { start: estart, len: elen }));
                            break;
                        }
                        out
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
            n.spike = o.spike; n.death = o.death; n.fire = o.fire;
            if let Some(k) = new_kids[j].take() { n.kids = kids.len() as u32; kids.push(k); }
            let d = n.depth as usize;
            if depth_counts.len() <= d { depth_counts.resize(d + 1, 0); }
            depth_counts[d] += 1;
            nodes.push(n);
        }
        // exact per-depth capacity: rebuilding the key maps never rehashes
        let mut maps: Vec<KeyMap> = (0..depth_counts.len()).map(|d| {
            if d == 0 { KeyMap::new() } else { KeyMap::with_capacity(depth_counts[d] as usize) }
        }).collect();
        for j in 1..nodes.len() {
            let d = nodes[j].depth as usize;
            maps[d].insert(key_s(&states[j]), j as u32);
        }
        // parent links straight from the new kids lists (no temporary Vec<(child, parent)>)
        let mut xparents: Vec<Vec<u32>> = Vec::new();
        for j in 0..nodes.len() {
            let ki = nodes[j].kids;
            if ki == NONE { continue; }
            match kids[ki as usize] {
                Kids::Known(r) => for e in &pool[r.start as usize..r.start as usize + r.len as usize] { add_parent_to(&mut nodes, &mut xparents, e.child, j as u32); },
                Kids::Spec { start, len } => for gi in 0..len as usize {
                    let r = spec[start as usize + gi].1;
                    for e in &pool[r.start as usize..r.start as usize + r.len as usize] { add_parent_to(&mut nodes, &mut xparents, e.child, j as u32); }
                },
            }
        }
        Rebuilt { nodes, kids, maps, xparents, edge_pool: pool, spec_pool: spec }
    }

    /// Non-destructive [`CcSearch::reroot`]: constructs the re-rooted search directly from `&self`
    /// without cloning the full retained DAG (zero clone of `self.nodes`/`self.kids`/`self.maps`).
    /// Preserves `self.rng` and `self.nn` identically to [`CcSearch::reroot`].
    pub fn reroot_cloned(&self, mv: &Move, new_root: SB, w: StdW) -> Option<CcSearch> {
        if self.plan.is_some() || self.cancel.is_some() { return None; }
        let k0 = self.nodes[0].kids;
        if k0 == NONE { return None; }
        let child = match self.kids[k0 as usize] {
            Kids::Known(r) => match self.edge_pool[r.start as usize..r.start as usize + r.len as usize].iter().find(|e| e.mv == *mv) { Some(e) => e.child, None => return None },
            Kids::Spec { .. } => return None,
        };
        if self.nodes[child as usize].death { return None; }
        let mut pred = self.root.clone();
        advance(&mut pred, mv);
        let nq = pred.queue.len();
        if new_root.board != pred.board || new_root.hold != pred.hold || new_root.b2b != pred.b2b || new_root.ren != pred.ren
            || new_root.queue.len() != nq + 1 || new_root.queue[..nq] != pred.queue[..]
            || new_root.bag != bag_after_push(pred.bag, new_root.queue[nq]) || new_root.queue.len() >= QN { return None; }
        let r = self.rebuild_subtree(child, &new_root);
        let root_s = S::from_sb(&new_root);
        let mut built = CcSearch {
            nodes: r.nodes,
            kids: r.kids,
            xparents: r.xparents,
            maps: r.maps,
            root: new_root,
            root_s,
            w,
            rng: self.rng.clone(),
            nn: self.nn.clone(),
            edge_pool: r.edge_pool,
            spec_pool: r.spec_pool,
            moves: Vec::with_capacity(160),
            gcache: GenCache::new(),
            kids_buf: Vec::with_capacity(160),
            order: Vec::with_capacity(160),
            sort_buf: Vec::new(),
            cur_buf: Vec::new(),
            next_buf: Vec::new(),
            ws_buf: Vec::new(),
            plan: None,
            cancel: None,
            root_state: None,
            root_allow: None,
        };
        for j in (0..built.nodes.len()).rev() {
            if built.nodes[j].kids != NONE { built.recompute(j as u32); }
        }
        Some(built)
    }

    /// Assemble a `CcSearch` from a [`Rebuilt`] tree (root node 0 == `root`).
    fn assemble(r: Rebuilt, root: SB, w: StdW, rng: Rng, nn: Option<NnCtx>, plan: Option<StackPlan>) -> CcSearch {
        let root_s = S::from_sb(&root);
        CcSearch {
            nodes: r.nodes,
            kids: r.kids,
            xparents: r.xparents,
            maps: r.maps,
            root,
            root_s,
            w,
            rng,
            nn,
            edge_pool: r.edge_pool,
            spec_pool: r.spec_pool,
            moves: Vec::with_capacity(160),
            gcache: GenCache::new(),
            kids_buf: Vec::with_capacity(160),
            order: Vec::with_capacity(160),
            sort_buf: Vec::new(),
            cur_buf: Vec::new(),
            next_buf: Vec::new(),
            ws_buf: Vec::new(),
            plan,
            cancel: None,
            root_state: None,
            root_allow: None,
        }
    }

    /// Pre-reroot a Normal search onto `child(mv)` right after the move was decided, **before** the
    /// next piece is known (Cold-Clear-style thinking ahead: the background worker deepens the tree
    /// of the position the game is about to hand us). The new root is the post-move position with
    /// the same queue (one piece shorter than the old root), so no key changes shape.
    ///
    /// Bonus deterministic-7-bag step: when exactly one piece is left in the bag the next draw is
    /// known, so it is appended immediately and `specialize_new_piece` collapses the chance nodes
    /// right away (the resulting tree is already specialized for the real next position).
    pub fn reroot_to_child_cloned(&self, mv: &Move) -> Option<CcSearch> {
        if self.plan.is_some() || self.cancel.is_some() { return None; }
        let k0 = self.nodes[0].kids;
        if k0 == NONE { return None; }
        let child = match self.kids[k0 as usize] {
            Kids::Known(r) => match self.edge_pool[r.start as usize..r.start as usize + r.len as usize].iter().find(|e| e.mv == *mv) { Some(e) => e.child, None => return None },
            Kids::Spec { .. } => return None,
        };
        if self.nodes[child as usize].death { return None; }
        let mut pred = self.root.clone();
        advance(&mut pred, mv);
        if pred.queue.is_empty() || pred.queue.len() >= QN { return None; }
        // deterministic bag: exactly one piece left, so the real next piece is already known
        let det_root = if pred.bag.count_ones() == 1 && pred.queue.len() + 1 < QN {
            let only_p = ALL_PIECES[pred.bag.trailing_zeros() as usize];
            let mut d = pred.clone();
            d.queue.push(only_p);
            d.bag = bag_after_push(pred.bag, only_p);
            Some(d)
        } else {
            None
        };
        let new_root = det_root.unwrap_or(pred);
        let r = self.rebuild_subtree(child, &new_root);
        let mut built = Self::assemble(r, new_root, self.w.clone(), self.rng.clone(), self.nn.clone(), None);
        for j in (0..built.nodes.len()).rev() {
            if built.nodes[j].kids != NONE { built.recompute(j as u32); }
        }
        Some(built)
    }

    /// Specialize a background tree (rooted at `self.root`, Normal or Stack) onto the real
    /// `new_root` once the newly revealed piece is known (via `addNextPiece` or `analyze(t+1)`).
    ///
    /// Case A: the queue and bag are already identical (the piece was appended by a previous
    /// `addNextPiece` or by the deterministic-1-bag step) -> only the incoming count and the
    /// weights are refreshed, zero rebuild cost.
    /// Case B: exactly one piece was appended -> the whole DAG is rebuilt from node 0, so every
    /// `Kids::Spec` chance node at the frontier collapses to `Known` for that piece.
    /// Returns false (caller searches fresh) when the real position is not the predicted one.
    pub fn specialize_new_piece(&mut self, new_root: SB, w: StdW, plan: Option<StackPlan>) -> bool {
        let dbg = crate::cfg::var("V3_BGDBG").is_ok();
        if self.cancel.is_some() { return false; }
        if self.nodes[0].death {
            if dbg { eprintln!("SPECFAIL root dead"); }
            return false;
        }
        if new_root.board != self.root.board || new_root.hold != self.root.hold || new_root.b2b != self.root.b2b
            || new_root.ren != self.root.ren || new_root.queue.len() >= QN {
            if dbg {
                eprintln!("SPECFAIL state board {} hold {} b2b {} ren {} qlen {} (own board {} hold {} b2b {} ren {})",
                    new_root.board != self.root.board, new_root.hold != self.root.hold, new_root.b2b != self.root.b2b,
                    new_root.ren != self.root.ren, new_root.queue.len(), self.root.ren, new_root.ren, self.root.b2b, new_root.b2b);
            }
            return false;
        }
        if self.plan != plan {
            if dbg { eprintln!("SPECFAIL plan differs: own ev {:?} vs new ev {:?}", self.plan.as_ref().map(|p| p.ev.clone()), plan.as_ref().map(|p| p.ev.clone())); }
            return false;
        }
        // Case A: exact same queue & bag (already specialized)
        if new_root.queue == self.root.queue && new_root.bag == self.root.bag {
            self.root.inc = new_root.inc;
            self.root_s.inc = new_root.inc;
            self.w = w;
            return true;
        }
        // Case B: exactly one new piece appended
        let nq = self.root.queue.len();
        if new_root.queue.len() == nq + 1 && new_root.queue[..nq] == self.root.queue[..]
            && new_root.bag == bag_after_push(self.root.bag, new_root.queue[nq]) {
            let r = self.rebuild_subtree(0, &new_root);
            self.nodes = r.nodes; self.kids = r.kids; self.maps = r.maps; self.xparents = r.xparents;
            self.edge_pool = r.edge_pool; self.spec_pool = r.spec_pool;
            self.root_s = S::from_sb(&new_root);
            self.root = new_root;
            self.w = w;
            self.plan = plan;
            for j in (0..self.nodes.len()).rev() {
                if self.nodes[j].kids != NONE { self.recompute(j as u32); }
            }
            return !self.nodes[0].death;
        }
        if dbg {
            eprintln!("SPECFAIL queue/bag: own q {:?} bag {:08b} vs new q {:?} bag {:08b}",
                self.root.queue, self.root.bag, new_root.queue, new_root.bag);
        }
        false
    }

    /// [`CcSearch::specialize_new_piece`] for the piece revealed by `addNextPiece`: append `piece`
    /// to the root queue (and consume it from the bag) and rebuild. False when it cannot be the
    /// next piece / the queue is full.
    pub fn specialize_append_piece(&mut self, piece: Piece) -> bool {
        if self.root.queue.len() + 1 >= QN { return false; }
        let bag = if self.root.bag == 0 { 127u8 } else { self.root.bag };
        if bag >> (piece as u8) & 1 == 0 { return false; }
        let mut new_root = self.root.clone();
        new_root.queue.push(piece);
        new_root.bag = bag_after_push(self.root.bag, piece);
        let w = self.w.clone();
        let plan = self.plan.clone();
        self.specialize_new_piece(new_root, w, plan)
    }

    /// Candidates best-first: (move, value, spike, attack, board after).
    pub fn candidates(&self) -> Vec<(Move, i32, i32, i32, Board)> {
        let mut out = Vec::new();
        let k0 = self.nodes[0].kids;
        if k0 == NONE { return out; }
        let Kids::Known(r) = self.kids[k0 as usize] else { return out };
        for e in &self.edge_pool[r.start as usize..r.start as usize + r.len as usize] {
            if let Some(v) = self.edge_val(e) {
                let mut sb = self.root.clone();
                advance(&mut sb, &e.mv);
                out.push((e.mv, v.0, v.1, e.atk, sb.board));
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
            let Kids::Known(r) = self.kids[k as usize] else { break };
            let es = &self.edge_pool[r.start as usize..r.start as usize + r.len as usize];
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
        if k0 == NONE { return None; }
        let Kids::Known(r0) = self.kids[k0 as usize] else { return None };
        let e = self.edge_pool[r0.start as usize..r0.start as usize + r0.len as usize]
            .iter().find(|e| e.mv == *mv && self.edge_val(e).is_some())?;
        let mut sb = self.root.clone();
        advance(&mut sb, &e.mv);
        let mut node = e.child;
        loop {
            let k = self.nodes[node as usize].kids;
            if k == NONE { break; }
            let Kids::Known(r) = self.kids[k as usize] else { break };
            let es = &self.edge_pool[r.start as usize..r.start as usize + r.len as usize];
            let Some(b) = es.iter().filter(|e| self.edge_val(e).is_some()).max_by_key(|e| self.edge_val(e).unwrap().0) else { break };
            advance(&mut sb, &b.mv);
            node = b.child;
        }
        Some(sb.board)
    }

    /// The moves of the best line starting with root move `mv` (the same chain [`CcSearch::pv_line`] replays):
    /// `mv` followed by the best known child at each node while the pieces are known. None = not a live root edge.
    pub fn pv_line_moves(&self, mv: &Move) -> Option<Vec<Move>> {
        let k0 = self.nodes[0].kids;
        if k0 == NONE { return None; }
        let Kids::Known(r0) = self.kids[k0 as usize] else { return None };
        let e = self.edge_pool[r0.start as usize..r0.start as usize + r0.len as usize]
            .iter().find(|e| e.mv == *mv && self.edge_val(e).is_some())?;
        let mut out = vec![e.mv];
        let mut node = e.child;
        loop {
            let k = self.nodes[node as usize].kids;
            if k == NONE { break; }
            let Kids::Known(r) = self.kids[k as usize] else { break };
            let es = &self.edge_pool[r.start as usize..r.start as usize + r.len as usize];
            let Some(b) = es.iter().filter(|e| self.edge_val(e).is_some()).max_by_key(|e| self.edge_val(e).unwrap().0) else { break };
            out.push(b.mv);
            node = b.child;
        }
        Some(out)
    }

    /// Like `pv_board`, plus the garbage of `cp` that falls due within the line: the line is replayed exactly as the
    /// tree searched it (no rise in between, so every move still fits), then the scheduled lines due by the line's
    /// last slot, less the line's attack (cancelled earliest first), rise at the END as solid rows (hole column
    /// unknown). Returns (board, pieces in the line, rows risen).
    /// The candidate's line over the known pieces: board at the end, line length, garbage rows that rose, and
    /// whether the player survives it. The line is replayed with the same garbage model the tree used: with a
    /// CancelPlan, the attack of each step cancels scheduled garbage earliest first at that step (an attack later in
    /// the line never cancels garbage that already rose); with `cx_rise` the due rows rise inside the line (the
    /// tree's placements stand on the risen board), otherwise they rise at the end of the line.
    pub fn pv_line(&self, mv: &Move, cp: Option<&CancelPlan>) -> Option<(Board, u8, u8, bool)> {
        self.pv_line_impl(mv, cp, 0)
    }

    /// [`CcSearch::pv_line`] with the line extended to `target_len` pieces: after the tree's best line ends (leaf or
    /// unknown piece), keep placing visible pieces greedily with the rule eval (the best placement of the current piece
    /// without hold; the held visible piece is played once the queue runs out), under the same garbage model as
    /// `pv_line`. Stops early (with `alive = false`) when no visible piece can be placed.
    pub fn pv_line_filled(&self, mv: &Move, cp: Option<&CancelPlan>, target_len: u8) -> Option<(Board, u8, u8, bool)> {
        self.pv_line_impl(mv, cp, target_len)
    }

    /// Best greedy placement of `piece` on `sb` for the rule eval (no garbage rise applied by itself; the caller's
    /// `cp`/`self.plan` advance matches the search tree's transition). Returns None when no move survives.
    fn greedy_pick(&self, sb: &S, piece: Piece, hold_flag: bool, cp: Option<&CancelPlan>) -> Option<Move> {
        let mut moves = Vec::with_capacity(64);
        crate::movegen_fast::fast_gen_piece(&sb.board, piece, hold_flag, &mut moves);
        let mut best: Option<(i32, (u8, u8, i8, i8, u8, bool), Move)> = None;
        for m in moves.iter() {
            if crate::rules::lock_out(&m.pl) { continue; }
            let mut c = *sb;
            let (lines, _attack, b2b_cont, pc, _rose, alive) = match cp {
                None => { let r = advance_p(&mut c, m, self.plan.as_ref()); (r.0, r.1, r.2, r.3, r.4, r.5) }
                Some(cp) => { let r = advance_c(&mut c, m, cp, self.w.cx_rise); (r.0, r.1, r.2, r.3, r.4, r.5) }
            };
            if !alive { continue; }
            let hmax = c.board.height_max();
            let (col, h) = board_cols_heights(&c.board, hmax);
            let ticks = m.inputs as i32 + 2 * m.soft_rows as i32;
            let rv = reward(&self.w, lines, m.pl.spin, pc, b2b_cont, c.ren, ticks, m.pl.piece, hmax);
            let sv = static_value_cols(&self.w, &c.board, &h, &col, c.b2b, 0, None, None);
            let score = sv + rv;
            let key = (m.pl.piece as u8, m.pl.rot, m.pl.x, m.pl.y, m.pl.spin as u8, m.hold);
            if best.as_ref().map_or(true, |b| score > b.0 || (score == b.0 && key < b.1)) { best = Some((score, key, *m)); }
        }
        best.map(|b| b.2)
    }

    fn pv_line_impl(&self, mv: &Move, cp: Option<&CancelPlan>, fill_to: u8) -> Option<(Board, u8, u8, bool)> {
        let k0 = self.nodes[0].kids;
        if k0 == NONE { return None; }
        let Kids::Known(r0) = self.kids[k0 as usize] else { return None };
        let e = self.edge_pool[r0.start as usize..r0.start as usize + r0.len as usize]
            .iter().find(|e| e.mv == *mv && self.edge_val(e).is_some())?;
        let mut sb = S::from_sb(&self.root);
        let in_tree = self.w.cx_rise;
        // without a CancelPlan a StackPlan search (V3_PLAN) already rises inside the line
        let plan = if cp.is_none() { self.plan.as_ref() } else { None };
        let (mut rose, mut late, mut alive) = (0u32, 0u32, true);
        let mut step = |sb: &mut S, m: &Move| match cp {
            None => {
                let r = advance_p(sb, m, plan);
                rose += r.4 as u32; alive &= r.5;
            }
            Some(c) => {
                if in_tree {
                    let r = advance_c(sb, m, c, true); rose += r.4 as u32; alive &= r.5;
                } else {
                    // the rows this step makes due (what a rising replay would raise), board unchanged
                    let mut t = sb.clone();
                    let due = advance_c(&mut t, m, c, true).4 as u32;
                    advance_c(sb, m, c, false);
                    late += due;
                }
            }
        };
        step(&mut sb, &e.mv);
        let mut len = 1u8;
        let mut node = e.child;
        loop {
            let k = self.nodes[node as usize].kids;
            if k == NONE { break; }
            let Kids::Known(r) = self.kids[k as usize] else { break };
            let es = &self.edge_pool[r.start as usize..r.start as usize + r.len as usize];
            let Some(b) = es.iter().filter(|e| self.edge_val(e).is_some()).max_by_key(|e| self.edge_val(e).unwrap().0) else { break };
            step(&mut sb, &b.mv);
            len = len.saturating_add(1);
            node = b.child;
        }
        while len < fill_to {
            if sb.qlen > 0 {
                let cur = sb.q[0];
                let Some(m) = self.greedy_pick(&sb, cur, false, cp) else { alive = false; break };
                step(&mut sb, &m);
            } else if let Some(h) = sb.hold {
                // the queue is empty: an unknown next piece is drawn and immediately held, so the visible held piece is played
                let mut c = sb;
                c.push(Piece::I); // placeholder for the unknown draw (never placed)
                let Some(m) = self.greedy_pick(&c, h, true, cp) else { alive = false; break };
                step(&mut c, &m);
                c.hold = None; // do not play the placeholder as a visible piece
                sb = c;
            } else {
                alive = false;
                break;
            }
            len = len.saturating_add(1);
        }
        let mut board = sb.board;
        if late > 0 { alive &= board.shift_up_solid(late as usize); rose += late; }
        Some((board, len, rose.min(255) as u8, alive))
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

/// Advance any search (Normal or Stack) by at most `max_steps` expansions while it holds fewer
/// than `max_nodes` nodes, stopping after 200 consecutive failed descents. Returns the nodes added.
pub fn step_search(s: &mut CcSearch, max_steps: u32, max_nodes: usize) -> u32 {
    let start = s.node_count();
    let mut fails = 0u32;
    let mut steps = 0u32;
    while steps < max_steps && s.node_count() < max_nodes && fails < 200 {
        if s.think_once() { fails = 0 } else { fails += 1; }
        steps += 1;
    }
    (s.node_count() - start) as u32
}

/// Expand a search until it holds `target` nodes (or 200 consecutive failed descents), keeping the
/// caller's failure counter. The node-budget counterpart of [`step_search`]'s time-sliced loop: the
/// deterministic pace emulation (`bench::switch`, `V3_PACE`) uses it to spend an exact node budget
/// on a prepared `NormalSpec` / `StackSpec` search. Returns the nodes added.
pub fn step_to_nodes(s: &mut CcSearch, target: usize, fails: &mut u32) -> u32 {
    let start = s.node_count();
    while s.node_count() < target && *fails < 200 {
        if s.think_once() { *fails = 0 } else { *fails += 1; }
    }
    (s.node_count() - start) as u32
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
    /// Normal play, cancel-dodge mode (StdW cx_*): garbage schedule for the next decision, set by the caller before
    /// choose (None = off; the search then runs exactly as without the mode)
    pub cancel: Option<CancelPlan>,
    /// V3_PLAN diagnostics of the last decision: (moves that survive, root stop value, best move value)
    pub pdiag: (u32, i32, i32),
    /// V3_VNET chooser: the search tree of the last Normal decision when `reuse` is off (`keep` holds it when reuse is
    /// on). Never used for rerooting; lets the chooser build candidates without changing the search behaviour.
    pub last: Option<Box<CcSearch>>,
    /// Root restriction for [`CcStyleBot::choose_from_state`] (None = normal spawn root)
    pub root_state: Option<RootState> }

impl CcStyleBot { pub fn new(nodes: usize) -> CcStyleBot { CcStyleBot { nodes, w: StdW::default(), seed: 7, label: format!("own{}k", nodes / 1000), mlp: None, nn_scale: 100.0, keep: None, reuse: reuse_on(), strict_fail: false, plan: None, cancel: None, fire_now: false, pdiag: (0, 0, 0), last: None, root_state: None } } }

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
    fn as_any(&self) -> Option<&dyn std::any::Any> { Some(self) }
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

/// A Stack-mode (V3_PLAN) search prepared in slices. The garbage plan and the root shape terms are
/// built once by `Switch::stack_step_begin`; [`stack_spec_step`] then runs a few hundred expansions
/// at a time so the caller can stop at a time budget, and `Switch::stack_step_finish` commits the
/// same state a plain `stack.choose` would.
pub struct StackSpec {
    pub s: CcSearch,
    pub fails: u32,
    pub target_nodes: usize,
    pub next_seed: u64,
    /// root `plan_floor` of the well (the Stack branch's `p`)
    pub p: crate::features::Plan,
    /// root shape terms `CcStyleBot::choose` writes into the stacker's weights before searching
    pub g0: i32,
    pub h0: i32,
    pub hc: i8,
    /// the garbage schedule the search scores with (also kept for the abort features)
    pub plan: StackPlan,
}

/// Advance a stepped Stack search by at most `max_steps` expansions. Returns true while work
/// remains (node budget not reached and fewer than 200 consecutive failed descents).
pub fn stack_spec_step(spec: &mut StackSpec, max_steps: u32) -> bool {
    let mut steps = 0u32;
    while spec.s.node_count() < spec.target_nodes && spec.fails < 200 {
        if steps >= max_steps { return true; }
        if spec.s.think_once() { spec.fails = 0 } else { spec.fails += 1; }
        steps += 1;
    }
    false
}

/// Current node count of a stepped Stack search.
pub fn stack_spec_nodes(spec: &StackSpec) -> usize { spec.s.node_count() }

impl CcStyleBot {
    /// Setup half of `choose_inner`, without mutating `self` (uses zero-clone `reroot_cloned`).
    fn prepare_search_nonmut(&self, v: &View) -> CcSearch {
        let next_seed = self.seed.wrapping_add(1);
        let mut w = self.w.clone();
        let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
        w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
        let root = root_from_view(v);
        let plan = self.plan.clone();
        let kept = if plan.is_some() || self.cancel.is_some() { None } else {
            self.keep.as_ref().and_then(|b| { let (s, mv) = &**b; s.reroot_cloned(mv, root.clone(), w.clone()) })
        };
        if crate::cfg::var("V3_REUSE_DBG").is_ok() { eprintln!("REUSE {} kept {}", self.label, kept.as_ref().map_or(0, |s| s.node_count())); }
        let mut s = kept.unwrap_or_else(|| CcSearch::new_with_cap(root, w, next_seed, self.nodes.min(1 << 17)));
        s.plan = plan;
        s.cancel = self.cancel.clone();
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

    /// [`CcStyleBot::spec_begin`] but reusing a background pre-search (`bg`) of this turn's
    /// position: the tree is specialized on the real queue (the newly revealed piece) and, when
    /// that succeeds, keeps every node already searched in the animation window.
    /// Returns `(spec, hit)`; `hit == false` means a fresh search was prepared.
    pub fn spec_begin_with_bg(&self, v: &View, bg: Option<CcSearch>) -> (NormalSpec, bool) {
        if let Some(mut s) = bg.filter(|_| self.cancel.is_none()) {
            let mut w = self.w.clone();
            let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
            w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
            let root = root_from_view(v);
            if s.specialize_new_piece(root, w.clone(), None) && s.node_count() > 1 {
                if let Some(m) = &self.mlp {
                    let opp = crate::features::side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                    s.nn = Some(NnCtx { mlp: m.clone(), scale: self.nn_scale, opp, root_pending: v.me.pending });
                }
                return (NormalSpec { target_nodes: self.nodes, next_seed: self.seed.wrapping_add(1), w, plan: None, s, fails: 0 }, true);
            }
        }
        (self.spec_begin(v), false)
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

    /// [`CcStyleBot::spec_finish`] without the top-up to `target_nodes`: the search stops at the
    /// nodes already expanded (Cold-Clear-style `thinkTimeMs`). At least one root expansion is
    /// guaranteed so `finish_search` always has candidates. The retained tree is saved exactly as
    /// `spec_finish` does, so background thinking can keep deepening it.
    pub fn spec_finish_now(&mut self, v: &View, mut spec: NormalSpec) -> Option<Move> {
        self.seed = spec.next_seed;
        if spec.s.node_count() <= 1 { spec.s.think_once(); }
        let m = self.finish_search(v, spec.s);
        match (m, self.keep.as_mut()) { (Some(mv), Some(k)) => k.1 = mv, _ => self.keep = None }
        m
    }

    /// [`Bot::choose`] with a temporary node cap: the search stops at `min(self.nodes, cap)` nodes.
    /// Used by the timed path for a stack search that cannot be stepped (the trigger decision
    /// enters Stack mode inside the Normal decision). Identical to `choose` when `cap >= self.nodes`.
    pub fn choose_capped(&mut self, v: &View, cap: usize) -> Option<Move> {
        let saved = self.nodes;
        self.nodes = saved.min(cap.max(1));
        let m = self.choose_inner(v);
        self.nodes = saved;
        match (m, self.keep.as_mut()) { (Some(mv), Some(k)) => k.1 = mv, _ => self.keep = None }
        m
    }

    /// Node count of the retained tree (0 when there is none).
    pub fn keep_node_count(&self) -> usize { self.keep.as_ref().map_or(0, |b| b.0.node_count()) }

    /// Run the Normal search when the current piece is already at the mid-board `state`
    /// (after an interrupted stall route): the root's first-ply moves are only the placements
    /// reachable from there. Same weights, node budget and move choice as [`Bot::choose`]; the
    /// bot's retained tree, seed and counters are left untouched.
    pub fn choose_from_state(&self, v: &View, state: RootState) -> Option<Move> {
        let mut b = CcStyleBot { nodes: self.nodes, w: self.w.clone(), seed: self.seed, label: self.label.clone(), mlp: self.mlp.clone(), nn_scale: self.nn_scale, keep: None, reuse: false, strict_fail: false, plan: None, cancel: None, fire_now: false, pdiag: (0, 0, 0), last: None, root_state: Some(state) };
        b.choose_inner(v)
    }

    fn choose_inner(&mut self, v: &View) -> Option<Move> {
        self.seed = self.seed.wrapping_add(1);
        let mut w = self.w.clone();
        let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
        w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
        let kept = if self.root_state.is_some() { None } else {
            self.keep.take().and_then(|b| { let (mut s, mv) = *b; if s.reroot(&mv, root_from_view(v), w.clone()) { Some(s) } else { None } })
        };
        if crate::cfg::var("V3_REUSE_DBG").is_ok() { eprintln!("REUSE {} kept {}", self.label, kept.as_ref().map_or(0, |s| s.node_count())); }
        let kept = if self.plan.is_some() || self.cancel.is_some() { None } else { kept };
        let mut s = kept.unwrap_or_else(|| {
            let mut s = CcSearch::new_with_cap(root_from_view(v), w, self.seed, self.nodes.min(1 << 17));
            s.root_state = self.root_state;
            s
        });
        s.plan = self.plan.clone();
        s.cancel = self.cancel.clone();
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
        self.last = None;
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
        if self.reuse {
            self.keep = cands.first().map(|c| Box::new((s, c.0)));
        } else {
            self.keep = None;
            // V3_VNET chooser: keep the tree for the candidate list (no effect when V3_VNET is not set)
            if !cands.is_empty() && crate::cfg::var("V3_VNET").is_ok() { self.last = Some(Box::new(s)); }
        }
        if cands.is_empty() && !self.w.tall_ok {
            // every move was pruned by the height-22 safety margin, but the sim only ends the game when the
            // spawn area is blocked: search again with the sim's rule instead of giving up
            let mut b = CcStyleBot { nodes: self.nodes, w: self.w.clone(), seed: self.seed, label: self.label.clone(), mlp: self.mlp.clone(), nn_scale: self.nn_scale, keep: None, reuse: self.reuse, strict_fail: false, plan: None, cancel: self.cancel.clone(), fire_now: false, pdiag: (0, 0, 0), last: None, root_state: self.root_state };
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
        if self.w.dodge_h > 0 && incoming > 0 && cands[0].3 > 0 {
            // rule-based cancel dodge: take the garbage first, attack after it has risen
            let best = cands[0].1;
            if let Some(c) = cands.iter().find(|c| c.3 <= 0 && c.1 >= best.saturating_sub(self.w.dodge_gap)
                && { let h = c.4.heights(); (3..=6).all(|x| incoming + h[x] <= self.w.dodge_h) }) {
                return Some(c.0);
            }
        }
        if self.w.od_ren > 0 && v.opp.ren >= self.w.od_ren - 1 && cands[0].3 > 0 {
            // rule-based opponent-side dodge: the opponent is mid-combo, so its next clears would cancel our attack
            let best = cands[0].1;
            if let Some(c) = cands.iter().find(|c| c.3 <= 0 && c.1 >= best.saturating_sub(self.w.od_gap)
                && { let h = c.4.heights(); (3..=6).all(|x| incoming + h[x] <= self.w.od_h) }) {
                return Some(c.0);
            }
        }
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
                             slots: 0, ev_i: 0, ev_rem: 0, vrise: 0, oi: 0, orem: 0 };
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
        // Every rank i < 256 and every d (all perfect-square numerators of the 32-bit fast path
        // exhaustively, the larger ones sampled): the fast quotients must equal the integer division.
        let mut rng = Rng::new(9);
        for i in 0..256usize {
            let m = i as i64 * i as i64 + 1;
            let md = m as u64;
            // exhaustive over every numerator with d*d <= u32::MAX (the wasm32 32-bit path)
            for d in 0..65_536i64 {
                let num = (d * d) as u32;
                assert_eq!(div_rank(d, i), (d * d / m) as u64, "i {i} d {d}");
                assert_eq!(div_rank_32(num, md as u32) as u64, (num as u64 / md), "32-bit i {i} d {d}");
            }
            for d in [0i64, 1, 2, 10, 11, 100, 1_000, 1 << 20, 1 << 31, 2_000_000_000] {
                assert_eq!(div_rank(d, i), (d * d / m) as u64, "i {i} d {d}");
            }
            for _ in 0..50_000 { let d = (rng.next_u64() % 2_000_000_001) as i64; assert_eq!(div_rank(d, i), (d * d / m) as u64, "i {i} d {d}"); }
            // negative weights (`v - minv + 10` can be negative) go through the u128 fallback
            for d in [-1i64, -2, -(1i64 << 40), i64::MIN] {
                let dd = d as u64;
                assert_eq!(div_rank(d, i), ((dd as u128 * dd as u128) / (i as u128 * i as u128 + 1)) as u64);
            }
        }
        // i >= 256 falls back to the real division
        for i in [256usize, 257, 1000] { let m = i as i64 * i as i64 + 1; for d in [0i64, 12345, 2_000_000_000] { assert_eq!(div_rank(d, i), (d * d / m) as u64); } }
    }

    #[test]
    fn fast_key_map_matches_hash_map() {
        // get-or-insert over 300k keys (many duplicates), with growth: ids and lookups must match a
        // std HashMap exactly; the empty sentinel must not confuse key 0 with an empty slot.
        let mut rng = Rng::new(0x4b17);
        let mut map = FastKeyMap::new();
        let mut want: std::collections::HashMap<u64, u32> = std::collections::HashMap::new();
        let mut next = 0u32;
        for step in 0..300_000u32 {
            let k = match step % 7 { 0 => 0, 1 => u64::MAX, _ => rng.next_u64() >> (step % 32) };
            let before = want.len();
            let (id, fresh) = map.get_or_insert(k, next);
            let r = *want.entry(k).or_insert_with(|| { next += 1; next - 1 });
            assert_eq!(id, r);
            assert_eq!(fresh, want.len() > before);
            assert_eq!(map.get(&k), Some(r));
        }
        assert_eq!(map.len as usize, want.len());
        for (k, v) in want.iter() { assert_eq!(map.get(k), Some(*v)); }
        // with_capacity + insert (the reroot rebuild) keeps every id, including a duplicate key
        let mut m2 = FastKeyMap::with_capacity(100);
        for i in 0..100u32 { m2.insert(rng.next_u64(), i); }
        m2.insert(42, 7); m2.insert(42, 9);
        assert_eq!(m2.get(&42), Some(9));
    }

    #[test]
    fn process_edges_matches_reference() {
        // The arena version returns the same max and live count, and leaves the slice sorted, as the
        // old Vec-based implementation.
        let mut rng = Rng::new(0x9e01);
        let mut sort_buf = Vec::new();
        for round in 0..20_000u32 {
            let n = rng.below(40) as usize;
            let mut nodes: Vec<Node> = Vec::new();
            for _ in 0..40 {
                let nd = Node::new(rng.below(2000) as i32 - 1000, 0);
                nodes.push(nd);
            }
            let mut edges: Vec<Edge> = (0..n).map(|_| Edge {
                mv: Move { pl: crate::board::Placement { piece: Piece::I, rot: 0, x: 0, y: 0, spin: crate::piece::Spin::None }, hold: false, inputs: 0, soft_rows: 0, time_ms: 0 },
                rv: rng.below(200) as i32 - 100, atk: if rng.below(2) == 0 { -1 } else { rng.below(5) as i32 },
                child: rng.below(40),
            }).collect();
            for nd in nodes.iter_mut() { if rng.below(4) == 0 { nd.death = true; } }
            // reference: current values, stable sort by (val, spike) descending with dead last
            let val = |e: &Edge| -> Option<(i32, i32)> { let c = &nodes[e.child as usize]; if c.death { None } else { Some((c.val + e.rv, c.spike + if e.atk >= 0 { e.atk } else { 0 })) } };
            let mut pairs: Vec<(Option<(i32, i32)>, Edge)> = edges.iter().map(|e| (val(e), *e)).collect();
            let sorted_already = pairs.windows(2).all(|w| cmp_val(&w[0].0, &w[1].0) != std::cmp::Ordering::Greater);
            if !sorted_already { pairs.sort_by(|a, b| cmp_val(&a.0, &b.0)); }
            let mut want_n = pairs.len();
            while want_n > 0 && pairs[want_n - 1].0.is_none() { want_n -= 1; }
            let want_best = pairs[..want_n].iter().fold(None, |b: Option<(i32, i32)>, p| {
                Some(match b {
                    None => p.0.unwrap(),
                    Some(x) => (x.0.max(p.0.unwrap().0), x.1.max(p.0.unwrap().1)),
                })
            });
            let (got_best, got_n) = process_edges(&nodes, &mut edges, &mut sort_buf);
            assert_eq!((got_best, got_n), (want_best, want_n), "round {round}");
            for j in 0..got_n { assert_eq!(Some(edges[j]), Some(pairs[j].1), "round {round} j {j}"); }
            for j in got_n..n { assert!(val(&edges[j]).is_none()); }
        }
    }

    #[test]
    fn edge_range_arena_keeps_children_alive() {
        // Kids ranges are stable while the arena grows (no Vec<Edge> per node is ever reallocated):
        // append three lists, then read all three back after the arena reallocates.
        let mut pool: Vec<Edge> = Vec::with_capacity(2);
        let mk = |c: u32| Edge { mv: Move { pl: crate::board::Placement { piece: Piece::O, rot: 0, x: 0, y: 0, spin: crate::piece::Spin::None }, hold: false, inputs: 0, soft_rows: 0, time_ms: 0 }, rv: 0, atk: -1, child: c };
        let mut ranges = Vec::new();
        for g in 0..3u32 {
            let start = pool.len() as u32;
            for i in 0..5u32 { pool.push(mk(g * 10 + i)); }
            ranges.push(EdgeRange { start, len: 5 });
        }
        for (g, r) in ranges.iter().enumerate() {
            let got: Vec<u32> = pool[r.start as usize..r.start as usize + r.len as usize].iter().map(|e| e.child).collect();
            assert_eq!(got, (0..5).map(|i| g as u32 * 10 + i).collect::<Vec<_>>());
        }
        // shrinking a range (process dropping dead tail edges) never moves the others
        ranges[0].len = 3;
        assert_eq!(pool[ranges[1].start as usize].child, 10);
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
                       ren: -1, bag: 0, inc: 0, clean: true, slots: 0, ev_i: 0, ev_rem: 0, vrise: 0, oi: 0, orem: 0 };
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
        for f in 0..2 {
            let mut m = base;
            match f { 0 => m.oi = 1, _ => m.orem = 1 }
            assert_ne!(key_s(&base), key_s(&m));
        }
        let _ = key_s_ref(&base);
    }
}

/// CancelPlan bookkeeping: own garbage cancelled earliest first, the rest split by the opponent forecast window.
#[cfg(test)]
mod cancel_tests {
    use super::*;
    #[test]
    fn advance_c_cancels_own_then_splits_by_forecast() {
        // a 4-line tetris ready in column 0 (I vertical)
        let mut b = Board::default();
        for y in 0..4 { b.rows[y] = crate::board::FULL & !1; }
        b.rows[4] = 1 << 9; // no perfect clear
        let sb = SB { board: b, queue: vec![Piece::I, Piece::O], hold: None, b2b: false, ren: -1, bag: 0, inc: 0 };
        let s0 = S::from_sb(&sb);
        let mut ms = Vec::new();
        crate::movegen::gen_piece(&b, Piece::I, false, &mut ms);
        let mv = *ms.iter().find(|m| { let mut t = s0; advance_s(&mut t, m).0 == 4 }).expect("tetris move");
        let cp = CancelPlan { ev: vec![(1, 1), (3, 1)], opp: vec![(0, 5), (2, 1), (9, 3)], clear_slots: 2, vuln_slots: 4 };
        let mut s = s0;
        let (lines, attack, _, _, rose, alive, own, ocx) = advance_c(&mut s, &mv, &cp, true);
        assert_eq!((lines, attack), (4, 4));
        assert_eq!(own, 2); // both own events cancelled
        assert_eq!(ocx, 1); // forecast at slot 0 is before our lock, slot 2 is in the window, slot 9 is not
        assert_eq!((rose, alive), (0, true));
        assert_eq!((s.slots, s.ev_i, s.oi, s.orem), (3, 2, 2, 0));
        assert_eq!(cancel_left(&s, &cp), 0);
        // without the attack the first event rises after the lock (cx_rise) and the second is still waiting
        let mut s = s0;
        let quiet = *ms.iter().find(|m| { let mut t = s0; advance_s(&mut t, m).0 == 0 }).unwrap();
        let (_, _, _, _, rose, _, own, ocx) = advance_c(&mut s, &quiet, &cp, true);
        assert_eq!((rose, own, ocx, cancel_left(&s, &cp)), (1, 0, 0, 1));
    }
}

/// Think-ahead invariants: re-rooting onto `child(mv)` and re-specializing on the newly revealed
/// piece must leave a valid DAG (every node reachable, depth-consistent, and present in `maps[d]`
/// under exactly the state key `advance_p` produces).
#[cfg(test)]
mod think_ahead_tests {
    use super::*;
    use crate::board::FULL;

    /// A board with a 4-wide open well in columns 3..=6 and `hl` rows of solid sides.
    fn well_board(hl: usize) -> Board {
        let mut b = Board::default();
        let side = FULL & !(0b1111u16 << 3);
        for y in 0..hl { b.rows[y] = side; }
        // a little unevenness on the sides so placements differ
        for y in hl..hl + 2 { b.rows[y] = 0b0000_0011; }
        b
    }

    fn root(board: Board) -> SB {
        SB {
            board,
            queue: vec![Piece::T, Piece::I, Piece::L, Piece::J, Piece::S, Piece::Z, Piece::O, Piece::T],
            hold: Some(Piece::O),
            b2b: false,
            ren: -1,
            bag: 0,
            inc: 0,
        }
    }

    fn expand_to(s: &mut CcSearch, target: usize) {
        let mut fails = 0;
        while s.node_count() < target && fails < 200 {
            if s.think_once() { fails = 0 } else { fails += 1; }
        }
        assert!(s.node_count() >= target / 2, "search stalled at {} nodes", s.node_count());
    }

    type StateOf = std::collections::HashMap<u32, S>;

    /// Reconstruct the state of every node from the root and check the DAG invariants.
    fn check_dag(s: &CcSearch) {
        let mut states: StateOf = std::collections::HashMap::with_capacity(s.nodes.len());
        states.insert(0, s.root_s);
        let mut queue = vec![0u32];
        let mut head = 0;
        while head < queue.len() {
            let id = queue[head];
            head += 1;
            let st = *states.get(&id).unwrap();
            let ki = s.nodes[id as usize].kids;
            if ki == NONE { continue; }
            let visit = |child: u32, c: S, states: &mut StateOf, queue: &mut Vec<u32>| {
                if let Some(prev) = states.get(&child) {
                    assert_eq!(key_s(prev), key_s(&c), "node {child} reached with two different states");
                } else {
                    states.insert(child, c);
                    queue.push(child);
                }
            };
            match s.kids[ki as usize] {
                Kids::Known(r) => {
                    let edges: Vec<Edge> = s.edge_pool[r.start as usize..r.start as usize + r.len as usize].to_vec();
                    for e in edges.iter() {
                        let mut c = st;
                        advance_p(&mut c, &e.mv, s.plan.as_ref());
                        visit(e.child, c, &mut states, &mut queue);
                    }
                }
                Kids::Spec { start, len } => {
                    for gi in 0..len as usize {
                        let (p, r) = s.spec_pool[start as usize + gi];
                        let mut c0 = st;
                        c0.push(p);
                        c0.bag = bag_after_push(st.bag, p);
                        let edges: Vec<Edge> = s.edge_pool[r.start as usize..r.start as usize + r.len as usize].to_vec();
                        for e in edges.iter() {
                            let mut c = c0;
                            advance_p(&mut c, &e.mv, s.plan.as_ref());
                            visit(e.child, c, &mut states, &mut queue);
                        }
                    }
                }
            }
        }
        // (a search never deletes nodes: children whose edge died stay allocated but unreachable)
        assert!(states.len() * 10 >= s.nodes.len() * 9, "only {} of {} nodes reachable", states.len(), s.nodes.len());
        let mut seen_keys: std::collections::HashMap<(usize, u64), u32> = std::collections::HashMap::new();
        for (id, st) in states.iter() {
            if *id == 0 { continue; } // the root has no key-map entry (rebuild_subtree leaves maps[0] empty)
            let d = s.nodes[*id as usize].depth as usize;
            assert!(d < s.maps.len(), "node {id} depth {d} has no key map");
            assert_eq!(s.maps[d].get(&key_s(st)), Some(*id), "node {id} depth {d} is not in maps[{d}] under its state key");
            assert_eq!(seen_keys.insert((d, key_s(st)), *id), None, "two reachable nodes share the depth-{d} key");
        }
    }

    #[test]
    fn reroot_to_child_and_specialize_normal_keeps_dag_valid() {
        let r = root(well_board(7));
        let mut s = CcSearch::new_with_cap(r.clone(), StdW::default(), 0x5eed, 1 << 16);
        expand_to(&mut s, 20_000);
        let cands = s.candidates();
        assert!(!cands.is_empty());
        let mv = cands[0].0;
        let mut bg = s.reroot_to_child_cloned(&mv).expect("reroot onto the decided child");
        assert!(bg.plan.is_none());
        // the new root is exactly the position after `mv` (no new piece yet)
        let mut pred = r.clone();
        advance(&mut pred, &mv);
        assert_eq!(bg.root.queue, pred.queue);
        expand_to(&mut bg, 30_000);
        // reveal the next piece through the real 7-bag
        let piece = Piece::I;
        let mut new_root = pred;
        new_root.queue.push(piece);
        new_root.bag = bag_after_push(new_root.bag, piece);
        assert!(bg.specialize_new_piece(new_root, StdW::default(), None), "specialization must succeed");
        assert!(bg.node_count() > 10_000, "kept {} nodes", bg.node_count());
        check_dag(&bg);
        expand_to(&mut bg, 40_000);
        check_dag(&bg);
    }

    fn stack_plan(ev: Vec<(u8, u8)>) -> StackPlan {
        StackPlan {
            ev,
            clear_slots: 3,
            well: 3,
            knee: 12,
            cap: 20,
            w_overcap: -76,
            hcx_unk: -2,
            step_risk: -1,
            fire: true,
            fire_hcx: -1599,
            fire_unk: -92,
            fire_hollow: -1014,
            fire_danger: -25,
            vuln_slots: 3,
            min_hf: 4,
        }
    }

    fn stack_tree(plan: StackPlan) -> CcSearch {
        let r = root(well_board(9));
        let mut s = CcSearch::new_with_cap(r, StdW::default(), 0x5757, 1 << 16);
        s.plan = Some(plan);
        expand_to(&mut s, 20_000);
        s
    }

    #[test]
    fn specialize_stack_plan_preserves_fire_and_dag_valid() {
        for ev in [Vec::new(), vec![(2u8, 4u8), (5, 6), (9, 3)]] {
            let plan = stack_plan(ev);
            let mut s = stack_tree(plan.clone());
            assert!(!s.candidates().is_empty());
            let before = s.node_count();
            assert!(before >= 10_000);
            // the newly revealed piece appends to the root queue: same board, one more piece
            let piece = Piece::L;
            let mut new_root = s.root.clone();
            new_root.queue.push(piece);
            new_root.bag = bag_after_push(new_root.bag, piece);
            assert!(s.specialize_new_piece(new_root, StdW::default(), Some(plan.clone())), "stack specialization must succeed (ev len {})", plan.ev.len());
            assert!(s.node_count() > 10_000, "kept {} nodes", s.node_count());
            check_dag(&s);
            // plan values: a fired node's continuation value is at least its stop value
            let mut fired = 0;
            for n in s.nodes.iter() {
                if n.fire > NO_FIRE { fired += 1; assert!(n.val >= n.fire, "val {} < fire {}", n.val, n.fire); }
                // `closed` means nothing left to expand: every live child must be closed
                if n.closed && n.kids != NONE {
                    let k = n.kids as usize;
                    let closed = match s.kids[k] {
                        Kids::Known(r) => s.edge_pool[r.start as usize..r.start as usize + r.len as usize].iter().all(|e| s.nodes[e.child as usize].closed),
                        Kids::Spec { start, len } => (0..len as usize).all(|gi| {
                            let r = s.spec_pool[start as usize + gi].1;
                            s.edge_pool[r.start as usize..r.start as usize + r.len as usize].iter().all(|e| s.nodes[e.child as usize].closed)
                        }),
                    };
                    assert!(closed, "a closed node has an open child");
                }
            }
            assert!(fired > 0, "a firing stack plan must produce stop values");
            assert!(s.root_fire() > NO_FIRE, "root_fire must be a real stop value");
            let n = s.node_count();
            expand_to(&mut s, n + 10_000);
            check_dag(&s);
        }
    }
}

/// pv_line replays the tree's line under the tree's own garbage model (adversarial review 2 #5).
#[cfg(test)]
mod pv_line_tests {
    use super::*;
    use crate::game::{PlayerState, View};

    fn cells(b: &Board) -> u32 { (0..40).map(|y| b.rows[y].count_ones()).sum() }

    #[test]
    fn line_is_a_real_game_line() {
        for (seed, rise) in [(3u64, true), (4, true), (5, false), (6, false)] {
            let mut me = PlayerState::new(seed, 5);
            for y in 0..3 { me.board.rows[y] = crate::board::FULL & !(1 << (seed as usize % 10)); }
            let op = PlayerState::new(seed + 100, 5);
            let v = View { me: &me, opp: &op, now: 0 };
            let mut w = crate::cceval::StdW::default();
            w.cx_rise = rise;
            let mut s = CcSearch::new(root_from_view(&v), w, 3);
            let cp = CancelPlan { ev: vec![(1, 4), (3, 2)], opp: vec![], clear_slots: 2, vuln_slots: 4 };
            s.cancel = Some(cp.clone());
            for _ in 0..5000 { s.think_once(); }
            let mut checked = 0;
            for (mv, ..) in s.candidates().iter().take(12) {
                let (b, len, rose, alive) = s.pv_line(mv, Some(&cp)).unwrap();
                if !alive { continue; }
                // a real board: no full rows, and the cells add up (4 per piece, 10 per risen solid row, minus clears)
                // (the risen garbage stands in as solid rows at the bottom)
                assert!((rose as usize..40).all(|y| b.rows[y] != crate::board::FULL), "full row left: seed {seed} rise {rise}");
                let added = cells(&me.board) + 4 * len as u32 + 10 * rose as u32;
                assert!(added >= cells(&b) && (added - cells(&b)) % 10 == 0, "cells: seed {seed} rise {rise} {added} {}", cells(&b));
                assert!(rose <= 6);
                checked += 1;
            }
            assert!(checked >= 4);
        }
    }

    #[test]
    fn filled_line_reaches_visible_queue() {
        for (seed, rise) in [(7u64, true), (8, false)] {
            let me = PlayerState::new(seed, 5);
            let op = PlayerState::new(seed + 100, 5);
            let v = View { me: &me, opp: &op, now: 0 };
            let mut w = crate::cceval::StdW::default();
            w.cx_rise = rise;
            let mut s = CcSearch::new(root_from_view(&v), w, 3);
            let cp = CancelPlan { ev: vec![(1, 4), (3, 2)], opp: vec![], clear_slots: 2, vuln_slots: 4 };
            s.cancel = Some(cp.clone());
            for _ in 0..5000 { s.think_once(); }
            let target = s.root().queue.len() as u8;
            let mut checked = 0;
            for (mv, ..) in s.candidates().iter().take(12) {
                let (b, len, rose, alive) = s.pv_line_filled(mv, Some(&cp), target).unwrap();
                if !alive { continue; }
                assert_eq!(len, target, "seed {seed} rise {rise}");
                assert!((rose as usize..40).all(|y| b.rows[y] != crate::board::FULL), "full row left: seed {seed} rise {rise}");
                let added = cells(&me.board) + 4 * len as u32 + 10 * rose as u32;
                assert!(added >= cells(&b) && (added - cells(&b)) % 10 == 0, "cells: seed {seed} rise {rise} {added} {}", cells(&b));
                assert!(rose <= 6);
                checked += 1;
            }
            assert!(checked >= 4);
        }
    }
}

#[cfg(test)]
mod root_state_tests {
    use super::*;
    use crate::movegen::gen_piece_from;

    #[test]
    fn root_state_restricts_first_ply_moves_to_the_reachable_set() {
        let board = Board::from_strings(&["##........", "#...######", "##.#######"]);
        let root = SB {
            board,
            queue: vec![Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z, Piece::I, Piece::O],
            hold: None,
            b2b: false,
            ren: -1,
            bag: 0,
            inc: 0,
        };
        let state = RootState { x: 2, y: 10, rot: 2, already_held: true };
        let mut s = CcSearch::new(root, crate::cceval::StdW::default(), 3);
        s.root_state = Some(state);
        for _ in 0..1000 {
            if !s.think_once() { break; }
        }
        let mut allowed = Vec::new();
        gen_piece_from(&board, Piece::T, state.x, state.y, state.rot, false, &mut allowed);
        let cands = s.candidates();
        assert!(!cands.is_empty());
        for (mv, ..) in cands.iter() {
            assert!(!mv.hold, "already-held root must not offer HOLD");
            assert_eq!(mv.pl.piece, Piece::T);
            assert!(allowed.iter().any(|a| a.pl == mv.pl && a.inputs == mv.inputs && a.time_ms == mv.time_ms),
                "candidate {mv:?} is not reachable from the root state");
        }
    }

    #[test]
    fn root_state_search_works_with_a_blocked_spawn() {
        // rows 19/20 block the spawn columns (3..6); a vertical I at x=0 can clear them.
        let mut board = Board::default();
        for y in 0..19 { board.rows[y] = 1; }
        board.rows[19] = crate::board::FULL & !1;
        board.rows[20] = crate::board::FULL & !1;
        let mut me = crate::game::PlayerState::new(0, 4);
        me.board = board;
        me.current = Piece::I;
        me.queue = vec![Piece::T, Piece::L, Piece::J, Piece::S];
        me.hold = Some(Piece::Z);
        me.seen = vec![Piece::I, Piece::T, Piece::L, Piece::J, Piece::S];
        let opp = crate::game::PlayerState::new(1, 4);
        let v = crate::game::View { me: &me, opp: &opp, now: 1000 };
        let bot = CcStyleBot::new(5000);
        let state = RootState { x: 0, y: 21, rot: 1, already_held: false };
        assert!(board.fits(Piece::I, 1, 0, 21));
        let mv = bot.choose_from_state(&v, state);
        assert!(mv.is_some(), "restricted search returned no move with blocked spawn");
    }
}
