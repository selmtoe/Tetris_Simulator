//! REN expectation by virtual-next rollouts (spec section 13).
//!
//! The known queue (current + previews) is extended with random 7-bag-consistent pieces.
//! A simulated player then repeatedly looks only at current + 5 previews + hold, runs a
//! small exact DFS over *line-clearing* placements inside that visible window (maximise
//! the number of consecutive clearing locks, ties broken by attack), plays the first move
//! of the best line, reveals one more piece and repeats, until no clearing placement
//! exists or `MAX_LOCKS` locks were played. The result is averaged over N samples.
//!
//! Works on any board (garbage holes, overhangs, spins): placements come from the real
//! move generator (`crate::movegen::gen_piece`, SRS kicks + soft drops) and attack from
//! `crate::rules::score_lock`. No shape features are used.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};

use crate::board::Board;
use crate::game::Rng;
use crate::movegen::{gen_piece, Move};
use crate::piece::Piece;
use crate::rules::score_lock;

/// Previews visible to the simulated player (in addition to the current piece).
pub const PREVIEWS: usize = 5;
/// Cap on the number of locks in one rollout (= max clears counted per sample).
pub const MAX_LOCKS: usize = 20;
/// DFS expansions allowed per root decision (safety bound; see RESULT.md).
pub const NODE_BUDGET: u32 = 3000;
/// Pieces in one extended sequence: enough for MAX_LOCKS locks, one hold-from-empty and
/// the last visible window.
const SEQ_LEN: usize = MAX_LOCKS + PREVIEWS + 2;

// ---------------------------------------------------------------------------------------
// hashing

#[derive(Default)]
struct IdHasher(u64);
impl Hasher for IdHasher {
    fn finish(&self) -> u64 { self.0 }
    fn write(&mut self, bytes: &[u8]) { for &b in bytes { self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(0x51_7cc1_b727_220a_95); } }
    fn write_u64(&mut self, v: u64) { self.0 = v; }
}
type Map<K, V> = HashMap<K, V, BuildHasherDefault<IdHasher>>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key { board: Board, meta: u64 }
impl Hash for Key {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let mut x = self.meta.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for c in self.board.rows.chunks_exact(4) {
            let w = c[0] as u64 | (c[1] as u64) << 16 | (c[2] as u64) << 32 | (c[3] as u64) << 48;
            x = (x ^ w).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x ^= x >> 29;
        }
        h.write_u64(x);
    }
}

#[inline]
fn key(board: &Board, seq: &[Piece], hold: Option<Piece>, b2b: bool, ren: i32) -> Key {
    debug_assert!(seq.len() <= 7);
    let mut m = 0u64;
    for (i, &p) in seq.iter().enumerate() { m |= (p as u64) << (3 * i); }
    m |= (seq.len() as u64) << 21;
    m |= (hold.map_or(0, |p| p as u64 + 1)) << 24;
    m |= (b2b as u64) << 28;
    m |= ((ren.clamp(-1, 13) + 1) as u64) << 29;
    Key { board: *board, meta: m }
}

// ---------------------------------------------------------------------------------------
// search

/// One line-clearing option from a state.
#[derive(Clone, Copy, Debug)]
pub struct Child {
    pub board: Board,
    pub mv: Move,
    /// queue entries consumed (1, or 2 for a hold from an empty hold slot)
    pub consumed: u8,
    pub hold: Option<Piece>,
    pub b2b: bool,
    pub ren: i32,
    pub attack: u16,
}

/// Fewest filled cells a row needs before `p` can complete it (cells of `p` in one row).
#[inline]
fn can_clear(board: &Board, p: Piece) -> bool {
    let need = match p { Piece::I => 6, Piece::T | Piece::L | Piece::J => 7, _ => 8 };
    let top = board.height_max() as usize;
    board.rows[..top].iter().any(|r| r.count_ones() >= need)
}

