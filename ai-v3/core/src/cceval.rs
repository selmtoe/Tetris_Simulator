//! "Standard"-style evaluator written from the prose specification (ds-ccsearch-spec/SPEC.md §8).
//! No source code was copied. Returns (static value, reward value, attack or -1).
use crate::board::{Board, FULL};
use crate::piece::{Piece, Spin};

#[derive(Clone, Debug)]
pub struct StdW {
    pub back_to_back: i32, pub bumpiness: i32, pub bumpiness_sq: i32, pub row_transitions: i32,
    pub height: i32, pub top_half: i32, pub top_quarter: i32, pub jeopardy: i32,
    pub cavity_cells: i32, pub cavity_cells_sq: i32, pub overhang_cells: i32, pub overhang_cells_sq: i32,
    pub covered_cells: i32, pub covered_cells_sq: i32, pub tslot: [i32; 4], pub well_depth: i32,
    pub max_well_depth: i32, pub well_column: [i32; 10], pub b2b_clear: i32,
    pub clear: [i32; 5], pub tspin: [i32; 4], pub mini: [i32; 3], pub perfect_clear: i32,
    pub combo_garbage: i32, pub move_time: i32, pub wasted_t: i32,
    // own additions (0 = off): stacking plan terms
    pub st_hf: i32, pub st_intrude: i32, pub st_seed3: i32,
    // opponent pressure: extra reward per attack line when the opponent is in danger (0..1)
    pub kill: i32, pub opp_danger: f32,
}

impl Default for StdW {
    fn default() -> Self {
        StdW { back_to_back: 52, bumpiness: -24, bumpiness_sq: -7, row_transitions: -5, height: -39,
               top_half: -150, top_quarter: -511, jeopardy: -11, cavity_cells: -173, cavity_cells_sq: -3,
               overhang_cells: -34, overhang_cells_sq: -1, covered_cells: -17, covered_cells_sq: -1,
               tslot: [8, 148, 192, 407], well_depth: 57, max_well_depth: 17,
               well_column: [20, 23, 20, 50, 59, 21, 59, 10, -10, 24], b2b_clear: 104,
               clear: [0, -143, -100, -58, 390], tspin: [0, 121, 410, 602], mini: [0, -158, -93],
               perfect_clear: 999, combo_garbage: 150, move_time: -3, wasted_t: -152,
               st_hf: 0, st_intrude: 0, st_seed3: 0, kill: 0, opp_danger: 0.0 }
    }
}

pub const COMBO_TABLE: [i32; 12] = [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 5];

#[inline] fn occ(b: &Board, x: i32, y: i32) -> bool { b.occupied(x, y) }
#[inline] fn emp(b: &Board, x: i32, y: i32) -> bool { !b.occupied(x, y) }

/// Reward of one placement. `lines`, `spin`, `pc`, `b2b_continued` (this clear got the B2B bonus),
/// `ren_after` (sim ren after the lock; >= 0 if a clear), move ticks, piece, max height after lock.
pub fn reward(w: &StdW, lines: u32, spin: Spin, pc: bool, b2b_continued: bool, ren_after: i32, ticks: i32, piece: Piece, h_after: i32) -> i32 {
    let mut acc = 0;
    if pc { acc += w.perfect_clear; }
    acc += (w.kill as f32 * w.opp_danger) as i32 * attack_hint(lines, spin, ren_after, pc);
    if !pc {
        if b2b_continued { acc += w.b2b_clear; }
        if lines > 0 && ren_after >= 0 { acc += w.combo_garbage * COMBO_TABLE[(ren_after as usize).min(11)]; }
        acc += match (spin, lines) {
            (Spin::Full, l) if l > 0 => w.tspin[l.min(3) as usize],
            (Spin::Mini, l) if l > 0 => w.mini[l.min(2) as usize],
            (Spin::None, l) if l > 0 => w.clear[l.min(4) as usize],
            _ => 0,
        };
    }
    let full_ts = spin == Spin::Full && lines > 0;
    if piece == Piece::T && !full_ts { acc += w.wasted_t; }
    let m2 = ticks + if lines > 0 { 40 } else { 0 };
    acc += w.move_time * m2;
    acc += w.jeopardy * (h_after - 10).max(0) * m2 / 10;
    acc
}

fn heights(b: &Board) -> [i32; 10] { b.heights() }

