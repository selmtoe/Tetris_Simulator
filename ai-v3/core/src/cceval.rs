//! "Standard"-style evaluator written from the prose specification (ds-ccsearch-spec/SPEC.md ﾂｧ8).
//! No source code was copied. Returns (static value, reward value, attack or -1).
use crate::board::Board;
use crate::piece::{Piece, Spin};

/// PartialEq compares every field (including the `f32` opponent-pressure term) exactly. It is used
/// by the think-ahead code to decide whether a background tree was scored with the same weights as
/// the current decision; callers that need tolerance compare `opp_danger` by hand.
#[derive(Clone, Debug, PartialEq)]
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
    /// normal play, cancel-dodge mode ("相殺外し"; all 0/false = off, moves unchanged). Used only when the caller
    /// hands the search a garbage schedule (`CcSearch::cancel`, built by the bench switch):
    /// per attack line that cancels our own scheduled garbage, per attack line that goes on to the opponent and is not
    /// expected to be cancelled there, per line of our own garbage still unconfirmed after a non-clearing move
    /// (waiting with the fuel kept), per attack line the opponent's forecast attack is expected to cancel on its side;
    /// cx_rise: due garbage rises into the search board (solid rows) as in the Stack plan.
    pub cx_own: i32, pub cx_reach: i32, pub cx_wait: i32, pub cx_ocan: i32, pub cx_rise: bool,
    /// rule-based cancel dodge (0 = off): while own garbage is waiting (pending or unconfirmed), play the best root
    /// move that sends no attack (so the attack is not spent cancelling own garbage; fire after it has risen),
    /// provided the centre columns stay at most dodge_h with all waiting garbage risen and its value is within
    /// dodge_gap of the best move
    pub dodge_h: i32, pub dodge_gap: i32,
    /// rule-based opponent-side dodge (od_ren 0 = off): while the opponent's combo counter is at least od_ren-1
    /// (ren >= od_ren-1, ren 0 = one clear), our attack would be cancelled by its next clears, so play the best
    /// non-attacking root move within od_gap of the best, keeping centre columns (incl. waiting garbage) <= od_h
    pub od_ren: i32, pub od_gap: i32, pub od_h: i32,
}

impl StdW {
    /// True when any cancel-dodge weight is set (the caller then builds a `CancelPlan` for the search).
    pub fn cx_on(&self) -> bool { self.cx_own != 0 || self.cx_reach != 0 || self.cx_wait != 0 || self.cx_ocan != 0 || self.cx_rise }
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
            "cx_own" => &mut self.cx_own,
            "cx_reach" => &mut self.cx_reach,
            "cx_wait" => &mut self.cx_wait,
            "cx_ocan" => &mut self.cx_ocan,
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
               st_hf: 0, st_intrude: 0, st_seed3: 0, kill: 0, opp_danger: 0.0, ren_root: 0, ren_k: 5, st_floor: false, st_well: -1, tall_ok: false, st_holecol: 0, st_ren: 0, st_ren_k: 6, no_pc: false, st_deficit: 0, st_holefloor: false, st_balance: 0, st_hollow: 0, st_step: 0, st_hcx: 0, st_h0: 0, st_hc: -1, st_g0: 0, valley: 0, valley_cap: 8, wcol: 0, wcol_w: 3, wcol_cap: 8, cx_own: 0, cx_reach: 0, cx_wait: 0, cx_ocan: 0, cx_rise: false, dodge_h: 0, dodge_gap: 0, od_ren: 0, od_gap: 0, od_h: 14 }
    }
}

pub const COMBO_TABLE: [i32; 12] = [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 5];

/// Column bitboards `col[x]` (bit y = cell (x, y)) with the wall/floor trick: `colext[x + 1]`
/// has bit `y + 4` set iff cell (x, y) is occupied, for every x in -1..=10 and y in -4..=59.
/// `colext[0]` and `colext[11]` are all-ones (walls and floor).
#[inline]
fn colext(col: &[u64; 10]) -> [u64; 12] {
    let mut ce = [u64::MAX; 12];
    for x in 0..10 { ce[x + 1] = (col[x] << 4) | 0xF; }
    ce
}

/// Occupied test through `colext` (same as `Board::occupied`, including walls and floor).
#[inline(always)]
fn ebit(ce: &[u64; 12], x: i32, y: i32) -> bool {
    if x < -1 || x > 10 || y < -4 { return true; }
    if y >= 60 { return false; }
    ce[(x + 1) as usize] >> ((y + 4) as u32) & 1 == 1
}

#[inline(always)]
fn fits_ce(ce: &[u64; 12], p: Piece, rot: u8, x: i32, y: i32) -> bool {
    for &(dx, dy) in crate::piece::CELLS.get(p, rot) {
        if ebit(ce, x + dx as i32, y + dy as i32) { return false; }
    }
    true
}

#[inline]
fn drop_y_ce(ce: &[u64; 12], p: Piece, rot: u8, x: i32, mut y: i32) -> i32 {
    while fits_ce(ce, p, rot, x, y - 1) { y -= 1; }
    y
}

/// Column bits of column `x`, with x < 0 or x >= 10 treated as a wall (all occupied).
#[inline(always)]
fn cbits(col: &[u64; 10], x: i32) -> u64 {
    if (x as u32) < 10 { col[x as usize] } else { u64::MAX }
}

