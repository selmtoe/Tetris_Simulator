//! Faster drop-in replacement for `v3core::movegen::{gen_piece, gen_moves}`.
//!
//! The search space is exactly the reference one: BFS over
//! `(x, y, rotation, last-input-kind)`; phase 1 allows only moves/rotations and
//! a hard drop, phase 2 additionally allows soft drops; SRS kicks; placements
//! are deduplicated by final cells + spin keeping the minimum time.
//!
//! Speed comes from:
//!   * per-rotation collision masks precomputed for every legal centre x
//!     (one AND per occupied row),
//!   * per-column bitboards for O(1)-ish hard-drop distance,
//!   * a `u32` packed BFS state and fixed visited bitsets with power-of-two
//!     indexing (no multiplications/divisions on the hot path),
//!   * a small open-addressing dedupe table instead of a linear scan,
//!   * a bottom-state flag that skips re-computing the drop for soft-dropped
//!     states,
//!   * reusable thread-local scratch buffers and a short touched-slot list for
//!     the dedupe table,
//!   * a phase-1 replay table (the empty-board BFS, projected onto the first
//!     pop of every `(x, y, rot)`),
//!   * a phase-1-only shortcut on overhang-free boards, where phase 2 provably
//!     adds neither a placement nor a better time,
//!   * a `BoardCtx` shared by every piece generated on the same board.
//!
//! No code from `third_party/` was read or used.

use std::cell::RefCell;
use std::sync::OnceLock;
use crate::board::{Board, Placement, H, W};
use crate::movegen::{input_ms, soft_row_ms, Move};
use crate::piece::{kicks, Piece, Spin, ALL_PIECES, CELLS};

/// Power-of-two state layout: `((y + 2) << 6) | ((x + 2) << 2) | rot`.
/// x in -2..12 (4 bits with the +2 bias), y in -2..42, rot in 0..4.
const NBASE: usize = 44 * 16 * 4; // 2816
const SEEN3_WORDS: usize = (NBASE * 3 + 63) / 64; // 132
const EXP_WORDS: usize = NBASE / 64; // 44

#[inline(always)]
fn bidx(x: i32, y: i32, r: u8) -> usize {
    debug_assert!(x >= -2 && x < 14 && y >= -2 && y < 42 && r < 4);
    (((y + 2) as usize) << 6) | (((x + 2) as usize) << 2) | (r as usize)
}

// ---------------------------------------------------------------------------
// Precomputed piece geometry
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Shape {
    cells: [(i32, i32); 4],
    /// Distinct dy values and, for each, the mask of touched board columns at
    /// a given centre x.  `masks[x]` is only valid for xmin <= x <= xmax.
    row_dy: [i32; 4],
    masks: [[u16; 4]; 10],
    nrows: u8,
    xmin: i32,
    xmax: i32,
    min_dy: i32,
    max_dy: i32,
    /// `key_add[i]` = key_dy * 16 + key_dx, cells sorted by (dy, dx).
    key_add: [i32; 4],
}

const SHAPE0: Shape = Shape {
    cells: [(0, 0); 4],
    row_dy: [0; 4],
    masks: [[0; 4]; 10],
    nrows: 0,
    xmin: 0,
    xmax: 9,
    min_dy: 0,
    max_dy: 0,
    key_add: [0; 4],
};

struct Tables {
    shapes: [[Shape; 4]; 7],
    /// [piece][from][direction 0=+1, 1=-1][kick]
    kicks: [[[[(i8, i8); 5]; 2]; 4]; 7],
    kick_n: [[[u8; 2]; 4]; 7],
}

static TABLES: OnceLock<Tables> = OnceLock::new();

#[inline(always)]
fn tables() -> &'static Tables {
    TABLES.get_or_init(build_tables)
}