/// A cached clearing placement of one piece on one board.
#[derive(Clone, Copy)]
struct ClearMove { after: Board, mv: Move, lines: u8 }

#[derive(Default)]
pub struct RenSearch {
    memo: Map<Key, (u8, u16)>,
    /// (board, piece) -> index into `gens`: distinct clearing placements (by result + spin)
    gen_idx: Map<Key, u32>,
    gens: Vec<Vec<ClearMove>>,
    /// statistics: move-generator calls
    pub gen_calls: u64,
    root: Map<Key, Option<Child>>,
    moves: Vec<Move>,
    pool: Vec<Vec<Child>>,
    nodes: u32,
    gen_used: usize,
    /// total DFS expansions (statistics)
    pub expansions: u64,
    /// root decisions that hit NODE_BUDGET (statistics)
    pub truncated: u64,
}

impl RenSearch {
    pub fn new() -> RenSearch { RenSearch::default() }

    pub fn clear(&mut self) {
        self.memo.clear();
        self.root.clear();
        self.gen_idx.clear();
        for g in self.gens.iter_mut() { g.clear(); }
        self.gen_used = 0;
    }

    /// Index of the cached clearing placements of `p` on `board`.
    fn clears_of(&mut self, board: &Board, p: Piece) -> usize {
        let k = Key { board: *board, meta: p as u64 };
        if let Some(&i) = self.gen_idx.get(&k) { return i as usize; }
        let i = self.gen_used;
        self.gen_used += 1;
        if self.gens.len() <= i { self.gens.push(Vec::new()); }
        let mut list = std::mem::take(&mut self.gens[i]);
        list.clear();
        if can_clear(board, p) {
            self.gen_calls += 1;
            self.moves.clear();
            gen_piece(board, p, false, &mut self.moves);
            for m in &self.moves {
                let mut nb = *board;
                let lines = nb.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32);
                if lines == 0 { continue; }
                if list.iter().any(|c| c.mv.pl.spin == m.pl.spin && c.after == nb) { continue; }
                list.push(ClearMove { after: nb, mv: *m, lines: lines as u8 });
            }
        }
        self.gens[i] = list;
        self.gen_idx.insert(k, i as u32);
        i
    }

    /// All distinct clearing children of a state whose visible pieces are `seq`
    /// (`seq[0]` = current).
    fn expand(&mut self, board: &Board, seq: &[Piece], hold: Option<Piece>, b2b: bool, ren: i32, out: &mut Vec<Child>) {
        out.clear();
        if seq.is_empty() { return; }
        let cur = seq[0];
        let mut opts: [(Piece, u8, Option<Piece>, bool); 2] = [(cur, 1, hold, false); 2];
        let mut n = 1;
        match hold {
            Some(h) => { if h != cur { opts[1] = (h, 1, Some(cur), true); n = 2; } }
            None => { if seq.len() >= 2 { opts[1] = (seq[1], 2, Some(cur), true); n = 2; } }
        }
        let ren = ren.min(crate::rules::rules().ren_cap() as i32); // the REN bonus saturates here
        for &(p, consumed, nh, used_hold) in &opts[..n] {
            let gi = self.clears_of(board, p);
            for c in self.gens[gi].iter() {
                let (mut b, mut r) = (b2b, ren);
                let info = score_lock(c.lines as u32, c.mv.pl.spin, &c.after, &mut b, &mut r);
                let attack = info.attack as u16;
                if out.iter().any(|o| o.consumed == consumed && o.hold == nh && o.b2b == b && o.attack == attack && o.board == c.after) { continue; }
                let mut mv = c.mv;
                mv.hold = used_hold;
                out.push(Child { board: c.after, mv, consumed, hold: nh, b2b: b, ren: r, attack });
            }
        }
    }

    /// Best (further clearing locks, attack) using only the pieces in `seq` (+ hold).
    /// Third value: false if the node budget cut the subtree (result is a lower bound).
    fn best(&mut self, board: &Board, seq: &[Piece], hold: Option<Piece>, b2b: bool, ren: i32) -> (u8, u16, bool) {
        if seq.is_empty() { return (0, 0, true); }
        let k = key(board, seq, hold, b2b, ren);
        if let Some(&(c, a)) = self.memo.get(&k) { return (c, a, true); }
        if self.nodes >= NODE_BUDGET { return (0, 0, false); }
        self.nodes += 1;
        self.expansions += 1;
        let mut kids = self.pool.pop().unwrap_or_default();
        self.expand(board, seq, hold, b2b, ren, &mut kids);
        let mut best = (0u8, 0u16);
        let mut exact = true;
        for c in kids.iter() {
            let (cl, at, ex) = self.best(&c.board, &seq[c.consumed as usize..], c.hold, c.b2b, c.ren);
            exact &= ex;
            let cand = (cl + 1, at + c.attack);
            if cand > best { best = cand; }
        }
        self.pool.push(kids);
        if exact { self.memo.insert(k, best); }
        (best.0, best.1, exact)
    }

    /// The simulated player's move for the visible window `seq` (current + previews):
    /// the clearing child with the best (clears, attack) continuation inside the window.
    /// None = no clearing placement (the REN ends).
    pub fn choose(&mut self, board: &Board, seq: &[Piece], hold: Option<Piece>, b2b: bool, ren: i32) -> Option<Child> {
        let k = key(board, seq, hold, b2b, ren);
        if let Some(c) = self.root.get(&k) { return *c; }
        self.nodes = 0;
        let mut kids = self.pool.pop().unwrap_or_default();
        self.expand(board, seq, hold, b2b, ren, &mut kids);
        let mut best: Option<((u8, u16), Child)> = None;
        let mut exact = true;
        for c in kids.iter() {
            let (cl, at, ex) = self.best(&c.board, &seq[c.consumed as usize..], c.hold, c.b2b, c.ren);
            exact &= ex;
            let cand = (cl + 1, at + c.attack);
            if best.as_ref().map_or(true, |(v, _)| cand > *v) { best = Some((cand, *c)); }
        }
        self.pool.push(kids);
        if !exact { self.truncated += 1; }
        let res = best.map(|b| b.1);
        if exact { self.root.insert(k, res); }
        res
    }

    /// All distinct clearing children of the root (public wrapper of `expand`).
    pub fn root_children(&mut self, board: &Board, seq: &[Piece], hold: Option<Piece>, b2b: bool, ren: i32) -> Vec<Child> {
        let mut kids = Vec::new();
        self.expand(board, seq, hold, b2b, ren, &mut kids);
        kids
    }

    /// Exact window value (clears, attack) of `seq` + hold, as the DFS sees it.
    pub fn window_value(&mut self, board: &Board, seq: &[Piece], hold: Option<Piece>, b2b: bool, ren: i32) -> (u8, u16) {
        self.nodes = 0;
        let (c, a, _) = self.best(board, seq, hold, b2b, ren);
        (c, a)
    }

    /// Play one rollout over a fully given piece sequence (`seq[0]` = current piece).
    /// The player sees `seq[idx..idx + 1 + PREVIEWS]` + hold at each lock.
    /// Returns (clearing locks, attack). Stops when the sequence runs out.
    pub fn play(&mut self, board: &Board, seq: &[Piece], hold: Option<Piece>, b2b: bool, ren: i32) -> (u32, u32) {
        let (mut board, mut hold, mut b2b, mut ren) = (*board, hold, b2b, ren);
        let (mut idx, mut clears, mut attack) = (0usize, 0u32, 0u32);
        for _ in 0..MAX_LOCKS {
            if idx >= seq.len() { break; }
            let end = (idx + 1 + PREVIEWS).min(seq.len());
            let Some(c) = self.choose(&board, &seq[idx..end], hold, b2b, ren) else { break };
            board = c.board; hold = c.hold; b2b = c.b2b; ren = c.ren;
            idx += c.consumed as usize;
            clears += 1;
            attack += c.attack as u32;
        }
        (clears, attack)
    }
}