/// T-slot detectors (spec §8.4.1), bitboard form. Every `occ`/`emp` chain of the original
/// row-based detector becomes one shift-and-mask of the relevant column(s); the height guards
/// are kept verbatim. Return (rot, x, y) of a T placement with centre (x, y).
///
/// Every detector needs a *covered hole* (an empty cell with a filled cell above it in the same
/// column) at a specific column, so they iterate only the columns in `holes` (bit x = column x has a
/// hole) instead of all eight windows. That keeps the first-match order: `trailing_zeros` walks the
/// candidates in ascending column order, and any matching window is guaranteed to be in the set.
fn sky_left_c(col: &[u64; 10], h: &[i32; 10], holes: u16) -> Option<(u8, i32, i32)> {
    // needs a hole in column c + 2 (c in 0..8)
    let mut m = (holes >> 2) & 0xFF;
    while m != 0 {
        let c = m.trailing_zeros() as usize;
        m &= m - 1;
        let h1 = h[c];
        if h[c + 1] < h1 && h[c + 2] >= h1 + 2 && (col[c + 2] >> (h1 - 1)) & 7 == 5 {
            return Some((2, c as i32 + 1, h1));
        }
    }
    None
}
fn sky_right_c(col: &[u64; 10], h: &[i32; 10], holes: u16) -> Option<(u8, i32, i32)> {
    // needs a hole in column c (c in 0..8)
    let mut m = holes & 0xFF;
    while m != 0 {
        let c = m.trailing_zeros() as usize;
        m &= m - 1;
        let h2 = h[c + 2];
        if h[c + 1] < h2 && h[c] >= h2 + 2 && (col[c] >> (h2 - 1)) & 7 == 5 {
            return Some((2, c as i32 + 1, h2));
        }
    }
    None
}
fn tst_left_c(col: &[u64; 10], h: &[i32; 10], holes: u16) -> Option<(u8, i32, i32)> {
    // needs a hole in column c + 2 (c in 0..8)
    let mut m = (holes >> 2) & 0xFF;
    while m != 0 {
        let c = m.trailing_zeros() as usize;
        m &= m - 1;
        let h2 = h[c + 1];
        // h2 >= 3: the original chain ends with emp(c+2, h2-3); below row 0 that is never empty
        if h[c] <= h2 && h[c + 2] >= h2 + 2 && h2 >= 3 {
            let two = (cbits(col, c as i32 - 1) >> h2) & 3;
            if (two == 0 || two == 3)
                && (col[c + 2] >> (h2 - 1)) & 7 == 4
                && (col[c + 1] >> (h2 - 2)) & 1 == 0
                && (col[c + 2] >> (h2 - 3)) & 3 == 0 {
                return Some((3, c as i32 + 2, h2 - 2));
            }
        }
    }
    None
}
fn tst_right_c(col: &[u64; 10], h: &[i32; 10], holes: u16) -> Option<(u8, i32, i32)> {
    // needs a hole in column c (c in 0..8)
    let mut m = holes & 0xFF;
    while m != 0 {
        let c = m.trailing_zeros() as usize;
        m &= m - 1;
        let h1 = h[c + 1];
        // h1 >= 3: the original chain ends with emp(c, h1-3)
        if h[c + 2] <= h1 && h[c] >= h1 + 2 && h1 >= 3 {
            let two = (cbits(col, c as i32 + 3) >> h1) & 3;
            if (two == 0 || two == 3)
                && (col[c] >> (h1 - 1)) & 7 == 4
                && (col[c + 1] >> (h1 - 2)) & 1 == 0
                && (col[c] >> (h1 - 3)) & 3 == 0 {
                return Some((1, c as i32, h1 - 2));
            }
        }
    }
    None
}
fn fin_left_c(col: &[u64; 10], h: &[i32; 10], holes: u16) -> Option<(u8, i32, i32)> {
    // needs a hole in column c + 2 (c in 0..7)
    let mut m = (holes >> 2) & 0x7F;
    while m != 0 {
        let c = m.trailing_zeros() as usize;
        m &= m - 1;
        let h1 = h[c];
        let h2 = h[c + 1];
        // h2 >= 2: the original chain needs emp(c+3, h2-2), i.e. not below the floor
        if h1 <= h2 + 1 && h[c + 2] >= h2 + 3 && h2 >= 2 {
            let sh = h2 - 2;
            if (col[c + 2] >> sh) & 0x1F == 0b10001
                && (col[c + 3] >> sh) & 0x1F == 0b10000
                && (cbits(col, c as i32 + 4) >> sh) & 0b101 == 0b101 {
                return Some((3, c as i32 + 3, h2 - 1));
            }
        }
    }
    None
}
fn fin_right_c(col: &[u64; 10], h: &[i32; 10], holes: u16) -> Option<(u8, i32, i32)> {
    // needs a hole in column c (c in 0..7)
    let mut m = holes & 0x7F;
    while m != 0 {
        let c = m.trailing_zeros() as usize;
        m &= m - 1;
        let h1 = h[c + 2];
        let h2 = h[c + 3];
        // h1 >= 2: the original chain needs emp(c, h1-2)
        if h2 <= h1 + 1 && h[c] >= h1 + 3 && h1 >= 2 {
            let sh = h1 - 2;
            if (cbits(col, c as i32 - 1) >> sh) & 0b101 == 0b101
                && (col[c] >> sh) & 0x1F == 0b10000
                && (col[c + 1] >> sh) & 0x1F == 0b10001 {
                return Some((1, c as i32, h1 - 1));
            }
        }
    }
    None
}