/// T-slot detectors (§8.4.1). Return (rot, x, y) of a T placement with centre (x, y).
fn sky_left(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    for c in 0..8 {
        let (h1, h2) = (h[c], h[c + 1]);
        let c = c as i32;
        if h2 < h1 && occ(b, c + 2, h1 + 1) && emp(b, c + 2, h1) && occ(b, c + 2, h1 - 1) { return Some((2, c + 1, h1)); }
    }
    None
}
fn sky_right(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    for c in 0..8 {
        let (h1, h2) = (h[c + 1], h[c + 2]);
        let c = c as i32;
        if h1 < h2 && occ(b, c, h2 + 1) && emp(b, c, h2) && occ(b, c, h2 - 1) { return Some((2, c + 1, h2)); }
    }
    None
}
fn tst_left(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    for c in 0..8 {
        let (h1, h2) = (h[c], h[c + 1]);
        let c = c as i32;
        if h1 <= h2 && occ(b, c - 1, h2) == occ(b, c - 1, h2 + 1)
            && occ(b, c + 2, h2 + 1) && emp(b, c + 2, h2) && emp(b, c + 2, h2 - 1)
            && emp(b, c + 1, h2 - 2) && emp(b, c + 2, h2 - 2) && emp(b, c + 2, h2 - 3) {
            return Some((3, c + 2, h2 - 2));
        }
    }
    None
}
fn tst_right(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    for c in 0..8 {
        let (h1, h2) = (h[c + 1], h[c + 2]);
        let c = c as i32;
        if h2 <= h1 && occ(b, c + 3, h1) == occ(b, c + 3, h1 + 1)
            && occ(b, c, h1 + 1) && emp(b, c, h1) && emp(b, c, h1 - 1)
            && emp(b, c, h1 - 2) && emp(b, c + 1, h1 - 2) && emp(b, c, h1 - 3) {
            return Some((1, c, h1 - 2));
        }
    }
    None
}
fn fin_left(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    for c in 0..7 {
        let (h1, h2) = (h[c], h[c + 1]);
        let c = c as i32;
        if h1 <= h2 + 1
            && occ(b, c + 2, h2 + 2) && occ(b, c + 3, h2 + 2)
            && emp(b, c + 2, h2 + 1) && emp(b, c + 3, h2 + 1)
            && emp(b, c + 2, h2) && emp(b, c + 3, h2) && occ(b, c + 4, h2)
            && emp(b, c + 2, h2 - 1) && emp(b, c + 3, h2 - 1)
            && occ(b, c + 2, h2 - 2) && emp(b, c + 3, h2 - 2) && occ(b, c + 4, h2 - 2) {
            return Some((3, c + 3, h2 - 1));
        }
    }
    None
}
fn fin_right(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    for c in 0..7 {
        let (h1, h2) = (h[c + 2], h[c + 3]);
        let c = c as i32;
        if h2 <= h1 + 1 && occ(b, c - 1, h1) && occ(b, c - 1, h1 - 2)
            && occ(b, c, h1 + 2) && occ(b, c + 1, h1 + 2)
            && emp(b, c, h1 + 1) && emp(b, c + 1, h1 + 1)
            && emp(b, c, h1) && emp(b, c + 1, h1)
            && emp(b, c, h1 - 1) && emp(b, c + 1, h1 - 1)
            && emp(b, c, h1 - 2) && occ(b, c + 1, h1 - 2) {
            return Some((1, c, h1 - 1));
        }
    }
    None
}

fn cave(b: &Board, t: (u8, i32, i32)) -> Option<(u8, i32, i32)> {
    let (r, x0, y0) = t;
    let y = b.drop_y(Piece::T, r, x0, y0);
    let x = x0;
    match r {
        1 => {
            if emp(b, x - 1, y) && occ(b, x - 1, y - 1) && occ(b, x + 1, y - 1) && occ(b, x - 1, y + 1) { return Some((2, x, y)); }
            if emp(b, x + 1, y - 1) && emp(b, x + 2, y - 1) && emp(b, x + 1, y - 2) && occ(b, x - 1, y) && occ(b, x + 2, y)
                && occ(b, x, y - 2) && occ(b, x + 2, y - 2) { return Some((2, x + 1, y - 1)); }
            None
        }
        3 => {
            if emp(b, x + 1, y) && occ(b, x + 1, y + 1) && occ(b, x + 1, y - 1) && occ(b, x - 1, y - 1) { return Some((2, x, y)); }
            if emp(b, x - 1, y - 1) && emp(b, x - 2, y - 1) && emp(b, x - 1, y - 2) && occ(b, x + 1, y) && occ(b, x - 2, y)
                && occ(b, x - 2, y - 2) && occ(b, x, y - 2) { return Some((2, x - 1, y - 1)); }
            None
        }
        _ => None,
    }
}