/// Draw one piece from the remaining-bag mask (0 = fresh bag).
pub fn draw_from_bag(bag: &mut u8, rng: &mut Rng) -> Piece {
    let rem = if *bag == 0 { 0x7f } else { *bag & 0x7f };
    let mut k = rng.below(rem.count_ones());
    for i in 0..7u8 {
        if rem >> i & 1 == 1 {
            if k == 0 { *bag = rem & !(1 << i); return Piece::from_index(i as usize); }
            k -= 1;
        }
    }
    unreachable!()
}

thread_local! {
    static SEARCH: RefCell<RenSearch> = RefCell::new(RenSearch::new());
}

/// REN expectation of a position: (expected further consecutive clearing locks, expected
/// attack from them), averaged over `samples` virtual-next rollouts.
///
/// * `cur` = piece to play now, `queue` = known previews (front = next; any length).
/// * `bag_left` = bitmask (bit = `Piece as u8`) of pieces still in the current bag after
///   the last known queue piece; 0 = the next unknown piece starts a fresh bag.
/// * `ren` = current combo counter (-1 = no combo); it only changes the attack (REN bonus).
pub fn ren_expect(board: &Board, cur: Piece, queue: &[Piece], hold: Option<Piece>, ren: i32, b2b: bool,
                  bag_left: u8, samples: usize, rng: &mut Rng) -> (f32, f32) {
    SEARCH.with(|s| {
        let mut s = s.borrow_mut();
        s.clear();
        ren_expect_with(&mut s, board, cur, queue, hold, ren, b2b, bag_left, samples, rng)
    })
}