fn build_tables() -> Tables {
    let mut shapes = [[SHAPE0; 4]; 7];
    let mut kick_tbl = [[[[(0i8, 0i8); 5]; 2]; 4]; 7];
    let mut kick_n = [[[1u8; 2]; 4]; 7];

    for &piece in ALL_PIECES.iter() {
        let p = piece as usize;
        for r in 0..4u8 {
            let cells = *CELLS.get(piece, r);
            let mut min_dx = i32::MAX;
            let mut max_dx = i32::MIN;
            let mut min_dy = i32::MAX;
            let mut max_dy = i32::MIN;
            let mut row_dy = [0i32; 4];
            let mut nrows = 0usize;
            for &(dx, dy) in cells.iter() {
                let (dx, dy) = (dx as i32, dy as i32);
                min_dx = min_dx.min(dx);
                max_dx = max_dx.max(dx);
                min_dy = min_dy.min(dy);
                max_dy = max_dy.max(dy);
                if !row_dy[..nrows].contains(&dy) {
                    row_dy[nrows] = dy;
                    nrows += 1;
                }
            }
            let xmin = -min_dx;
            let xmax = 9 - max_dx;
            let mut masks = [[0u16; 4]; 10];
            for x in xmin..=xmax {
                for &(dx, dy) in cells.iter() {
                    let ri = row_dy[..nrows]
                        .iter()
                        .position(|&d| d == dy as i32)
                        .unwrap();
                    masks[x as usize][ri] |= 1u16 << (x + dx as i32) as u32;
                }
            }

            let mut order = [0usize, 1, 2, 3];
            order.sort_unstable_by_key(|&i| (cells[i].1, cells[i].0));
            let mut key_add = [0i32; 4];
            for (k, &i) in order.iter().enumerate() {
                key_add[k] = cells[i].1 as i32 * 16 + cells[i].0 as i32;
            }

            shapes[p][r as usize] = Shape {
                cells: [
                    (cells[0].0 as i32, cells[0].1 as i32),
                    (cells[1].0 as i32, cells[1].1 as i32),
                    (cells[2].0 as i32, cells[2].1 as i32),
                    (cells[3].0 as i32, cells[3].1 as i32),
                ],
                row_dy,
                masks,
                nrows: nrows as u8,
                xmin,
                xmax,
                min_dy,
                max_dy,
                key_add,
            };
        }
        for r in 0..4u8 {
            for (di, &dir) in [1u8, 3u8].iter().enumerate() {
                let to = (r + dir) % 4;
                let (off, n) = kicks(piece, r, to);
                kick_n[p][r as usize][di] = n as u8;
                for i in 0..n {
                    kick_tbl[p][r as usize][di][i] = off[i];
                }
            }
        }
    }
    Tables {
        shapes,
        kicks: kick_tbl,
        kick_n,
    }
}

// ---------------------------------------------------------------------------
// Board context: rows plus per-column occupancy bitboards
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Ctx {
    rows: [u16; H as usize],
    col: [u64; 10],
}

impl Ctx {
    #[inline]
    fn new(board: &Board) -> Ctx {
        let rows = board.rows;
        let mut col = [0u64; 10];
        for y in 0..H as usize {
            let mut m = rows[y];
            while m != 0 {
                let x = m.trailing_zeros() as usize;
                col[x] |= 1u64 << y;
                m &= m - 1;
            }
        }
        Ctx { rows, col }
    }

    #[inline(always)]
    fn fits(&self, sh: &Shape, x: i32, y: i32) -> bool {
        if x < sh.xmin || x > sh.xmax || y < -sh.min_dy {
            return false;
        }
        let m = &sh.masks[x as usize];
        let n = sh.nrows as usize;
        if y + sh.max_dy < H {
            for i in 0..n {
                if m[i] & self.rows[(y + sh.row_dy[i]) as usize] != 0 {
                    return false;
                }
            }
        } else {
            for i in 0..n {
                let ry = y + sh.row_dy[i];
                if ry >= H {
                    continue;
                }
                if m[i] & self.rows[ry as usize] != 0 {
                    return false;
                }
            }
        }
        true
    }

    #[inline(always)]
    fn occupied(&self, x: i32, y: i32) -> bool {
        if x < 0 || x >= W || y < 0 {
            return true;
        }
        if y >= H {
            return false;
        }
        (self.rows[y as usize] >> x) & 1 == 1
    }

    #[inline(always)]
    fn spin_status(&self, rot: u8, x: i32, y: i32, kick5: bool) -> Spin {
        let tl = self.occupied(x - 1, y + 1);
        let tr = self.occupied(x + 1, y + 1);
        let bl = self.occupied(x - 1, y - 1);
        let br = self.occupied(x + 1, y - 1);
        let n = tl as u8 + tr as u8 + bl as u8 + br as u8;
        if n < 3 {
            return Spin::None;
        }
        let front = match rot {
            0 => tl && tr,
            1 => tr && br,
            2 => bl && br,
            _ => tl && bl,
        };
        if front || kick5 {
            Spin::Full
        } else {
            Spin::Mini
        }
    }
}

/// Board-derived context shared by every piece generated on one board.
/// Scans only the occupied rows (`0..board.height_max()`) and caches the top.
#[derive(Clone)]
pub struct BoardCtx {
    ctx: Ctx,
    top: i32,
}

impl BoardCtx {
    pub fn new(board: &Board) -> BoardCtx {
        let top = board.height_max();
        let mut col = [0u64; 10];
        for y in 0..top as usize {
            let mut m = board.rows[y];
            while m != 0 {
                let x = m.trailing_zeros() as usize;
                col[x] |= 1u64 << y;
                m &= m - 1;
            }
        }
        BoardCtx { ctx: Ctx { rows: board.rows, col }, top }
    }

    #[inline]
    pub fn cols(&self) -> &[u64; 10] { &self.ctx.col }

    #[inline]
    pub fn top(&self) -> i32 { self.top }

    #[inline]
    pub fn heights(&self) -> [i32; 10] {
        let mut h = [0i32; 10];
        for x in 0..10 {
            let c = self.ctx.col[x];
            h[x] = if c == 0 { 0 } else { 64 - c.leading_zeros() as i32 };
        }
        h
    }
}

// ---------------------------------------------------------------------------
// Per-piece blocked bitboards: bit (y + 4) of blk[r][x] is set iff the piece in
// rotation r with centre (x, y) overlaps a block or the floor.  Rows >= 40 are empty.
// ---------------------------------------------------------------------------