fn cave_c(ce: &[u64; 12], t: (u8, i32, i32)) -> Option<(u8, i32, i32)> {
    let (r, x0, y0) = t;
    let y = drop_y_ce(ce, Piece::T, r, x0, y0);
    let x = x0;
    match r {
        1 => {
            if !ebit(ce, x - 1, y) && ebit(ce, x - 1, y - 1) && ebit(ce, x + 1, y - 1) && ebit(ce, x - 1, y + 1) { return Some((2, x, y)); }
            if !ebit(ce, x + 1, y - 1) && !ebit(ce, x + 2, y - 1) && !ebit(ce, x + 1, y - 2) && ebit(ce, x - 1, y) && ebit(ce, x + 2, y)
                && ebit(ce, x, y - 2) && ebit(ce, x + 2, y - 2) { return Some((2, x + 1, y - 1)); }
            None
        }
        3 => {
            if !ebit(ce, x + 1, y) && ebit(ce, x + 1, y + 1) && ebit(ce, x + 1, y - 1) && ebit(ce, x - 1, y - 1) { return Some((2, x, y)); }
            if !ebit(ce, x - 1, y - 1) && !ebit(ce, x - 2, y - 1) && !ebit(ce, x - 1, y - 2) && ebit(ce, x + 1, y) && ebit(ce, x - 2, y)
                && ebit(ce, x - 2, y - 2) && ebit(ce, x, y - 2) { return Some((2, x - 1, y - 1)); }
            None
        }
        _ => None,
    }
}

fn find_slot_ce(col: &[u64; 10], h: &[i32; 10], ce: &[u64; 12], holes: u16) -> Option<(u8, i32, i32)> {
    if let Some(s) = sky_left_c(col, h, holes) { return Some(s); }
    if let Some(s) = sky_right_c(col, h, holes) { return Some(s); }
    if let Some(t) = tst_left_c(col, h, holes).or_else(|| tst_right_c(col, h, holes)) { return tst_or_cave(ce, t); }
    if let Some(s) = fin_left_c(col, h, holes) { return Some(s); }
    fin_right_c(col, h, holes)
}

/// `find_slot_ce` that builds `colext` only when a T-slot candidate actually needs it. All the
/// `sky_*` / `tst_*` / `fin_*` detectors read columns and heights only, so on the common path
/// (no slot) the 12-word `colext` is never built.
#[inline]
fn find_slot_lazy(col: &[u64; 10], h: &[i32; 10], ce: &mut Option<[u64; 12]>, holes: u16) -> Option<(u8, i32, i32)> {
    if let Some(s) = sky_left_c(col, h, holes) { return Some(s); }
    if let Some(s) = sky_right_c(col, h, holes) { return Some(s); }
    if let Some(t) = tst_left_c(col, h, holes).or_else(|| tst_right_c(col, h, holes)) {
        return tst_or_cave(ce.get_or_insert_with(|| colext(col)), t);
    }
    if let Some(s) = fin_left_c(col, h, holes) { return Some(s); }
    fin_right_c(col, h, holes)
}

#[inline]
fn tst_or_cave(ce: &[u64; 12], t: (u8, i32, i32)) -> Option<(u8, i32, i32)> {
    if let Some(c) = cave_c(ce, t) { return Some(c); }
    let (r, x, y) = t;
    let corners = [(-1, -1), (1, -1), (-1, 1), (1, 1)].iter().filter(|&&(dx, dy)| ebit(ce, x + dx, y + dy)).count();
    let on_stack = crate::piece::CELLS.get(Piece::T, r).iter().any(|&(dx, dy)| ebit(ce, x + dx as i32, y + dy as i32 - 1));
    if corners >= 3 && on_stack { return Some(t); }
    None
}

/// Row-transition count of one 10-bit row (`((r | 1<<10) ^ ((r<<1) | 1)) & 0x7FF`).
const ROW_TRANS: [u8; 1024] = build_row_trans();
const fn build_row_trans() -> [u8; 1024] {
    let mut t = [0u8; 1024];
    let mut r = 0usize;
    while r < 1024 {
        t[r] = ((((r as u32) | (1 << 10)) ^ (((r as u32) << 1) | 1)) & 0x7FF).count_ones() as u8;
        r += 1;
    }
    t
}

/// Row-transition count of a board whose rows at index >= `hmax` are empty.
#[inline]
pub fn row_transitions(b: &Board, hmax: i32) -> i32 {
    let mut t = 2 * (40 - hmax);
    for y in 0..hmax as usize { t += ROW_TRANS[(b.rows[y] & 0x3FF) as usize] as i32; }
    t
}

/// Per (piece, rotation): the distinct board rows its cells occupy, each with the mask of the cells in
/// that row (bit `dx + 2`, so it can be shifted by the placement x).
#[derive(Clone, Copy)]
struct RowCells { n: u8, rows: [(i8, u16); 4] }

fn row_cells() -> &'static [[RowCells; 4]; 7] {
    static T: std::sync::OnceLock<[[RowCells; 4]; 7]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = [[RowCells { n: 0, rows: [(0, 0); 4] }; 4]; 7];
        for p in 0..7usize {
            for r in 0..4usize {
                let cells = crate::piece::CELLS.get(crate::piece::ALL_PIECES[p], r as u8);
                let mut rows: [(i8, u16); 4] = [(0, 0); 4];
                let mut n = 0usize;
                for &(dx, dy) in cells.iter() {
                    let mut found = false;
                    for k in 0..n {
                        if rows[k].0 == dy { rows[k].1 |= 1u16 << (dx as i32 + 2); found = true; break; }
                    }
                    if !found { rows[n] = (dy, 1u16 << (dx as i32 + 2)); n += 1; }
                }
                t[p][r] = RowCells { n: n as u8, rows };
            }
        }
        t
    })
}