/// `ren_expect` with an explicit search object (statistics, no thread-local).
pub fn ren_expect_with(s: &mut RenSearch, board: &Board, cur: Piece, queue: &[Piece], hold: Option<Piece>, ren: i32, b2b: bool,
                       bag_left: u8, samples: usize, rng: &mut Rng) -> (f32, f32) {
    if samples == 0 { return (0.0, 0.0); }
    let mut seq: Vec<Piece> = Vec::with_capacity(SEQ_LEN.max(queue.len() + 1));
    seq.push(cur);
    seq.extend_from_slice(queue);
    let known = seq.len();
    // Fast exit: whether *any* clearing move exists now depends only on cur, hold and
    // (for an empty hold) the first preview. Without one every sample is (0, 0).
    if hold.is_some() || known >= 2 {
        let mut kids = s.pool.pop().unwrap_or_default();
        s.expand(board, &seq[..known.min(2)], hold, b2b, ren, &mut kids);
        let none = kids.is_empty();
        s.pool.push(kids);
        if none { return (0.0, 0.0); }
    }
    // Fully known sequence: all samples are identical.
    if known >= SEQ_LEN {
        let (c, a) = s.play(board, &seq, hold, b2b, ren);
        return (c as f32, a as f32);
    }
    let (mut sc, mut sa) = (0u64, 0u64);
    for _ in 0..samples {
        seq.truncate(known);
        let mut bag = bag_left;
        while seq.len() < SEQ_LEN { seq.push(draw_from_bag(&mut bag, rng)); }
        let (c, a) = s.play(board, &seq, hold, b2b, ren);
        sc += c as u64;
        sa += a as u64;
    }
    (sc as f32 / samples as f32, sa as f32 / samples as f32)
}

/// Deterministic variant for feature vectors: fixed sample count, rng seeded from the
/// position hash (board, pieces, hold, ren, b2b, bag).
pub fn ren_expect_det(board: &Board, cur: Piece, queue: &[Piece], hold: Option<Piece>, ren: i32, b2b: bool,
                      bag_left: u8, samples: usize) -> (f32, f32) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| { h = (h ^ v).wrapping_mul(0x0000_0100_0000_01B3); h ^= h >> 32; };
    for &r in &board.rows { mix(r as u64); }
    mix(cur as u64);
    for &p in queue { mix(p as u64 + 16); }
    mix(hold.map_or(99, |p| p as u64));
    mix((ren + 1) as u64);
    mix(b2b as u64);
    mix(bag_left as u64);
    let mut rng = Rng::new(h);
    ren_expect(board, cur, queue, hold, ren, b2b, bag_left, samples, &mut rng)
}

