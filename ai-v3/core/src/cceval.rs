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
    // root-only REN look-ahead: value += ren_root * expected REN attack (virtual-next rollouts) for the top root moves
    pub ren_root: i32, pub ren_k: u8,
    // forced stacker only: count fuel from the well floor (features::plan_floor)
    pub st_floor: bool, pub st_well: i8,
    // stacker / REN executor: allow tall side stacks (prune only on the spawn area)
    pub tall_ok: bool,
    // stacker: penalty per cell above the fuel top in side columns that contain a hole
    pub st_holecol: i32,
    // stacker: weight of the REN expectation (if the REN started right after the move) in a top-k rerank
    pub st_ren: i32,
    pub st_ren_k: u8,
    // never make a perfect clear (search prunes PC moves)
    pub no_pc: bool,
    // stacker: per cell missing below the highest column on each side of the well
    pub st_deficit: i32,
    // stacker: hole rules ignore holes below the well floor
    pub st_holefloor: bool,
    // stacker: per row of height difference between the two sides of a centre well
    pub st_balance: i32,
    /// stacker shape terms (0 = off): per covered empty cell more than the root had (st_h0), per row beyond 1 of a
    /// step between neighbouring side columns (garbage-hole column st_hc left out), per row the garbage-hole column
    /// stands above the lowest other side column
    pub st_hollow: i32, pub st_step: i32, pub st_hcx: i32, pub st_h0: i32, pub st_hc: i8, pub st_g0: i32,
    /// normal play: per standing fuel row of the best centre 4-wide well (capped at valley_cap)
    pub valley: i32, pub valley_cap: i32,
    /// normal play: per cell the columns outside the best well window (width wcol_w, any position) stand above the window top (each capped at wcol_cap)
    pub wcol: i32, pub wcol_w: i32, pub wcol_cap: i32,
}

impl StdW {
    /// The integer weight called `k` (tslotN / clearN / tspinN / miniN for array entries), for tuning by name.
    pub fn named_mut(&mut self, k: &str) -> Option<&mut i32> {
        Some(match k {
            "back_to_back" => &mut self.back_to_back,
            "bumpiness" => &mut self.bumpiness,
            "bumpiness_sq" => &mut self.bumpiness_sq,
            "row_transitions" => &mut self.row_transitions,
            "height" => &mut self.height,
            "top_half" => &mut self.top_half,
            "top_quarter" => &mut self.top_quarter,
            "jeopardy" => &mut self.jeopardy,
            "cavity_cells" => &mut self.cavity_cells,
            "cavity_cells_sq" => &mut self.cavity_cells_sq,
            "overhang_cells" => &mut self.overhang_cells,
            "overhang_cells_sq" => &mut self.overhang_cells_sq,
            "covered_cells" => &mut self.covered_cells,
            "covered_cells_sq" => &mut self.covered_cells_sq,
            "well_depth" => &mut self.well_depth,
            "max_well_depth" => &mut self.max_well_depth,
            "b2b_clear" => &mut self.b2b_clear,
            "perfect_clear" => &mut self.perfect_clear,
            "combo_garbage" => &mut self.combo_garbage,
            "wasted_t" => &mut self.wasted_t,
            "st_hf" => &mut self.st_hf,
            "st_intrude" => &mut self.st_intrude,
            "st_seed3" => &mut self.st_seed3,
            "st_holecol" => &mut self.st_holecol,
            "st_ren" => &mut self.st_ren,
            "st_deficit" => &mut self.st_deficit,
            "st_balance" => &mut self.st_balance,
            "st_hollow" => &mut self.st_hollow,
            "st_step" => &mut self.st_step,
            "st_hcx" => &mut self.st_hcx,
            "tslot1" => &mut self.tslot[1],
            "tslot2" => &mut self.tslot[2],
            "tslot3" => &mut self.tslot[3],
            "clear1" => &mut self.clear[1],
            "clear2" => &mut self.clear[2],
            "clear3" => &mut self.clear[3],
            "clear4" => &mut self.clear[4],
            "tspin1" => &mut self.tspin[1],
            "tspin2" => &mut self.tspin[2],
            "tspin3" => &mut self.tspin[3],
            "mini1" => &mut self.mini[1],
            "mini2" => &mut self.mini[2],
            _ => return None,
        })
    }
    /// Every name `named_mut` knows.
    pub fn names() -> &'static [&'static str] {
        &["back_to_back", "bumpiness", "bumpiness_sq", "row_transitions", "height", "top_half", "top_quarter", "jeopardy", "cavity_cells", "cavity_cells_sq", "overhang_cells", "overhang_cells_sq", "covered_cells", "covered_cells_sq", "well_depth", "max_well_depth", "b2b_clear", "perfect_clear", "combo_garbage", "wasted_t", "st_hf", "st_intrude", "st_seed3", "st_holecol", "st_ren", "st_deficit", "st_balance", "st_hollow", "st_step", "st_hcx", "tslot1", "tslot2", "tslot3", "clear1", "clear2", "clear3", "clear4", "tspin1", "tspin2", "tspin3", "mini1", "mini2"]
    }
    /// Apply "name=value;name=value" (unknown names are reported).
    pub fn apply_named(&mut self, spec: &str) {
        for kv in spec.split(';').filter(|x| !x.trim().is_empty()) {
            let ok = match kv.split_once('=') {
                Some((k, v)) => match (self.named_mut(k.trim()), v.trim().parse::<f64>()) { (Some(r), Ok(x)) => { *r = x.round() as i32; true } _ => false },
                None => false,
            };
            // a typo would silently tune nothing: fail loudly (native only; the wasm build keeps going)
            if !ok {
                #[cfg(not(target_arch = "wasm32"))] panic!("apply_named: bad entry {kv}");
                #[cfg(target_arch = "wasm32")] eprintln!("apply_named: bad entry {kv}");
            }
        }
    }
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
               st_hf: 0, st_intrude: 0, st_seed3: 0, kill: 0, opp_danger: 0.0, ren_root: 0, ren_k: 5, st_floor: false, st_well: -1, tall_ok: false, st_holecol: 0, st_ren: 0, st_ren_k: 6, no_pc: false, st_deficit: 0, st_holefloor: false, st_balance: 0, st_hollow: 0, st_step: 0, st_hcx: 0, st_h0: 0, st_hc: -1, st_g0: 0, valley: 0, valley_cap: 8, wcol: 0, wcol_w: 3, wcol_cap: 8 }
    }
}