/// Incremental `row_transitions` of a child board = parent board plus the cells of one piece (no line
/// clear, no garbage rise). `parent_rt` must be `row_transitions(parent, parent_top)`; `child_hmax` the
/// child's height. Only the (at most four) rows touched by the piece change, so the parent's total is
/// adjusted by `ROW_TRANS[new] - ROW_TRANS[old]` for each of them. Rows at or above `parent_top` were
/// empty in the parent; `ROW_TRANS[0] == 2` matches the `2 * (40 - top)` term the total uses for them,
/// which is why moving that term up to `child_hmax` needs no extra adjustment.
#[inline]
pub fn row_transitions_add_piece(parent: &Board, parent_rt: i32, parent_top: i32, child_hmax: i32,
                                 piece: Piece, rot: u8, px: i32, py: i32) -> i32 {
    let info = &row_cells()[piece as usize][rot as usize];
    let mut t = parent_rt;
    for k in 0..info.n as usize {
        let (dy, bias) = info.rows[k];
        let cy = py + dy as i32;
        if cy < 0 || cy >= child_hmax { continue; }
        let mask = (((bias as u32) << px) >> 2) as u16;
        let old = if cy < parent_top { parent.rows[cy as usize] } else { 0 };
        let new = old | mask;
        t += ROW_TRANS[(new & 0x3FF) as usize] as i32 - ROW_TRANS[(old & 0x3FF) as usize] as i32;
    }
    t
}

/// Bit x set when column x has a covered hole: an empty cell with a filled cell above it.
/// For one column bitboard `c` that is `c & (c + 1) != 0` (`c + 1` carries through the trailing run
/// of filled cells to the lowest empty cell; the AND keeps the filled cells above it).
///
/// Every T-slot detector requires such a hole in a known column, so the `holes` mask lets
/// `find_slot*` visit only the few columns that can possibly host a slot, and `holes == 0` proves
/// there is none at all.
#[inline]
pub fn hole_mask(col: &[u64; 10]) -> u16 {
    let mut m = 0u16;
    for x in 0..10 {
        let c = col[x];
        if c & c.wrapping_add(1) != 0 { m |= 1 << x; }
    }
    m
}

#[inline]
pub fn has_holes(col: &[u64; 10]) -> bool { hole_mask(col) != 0 }