/// Best way to (start or continue) the REN from this position, with its value = expected REN length
/// (clearing locks) from here. Clearing placements score 1 + rollout expectation after them; before
/// the REN has started (`ren < 0`) and with `seed_well = Some(x)`, non-clearing placements fully inside
/// the 4 columns from x (building the seed) score their rollout expectation minus `delay`.
pub fn start_best(board: &Board, seq: &[Piece], hold: Option<Piece>, b2b: bool, ren: i32, bag: u8,
                  seed_well: Option<i32>, delay: f32, samples: usize, seed: u64) -> Option<(f32, Move)> {
    if seq.is_empty() { return None; }
    let mut s = RenSearch::new();
    let kids = s.root_children(board, seq, hold, b2b, ren);
    let mut rng = Rng::new(seed);
    let mut best: Option<(f32, Move)> = None;
    for c in &kids {
        if crate::rules::lock_out(&c.mv.pl) { continue; }
        let rest = &seq[c.consumed as usize..];
        let val = if rest.is_empty() { 1.0 } else {
            s.clear();
            let (cl, at) = ren_expect_with(&mut s, &c.board, rest[0], &rest[1..], c.hold, c.ren, c.b2b, bag, samples, &mut rng);
            1.0 + cl + 0.01 * (at + c.attack as f32)
        };
        if best.as_ref().map_or(true, |(b, _)| val > *b) { best = Some((val, c.mv)); }
    }
    if let (true, Some(well)) = (ren < 0, seed_well) {
        let no_cover = crate::cfg::var("V3_SEEDCOVER").map_or(false, |x| x == "0");
        let cur = seq[0];
        let mut opts: Vec<(Piece, bool, Option<Piece>, usize)> = vec![(cur, false, hold, 1)];
        match hold { Some(h) if h != cur => opts.push((h, true, Some(cur), 1)), None if seq.len() >= 2 => opts.push((seq[1], true, Some(cur), 2)), _ => {} }
        let mut moves = Vec::new();
        for (p, used_hold, nh, consumed) in opts {
            moves.clear();
            gen_piece(board, p, false, &mut moves);
            for m in &moves {
                if crate::rules::lock_out(&m.pl) { continue; }
                let cells = crate::piece::CELLS.get(m.pl.piece, m.pl.rot);
                if !cells.iter().all(|&(dx, _)| { let x = m.pl.x as i32 + dx as i32; x >= well && x < well + 4 }) { continue; }
                let mut nb = *board;
                if nb.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) != 0 { continue; }
                if no_cover && well_covered(&nb, well) > well_covered(board, well) { continue; }
                let rest = &seq[consumed..];
                if rest.is_empty() { continue; }
                s.clear();
                let (cl, at) = ren_expect_with(&mut s, &nb, rest[0], &rest[1..], nh, -1, b2b, bag, samples, &mut rng);
                let val = cl + 0.01 * at - delay;
                if best.as_ref().map_or(true, |(b, _)| val > *b) { let mut mv = *m; mv.hold = used_hold; best = Some((val, mv)); }
            }
        }
    }
    best
}

/// Empty cells in the 4 well columns from x that have a filled cell above them (in the same column).
pub fn well_covered(b: &Board, well: i32) -> u32 {
    let mut n = 0;
    for x in well..well + 4 {
        let mut seen = false;
        for y in (0..40).rev() {
            let f = b.rows[y] >> x & 1 != 0;
            if f { seen = true; } else if seen { n += 1; }
        }
    }
    n
}
