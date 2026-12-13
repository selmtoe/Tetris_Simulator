//! Feature vector for the learned value (hand features + stacking/plan features + opponent summary).
use crate::board::{Board, FULL};
use crate::eval::board_features;
use crate::piece::Piece;

pub const NF: usize = 48;
/// Rollout samples for the REN-expectation slots (43, 44). Deterministic: the rng is
/// seeded from the position hash (see `ren::ren_expect_det`).
pub const REN_SAMPLES: usize = 4;

#[derive(Clone, Copy, Debug, Default)]
/// `res` (plan_floor only): residue code r0 | r1 << 4 (bit i = well column s+i; r0 = lower residue row).
/// `ftop` (plan_floor only): row just above the fuel block (cells of side columns at or above it wait for the next fuel row).
pub struct Plan { pub w: i32, pub s: i32, pub hf: i32, pub seeds: i32, pub intrude: i32, pub g: i32, pub centre: f32, pub out_bump: i32, pub res: i32, pub ftop: i32 }

/// Best 3- or 4-wide well (stacking plan). g = garbage-like bottom rows (9 filled).
pub fn plan(b: &Board, w: i32) -> Plan {
    let mut g = 0;
    while g < 40 && b.rows[g as usize].count_ones() == 9 { g += 1; }
    let top = b.height_max();
    let mut best: Option<((i32, i32, i32), Plan)> = None;
    for s in 0..=(10 - w) {
        let wellmask: u16 = (((1u32 << w) - 1) << s) as u16;
        let outside = FULL & !wellmask;
        let mut hf = 0;
        let mut seeds = 0;
        let mut y = g;
        while y < top && b.rows[y as usize] & outside == outside && b.rows[y as usize] & wellmask != wellmask {
            hf += 1;
            seeds += (b.rows[y as usize] & wellmask).count_ones() as i32;
            y += 1;
        }
        let mut intrude = 0;
        for yy in (g + hf)..top { intrude += (b.rows[yy as usize] & wellmask).count_ones() as i32; }
        let centre = ((s as f32 + w as f32 / 2.0) - 5.0).abs();
        let key = (hf, -intrude, -(centre * 2.0) as i32);
        if best.as_ref().map_or(true, |(k, _)| key > *k) {
            // outside bumpiness above the fuel rows
            let h = b.heights();
            let mut ob = 0; let mut prev: Option<i32> = None;
            for x in 0..10 { if x >= s && x < s + w { prev = None; continue; } if let Some(p) = prev { ob += (h[x as usize] - p).abs(); } prev = Some(h[x as usize]); }
            best = Some((key, Plan { w, s, hf, seeds, intrude, g, centre, out_bump: ob, res: 0, ftop: 0 }));
        }
    }
    best.map(|b| b.1).unwrap_or_default()
}