pub const COMBO_TABLE: [i32; 12] = [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 5];

/// Same as `Board::occupied`: walls and floor are occupied, rows >= 40 empty.
#[inline(always)] fn occ(b: &Board, x: i32, y: i32) -> bool {
    if (y as u32) < 40 && (x as u32) < 10 { return b.rows[y as usize] >> x & 1 == 1; }
    b.occupied(x, y)
}
#[inline(always)] fn emp(b: &Board, x: i32, y: i32) -> bool { !occ(b, x, y) }

/// Column `j` (0..5) of a 5-bit index spread to bit 6*j: per-column 6-bit counters.
const fn spread_tbl(shift: u32) -> [u64; 32] {
    let mut t = [0u64; 32];
    let mut i = 0;
    while i < 32 {
        let mut j = 0;
        while j < 5 { if i >> j & 1 == 1 { t[i] |= 1u64 << (6 * (j + shift)); } j += 1; }
        i += 1;
    }
    t
}
const SPREAD_LO: [u64; 32] = spread_tbl(0);
const SPREAD_HI: [u64; 32] = spread_tbl(5);

/// Column heights (same as `Board::heights`) when every row >= `top` is empty in columns 0..9.
/// h[x] = number of rows y < top whose cumulative OR from the top has bit x.
#[inline]
fn heights_top(b: &Board, top: i32) -> [i32; 10] {
    let mut acc: u16 = 0;
    let mut sum: u64 = 0;
    let mut y = top.clamp(0, 40) as usize;
    while y > 0 {
        y -= 1;
        acc |= b.rows[y] & FULL;
        sum += SPREAD_LO[(acc & 31) as usize] | SPREAD_HI[(acc >> 5) as usize];
    }
    let mut h = [0i32; 10];
    for x in 0..10 { h[x] = (sum >> (6 * x) & 63) as i32; }
    h
}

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