/// `static_value` for a board whose rows at index >= max(`h0v`) are all empty, given its
/// column heights `h0v` and column bitboards `col0` (bit y of `col0[x]` = cell (x, y)).
/// `plan_out`: Stack mode fills the evaluated `plan_floor` so `ccsearch::plan_terms` can reuse it.
/// `rt_hint`: the exact row-transition count of `b0` when the caller already knows it (incremental
/// children in `make_children`); used only when the T-slot simulation left the board untouched.
pub fn static_value_cols(w: &StdW, b0: &Board, h0v: &[i32; 10], col0: &[u64; 10], b2b: bool, ts: u32,
                         plan_out: Option<&mut crate::features::Plan>, rt_hint: Option<i32>) -> i32 {
    let mut v = 0;
    let h0 = *h0v.iter().max().unwrap();
    if b2b { v += w.back_to_back; }
    v += w.top_quarter * (h0 - 15).max(0);
    v += w.top_half * (h0 - 10).max(0);
    // T-slot simulation. Only a clearing T-slot needs a board copy; when `ts == 0` the board is
    // never touched and no colext is built. `colext` is also built lazily (only when the scan
    // finds a candidate that needs the occupied-cell test): most boards have no T-slot at all.
    struct Sim { b: Board, h: [i32; 10], col: [u64; 10], ce: [u64; 12] }
    let mut sim: Option<Sim> = None;
    if ts > 0 {
        let mut ce0: Option<[u64; 12]> = None;
        for _ in 0..ts {
            let slot;
            let bb: &Board;
            match &sim {
                Some(s) => {
                    let holes = hole_mask(&s.col);
                    slot = if holes != 0 { find_slot_ce(&s.col, &s.h, &s.ce, holes) } else { None };
                    bb = &s.b;
                }
                None => {
                    let holes = hole_mask(col0);
                    slot = if holes != 0 { find_slot_lazy(col0, h0v, &mut ce0, holes) } else { None };
                    bb = b0;
                }
            }
            let Some((r, x, y)) = slot else { break };
            // a slot was found: the drop / fits test needs the extended columns
            let ce: &[u64; 12] = match &sim { Some(s) => &s.ce, None => ce0.get_or_insert_with(|| colext(col0)) };
            if !fits_ce(ce, Piece::T, r, x, y) { break; }
            let mut c = *bb;
            // solid stand-in garbage rows (search-time rise) are full already: do not count them as cleared
            let solid = c.rows.iter().take_while(|&&r| r == crate::board::FULL).count() as u32;
            let lines = c.place(Piece::T, r, x, y) - solid;
            // `place` cleared the stand-in rows too: put them back under the board (the shape terms below would see
            // a board `solid` rows too low; adversarial review 2 #4)
            c.shift_up_solid(solid as usize);
            v += w.tslot[(lines as usize).min(3)];
            if lines >= 2 {
                let hm = c.height_max();
                let (col, h) = crate::ccsearch::board_cols_heights(&c, hm);
                let ce2 = colext(&col);
                sim = Some(Sim { b: c, h, col, ce: ce2 });
            } else { break; }
        }
    }
    let (b, h, col): (&Board, &[i32; 10], &[u64; 10]) = match &sim {
        Some(s) => (&s.b, &s.h, &s.col),
        None => (b0, h0v, col0),
    };
    let hmax = *h.iter().max().unwrap();
    v += w.height * hmax;
    // well
    let mut well = 0usize;
    for x in 1..10 { if h[x] <= h[well] { well = x; } }
    let depth;
    if h[well] < 20 {
        let mut other_and = u64::MAX;
        for x in 0..10 { if x != well { other_and &= col[x]; } }
        depth = (!(other_and >> h[well])).trailing_zeros().min((20 - h[well]) as u32) as i32;
    } else { depth = 0; }
    let depth = depth.min(w.max_well_depth);
    v += w.well_depth * depth;
    if depth != 0 { v += w.well_column[well]; }
    // row transitions (rows at or above hmax have no cells in columns 0..9 and give 2 each)
    if w.row_transitions != 0 {
        let t = match rt_hint {
            // the hint is only valid for the original board (no T-slot clearing modified it)
            Some(t) if sim.is_none() => t,
            _ => row_transitions(b, hmax),
        };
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
        for x in 0..10usize {
            let hx = h[x];
            if hx <= 0 { continue; }
            let mut holes = !col[x] & ((1u64 << hx) - 1);
            if holes == 0 { continue; }
            while holes != 0 {
                let y = holes.trailing_zeros() as i32;
                holes &= holes - 1;
                if y <= hx - 3 { let c = (hx - y - 1).min(6); cov += c; cov2 += c * c; }
                if x > 1 && h[x - 1] <= y - 1 && h[x - 2] <= y { ovh += 1; continue; }
                if x < 8 && h[x + 1] <= y - 1 && h[x + 2] <= y { ovh += 1; continue; }
                cav += 1;
            }
        }
        v += w.cavity_cells * cav + w.cavity_cells_sq * cav * cav + w.overhang_cells * ovh + w.overhang_cells_sq * ovh * ovh;
        v += w.covered_cells * cov + w.covered_cells_sq * cov2;
    }
    // own stacking terms: all of them read the ORIGINAL board (b0 / h0v / col0), never the T-slot board
    let need_plan = w.st_hf != 0 || w.st_seed3 != 0 || (w.st_floor && plan_out.is_some());
    let p_opt: Option<crate::features::Plan> = if need_plan {
        let fixed = if w.st_well >= 0 { Some(w.st_well as i32) } else { None };
        Some(if w.st_floor {
            crate::features::plan_floor_cols(b0, col0, h0, fixed)
        } else {
            // Normal play is tuned with st_intrude = st_seed3 = 0: the window search only has to
            // produce `hf`, so skip the seeds (28 popcounts) and the intrusion tie-break popcounts.
            crate::features::plan_fast_cols_opt(b0, col0, h0, w.st_intrude != 0, w.st_seed3 != 0)
        })
    } else { None };
    if let Some(slot) = plan_out { if w.st_floor { if let Some(p) = p_opt { *slot = p; } } }
    if w.st_hf != 0 || w.st_seed3 != 0 {
        let p = p_opt.unwrap();
        if p.hf >= 2 || w.st_floor {
            v += w.st_hf * p.hf.min(if w.st_floor { 22 } else { 14 }) + w.st_intrude * p.intrude;
            if w.st_floor {
                // seed strength from the seed table; cells above the fuel top in side columns that hold a hole
                // (garbage hole) bury that hole deeper and make that side taller: penalise them
                v += w.st_seed3 * crate::features::seed_quality(p.res) / 50;
                // V3_STRICT_W=x: inside the search, every hollow and every row the garbage-hole column stands above the
                // lowest side column costs x, so the stacker plans around dead ends instead of meeting them at the root
                let sw = strict_w();
                if sw != 0 { v -= sw * crate::features::hollows(b0); }
                if w.st_hollow != 0 || w.st_step != 0 || w.st_hcx != 0 {
                    let wl = if w.st_well >= 0 { w.st_well as i32 } else { p.s };
                    if w.st_hollow != 0 { v += w.st_hollow * (crate::features::side_holes_from_cols(col0, h0v, wl, w.st_g0) - w.st_h0).max(0); }
                    if w.st_step != 0 {
                        for (a, z) in [(0, wl), (wl + 4, 10)] {
                            let a = a.max(0) as usize;
                            let z = z.min(10) as usize;
                            if a < z {
                                let mut sum = 0;
                                for i in a + 1..z { sum += ((h0v[i - 1] - h0v[i]).abs() - 1).max(0); }
                                v += w.st_step * sum;
                            }
                        }
                    }
                    let hc = w.st_hc as i32;
                    if w.st_hcx != 0 && hc >= 0 { v += w.st_hcx * crate::features::hole_col_excess_h(h0v, wl, Some(hc)); }
                }
                if w.st_balance != 0 && p.s >= 1 && p.s <= 5 {
                    // fuel rows need both sides; the stop comes from the higher side: keep the two tops level
                    let s0 = p.s as usize;
                    let tl = (0..s0).map(|x| h0v[x]).max().unwrap_or(0);
                    let tr = (s0 + 4..10).map(|x| h0v[x]).max().unwrap_or(0);
                    v += w.st_balance * (tl - tr).abs();
                }
                if w.st_deficit != 0 && p.s >= 0 {
                    // each side of the well: cells missing below that side's highest column (towers next to
                    // an empty column give no fuel rows)
                    let s0 = p.s as i32;
                    for (a, z) in [(0, s0), (s0 + 4, 10)] {
                        if a >= z { continue; }
                        let (a, z) = (a as usize, z as usize);
                        let top = *h0v[a..z].iter().max().unwrap();
                        let mut sum = 0;
                        for i in a..z { sum += top - h0v[i]; }
                        v += w.st_deficit * sum;
                    }
                }
                if w.st_holecol != 0 {
                    let lo = if w.st_holefloor { crate::features::well_floor_cols(col0, p.s) } else { 0 };
                    let wellmask: u16 = 0b1111u16 << p.s;
                    for x in 0..10usize {
                        if wellmask >> x & 1 == 1 { continue; }
                        let hx = h0v[x];
                        if hx > p.ftop && hx > lo {
                            let mask = ((1u64 << hx) - 1) & !((1u64 << lo) - 1);
                            if (col0[x] & mask) != mask { v += w.st_holecol * (hx - p.ftop); }
                        }
                    }
                }
            } else if p.seeds % 4 == 3 { v += w.st_seed3; }
        }
    }
    if w.valley != 0 {
        // normal play: fuel already standing for a centre 4-wide well (sides full, well empty), so a REN can start any time
        let hf = (2..=4).map(|s| crate::features::plan_floor_cols(b0, col0, h0, Some(s)).hf).max().unwrap_or(0);
        v += w.valley * hf.min(w.valley_cap);
    }
    if w.wcol != 0 { v += w.wcol * crate::features::valley_soft(b0, w.wcol_w, w.wcol_cap).0; }
    v
}