/// Stacking plan for the forced stacker, counted from the top down so fuel built on a messy base counts.
/// Scanning down from the stack top: rows whose outside is not yet full are skipped (well cells there are
/// `intrude`); then fuel rows = outside full and well empty; then up to 2 residue (seed) rows with a partly
/// filled well also count as fuel. `fixed` = Some(start column) pins the well. Used only by the stacker.
pub fn plan_floor(b: &Board, w: i32, fixed: Option<i32>) -> Plan {
    let top = b.height_max();
    let mut best: Option<((i32, i32, i32), Plan)> = None;
    for s in 0..=(10 - w) {
        if let Some(f) = fixed { if f != s { continue; } }
        let wellmask: u16 = (((1u32 << w) - 1) << s) as u16;
        let outside = FULL & !wellmask;
        let (mut hf, mut seeds, mut intrude) = (0, 0, 0);
        let mut y = top - 1;
        while y >= 0 && b.rows[y as usize] & outside != outside { intrude += (b.rows[y as usize] & wellmask).count_ones() as i32; y -= 1; }
        let ftop = y + 1;
        while y >= 0 && b.rows[y as usize] & outside == outside && b.rows[y as usize] & wellmask == 0 { hf += 1; y -= 1; }
        let mut r: i32 = 0;
        let mut res_rows: [u16; 2] = [0; 2]; // upper first
        while r < 2 && y >= 0 && b.rows[y as usize] & outside == outside && b.rows[y as usize] & wellmask != wellmask {
            res_rows[r as usize] = (b.rows[y as usize] & wellmask) >> s;
            hf += 1; seeds += (b.rows[y as usize] & wellmask).count_ones() as i32; y -= 1; r += 1;
        }
        let res = match r { 1 => res_rows[0] as i32, 2 => (res_rows[1] | res_rows[0] << 4) as i32, _ => 0 };
        // only a 3- or 6-cell seed (or an empty well bottom) starts a clean REN; other residues block it
        // V3_SEEDQ=1: the residue must also be a seed shape that works (seed table); other 3/6-cell residues
        // (overhangs, covered cells) block the REN like any other junk in the well
        if seeds != 0 && (seeds != 3 && seeds != 6 || (seedq() && seed_quality(res) == 0)) { hf -= r; intrude += seeds; }
        let centre = ((s as f32 + w as f32 / 2.0) - 5.0).abs();
        let key = (hf - intrude, -intrude, -(centre * 2.0) as i32);
        if best.as_ref().map_or(true, |(k, _)| key > *k) {
            best = Some((key, Plan { w, s, hf, seeds, intrude, g: y + 1, centre, out_bump: 0, res, ftop }));
        }
    }
    best.map(|b| b.1).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Bitboard variants: column bitboards `col[x]` (bit y = cell (x, y)) instead of per-row scans.
// All of these are exact rewrites of the row-based functions above (checked by the differential
// tests at the bottom of this file); the evaluator uses them on the hot path.

/// `plan(b, 4)` from column bitboards: skips `Board::heights()` and the unused `out_bump`.
/// `top` must be `b.height_max()` (all rows at index >= top empty).
pub fn plan_fast_cols(b: &Board, col: &[u64; 10], top: i32) -> Plan {
    plan_fast_cols_opt(b, col, top, true, true)
}

/// `plan_fast_cols` that skips the fields the caller does not read. The `(hf, -intrude, -centre)`
/// tie-break keeps `hf` first, so `hf` is the plain maximum over the windows and can be computed
/// without `intrude`/`seeds`:
/// * `intrude` is only read when `st_intrude != 0`; without it the tie-break degrades to
///   `(hf, -centre)` and the winning `hf` is unchanged.
/// * `seeds` never takes part in the tie-break at all and is only read when `st_seed3 != 0`.
///
/// When `seeds` is requested but `intrude` is not, `intrude` is still computed because it is part
/// of the key: the same `hf` must pick the same window, and `seeds` depends on the window.
pub fn plan_fast_cols_opt(b: &Board, col: &[u64; 10], top: i32, need_intrude: bool, need_seeds: bool) -> Plan {
    let need_intrude = need_intrude || need_seeds;
    let mut g = 0;
    while g < top && b.rows[g as usize].count_ones() == 9 { g += 1; }
    let top_mask: u64 = if top >= 64 { u64::MAX } else { (1u64 << top) - 1 };
    let mut pref = [u64::MAX; 11];
    for i in 0..10 { pref[i + 1] = pref[i] & col[i]; }
    let mut suff = [u64::MAX; 11];
    for i in (0..10).rev() { suff[i] = suff[i + 1] & col[i]; }
    let mut best: Option<((i32, i32, i32), Plan)> = None;
    for s in 0..=6usize {
        let out_full = pref[s] & suff[s + 4];
        let well_full = col[s] & col[s + 1] & col[s + 2] & col[s + 3];
        let valid = out_full & !well_full;
        let hf = if g < top { (!(valid >> g)).trailing_zeros().min((top - g) as u32) as i32 } else { 0 };
        let centre = ((s as f32 + 2.0) - 5.0).abs();
        let c2 = -(centre * 2.0) as i32;
        // Cannot beat the current best: `hf` is the primary key, and without `intrude` the rest of
        // the key is just the centre term.
        if let Some((k, _)) = &best {
            if hf < k.0 || (hf == k.0 && !need_intrude && c2 <= k.2) { continue; }
        }
        let seeds = if need_seeds {
            let fuel_mask = if hf > 0 { ((1u64 << hf) - 1) << g } else { 0 };
            ((col[s] & fuel_mask).count_ones() + (col[s + 1] & fuel_mask).count_ones()
                + (col[s + 2] & fuel_mask).count_ones() + (col[s + 3] & fuel_mask).count_ones()) as i32
        } else { 0 };
        let intrude = if need_intrude {
            let above_mask = if g + hf < top { top_mask & !((1u64 << (g + hf)) - 1) } else { 0 };
            ((col[s] & above_mask).count_ones() + (col[s + 1] & above_mask).count_ones()
                + (col[s + 2] & above_mask).count_ones() + (col[s + 3] & above_mask).count_ones()) as i32
        } else { 0 };
        let key = (hf, -intrude, c2);
        if best.as_ref().map_or(true, |(k, _)| key > *k) {
            best = Some((key, Plan { w: 4, s: s as i32, hf, seeds, intrude, g, centre, out_bump: 0, res: 0, ftop: 0 }));
        }
    }
    best.map(|b| b.1).unwrap_or_default()
}

/// One window `s` of `plan_floor_cols`: the whole per-window body of `plan_floor` plus its key.
#[inline]
fn plan_floor_one(b: &Board, col: &[u64; 10], top_mask: u64, s: usize, out_full: u64) -> ((i32, i32, i32), Plan) {
    let well_any = col[s] | col[s + 1] | col[s + 2] | col[s + 3];
    let clean = out_full & !well_any;
    let out_in = out_full & top_mask;
    let ftop = if out_in == 0 { 0 } else { 64 - out_in.leading_zeros() as i32 };
    let low_mask: u64 = if ftop >= 64 { u64::MAX } else { (1u64 << ftop) - 1 };
    let not_clean = !clean & low_mask;
    let stop_y = if not_clean == 0 { -1 } else { 63 - not_clean.leading_zeros() as i32 };
    let mut hf = ftop - 1 - stop_y;
    let mut y = stop_y;
    let above = top_mask & !low_mask;
    let mut intrude = ((col[s] & above).count_ones() + (col[s + 1] & above).count_ones()
        + (col[s + 2] & above).count_ones() + (col[s + 3] & above).count_ones()) as i32;
    let wellmask: u16 = 0b1111u16 << s;
    let outside: u16 = FULL & !wellmask;
    let mut r: i32 = 0;
    let mut res_rows: [u16; 2] = [0; 2]; // upper first
    let mut seeds = 0;
    while r < 2 && y >= 0 && b.rows[y as usize] & outside == outside && b.rows[y as usize] & wellmask != wellmask {
        res_rows[r as usize] = (b.rows[y as usize] & wellmask) >> s;
        hf += 1; seeds += (b.rows[y as usize] & wellmask).count_ones() as i32; y -= 1; r += 1;
    }
    let res = match r { 1 => res_rows[0] as i32, 2 => (res_rows[1] | res_rows[0] << 4) as i32, _ => 0 };
    if seeds != 0 && (seeds != 3 && seeds != 6 || (seedq() && seed_quality(res) == 0)) { hf -= r; intrude += seeds; }
    let centre = ((s as f32 + 2.0) - 5.0).abs();
    let key = (hf - intrude, -intrude, -(centre * 2.0) as i32);
    (key, Plan { w: 4, s: s as i32, hf, seeds, intrude, g: y + 1, centre, out_bump: 0, res, ftop })
}

/// `plan_floor(b, 4, fixed)` from column bitboards. `top` must be `b.height_max()`.
pub fn plan_floor_cols(b: &Board, col: &[u64; 10], top: i32, fixed: Option<i32>) -> Plan {
    if let Some(f) = fixed { if !(0..=6).contains(&f) { return Plan::default(); } }
    let top_mask: u64 = if top >= 64 { u64::MAX } else { (1u64 << top) - 1 };
    if let Some(f) = fixed {
        // Stack mode always pins the well: one window, and only the six side columns need ANDing
        // (instead of the 22-entry prefix/suffix tables and a seven-window loop).
        let s = f as usize;
        let mut out_full = u64::MAX;
        for x in 0..10usize { if x < s || x >= s + 4 { out_full &= col[x]; } }
        return plan_floor_one(b, col, top_mask, s, out_full).1;
    }
    let mut pref = [u64::MAX; 11];
    for i in 0..10 { pref[i + 1] = pref[i] & col[i]; }
    let mut suff = [u64::MAX; 11];
    for i in (0..10).rev() { suff[i] = suff[i + 1] & col[i]; }
    let mut best: Option<((i32, i32, i32), Plan)> = None;
    for s in 0..=6usize {
        let out_full = pref[s] & suff[s + 4];
        let kp = plan_floor_one(b, col, top_mask, s, out_full);
        if best.as_ref().map_or(true, |(k, _)| kp.0 > *k) { best = Some(kp); }
    }
    best.map(|b| b.1).unwrap_or_default()
}

/// `well_floor(b, well)` from column bitboards.
pub fn well_floor_cols(col: &[u64; 10], well: i32) -> i32 {
    let occ = col[well as usize] | col[well as usize + 1] | col[well as usize + 2] | col[well as usize + 3];
    (!occ).trailing_zeros().min(40) as i32
}

/// `side_holes_from(b, well, y0)` from column bitboards / heights.
pub fn side_holes_from_cols(col: &[u64; 10], h: &[i32; 10], well: i32, y0: i32) -> i32 {
    let y0 = y0.max(0);
    let mut n = 0;
    for x in 0..10i32 {
        if x >= well && x < well + 4 { continue; }
        let hx = h[x as usize];
        if hx > y0 {
            let mask = ((1u64 << hx) - 1) & !((1u64 << y0) - 1);
            n += (!col[x as usize] & mask).count_ones() as i32;
        }
    }
    n
}

/// `hole_col_excess(b, well, hc)` from column heights.
pub fn hole_col_excess_h(h: &[i32; 10], well: i32, hc: Option<i32>) -> i32 {
    let Some(hc) = hc else { return 0 };
    let m = (0..10).filter(|&x| (x < well || x >= well + 4) && x != hc).map(|x| h[x as usize]).min().unwrap_or(0);
    (h[hc as usize] - m).max(0)
}

fn seedq() -> bool { static Q: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *Q.get_or_init(|| crate::cfg::var("V3_SEEDQ").map_or(false, |x| x == "1")) }

/// Strength of a centre 4-wide seed (residue code from `plan_floor`): % of samples reaching 15+ REN on
/// 18 fuel rows (bench/src/bin/seedtable.rs, runs/seeds/fuel18.txt). Unknown shapes = 0.
pub fn seed_quality(code: i32) -> i32 {
    match code {
        0x8c => 59, 0x13 => 58, 0x89 => 58, 0x19 => 57, 0x0e => 53, 0x07 => 52, 0xdd => 51, 0xbb => 50, 0x0b => 48, 0x0d => 47,
        0xee => 40, 0x77 => 40, 0x8a => 28, 0x15 => 27, 0x23 => 25, 0x4c => 24, _ => 0,
    }
}

#[derive(Clone)]
pub struct SideSummary { pub max_h: f32, pub holes: f32, pub incoming: f32, pub b2b: f32, pub ren: f32, pub hf4: f32 }

pub fn side_summary(b: &Board, b2b: bool, ren: i32, incoming: u32) -> SideSummary {
    let f = board_features(b);
    let p = plan(b, 4);
    SideSummary { max_h: f.max_h as f32, holes: f.holes as f32, incoming: incoming as f32, b2b: b2b as u8 as f32, ren: ren.max(0) as f32, hf4: p.hf as f32 }
}

/// Feature vector of a state. `pending` = confirmed garbage, `queued` = unconfirmed garbage.
/// `next` = previews (the current piece is not passed here); for the REN slots the first
/// preview is used as the piece to play and the bag is assumed fresh after the known
/// pieces. Use `features_full` when the current piece and bag state are known.
pub fn features(b: &Board, b2b: bool, ren: i32, hold: Option<Piece>, pending: u32, queued: u32, next: &[Piece], opp: &SideSummary, out: &mut [f32; NF]) {
    let (cur, rest) = match next.split_first() { Some((c, r)) => (Some(*c), r), None => (None, next) };
    features_full(b, cur, rest, 0, b2b, ren, hold, pending, queued, next, opp, out)
}

/// `features` with the piece to play (`cur`), the previews after it (`queue`) and the
/// remaining-bag mask after the last known piece (`bag_left`, 0 = fresh bag) for the REN
/// slots. `next` keeps its old meaning (slots 40/41 count I/T in its first 5 entries).
/// Slot 43 = expected further consecutive clearing locks / 4, slot 44 = expected attack
/// from them / 4 (virtual-next rollouts, spec section 13).
pub fn features_full(b: &Board, cur: Option<Piece>, queue: &[Piece], bag_left: u8, b2b: bool, ren: i32, hold: Option<Piece>,
                     pending: u32, queued: u32, next: &[Piece], opp: &SideSummary, out: &mut [f32; NF]) {
    let f = board_features(b);
    let h = b.heights();
    let mean_h = h.iter().sum::<i32>() as f32 / 10.0;
    let p4 = plan(b, 4);
    let p3 = plan(b, 3);
    out.fill(0.0);
    let mut i = 0;
    let mut put = |v: f32| { out[i] = v; i += 1; };
    put(f.max_h as f32 / 10.0);
    put(mean_h / 10.0);
    put(f.bump as f32 / 10.0);
    put(f.bump_sq as f32 / 100.0);
    put(f.holes as f32 / 5.0);
    put(f.covered.min(40) as f32 / 10.0);
    put(f.row_trans as f32 / 20.0);
    put(f.well as f32 / 4.0);
    put(f.tslot as f32);
    put(p4.hf as f32 / 5.0);
    put(p4.seeds as f32 / 4.0);
    for k in 0..4 { put(((p4.seeds % 4) == k) as u8 as f32); }
    put(p4.intrude.min(20) as f32 / 5.0);
    put(p4.centre / 3.0);
    put(p4.out_bump as f32 / 10.0);
    put(p3.hf as f32 / 5.0);
    put(p3.intrude.min(20) as f32 / 5.0);
    put(p4.g as f32 / 5.0);
    put(b2b as u8 as f32);
    put(ren.max(0).min(12) as f32 / 4.0);
    put(pending as f32 / 4.0);
    put(queued as f32 / 4.0);
    put(((f.max_h + pending as i32) as f32 - 14.0).max(0.0) / 4.0);
    put(opp.max_h / 10.0);
    put(opp.holes / 5.0);
    put(opp.incoming / 4.0);
    put(opp.b2b);
    put(opp.ren.min(12.0) / 4.0);
    put(opp.hf4 / 5.0);
    for k in 0..8 { put((hold.map(|p| p as usize + 1).unwrap_or(0) == k) as u8 as f32); }
    let n5 = &next[..next.len().min(5)];
    put(n5.iter().filter(|&&p| p == Piece::I).count() as f32);
    put(n5.iter().filter(|&&p| p == Piece::T).count() as f32);
    put((b.rows[0] == 0) as u8 as f32);
    let (ec, ea) = match cur {
        Some(c) => crate::ren::ren_expect_det(b, c, queue, hold, ren, b2b, bag_left, REN_SAMPLES),
        None => (0.0, 0.0),
    };
    put(ec / 4.0);
    put(ea / 4.0);
}

#[cfg(test)]
pub mod testutil {
    use super::*;

    /// xorshift64*: deterministic and dependency-free (tests only).
    pub struct Rng(pub u64);
    impl Rng {
        pub fn new(seed: u64) -> Rng { Rng(seed | 1) }
        pub fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13; x ^= x >> 7; x ^= x << 17;
            self.0 = x;
            x.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        pub fn below(&mut self, n: u32) -> u32 { (self.next() % n as u64) as u32 }
        pub fn f(&mut self) -> f64 { (self.next() >> 11) as f64 / 9_007_199_254_740_992.0 }
    }

    /// Column bitboards and heights from a board (same definition as `Board::heights`).
    pub fn cols_heights(b: &Board) -> ([u64; 10], [i32; 10]) {
        let mut col = [0u64; 10];
        for y in 0..40usize {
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

    /// Random board, mixing per-column stacks (with holes), a 4-wide well with side towers,
    /// garbage rows (9 cells), random row masks and the empty board.
    pub fn random_board(rng: &mut Rng) -> Board {
        let mut b = Board::default();
        match rng.below(8) {
            0 => return b,
            1 => {
                let n = rng.below(41) as usize;
                for y in 0..n { b.rows[y] = rng.next() as u16 & FULL; }
                return b;
            }
            _ => {}
        }
        if rng.below(3) == 0 {
            let g = rng.below(5) as usize;
            let hole = rng.below(10);
            let mask = FULL & !(1u16 << hole);
            for y in 0..g { b.rows[y] = mask; }
        }
        let well_mode = rng.below(2) == 0;
        let s = rng.below(7) as i32;
        let base = if well_mode { rng.below(7) as i32 } else { 0 };
        for x in 0..10i32 {
            let inwell = well_mode && x >= s && x < s + 4;
            let h = if inwell {
                base + rng.below(5) as i32
            } else if well_mode {
                (base + 2 + rng.below(23) as i32).min(24)
            } else {
                rng.below(25) as i32
            };
            let dense = 0.55 + rng.f() * 0.45;
            for y in 0..h {
                let solid_bottom = (y as usize) < base as usize;
                let p = if inwell { 0.10 } else { dense };
                if solid_bottom || rng.f() < p { b.rows[y as usize] |= 1u16 << x; }
            }
        }
        b
    }
}

#[cfg(test)]
mod bitboard_tests {
    use super::testutil::{cols_heights, random_board, Rng};
    use super::*;

    fn same_plan(a: &Plan, b: &Plan) -> bool {
        a.w == b.w && a.s == b.s && a.hf == b.hf && a.seeds == b.seeds && a.intrude == b.intrude
            && a.g == b.g && a.centre == b.centre && a.out_bump == b.out_bump && a.res == b.res && a.ftop == b.ftop
    }
    /// `plan_fast_cols` deliberately skips `out_bump` (unused by the evaluator).
    fn same_plan_core(a: &Plan, b: &Plan) -> bool {
        a.w == b.w && a.s == b.s && a.hf == b.hf && a.seeds == b.seeds && a.intrude == b.intrude
            && a.g == b.g && a.centre == b.centre && a.res == b.res && a.ftop == b.ftop
    }

    #[test]
    fn cols_heights_matches_board() {
        let mut rng = Rng::new(0xc011);
        for _ in 0..20_000 {
            let b = random_board(&mut rng);
            let (col, h) = cols_heights(&b);
            assert_eq!(h, b.heights());
            for x in 0..10 {
                for y in 0..40 { assert_eq!(col[x] >> y & 1 == 1, b.rows[y] >> x & 1 == 1); }
            }
        }
    }

    #[test]
    fn plan_fast_cols_matches_plan() {
        let mut rng = Rng::new(0x9a11);
        for i in 0..500_000u32 {
            let b = random_board(&mut rng);
            let (col, _) = cols_heights(&b);
            let top = b.height_max();
            let want = plan(&b, 4);
            let got = plan_fast_cols(&b, &col, top);
            assert!(same_plan_core(&want, &got), "i={i}\nboard={b:?}\nwant={want:?}\ngot={got:?}");
        }
    }

    #[test]
    fn plan_floor_cols_matches_plan_floor() {
        let mut rng = Rng::new(0xf100);
        let fixeds: [Option<i32>; 9] = [None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(5), Some(6), Some(7)];
        for i in 0..500_000u32 {
            let b = random_board(&mut rng);
            let (col, _) = cols_heights(&b);
            let top = b.height_max();
            let fixed = fixeds[i as usize % fixeds.len()];
            let want = plan_floor(&b, 4, fixed);
            let got = plan_floor_cols(&b, &col, top, fixed);
            assert!(same_plan(&want, &got), "i={i} fixed={fixed:?}\nboard={b:?}\nwant={want:?}\ngot={got:?}");
        }
    }

    #[test]
    fn plan_fast_cols_opt_matches_plan_500k() {
        let mut rng = Rng::new(0x9a12);
        for i in 0..500_000u32 {
            let b = random_board(&mut rng);
            let (col, _) = cols_heights(&b);
            let top = b.height_max();
            let want = plan(&b, 4);
            for (ni, ns) in [(false, false), (true, false), (false, true), (true, true)] {
                let got = plan_fast_cols_opt(&b, &col, top, ni, ns);
                assert_eq!(got.hf, want.hf, "hf i={i} ni={ni} ns={ns}\nboard={b:?}\nwant={want:?}\ngot={got:?}");
                if ni || ns {
                    // `seeds` needs the exact window, so the intrusion tie-break is kept for it
                    assert_eq!(got.intrude, want.intrude, "intrude i={i} ni={ni} ns={ns}");
                }
                if ns {
                    assert_eq!(got.seeds, want.seeds, "seeds i={i} ni={ni} ns={ns}");
                    assert!(same_plan_core(&want, &got), "plan i={i} ni={ni} ns={ns}\nboard={b:?}\nwant={want:?}\ngot={got:?}");
                }
            }
        }
    }

    #[test]
    fn well_floor_cols_matches_well_floor() {
        let mut rng = Rng::new(0xf1002);
        for _ in 0..500_000u32 {
            let b = random_board(&mut rng);
            let (col, _) = cols_heights(&b);
            let well = rng.below(7) as i32;
            assert_eq!(well_floor(&b, well), well_floor_cols(&col, well));
        }
    }

    #[test]
    fn side_holes_from_cols_matches_side_holes_from() {
        let mut rng = Rng::new(0xf1003);
        for _ in 0..500_000u32 {
            let b = random_board(&mut rng);
            let (col, h) = cols_heights(&b);
            let well = rng.below(7) as i32;
            let y0 = rng.below(45) as i32 - 3;
            assert_eq!(side_holes_from(&b, well, y0), side_holes_from_cols(&col, &h, well, y0));
        }
    }

    #[test]
    fn hole_col_excess_h_matches_hole_col_excess() {
        let mut rng = Rng::new(0xf1004);
        for _ in 0..500_000u32 {
            let b = random_board(&mut rng);
            let (_, h) = cols_heights(&b);
            let well = rng.below(7) as i32;
            let hc = if rng.below(4) == 0 { None } else { Some(rng.below(10) as i32) };
            assert_eq!(hole_col_excess(&b, well, hc), hole_col_excess_h(&h, well, hc));
        }
    }
}

#[cfg(test)]
mod ren_slot_tests {
    use super::*;
    #[test]
    fn ren_slots_filled_and_deterministic() {
        let opp = side_summary(&Board::default(), false, -1, 0);
        // 10-deep column well, all I: exactly 3 clears / 11 attack (see ren-claude tests)
        let b = Board::from_strings(&["#########."; 10]);
        let next = [Piece::I; 5];
        let (mut f1, mut f2) = ([0f32; NF], [0f32; NF]);
        features_full(&b, Some(Piece::I), &next, 0, false, -1, None, 0, 0, &next, &opp, &mut f1);
        features_full(&b, Some(Piece::I), &next, 0, false, -1, None, 0, 0, &next, &opp, &mut f2);
        assert_eq!(f1, f2);
        assert!(f1[43] > 0.0 && f1[44] > 0.0);
        assert!(f1[45..].iter().all(|&v| v == 0.0));
        // empty board: no REN possible
        features(&Board::default(), false, -1, None, 0, 0, &next, &opp, &mut f1);
        assert_eq!((f1[43], f1[44]), (0.0, 0.0));
    }
}

/// Lowest row whose 4 well cells (columns well..well+4) are all empty (the REN floor).
/// Soft valley: best window of `w` columns (any position) by the sum over the outside columns of
/// min(column height - window top, cap) (window top = highest cell in the window). Returns (score, start column).
pub fn valley_soft(b: &Board, w: i32, cap: i32) -> (i32, i32) {
    let h = b.heights();
    let mut best = (i32::MIN, 0);
    for s in 0..=(10 - w) {
        let top = (s..s + w).map(|x| h[x as usize]).max().unwrap_or(0);
        let sc: i32 = (0..10).filter(|&x| x < s || x >= s + w).map(|x| (h[x as usize] - top).clamp(0, cap)).sum();
        if sc > best.0 { best = (sc, s); }
    }
    best
}

pub fn well_floor(b: &Board, well: i32) -> i32 {
    let m: u16 = 0b1111 << well;
    (0..40).find(|&y| b.rows[y] & m == 0).map_or(40, |y| y as i32)
}

/// Covered empty cells in the side columns (outside the well) at or above the well floor.
/// Holes below the floor sit under the REN and never matter for fuel.
/// Covered empty cells in the side columns at or above row `y0` (a fixed floor, so filling the well cannot hide them).
pub fn side_holes_from(b: &Board, well: i32, y0: i32) -> i32 {
    let mut n = 0;
    for x in 0..10 {
        if x >= well && x < well + 4 { continue; }
        let mut seen = false;
        for y in (y0.max(0) as usize..40).rev() {
            if b.rows[y] >> x & 1 != 0 { seen = true; } else if seen { n += 1; }
        }
    }
    n
}

pub fn side_holes_above_floor(b: &Board, well: i32) -> i32 {
    let wf = well_floor(b, well) as usize;
    let mut n = 0;
    for x in 0..10 {
        if x >= well && x < well + 4 { continue; }
        let mut seen = false;
        for y in (wf..40).rev() {
            if b.rows[y] >> x & 1 != 0 { seen = true; } else if seen { n += 1; }
        }
    }
    n
}

// ---------------------------------------------------------------------------------------------
// Strict stacking rules (V3_STRICT): no new hollow cell anywhere, and the column above the latest
// garbage hole (下穴) is the lowest of all stacked side columns, so the REN can run through the garbage.

/// Covered empty cells, per row (bit x of entry y).
pub fn hollow_mask(b: &Board) -> [u16; 40] {
    let mut m = [0u16; 40];
    for x in 0..10 {
        let mut seen = false;
        for y in (0..40).rev() {
            if b.rows[y] >> x & 1 != 0 { seen = true; } else if seen { m[y] |= 1 << x; }
        }
    }
    m
}

/// All covered empty cells (any column).
pub fn hollows(b: &Board) -> i32 { hollow_mask(b).iter().map(|r| r.count_ones() as i32).sum() }

/// The latest garbage hole: the empty column of the topmost garbage row (from the game's garbage-row mask).
/// None when there is no garbage or that hole lies inside the 4-wide well at `well` (the REN runs through it).
pub fn garbage_hole(b: &Board, gmask: u64, well: i32) -> Option<i32> {
    if gmask == 0 { return None; }
    let y = 63 - gmask.leading_zeros() as usize;
    if y >= 40 { return None; }
    let empty = !b.rows[y] & crate::board::FULL;
    if empty.count_ones() != 1 { return None; }
    let x = empty.trailing_zeros() as i32;
    if x >= well && x < well + 4 { None } else { Some(x) }
}

/// How far the garbage-hole column `hc` stands above the lowest other side column (0 = rule kept).
pub fn hole_col_excess(b: &Board, well: i32, hc: Option<i32>) -> i32 {
    let Some(hc) = hc else { return 0 };
    let h = b.heights();
    let m = (0..10).filter(|&x| (x < well || x >= well + 4) && x != hc).map(|x| h[x as usize]).min().unwrap_or(0);
    (h[hc as usize] - m).max(0)
}

/// Both side tops flat (each side's columns, the garbage-hole column excluded, at one height) and the
/// garbage-hole column kept lowest.
pub fn sides_flat_rule_kept(b: &Board, well: i32, hc: Option<i32>) -> bool {
    if hole_col_excess(b, well, hc) > 0 { return false; }
    let h = b.heights();
    let skip = hc.unwrap_or(-1);
    let flat = |r: std::ops::Range<i32>| { let v: Vec<i32> = r.filter(|&x| x != skip).map(|x| h[x as usize]).collect(); v.windows(2).all(|p| p[0] == p[1]) };
    flat(0..well) && flat(well + 4..10)
}

/// A stacking line from `b0` to `b` breaks the strict rules: a covered empty cell that was not covered before
/// (by position, when no line was cleared; by count otherwise), or the garbage-hole column rising above the
/// lowest side column (or further above it when it already was). V3_STRICT_PARTS: "h" hollows only, "x" hole column only.
pub fn strict_bad(b0: &Board, b: &Board, well: i32, hc: Option<i32>) -> bool {
    let parts = crate::cfg::var("V3_STRICT_PARTS").unwrap_or_else(|_| "hx".into());
    let cells = |b: &Board| b.rows.iter().map(|r| r.count_ones() as i32).sum::<i32>();
    let new_hollow = if (cells(b) - cells(b0)) % 4 == 0 && cells(b) >= cells(b0) {
        let (m0, m1) = (hollow_mask(b0), hollow_mask(b));
        (0..40).any(|y| m1[y] & !m0[y] != 0)
    } else { hollows(b) > hollows(b0) };
    (parts.contains('h') && new_hollow) || (parts.contains('x') && hole_col_excess(b, well, hc) > hole_col_excess(b0, well, hc))
}