fn find_slot(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    if let Some(s) = sky_left(b, h) { return Some(s); }
    if let Some(s) = sky_right(b, h) { return Some(s); }
    if let Some(t) = tst_left(b, h).or_else(|| tst_right(b, h)) {
        if let Some(c) = cave(b, t) { return Some(c); }
        let (r, x, y) = t;
        let corners = [(-1, -1), (1, -1), (-1, 1), (1, 1)].iter().filter(|&&(dx, dy)| occ(b, x + dx, y + dy)).count();
        let on_stack = crate::piece::CELLS.get(Piece::T, r).iter().any(|&(dx, dy)| occ(b, x + dx as i32, y + dy as i32 - 1));
        if corners >= 3 && on_stack { return Some(t); }
    }
    if let Some(s) = fin_left(b, h) { return Some(s); }
    fin_right(b, h)
}

/// Static value of a board after a lock. `ts` = number of T pieces assumed available (0..3).
pub fn static_value(w: &StdW, b0: &Board, b2b: bool, ts: u32) -> i32 {
    let mut v = 0;
    let h0v = heights(b0);
    let h0 = *h0v.iter().max().unwrap();
    if b2b { v += w.back_to_back; }
    v += w.top_quarter * (h0 - 15).max(0);
    v += w.top_half * (h0 - 10).max(0);
    // T-slot simulation
    let mut b = *b0;
    for _ in 0..ts {
        let h = heights(&b);
        let Some((r, x, y)) = find_slot(&b, &h) else { break };
        if !b.fits(Piece::T, r, x, y) { break; }
        let mut c = b;
        let lines = c.place(Piece::T, r, x, y);
        v += w.tslot[(lines as usize).min(3)];
        if lines >= 2 { b = c; } else { break; }
    }
    let h = heights(&b);
    let hmax = *h.iter().max().unwrap();
    v += w.height * hmax;
    // well
    let mut well = 0usize;
    for x in 1..10 { if h[x] <= h[well] { well = x; } }
    let mut depth = 0;
    let mask = FULL & !(1 << well);
    for y in h[well]..20 { if b.rows[y as usize] & mask == mask { depth += 1; } else { break; } }
    let depth = depth.min(w.max_well_depth);
    v += w.well_depth * depth;
    if depth != 0 { v += w.well_column[well]; }
    // row transitions
    if w.row_transitions != 0 {
        let mut t = 0;
        for y in 0..40 {
            let r = b.rows[y];
            t += (((r | (1 << 10)) ^ ((r << 1) | 1)) & 0x7FF).count_ones() as i32;
        }
        v += w.row_transitions * t;
    }
    // bumpiness
    {
        let (mut bb, mut bs) = (-1i32, -1i32);
        let mut prev = if well == 0 { 1 } else { 0 };
        for i in 1..10 {
            if i == well { continue; }
            let d = (h[prev] - h[i]).abs();
            bb += d; bs += d * d; prev = i;
        }
        v += w.bumpiness * bb.abs() + w.bumpiness_sq * bs.abs();
    }
    // cavities / overhangs
    {
        let (mut cav, mut ovh) = (0i32, 0i32);
        for y in 0..hmax {
            for x in 0..10i32 {
                if occ(&b, x, y) || y >= h[x as usize] { continue; }
                if x > 1 && h[(x - 1) as usize] <= y - 1 && h[(x - 2) as usize] <= y { ovh += 1; continue; }
                if x < 8 && h[(x + 1) as usize] <= y - 1 && h[(x + 2) as usize] <= y { ovh += 1; continue; }
                cav += 1;
            }
        }
        v += w.cavity_cells * cav + w.cavity_cells_sq * cav * cav + w.overhang_cells * ovh + w.overhang_cells_sq * ovh * ovh;
    }
    // covered cells
    {
        let (mut cov, mut cov2) = (0i32, 0i32);
        for x in 0..10i32 {
            let hx = h[x as usize];
            let mut y = hx - 3;
            while y >= 0 {
                if emp(&b, x, y) { let c = (hx - y - 1).min(6); cov += c; cov2 += c * c; }
                y -= 1;
            }
        }
        v += w.covered_cells * cov + w.covered_cells_sq * cov2;
    }
    // own stacking terms
    if w.st_hf != 0 || w.st_seed3 != 0 {
        let p = crate::features::plan(b0, 4);
        if p.hf >= 2 {
            v += w.st_hf * p.hf.min(14) + w.st_intrude * p.intrude;
            if p.seeds % 4 == 3 { v += w.st_seed3; }
        }
    }
    v
}

/// Rough attack of a clear, for the opponent-pressure term.
fn attack_hint(lines: u32, spin: Spin, ren_after: i32, pc: bool) -> i32 {
    if lines == 0 { return 0; }
    if pc { return 10; }
    let base = match spin { Spin::Full => [0, 2, 4, 6, 6][lines as usize], _ => [0, 0, 1, 2, 4][lines as usize] };
    base + COMBO_TABLE[(ren_after.max(0) as usize).min(11)]
}