/// Static value of a board after a lock. `ts` = number of T pieces assumed available (0..3).
pub fn static_value(w: &StdW, b0: &Board, b2b: bool, ts: u32) -> i32 {
    static_value_top(w, b0, b2b, ts, b0.height_max())
}

/// `static_value` for a board whose rows at index >= `top` are all empty.
pub fn static_value_top(w: &StdW, b0: &Board, b2b: bool, ts: u32, top: i32) -> i32 {
    let (col, h) = crate::ccsearch::board_cols_heights(b0, top);
    static_value_cols(w, b0, &h, &col, b2b, ts, None, None)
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

/// Rough attack of a clear, for the opponent-pressure term.
fn attack_hint(lines: u32, spin: Spin, ren_after: i32, pc: bool) -> i32 {
    if lines == 0 { return 0; }
    let r = crate::rules::rules();
    if pc { return r.pc_attack as i32; }
    let base = match spin { Spin::Full => r.attack_tspin[lines as usize], _ => r.attack_plain[lines as usize] } as i32;
    base + COMBO_TABLE[(ren_after.max(0) as usize).min(11)]
}

fn strict_w() -> i32 { static W: std::sync::OnceLock<i32> = std::sync::OnceLock::new(); *W.get_or_init(|| crate::cfg::var("V3_STRICT_W").ok().and_then(|x| x.parse().ok()).unwrap_or(0)) }

#[cfg(test)]
mod reference {
    //! Verbatim copies of the row-based evaluator (the pre-optimisation implementation).
    //! Only the differential tests use them.
    use super::*;
    use crate::board::FULL;

    #[inline(always)] pub fn occ(b: &Board, x: i32, y: i32) -> bool {
        if (y as u32) < 40 && (x as u32) < 10 { return b.rows[y as usize] >> x & 1 == 1; }
        b.occupied(x, y)
    }
    #[inline(always)] pub fn emp(b: &Board, x: i32, y: i32) -> bool { !occ(b, x, y) }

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
    pub fn find_slot(b: &Board, h: &[i32; 10]) -> Option<(u8, i32, i32)> {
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
            // `place` cleared the stand-in rows too: put them back under the board (the shape terms below would see
            // a board `solid` rows too low; adversarial review 2 #4)
            c.shift_up_solid(solid as usize);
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
                    v += w.st_seed3 * crate::features::seed_quality(p.res) / 50;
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
                        let colh = |x: i32| (0..40).rev().find(|&y| b0.rows[y] >> x & 1 == 1).map_or(0, |y| y as i32 + 1);
                        let s0 = p.s as i32;
                        let tl = (0..s0).map(colh).max().unwrap_or(0);
                        let tr = (s0 + 4..10).map(colh).max().unwrap_or(0);
                        v += w.st_balance * (tl - tr).abs();
                    }
                    if w.st_deficit != 0 && p.s >= 0 {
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
            let hf = (2..=4).map(|s| crate::features::plan_floor(b0, 4, Some(s)).hf).max().unwrap_or(0);
            v += w.valley * hf.min(w.valley_cap);
        }
        if w.wcol != 0 { v += w.wcol * crate::features::valley_soft(b0, w.wcol_w, w.wcol_cap).0; }
        v
    }
}

#[cfg(test)]
mod diff_tests {
    use super::reference as r;
    use super::*;
    use crate::features::testutil::{cols_heights, random_board, Rng};
    use crate::features::Plan;

    fn plan_eq(a: &Plan, b: &Plan) -> bool {
        a.w == b.w && a.s == b.s && a.hf == b.hf && a.seeds == b.seeds && a.intrude == b.intrude
            && a.g == b.g && a.centre == b.centre && a.out_bump == b.out_bump && a.res == b.res && a.ftop == b.ftop
    }

    fn pick(rng: &mut Rng, lo: i32, hi: i32) -> i32 { lo + rng.below((hi - lo + 1) as u32) as i32 }