struct Blk { b: [[u64; 10]; 4], xmin: [i32; 4], xmax: [i32; 4] }

impl Blk {
    #[inline]
    fn new(ctx: &Ctx, shapes: &[Shape; 4], nrot: usize) -> Blk {
        let mut colext = [0u64; 10];
        for c in 0..10 { colext[c] = (ctx.col[c] << 8) | 0xFF; }
        let mut b = [[0u64; 10]; 4];
        let mut xmin = [0; 4];
        let mut xmax = [0; 4];
        for r in 0..nrot {
            let sh = &shapes[r];
            xmin[r] = sh.xmin; xmax[r] = sh.xmax;
            for x in sh.xmin..=sh.xmax {
                let mut m = 0u64;
                for &(dx, dy) in sh.cells.iter() { m |= colext[(x + dx) as usize] >> (dy + 4) as u32; }
                b[r][x as usize] = m;
            }
        }
        Blk { b, xmin, xmax }
    }

    /// True when the blocked y-states of every (rotation, centre x) are a
    /// contiguous run from bit 0, i.e. the piece meets no overhang or pocket
    /// anywhere on this board: every column is solid from the floor up as far
    /// as this piece can reach.
    #[inline]
    fn no_overhang(&self, nrot: usize) -> bool {
        for r in 0..nrot {
            for x in self.xmin[r]..=self.xmax[r] {
                let v = self.b[r][x as usize];
                if v & v.wrapping_add(1) != 0 {
                    return false;
                }
            }
        }
        true
    }

    /// Same result as `Ctx::fits(&shapes[r], x, y)`.
    #[inline(always)]
    fn fits(&self, r: usize, x: i32, y: i32) -> bool {
        if x < self.xmin[r] || x > self.xmax[r] || y < -4 { return false; }
        if y >= 56 { return true; }
        (self.b[r][x as usize] >> (y + 4) as u32) & 1 == 0
    }

    /// Same result as `Ctx::drop_y` for a fitting state.
    #[inline(always)]
    fn drop_y(&self, r: usize, x: i32, y: i32) -> i32 {
        let below = self.b[r][x as usize] & ((1u64 << (y + 4) as u32) - 1);
        (63 - below.leading_zeros() as i32) - 4 + 1
    }
}

// ---------------------------------------------------------------------------
// Packed state: x(4) | y(6) | rot(2) | kind(2) | inputs(8) | dropped(1) | bottom(1)
// ---------------------------------------------------------------------------

#[inline(always)]
fn pack(x: i32, y: i32, r: u8, k: u8, inputs: u8, dropped: bool, bottom: bool) -> u32 {
    ((x + 2) as u32)
        | (((y + 2) as u32) << 4)
        | ((r as u32) << 10)
        | ((k as u32) << 12)
        | ((inputs as u32) << 14)
        | ((dropped as u32) << 22)
        | ((bottom as u32) << 23)
}

#[inline(always)]
fn unpack(s: u32) -> (i32, i32, u8, u8, u8, bool, bool) {
    let x = (s & 15) as i32 - 2;
    let y = ((s >> 4) & 63) as i32 - 2;
    let r = ((s >> 10) & 3) as u8;
    let k = ((s >> 12) & 3) as u8;
    let inputs = ((s >> 14) & 255) as u8;
    let dropped = ((s >> 22) & 1) != 0;
    let bottom = ((s >> 23) & 1) != 0;
    (x, y, r, k, inputs, dropped, bottom)
}

// ---------------------------------------------------------------------------
// Dedupe table
// ---------------------------------------------------------------------------

struct Dedup {
    /// (key << 16) | (relative output index + 1); 0 = empty.
    entries: Vec<u64>,
    /// Slots written since the last clear (only these need zeroing).
    touched: Vec<u16>,
    mask: usize,
    len: usize,
}

impl Dedup {
    fn new() -> Dedup {
        Dedup {
            entries: vec![0u64; 128],
            touched: Vec::with_capacity(64),
            mask: 127,
            len: 0,
        }
    }

    #[inline]
    fn clear(&mut self) {
        for &i in self.touched.iter() { self.entries[i as usize] = 0; }
        self.touched.clear();
        self.len = 0;
    }

    #[inline(always)]
    fn insert(&mut self, key: u64, mv: Move, out: &mut Vec<Move>, base: usize) {
        if (self.len + 1) * 4 >= self.entries.len() * 3 {
            self.grow();
        }
        let mut h = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize & self.mask;
        loop {
            let e = self.entries[h];
            if e == 0 {
                let rel = (out.len() - base) as u64;
                self.entries[h] = (key << 16) | (rel + 1);
                self.touched.push(h as u16);
                out.push(mv);
                self.len += 1;
                return;
            }
            if (e >> 16) == key {
                let idx = base + ((e & 0xFFFF) as usize - 1);
                if mv.time_ms < out[idx].time_ms {
                    out[idx] = mv;
                }
                return;
            }
            h = (h + 1) & self.mask;
        }
    }