/// Each detector loop first tests a height condition implied by the first `occ` test of
/// its chain (an in-board cell at y >= h[x] is empty), so it only skips failing columns.
/// T-slot detectors (§8.4.1). Return (rot, x, y) of a T placement with centre (x, y).
fn sky_left(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    for c in 0..8 {
        let (h1, h2) = (h[c], h[c + 1]);
        let c = c as i32;
        if h2 < h1 && h[c as usize + 2] >= h1 + 2 && occ(b, c + 2, h1 + 1) && emp(b, c + 2, h1) && occ(b, c + 2, h1 - 1) { return Some((2, c + 1, h1)); }
    }
    None
}
fn sky_right(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    for c in 0..8 {
        let (h1, h2) = (h[c + 1], h[c + 2]);
        let c = c as i32;
        if h1 < h2 && h[c as usize] >= h2 + 2 && occ(b, c, h2 + 1) && emp(b, c, h2) && occ(b, c, h2 - 1) { return Some((2, c + 1, h2)); }
    }
    None
}
fn tst_left(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
    for c in 0..8 {
        let (h1, h2) = (h[c], h[c + 1]);
        let c = c as i32;
        if h1 <= h2 && h[c as usize + 2] >= h2 + 2 && occ(b, c - 1, h2) == occ(b, c - 1, h2 + 1)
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
        if h2 <= h1 && h[c as usize] >= h1 + 2 && occ(b, c + 3, h1) == occ(b, c + 3, h1 + 1)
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
        if h1 <= h2 + 1 && h[c as usize + 2] >= h2 + 3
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
        if h2 <= h1 + 1 && h[c as usize] >= h1 + 3 && occ(b, c - 1, h1) && occ(b, c - 1, h1 - 2)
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
    static_value_top(w, b0, b2b, ts, b0.height_max())
}

/// `static_value` for a board whose rows at index >= `top` are all empty.
pub fn static_value_top(w: &StdW, b0: &Board, b2b: bool, ts: u32, top: i32) -> i32 {
    let mut v = 0;
    let h0v = heights_top(b0, top);
    let h0 = *h0v.iter().max().unwrap();
    if b2b { v += w.back_to_back; }
    v += w.top_quarter * (h0 - 15).max(0);
    v += w.top_half * (h0 - 10).max(0);
    // T-slot simulation
    let mut b = *b0;
    let mut h = h0v; // heights of the current `b`
    for _ in 0..ts {
        let Some((r, x, y)) = find_slot(&b, &h) else { break };
        if !b.fits(Piece::T, r, x, y) { break; }
        let mut c = b;
        // solid stand-in garbage rows (search-time rise) are full already: do not count them as cleared
        let solid = b.rows.iter().take_while(|&&r| r == crate::board::FULL).count() as u32;
        let lines = c.place(Piece::T, r, x, y) - solid;
        v += w.tslot[(lines as usize).min(3)];
        if lines >= 2 { b = c; h = heights_top(&b, 40); } else { break; }
    }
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
    // row transitions (rows at or above hmax have no cells in columns 0..9 and give 2 each)
    if w.row_transitions != 0 {
        let mut t = 2 * (40 - hmax);
        for y in 0..hmax as usize {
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
    // cavities / overhangs / covered cells: only empty cells below the column surface count
    {
        let (mut cav, mut ovh) = (0i32, 0i32);
        let (mut cov, mut cov2) = (0i32, 0i32);
        // at_h[k] = columns whose height is k; under = columns with height > y
        let mut at_h = [0u16; 41];
        for x in 0..10 { at_h[h[x] as usize] |= 1 << x; }
        let mut under: u16 = FULL & !at_h[0];
        for y in 0..hmax {
            if y > 0 { under &= !at_h[y as usize]; }
            let mut holes = !b.rows[y as usize] & under;
            while holes != 0 {
                let x = holes.trailing_zeros() as i32;
                holes &= holes - 1;
                let hx = h[x as usize];
                if y <= hx - 3 { let c = (hx - y - 1).min(6); cov += c; cov2 += c * c; }
                if x > 1 && h[(x - 1) as usize] <= y - 1 && h[(x - 2) as usize] <= y { ovh += 1; continue; }
                if x < 8 && h[(x + 1) as usize] <= y - 1 && h[(x + 2) as usize] <= y { ovh += 1; continue; }
                cav += 1;
            }
        }
        v += w.cavity_cells * cav + w.cavity_cells_sq * cav * cav + w.overhang_cells * ovh + w.overhang_cells_sq * ovh * ovh;
        v += w.covered_cells * cov + w.covered_cells_sq * cov2;
    }
    // own stacking terms
    if w.st_hf != 0 || w.st_seed3 != 0 {
        let p = if w.st_floor { crate::features::plan_floor(b0, 4, if w.st_well >= 0 { Some(w.st_well as i32) } else { None }) } else { crate::features::plan(b0, 4) };
        if p.hf >= 2 || w.st_floor {
            v += w.st_hf * p.hf.min(if w.st_floor { 22 } else { 14 }) + w.st_intrude * p.intrude;
            if w.st_floor {
                // seed strength from the seed table; cells above the fuel top in side columns that hold a hole
                // (garbage hole) bury that hole deeper and make that side taller: penalise them
                v += w.st_seed3 * crate::features::seed_quality(p.res) / 50;
                // V3_STRICT_W=x: inside the search, every hollow and every row the garbage-hole column stands above the
                // lowest side column costs x, so the stacker plans around dead ends instead of meeting them at the root
                let sw = strict_w();
                if sw != 0 {
                    let wl = if w.st_well >= 0 { w.st_well as i32 } else { p.s };
                    let _ = wl; v -= sw * crate::features::hollows(b0);
                }
                if w.st_hollow != 0 || w.st_step != 0 || w.st_hcx != 0 {
                    let wl = if w.st_well >= 0 { w.st_well as i32 } else { p.s };
                    if w.st_hollow != 0 { v += w.st_hollow * (crate::features::side_holes_from(b0, wl, w.st_g0) - w.st_h0).max(0); }
                    let hh = b0.heights();
                    let hc = w.st_hc as i32;
                    if w.st_step != 0 {
                        for (a, z) in [(0, wl), (wl + 4, 10)] {
                            let cols: Vec<i32> = (a.max(0)..z.min(10)).map(|x| hh[x as usize]).collect();
                            v += w.st_step * cols.windows(2).map(|q| ((q[0] - q[1]).abs() - 1).max(0)).sum::<i32>();
                        }
                    }
                    if w.st_hcx != 0 && hc >= 0 { v += w.st_hcx * crate::features::hole_col_excess(b0, wl, Some(hc)); }
                }
                if w.st_balance != 0 && p.s >= 1 && p.s <= 5 {
                    // fuel rows need both sides; the stop comes from the higher side: keep the two tops level
                    let colh = |x: i32| (0..40).rev().find(|&y| b0.rows[y] >> x & 1 == 1).map_or(0, |y| y as i32 + 1);
                    let s0 = p.s as i32;
                    let tl = (0..s0).map(colh).max().unwrap_or(0);
                    let tr = (s0 + 4..10).map(colh).max().unwrap_or(0);
                    v += w.st_balance * (tl - tr).abs();
                }
                if w.st_deficit != 0 && p.s >= 0 {
                    // each side of the well: cells missing below that side's highest column (towers next to
                    // an empty column give no fuel rows)
                    let colh = |x: i32| (0..40).rev().find(|&y| b0.rows[y] >> x & 1 == 1).map_or(0, |y| y as i32 + 1);
                    let s0 = p.s as i32;
                    for (a, z) in [(0, s0), (s0 + 4, 10)] {
                        if a >= z { continue; }
                        let hs: Vec<i32> = (a..z).map(colh).collect();
                        let top = *hs.iter().max().unwrap();
                        v += w.st_deficit * hs.iter().map(|h| top - h).sum::<i32>();
                    }
                }
                if w.st_holecol != 0 {
                    let well: u16 = 0b1111 << p.s;
                    for x in 0..10 {
                        if well >> x & 1 == 1 { continue; }
                        let h = (0..40).rev().find(|&y| b0.rows[y] >> x & 1 == 1).map_or(0, |y| y as i32 + 1);
                        let lo = if w.st_holefloor { crate::features::well_floor(b0, p.s) } else { 0 };
                        let hole = (lo..h).any(|y| b0.rows[y as usize] >> x & 1 == 0);
                        if hole && h > p.ftop { v += w.st_holecol * (h - p.ftop); }
                    }
                }
            } else if p.seeds % 4 == 3 { v += w.st_seed3; }
        }
    }
    if w.valley != 0 {
        // normal play: fuel already standing for a centre 4-wide well (sides full, well empty), so a REN can start any time
        let hf = (2..=4).map(|s| crate::features::plan_floor(b0, 4, Some(s)).hf).max().unwrap_or(0);
        v += w.valley * hf.min(w.valley_cap);
    }
    if w.wcol != 0 { v += w.wcol * crate::features::valley_soft(b0, w.wcol_w, w.wcol_cap).0; }
    v
}

/// Rough attack of a clear, for the opponent-pressure term.
fn attack_hint(lines: u32, spin: Spin, ren_after: i32, pc: bool) -> i32 {
    if lines == 0 { return 0; }
    if pc { return 10; }
    let base = match spin { Spin::Full => [0, 2, 4, 6, 6][lines as usize], _ => [0, 0, 1, 2, 4][lines as usize] };
    base + COMBO_TABLE[(ren_after.max(0) as usize).min(11)]
}

fn strict_w() -> i32 { static W: std::sync::OnceLock<i32> = std::sync::OnceLock::new(); *W.get_or_init(|| crate::cfg::var("V3_STRICT_W").ok().and_then(|x| x.parse().ok()).unwrap_or(0)) }