    fn random_w(rng: &mut Rng, stack: bool) -> StdW {
        let mut w = StdW::default();
        w.back_to_back = pick(rng, -200, 200);
        w.bumpiness = pick(rng, -60, 60);
        w.bumpiness_sq = pick(rng, -20, 20);
        w.row_transitions = if rng.below(6) == 0 { 0 } else { pick(rng, -20, 20) };
        w.height = pick(rng, -80, 80);
        w.top_half = pick(rng, -300, 0);
        w.top_quarter = pick(rng, -900, 0);
        w.jeopardy = pick(rng, -30, 0);
        w.cavity_cells = pick(rng, -400, 0);
        w.cavity_cells_sq = pick(rng, -10, 10);
        w.overhang_cells = pick(rng, -100, 0);
        w.overhang_cells_sq = pick(rng, -10, 10);
        w.covered_cells = pick(rng, -100, 0);
        w.covered_cells_sq = pick(rng, -10, 10);
        for i in 0..4 { w.tslot[i] = pick(rng, -100, 500); }
        w.well_depth = pick(rng, -20, 120);
        w.max_well_depth = pick(rng, 0, 12);
        for i in 0..10 { w.well_column[i] = pick(rng, -60, 80); }
        w.combo_garbage = pick(rng, 0, 200);
        w.wasted_t = pick(rng, -300, 0);
        w.st_hf = pick(rng, -300, 300);
        w.st_intrude = pick(rng, -300, 300);
        w.st_seed3 = pick(rng, -300, 300);
        w.st_floor = stack;
        w.st_well = if stack { pick(rng, -1, 7) as i8 } else { -1 };
        w.st_holecol = if stack || rng.below(3) == 0 { pick(rng, -600, 0) } else { 0 };
        w.st_deficit = if stack { pick(rng, -300, 0) } else { 0 };
        w.st_holefloor = rng.below(2) == 0;
        w.st_balance = if stack { pick(rng, -300, 0) } else { 0 };
        w.st_hollow = if stack { pick(rng, -300, 0) } else { 0 };
        w.st_step = if stack { pick(rng, -300, 0) } else { 0 };
        w.st_hcx = if stack { pick(rng, -300, 0) } else { 0 };
        w.st_h0 = pick(rng, 0, 10);
        w.st_hc = pick(rng, -1, 9) as i8;
        w.st_g0 = pick(rng, 0, 20);
        w.valley = if rng.below(2) == 0 { pick(rng, 0, 40) } else { 0 };
        w.valley_cap = pick(rng, 0, 10);
        w.wcol = if rng.below(4) == 0 { pick(rng, -20, 20) } else { 0 };
        w.wcol_w = pick(rng, 2, 5);
        w.wcol_cap = pick(rng, 0, 10);
        w
    }

    /// The tuned Normal-mode theta (runs/tune5/theta_snap_0850.json).
    fn theta_w() -> StdW {
        let mut w = StdW::default();
        let t: [f64; 25] = [37.478894935211656, -19.576204570130983, -5.618040974627367, -9.797254613908676, -31.500206309262808,
            -102.78289791208776, -490.4523395433514, -10.217196986631157, -193.63687648003395, -39.716823642081934,
            -11.592881139723817, 118.89849938096913, 166.14859715526399, 291.4713049060517, 80.19980613028126,
            114.41262294667635, 483.5957772585052, 219.95880065326227, 588.0241029246106, 174.22452657751052,
            -162.6881512382137, -2.326255842134328, -1.5814084411516773, 11.590779326126789, -9.026677163155254];
        let g = |i: usize| t[i].round() as i32;
        w.back_to_back = g(0); w.bumpiness = g(1); w.bumpiness_sq = g(2); w.row_transitions = g(3); w.height = g(4);
        w.top_half = g(5); w.top_quarter = g(6); w.jeopardy = g(7); w.cavity_cells = g(8); w.overhang_cells = g(9);
        w.covered_cells = g(10); w.tslot[1] = g(11); w.tslot[2] = g(12); w.tslot[3] = g(13); w.well_depth = g(14);
        w.b2b_clear = g(15); w.clear[4] = g(16); w.tspin[2] = g(17); w.tspin[3] = g(18); w.combo_garbage = g(19);
        w.wasted_t = g(20); w.st_hf = g(21); w.st_intrude = g(22); w.st_seed3 = g(23); w.kill = g(24);
        w.valley = 0; w.wcol = 0;
        w
    }

    /// The stacker profile (bench::switch::stacker, default env values, V3_WELL=3).
    fn stack_w() -> StdW {
        let mut w = theta_w();
        let k = 120;
        w.st_hf = k; w.st_intrude = -k; w.st_seed3 = k;
        for i in 1..5 { w.clear[i] -= 3 * k; }
        w.tspin = [0, w.tspin[1] - 3 * k, w.tspin[2] - 3 * k, w.tspin[3] - 3 * k];
        w.combo_garbage = 0; w.st_floor = true; w.tall_ok = true; w.valley = 0; w.wcol = 0;
        w.st_holecol = -k / 2;
        w.st_holefloor = true;
        w.st_balance = -300;
        w.st_deficit = -150;
        w.st_hollow = -120; w.st_step = -120; w.st_hcx = -120;
        w.st_well = 3;
        w.top_half /= 10; w.top_quarter /= 10; w.height /= 10; w.jeopardy /= 10;
        w.cavity_cells *= 5; w.overhang_cells *= 5; w.covered_cells *= 5;
        w
    }

    #[test]
    fn has_holes_matches_the_column_formula_and_blocks_every_slot() {
        let mut rng = Rng::new(0x40_1505);
        let (mut solid, mut holed) = (0u32, 0u32);
        for i in 0..500_000u32 {
            let b = random_board(&mut rng);
            let (col, h) = cols_heights(&b);
            // a column is solid iff its bits are exactly 0..h[x]
            let want = (0..10).any(|x| h[x] > 0 && col[x] != (1u64 << h[x]) - 1);
            assert_eq!(has_holes(&col), want, "i={i}\nboard={b:?}\nh={h:?}");
            // no hole anywhere => no T-slot anywhere (so `static_value_cols` may skip the scan)
            if !want {
                assert_eq!(r::find_slot(&b, &h), None, "hole-free board has a slot i={i}\nboard={b:?}");
                solid += 1;
            } else { holed += 1; }
        }
        assert!(solid > 10_000 && holed > 10_000, "coverage {solid}/{holed}");
    }