    #[cold]
    fn grow(&mut self) {
        let new_len = self.entries.len() * 2;
        let mut new_entries = vec![0u64; new_len];
        let new_mask = new_len - 1;
        for e in self.entries.iter().copied() {
            if e == 0 {
                continue;
            }
            let key = e >> 16;
            let mut h = (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize & new_mask;
            while new_entries[h] != 0 {
                h = (h + 1) & new_mask;
            }
            new_entries[h] = e;
        }
        self.touched.clear();
        for (i, &e) in new_entries.iter().enumerate() {
            if e != 0 { self.touched.push(i as u16); }
        }
        self.entries = new_entries;
        self.mask = new_mask;
    }
}

// ---------------------------------------------------------------------------
// Reusable per-thread scratch
// ---------------------------------------------------------------------------

struct Work {
    /// Three bits per (x, y, rot): the reference's last-input-kind 0/1/2.
    /// (Kept for non-T pieces too: a cheaper phase-2 arrival with another kind
    /// must still be queued, exactly like the reference.)
    seen3: [u64; SEEN3_WORDS],
    /// (x, y, rot) whose successors were already generated.  Generating them
    /// twice is a no-op in the reference (every push hits `seen`), so once is
    /// enough.
    expanded: [u64; EXP_WORDS],
    q: Vec<u32>,
    q2: Vec<u32>,
    dedup: Dedup,
    /// Hard-drop landing y at spawn height for each (x, rot), or -1000.
    spawn_land: [i32; 40],
    /// Inputs of the phase-1 state at spawn height for each (x, rot), or 255.
    spawn_inputs: [u8; 40],
}

impl Work {
    fn new() -> Work {
        Work {
            seen3: [0; SEEN3_WORDS],
            expanded: [0; EXP_WORDS],
            q: Vec::with_capacity(512),
            q2: Vec::with_capacity(128),
            dedup: Dedup::new(),
            spawn_land: [-1000; 40],
            spawn_inputs: [255; 40],
        }
    }

    #[inline]
    fn reset(&mut self) {
        self.seen3.fill(0);
        self.expanded.fill(0);
        self.q.clear();
        self.q2.clear();
        self.dedup.clear();
        self.spawn_land.fill(-1000);
        self.spawn_inputs.fill(255);
    }
}

thread_local! {
    static WORK: RefCell<Work> = RefCell::new(Work::new());
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn try_push(
    seen: &mut [u64; SEEN3_WORDS],
    q: &mut Vec<u32>,
    x: i32,
    y: i32,
    r: u8,
    k: u8,
    inputs: u8,
    dropped: bool,
    bottom: bool,
) {
    let i = bidx(x, y, r) * 3 + k as usize;
    let w = i >> 6;
    let b = 1u64 << (i & 63);
    if seen[w] & b == 0 {
        seen[w] |= b;
        q.push(pack(x, y, r, k, inputs, dropped, bottom));
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_move(
    ctx: &Ctx,
    p: Piece,
    sh: &Shape,
    x: i32,
    y: i32,
    fy: i32,
    rot: u8,
    kind: u8,
    inputs: u8,
    dropped: bool,
    spawn_y: i32,
    hold_in: u8,
    hold_flag: bool,
    out: &mut Vec<Move>,
    dedup: &mut Dedup,
    base: usize,
) {
    let last_rot = kind > 0 && fy == y;
    let spin = if p == Piece::T && last_rot {
        ctx.spin_status(rot, x, fy, kind == 2)
    } else {
        Spin::None
    };

    // Four sorted 10-bit cell values -> injective 40-bit key.
    let b = (fy << 4) + x;
    let v0 = (b + sh.key_add[0]) as u64;
    let v1 = (b + sh.key_add[1]) as u64;
    let v2 = (b + sh.key_add[2]) as u64;
    let v3 = (b + sh.key_add[3]) as u64;
    let cells_key = (v0 << 30) | (v1 << 20) | (v2 << 10) | v3;
    let key = (cells_key << 2) | spin as u64;

    let soft = if dropped {
        (spawn_y - fy).max(0) as u8
    } else {
        0
    };
    let total_inputs = inputs.wrapping_add(1).wrapping_add(hold_in);
    let time_ms = total_inputs as u32 * input_ms() + soft as u32 * soft_row_ms();
    let mv = Move {
        pl: Placement {
            piece: p,
            rot,
            x: x as i8,
            y: fy as i8,
            spin,
        },
        hold: hold_flag,
        inputs: total_inputs,
        soft_rows: soft,
        time_ms,
    };
    dedup.insert(key, mv, out, base);
}

// ---------------------------------------------------------------------------
// Phase-1 replay.  Phase 1 (moves and rotations from spawn, no soft drop) only reads
// board rows >= `rowmin`; when those rows are empty its visiting order is the one of the
// empty board.  Soft-dropped (phase-2) states stay at y <= top + 5 (a resting centre is
// at most top + 2; a kick other than the first needs a collision, so y <= top + 2 before
// it and +2 after; first kicks keep y + offset_y(rot) constant, offsets differ by <= 1),
// so with top + 5 < miny they never meet a phase-1 (x, y, rot) and their visited bits
// are independent of phase 1.  Then phase 1 = replay of the recorded states, with the
// board only used for each state's drop/emission and the soft-drop pushes.
// ---------------------------------------------------------------------------

struct P1Trace {
    sy: i32,
    /// (x, y, rot, kind, inputs) in BFS pop order.
    states: Vec<(i8, i8, u8, u8, u8)>,
    /// First pop of each (x, y, rot) in BFS pop order (non-T).  Within phase 1 the
    /// BFS depth is non-decreasing, so the first pop of a state has the fewest
    /// inputs; later pops of the same non-T state emit the identical move.
    states1: Vec<(i8, i8, u8, u8)>,
    /// First pop of each (x, rot) in BFS pop order (non-T).  On a board with no
    /// overhang every state with a given (x, rot) hard-drops to the same cells, so
    /// only the first (cheapest) one can ever win the dedupe.
    emit1: Vec<(i8, i8, u8, u8)>,
    seen3: [u64; SEEN3_WORDS],
    expanded: [u64; EXP_WORDS],
    rowmin: i32,
    miny: i32,
}

static P1: OnceLock<Vec<P1Trace>> = OnceLock::new();

fn p1_traces() -> &'static [P1Trace] {
    P1.get_or_init(|| ALL_PIECES.iter().map(|&p| build_p1_trace(p)).collect())
}

/// Phase 1 of `gen_piece_ctx` on the empty board, recording states and the lowest row read.
fn build_p1_trace(p: Piece) -> P1Trace {
    let tbl = tables();
    let pidx = p as usize;
    let shapes = &tbl.shapes[pidx];
    let ctx = Ctx::new(&Board::default());
    let mut rowmin = i32::MAX;
    let mut test = |sh: &Shape, x: i32, y: i32| -> bool {
        if x >= sh.xmin && x <= sh.xmax && y >= -sh.min_dy { rowmin = rowmin.min(y + sh.min_dy); }
        ctx.fits(sh, x, y)
    };
    let (sx, sy) = if test(&shapes[0], 4, 19) { (4, 19) } else { (4, 20) };
    let mut seen = [0u64; SEEN3_WORDS];
    let mut expanded = [0u64; EXP_WORDS];
    let mut q: Vec<u32> = Vec::new();
    let i = bidx(sx, sy, 0) * 3;
    seen[i >> 6] |= 1u64 << (i & 63);
    q.push(pack(sx, sy, 0, 0, 0, false, false));
    let mut states = Vec::new();
    let mut head = 0;
    while head < q.len() {
        let s = q[head];
        head += 1;
        let (x, y, r, k, inputs, dropped, _) = unpack(s);
        states.push((x as i8, y as i8, r, k, inputs));
        let bi = bidx(x, y, r);
        if expanded[bi >> 6] >> (bi & 63) & 1 == 1 { continue; }
        expanded[bi >> 6] |= 1u64 << (bi & 63);
        let ni = inputs.saturating_add(1);
        let sh = &shapes[r as usize];
        if test(sh, x - 1, y) { try_push(&mut seen, &mut q, x - 1, y, r, 0, ni, dropped, false); }
        if test(sh, x + 1, y) { try_push(&mut seen, &mut q, x + 1, y, r, 0, ni, dropped, false); }
        if p != Piece::O {
            for di in 0..2usize {
                let to = (r + if di == 0 { 1 } else { 3 }) % 4;
                let n = tbl.kick_n[pidx][r as usize][di] as usize;
                for ki in 0..n {
                    let (kx, ky) = tbl.kicks[pidx][r as usize][di][ki];
                    let (nx, ny) = (x + kx as i32, y + ky as i32);
                    if test(&shapes[to as usize], nx, ny) {
                        let kind = if ki == 4 { 2 } else { 1 };
                        try_push(&mut seen, &mut q, nx, ny, to, kind, ni, dropped, false);
                        break;
                    }
                }
            }
        }
    }
    let miny = states.iter().map(|s| s.1 as i32).min().unwrap_or(i32::MIN);
    // Projections for non-T pieces: one state per (x, y, rot), then one per (x, rot).
    let mut states1 = Vec::with_capacity(states.len());
    let mut emit1 = Vec::with_capacity(states.len());
    if p != Piece::T {
        let mut have_xy = [0u64; EXP_WORDS];
        let mut have_x: u64 = 0;
        for &(x, y, r, _k, inputs) in states.iter() {
            let bi = bidx(x as i32, y as i32, r);
            if have_xy[bi >> 6] >> (bi & 63) & 1 == 0 {
                have_xy[bi >> 6] |= 1u64 << (bi & 63);
                states1.push((x, y, r, inputs));
            }
            let xi = ((x as i32 + 2) as u32) * 4 + r as u32;
            if have_x & (1u64 << xi) == 0 {
                have_x |= 1u64 << xi;
                emit1.push((x, y, r, inputs));
            }
        }
    }
    P1Trace { sy, states, states1, emit1, seen3: seen, expanded, rowmin, miny }
}

fn gen_piece_ctx(ctx: &BoardCtx, p: Piece, hold_flag: bool, out: &mut Vec<Move>, w: &mut Work) {
    let tbl = tables();
    let pidx = p as usize;
    let shapes = &tbl.shapes[pidx];
    let sh0 = &shapes[0];

    let (sx, sy) = if ctx.ctx.fits(sh0, 4, 19) {
        (4, 19)
    } else if ctx.ctx.fits(sh0, 4, 20) {
        (4, 20)
    } else {
        return;
    };

    let base = out.len();
    let hold_in = hold_flag as u8;
    let tr = &p1_traces()[pidx];
    let blk = Blk::new(&ctx.ctx, shapes, if p == Piece::O { 1 } else { 4 });

    // --- Fast path on overhang-free boards ---------------------------------
    // When no column has a hole/pocket anywhere this piece can reach, every
    // legal placement is already emitted by phase 1 (moves and rotations at
    // spawn height, then a hard drop) as soon as the spawn area is empty:
    // top <= tr.rowmin makes every phase-1 state of the empty-board trace fit
    // (its lowest tested cells are at row >= rowmin).  On such a board any
    // legal placement has the same cells as its hard drop from spawn height,
    // so phase 1 already emitted it; and any phase-2 path reaching it pays one
    // extra input for its soft drop plus `sy - fy` soft rows, so it can never
    // beat the phase-1 time of the same placement in the dedupe.
    // T is excluded: a late rotation can turn the same cells into a T-spin,
    // which is a distinct dedupe key.
    if p != Piece::T && sy == tr.sy && ctx.top <= tr.rowmin
        && blk.no_overhang(if p == Piece::O { 1 } else { 4 })
    {
        w.dedup.clear();
        if p == Piece::O {
            // O never rotates: phase 1 is the 9 horizontal placements in BFS order.
            const O_ORDER: [i8; 9] = [4, 3, 5, 2, 6, 1, 7, 0, 8];
            let sh = &shapes[0];
            for &x in O_ORDER.iter() {
                let x = x as i32;
                let fy = blk.drop_y(0, x, sy);
                let inputs = (x - 4).unsigned_abs() as u8;
                emit_move(&ctx.ctx, p, sh, x, sy, fy, 0, 0, inputs, false, sy, hold_in, hold_flag, out, &mut w.dedup, base);
            }
        } else {
            for &(x, y, r, inputs) in tr.emit1.iter() {
                let (xi, yi) = (x as i32, y as i32);
                let fy = blk.drop_y(r as usize, xi, yi);
                emit_move(&ctx.ctx, p, &shapes[r as usize], xi, yi, fy, r, 0, inputs, false, sy, hold_in, hold_flag, out, &mut w.dedup, base);
            }
        }
        return;
    }

    // --- General path -------------------------------------------------------
    // Second, slightly wider shortcut: if every cell of every state at spawn
    // height is on row >= `sy + min_dy` and that row is above the stack
    // (`top <= sy + min_dy`), phase 1 explores the whole empty-board
    // spawn-height graph and emits every legal placement.  On an overhang-free
    // board phase 2 can then neither add a placement (every legal one is
    // above) nor improve a time (its soft drop costs an input and `sy - fy`
    // soft rows).  Run the real phase-0 BFS only.  I has min_dy = -2, the
    // other non-T pieces -1 (O never rotates), hence the per-piece bound.
    let nrot = if p == Piece::O { 1 } else { 4 };
    let min_dy = shapes[..nrot].iter().map(|s| s.min_dy).min().unwrap();
    let phase2_skip = p != Piece::T && sy == tr.sy && ctx.top <= sy + min_dy
        && blk.no_overhang(nrot);

    w.reset();

    let first_phase = if sy == tr.sy && ctx.top <= tr.rowmin && ctx.top + 5 < tr.miny {
        // Phase 1 is the empty-board BFS: replay it (and queue its soft drops).
        w.seen3 = tr.seen3;
        w.expanded = tr.expanded;
        if p == Piece::T {
            for &(x, y, r, k, inputs) in tr.states.iter() {
                let (xi, yi) = (x as i32, y as i32);
                let fy = blk.drop_y(r as usize, xi, yi);
                emit_move(&ctx.ctx, p, &shapes[r as usize], xi, yi, fy, r, k, inputs, false, sy, hold_in, hold_flag, out, &mut w.dedup, base);
                if fy != y as i32 {
                    try_push(&mut w.seen3, &mut w.q2, xi, fy, r, 0, inputs.saturating_add(1), true, true);
                }
            }
        } else {
            for &(x, y, r, inputs) in tr.states1.iter() {
                let (xi, yi) = (x as i32, y as i32);
                let fy = blk.drop_y(r as usize, xi, yi);
                emit_move(&ctx.ctx, p, &shapes[r as usize], xi, yi, fy, r, 0, inputs, false, sy, hold_in, hold_flag, out, &mut w.dedup, base);
                if yi == sy {
                    let ci = (xi as usize) * 4 + r as usize;
                    w.spawn_land[ci] = fy;
                    w.spawn_inputs[ci] = inputs;
                }
                if fy != yi {
                    try_push(&mut w.seen3, &mut w.q2, xi, fy, r, 0, inputs.saturating_add(1), true, true);
                }
            }
        }
        1u8
    } else {
        let i = bidx(sx, sy, 0) * 3;
        w.seen3[i >> 6] |= 1u64 << (i & 63);
        w.q.push(pack(sx, sy, 0, 0, 0, false, false));
        0u8
    };

    let last_phase = if phase2_skip { 1 } else { 2 };
    let mut head = 0usize;
    for phase in first_phase..last_phase {
        if phase == 1 {
            w.q.clear();
            w.q.extend_from_slice(&w.q2);
            w.q2.clear();
            head = 0;
        }
        while head < w.q.len() {
            let s = w.q[head];
            head += 1;
            let (x, y, r, k, inputs, dropped, bottom) = unpack(s);
            let sh = &shapes[r as usize];
            // A state produced by a soft drop already sits at the bottom.
            // Otherwise, if (x, rot) was already dropped from spawn height,
            // every y between that landing row and spawn lands at the same row.
            let ci = (x as usize) * 4 + r as usize;
            let fy = if bottom {
                y
            } else {
                let cached = w.spawn_land[ci];
                if cached != -1000 && y <= sy && y >= cached {
                    cached
                } else {
                    let f = blk.drop_y(r as usize, x, y);
                    if y == sy && phase == 0 {
                        w.spawn_land[ci] = f;
                        w.spawn_inputs[ci] = inputs;
                    }
                    f
                }
            };

            // A phase-2 state that hard-drops to the same placement phase 1
            // already emitted (from the spawn-height state, with spawn_inputs)
            // can never win the dedupe when its own time is not smaller.
            let mut skip_emit = false;
            if phase == 1 && p != Piece::T && fy == w.spawn_land[ci] {
                let soft = (sy - fy).max(0) as u32;
                if inputs as u32 + soft >= w.spawn_inputs[ci] as u32 { skip_emit = true; }
            }
            if !skip_emit {
                emit_move(
                    &ctx.ctx,
                    p,
                    sh,
                    x,
                    y,
                    fy,
                    r,
                    k,
                    inputs,
                    dropped,
                    sy,
                    hold_in,
                    hold_flag,
                    out,
                    &mut w.dedup,
                    base,
                );
            }

            // Successors depend only on (x, y, rot); the reference re-expands
            // states that differ only in the last-input kind, but every push of
            // the second expansion hits `seen`, so once is enough.
            let bi = bidx(x, y, r);
            if w.expanded[bi >> 6] >> (bi & 63) & 1 == 1 { continue; }
            w.expanded[bi >> 6] |= 1u64 << (bi & 63);

            let ni = inputs.saturating_add(1);

            // left / right
            if blk.fits(r as usize, x - 1, y) {
                try_push(&mut w.seen3, &mut w.q, x - 1, y, r, 0, ni, dropped, false);
            }
            if blk.fits(r as usize, x + 1, y) {
                try_push(&mut w.seen3, &mut w.q, x + 1, y, r, 0, ni, dropped, false);
            }

            // rotations (O never rotates in the reference search)
            if p != Piece::O {
                for di in 0..2usize {
                    let to = (r + if di == 0 { 1 } else { 3 }) % 4;
                    let n = tbl.kick_n[pidx][r as usize][di] as usize;
                    for ki in 0..n {
                        let (kx, ky) = tbl.kicks[pidx][r as usize][di][ki];
                        let nx = x + kx as i32;
                        let ny = y + ky as i32;
                        if blk.fits(to as usize, nx, ny) {
                            let kind = if ki == 4 { 2 } else { 1 };
                            try_push(&mut w.seen3, &mut w.q, nx, ny, to, kind, ni, dropped, false);
                            break;
                        }
                    }
                }
            }

            // soft drop (phase 2 only)
            if fy != y && !phase2_skip {
                if phase == 0 {
                    try_push(&mut w.seen3, &mut w.q2, x, fy, r, 0, ni, true, true);
                } else {
                    try_push(&mut w.seen3, &mut w.q, x, fy, r, 0, ni, true, true);
                }
            }
        }
    }
}

/// Same signature and result set as `v3core::movegen::gen_piece`.
pub fn fast_gen_piece(board: &Board, p: Piece, hold_flag: bool, out: &mut Vec<Move>) {
    let ctx = BoardCtx::new(board);
    WORK.with(|w| {
        let mut w = w.borrow_mut();
        gen_piece_ctx(&ctx, p, hold_flag, out, &mut w);
    });
}

/// Generate one piece on a board whose context is already built (shared by
/// every piece of the same board).
pub fn fast_gen_piece_ctx(ctx: &BoardCtx, p: Piece, hold_flag: bool, out: &mut Vec<Move>) {
    WORK.with(|w| {
        let mut w = w.borrow_mut();
        gen_piece_ctx(ctx, p, hold_flag, out, &mut w);
    });
}

/// Same signature and result set as `v3core::movegen::gen_moves`.
pub fn fast_gen_moves(
    board: &Board,
    current: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    can_hold: bool,
    out: &mut Vec<Move>,
) {
    out.clear();
    let ctx = BoardCtx::new(board);
    WORK.with(|w| {
        let mut w = w.borrow_mut();
        gen_piece_ctx(&ctx, current, false, out, &mut w);
        if !can_hold {
            return;
        }
        let alt = match hold {
            Some(h) => Some(h),
            None => next,
        };
        if let Some(a) = alt {
            if a != current {
                gen_piece_ctx(&ctx, a, true, out, &mut w);
            }
        }
    });
}

#[cfg(test)]
mod exact_tests {
    use super::*;
    use crate::board::FULL;
    use crate::game::Rng;

    fn random_rows(rng: &mut Rng, maxh: u32) -> Board {
        let mut b = Board::default();
        let top = rng.below(maxh + 1) as usize;
        for y in 0..top {
            b.rows[y] = (rng.next_u64() as u16) & FULL;
            if b.rows[y] == FULL { b.rows[y] &= !(1 << rng.below(10)); }
        }
        b
    }

    fn random_cols(rng: &mut Rng, maxh: u32) -> Board {
        let mut b = Board::default();
        for x in 0..10usize {
            let h = rng.below(maxh + 1);
            for y in 0..h as usize { b.rows[y] |= 1 << x; }
        }
        b
    }

    fn random_holes(rng: &mut Rng, maxh: u32) -> Board {
        let mut b = random_cols(rng, maxh);
        for x in 0..10usize {
            if rng.below(3) == 0 {
                let h = b.height(x as i32);
                if h >= 2 { let y = rng.below(h as u32 - 1) as usize; b.rows[y] &= !(1 << x); }
            }
        }
        b
    }

    /// A 4-wide stack: sides at `minh..=maxh`, well columns low (sometimes with garbage).
    fn random_well(rng: &mut Rng, minh: u32, maxh: u32) -> Board {
        let mut b = Board::default();
        let wl = rng.below(7) as usize;
        let h = minh + rng.below(maxh - minh + 1);
        for x in 0..10usize {
            let inwell = x >= wl && x < wl + 4;
            let hh = if inwell { if rng.below(4) == 0 { rng.below(4) } else { 0 } } else { h };
            for y in 0..hh as usize { b.rows[y] |= 1 << x; }
        }
        b
    }

    fn board(rng: &mut Rng, i: usize) -> Board {
        match i % 5 {
            0 => random_rows(rng, 22),
            1 => random_cols(rng, 22),
            2 => random_holes(rng, 22),
            3 => random_well(rng, 8, 20),
            _ => random_well(rng, 13, 18),
        }
    }

    fn check(board: &Board, what: &str) {
        let mut a = Vec::new();
        let mut c = Vec::new();
        for &p in ALL_PIECES.iter() {
            for hold in [false, true] {
                a.clear();
                c.clear();
                crate::movegen::gen_piece_ref(board, p, hold, &mut a);
                fast_gen_piece(board, p, hold, &mut c);
                assert_eq!(a, c, "{what}: piece {p:?} hold {hold} board {board:?}");
            }
        }
        // gen_moves = the plain list + the hold-piece list, both from the reference
        let mut a = Vec::new();
        let mut c = Vec::new();
        crate::movegen::gen_piece_ref(board, Piece::T, false, &mut a);
        crate::movegen::gen_piece_ref(board, Piece::I, true, &mut a);
        fast_gen_moves(board, Piece::T, Some(Piece::I), Some(Piece::L), true, &mut c);
        assert_eq!(a, c, "{what}: gen_moves board {board:?}");
    }

    #[test]
    fn fast_matches_reference_exactly_on_random_boards() {
        let mut rng = Rng::new(0x5eed_1234);
        for i in 0..2000 {
            let b = board(&mut rng, i);
            check(&b, &format!("random board {i}"));
        }
    }

    #[test]
    fn fast_matches_reference_exactly_on_tall_4wide_stacks() {
        let mut rng = Rng::new(0xc0ff_ee11);
        for i in 0..4000 {
            let mut b = random_well(&mut rng, 10, 20);
            // half get garbage holes / overhangs
            if i % 2 == 0 {
                for x in 0..10usize {
                    if rng.below(4) == 0 {
                        let h = b.height(x as i32);
                        if h >= 3 { let y = 1 + rng.below(h as u32 - 2) as usize; b.rows[y] &= !(1 << x); }
                    }
                }
            }
            check(&b, &format!("tall stack {i}"));
        }
    }

    #[test]
    fn fast_matches_reference_exactly_on_tspin_setups() {
        let boards = [
            Board::from_strings(&["##........", "#...######", "##.#######"]),
            Board::from_strings(&["###....###", "###....###", "###....###", "###....###", "###....###"]),
            Board::from_strings(&["..........", "..........", "####..####", "####..####", "####..####"]),
            Board::from_strings(&["#........#", "#........#", "#...##...#", "##.#####.#", "##########"]),
            Board::from_strings(&["#########.", "#########.", "#########.", "#########."]),
        ];
        for (i, &b) in boards.iter().enumerate() {
            check(&b, &format!("tspin setup {i}"));
        }
    }
}