    #[test]
    fn find_slot_bitboard_matches_reference() {
        let mut rng = Rng::new(0x5107);
        for i in 0..2_000_000u32 {
            let b = random_board(&mut rng);
            let (col, h) = cols_heights(&b);
            let ce = colext(&col);
            let holes = hole_mask(&col);
            let want = r::find_slot(&b, &h);
            let got = find_slot_ce(&col, &h, &ce, holes);
            assert_eq!(want, got, "i={i}\nboard={b:?}\nh={h:?}");
            // the lazy variant must find the same slot and only build `colext` when it needs it
            let mut lazy: Option<[u64; 12]> = None;
            let got_lazy = find_slot_lazy(&col, &h, &mut lazy, holes);
            assert_eq!(want, got_lazy, "lazy i={i}\nboard={b:?}\nh={h:?}");
            if let Some(l) = lazy { assert_eq!(l, ce); }
        }
    }

    #[test]
    fn lazy_find_slot_builds_colext_only_when_needed() {
        // `colext` is built exactly for T-slot candidates (which need `cave`/corners) and never
        // for the sky/fin detectors or when there is no candidate at all.
        let mut rng = Rng::new(0x5108);
        let (mut with_ce, mut without_ce) = (0u32, 0u32);
        for _ in 0..200_000u32 {
            let b = random_board(&mut rng);
            let (col, h) = cols_heights(&b);
            let mut lazy: Option<[u64; 12]> = None;
            let holes = hole_mask(&col);
            find_slot_lazy(&col, &h, &mut lazy, holes);
            // the T-slot branch is reached only when neither sky detector fires first
            let reached_tst = sky_left_c(&col, &h, holes).is_none() && sky_right_c(&col, &h, holes).is_none()
                && tst_left_c(&col, &h, holes).or_else(|| tst_right_c(&col, &h, holes)).is_some();
            assert_eq!(lazy.is_some(), reached_tst);
            if reached_tst { with_ce += 1; } else { without_ce += 1; }
        }
        assert!(with_ce > 0 && without_ce > 0, "coverage {with_ce}/{without_ce}");
    }

    #[test]
    fn static_value_cols_matches_reference_500k() {
        let mut rng = Rng::new(0x5eed_c011);
        for i in 0..500_000u32 {
            let b = random_board(&mut rng);
            let (col, h) = cols_heights(&b);
            let top = b.height_max();
            let stack = i % 2 == 1;
            let w = match i % 100 {
                0 => theta_w(),
                1 => stack_w(),
                _ => random_w(&mut rng, stack),
            };
            let ts = rng.below(4);
            let b2b = rng.below(2) == 1;
            let want = r::static_value_top(&w, &b, b2b, ts, top);
            let got = static_value_cols(&w, &b, &h, &col, b2b, ts, None, None);
            assert_eq!(want, got, "i={i} stack={stack} ts={ts} b2b={b2b}\nboard={b:?}\nh={h:?}\nw={w:?}");
        }
    }

    #[test]
    fn static_value_cols_plan_out_matches_plan_floor_cols() {
        let mut rng = Rng::new(0x91a11);
        for i in 0..200_000u32 {
            let b = random_board(&mut rng);
            let (col, h) = cols_heights(&b);
            let top = b.height_max();
            let mut w = random_w(&mut rng, true);
            w.st_floor = true;
            let fixed = if w.st_well >= 0 { Some(w.st_well as i32) } else { None };
            let ts = rng.below(4);
            let b2b = rng.below(2) == 1;
            let want = r::static_value_top(&w, &b, b2b, ts, top);
            let mut slot = Plan::default();
            let got = static_value_cols(&w, &b, &h, &col, b2b, ts, Some(&mut slot), None);
            assert_eq!(want, got, "i={i}\nboard={b:?}\nw={w:?}");
            let p = crate::features::plan_floor_cols(&b, &col, top, fixed);
            assert!(plan_eq(&slot, &p), "i={i} fixed={fixed:?} slot={slot:?} plan={p:?}");
        }
    }

    /// The incremental `row_transitions` hint must equal the full count on every child board, and
    /// `static_value_cols` must produce the same value with and without it (sim T-slots included).
    #[test]
    fn incremental_row_transitions_matches_full_500k() {
        use crate::piece::{CELLS, ALL_PIECES};
        let mut rng = Rng::new(0x1207_2026);
        let mut checked = 0u32;
        for i in 0..1_000_000u32 {
            let b = random_board(&mut rng);
            let top = b.height_max();
            let parent_rt = row_transitions(&b, top);
            let p = ALL_PIECES[rng.below(7) as usize];
            let rot = rng.below(4) as u8;
            let x = rng.below(14) as i32 - 2;
            let y = rng.below(top as u32 + 6) as i32 - 2;
            if !b.fits(p, rot, x, y) { continue; }
            if CELLS.get(p, rot).iter().any(|&(_, dy)| (y + dy as i32) < 0) { continue; }
            let mut child = b;
            if child.place(p, rot, x, y) != 0 { continue; } // the hint is only used for line-free children
            let ctop = child.height_max();
            let hint = row_transitions_add_piece(&b, parent_rt, top, ctop, p, rot, x, y);
            assert_eq!(hint, row_transitions(&child, ctop),
                "i={i} p={p:?} rot={rot} x={x} y={y}\nparent={b:?}\nchild={child:?}");
            let (col, h) = cols_heights(&child);
            let w = random_w(&mut rng, i % 2 == 1);
            let ts = rng.below(4);
            let b2b = rng.below(2) == 1;
            let want = r::static_value_top(&w, &child, b2b, ts, ctop);
            let got = static_value_cols(&w, &child, &h, &col, b2b, ts, None, Some(hint));
            assert_eq!(want, got, "i={i} ts={ts}\nboard={child:?}\nw={w:?}");
            checked += 1;
        }
        assert!(checked > 100_000, "only {checked} placements checked");
    }
}
