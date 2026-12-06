//! Hand-written static evaluation (baseline). Features in the spirit of common Tetris bots.
use crate::board::Board;

#[derive(Clone, Debug)]
pub struct Weights {
    pub height: f32, pub top_half: f32, pub top_quarter: f32, pub bump: f32, pub bump_sq: f32,
    pub holes: f32, pub covered: f32, pub row_trans: f32, pub well_depth: f32,
    pub attack: f32, pub clear_noattack: f32, pub tslot: f32, pub b2b: f32, pub ren: f32, pub time: f32,
    pub incoming_height: f32,
    pub stack: f32, pub st_hf: f32, pub st_intrude: f32, pub st_seed3: f32, pub st_outbump: f32, pub st_cap: f32, pub st_top: f32,
}

impl Default for Weights {
    fn default() -> Self {
        Weights { height: -0.4, top_half: -1.5, top_quarter: -5.0, bump: -0.25, bump_sq: -0.07,
                  holes: -1.8, covered: -0.17, row_trans: -0.05, well_depth: 0.5,
                  attack: 1.0, clear_noattack: -0.6, tslot: 1.2, b2b: 0.5, ren: 0.0, time: -0.002,
                  incoming_height: -0.3,
                  stack: 0.0, st_hf: 0.9, st_intrude: -0.6, st_seed3: 1.5, st_outbump: -0.25, st_cap: 14.0, st_top: 13.0 }
    }
}

pub struct BoardFeat { pub max_h: i32, pub bump: i32, pub bump_sq: i32, pub holes: i32, pub covered: i32,
                       pub row_trans: i32, pub well: i32, pub well_col: i32, pub tslot: i32 }

pub fn board_features(b: &Board) -> BoardFeat {
    let h = b.heights();
    // well = lowest column; depth = min of neighbours - its height
    let mut wc = 0;
    for x in 0..10 { if h[x] < h[wc] { wc = x; } }
    let mut bump = 0; let mut bump_sq = 0;
    let mut prev: Option<i32> = None;
    for x in 0..10 {
        if x == wc { continue; }
        if let Some(p) = prev { let d = (h[x] - p).abs(); bump += d; bump_sq += d * d; }
        prev = Some(h[x]);
    }
    let left = if wc > 0 { h[wc - 1] } else { 99 };
    let right = if wc < 9 { h[wc + 1] } else { 99 };
    let well = (left.min(right) - h[wc]).max(0).min(8);
    let mut holes = 0; let mut covered = 0;
    for x in 0..10 {
        let mut above = 0;
        for y in (0..h[x]).rev() {
            if b.rows[y as usize] >> x & 1 == 1 { above += 1; } else { holes += 1; covered += above; }
        }
    }
    let mut rt = 0;
    let top = b.height_max();
    for y in 0..top as usize {
        let r = b.rows[y] | (1 << 10) | 1 << 15; // walls
        let r2 = (r << 1) | 1;
        rt += ((r ^ r2) & 0x7FF).count_ones() as i32;
    }
    // simple T-slot detector: a 3-wide notch with overhang
    let mut tslot = 0;
    for x in 1..9 {
        let (a, c, d) = (h[x - 1], h[x], h[x + 1]);
        if c + 1 < a.min(d) + 1 && (a - d).abs() == 2 && c < a.min(d) { tslot = 1; }
    }
    BoardFeat { max_h: h.iter().copied().max().unwrap_or(0), bump, bump_sq, holes, covered, row_trans: rt, well, well_col: wc as i32, tslot }
}

pub fn eval_board(b: &Board, w: &Weights, incoming: u32) -> f32 {
    let f = board_features(b);
    let mh = f.max_h + incoming as i32;
    let mut v = 0.0;
    v += w.height * mh as f32;
    v += w.top_half * (mh - 10).max(0) as f32;
    v += w.top_quarter * (mh - 15).max(0) as f32;
    v += w.bump * f.bump as f32 + w.bump_sq * f.bump_sq as f32;
    v += w.holes * f.holes as f32 + w.covered * f.covered.min(30) as f32;
    v += w.row_trans * f.row_trans as f32;
    v += w.well_depth * f.well as f32;
    v += w.tslot * f.tslot as f32;
    v
}

/// Stacking-aware evaluation: when a 4-wide well with fuel rows exists, judge the outside
/// stack only and reward fuel rows (spec F_p, hand weights). Falls back to eval_board.
pub fn eval_stack(b: &Board, w: &Weights, incoming: u32) -> f32 {
    let base = eval_board(b, w, incoming);
    if w.stack <= 0.0 { return base; }
    let p = crate::features::plan(b, 4);
    if p.hf < 2 { return base; }
    let f = board_features(b);
    let mh = f.max_h + incoming as i32;
    let mut v = 0.0;
    v += w.height * 0.3 * mh as f32;
    v += w.top_half * (mh - w.st_top as i32).max(0) as f32;
    v += w.top_quarter * (mh - w.st_top as i32 - 3).max(0) as f32;
    v += w.st_outbump * p.out_bump as f32;
    v += w.holes * f.holes as f32 + w.covered * f.covered.min(30) as f32;
    let hf = (p.hf as f32).min(w.st_cap);
    v += w.st_hf * hf;
    v += w.st_intrude * p.intrude as f32;
    if p.seeds % 4 == 3 { v += w.st_seed3; }
    v -= 0.3 * p.centre;
    w.stack * v + (1.0 - w.stack) * base
}

impl Weights {
    /// Override fields from "name=value,name=value".
    pub fn apply(&mut self, spec: &str) {
        for kv in spec.split(',') {
            let Some((k, v)) = kv.split_once('=') else { continue };
            let v: f32 = match v.trim().parse() { Ok(x) => x, Err(_) => continue };
            match k.trim() {
                "height" => self.height = v, "top_half" => self.top_half = v, "top_quarter" => self.top_quarter = v,
                "bump" => self.bump = v, "bump_sq" => self.bump_sq = v, "holes" => self.holes = v, "covered" => self.covered = v,
                "row_trans" => self.row_trans = v, "well_depth" => self.well_depth = v, "attack" => self.attack = v,
                "clear_noattack" => self.clear_noattack = v, "tslot" => self.tslot = v, "b2b" => self.b2b = v, "ren" => self.ren = v,
                "time" => self.time = v, "incoming_height" => self.incoming_height = v, "stack" => self.stack = v,
                "st_hf" => self.st_hf = v, "st_intrude" => self.st_intrude = v, "st_seed3" => self.st_seed3 = v,
                "st_outbump" => self.st_outbump = v, "st_cap" => self.st_cap = v, "st_top" => self.st_top = v,
                _ => eprintln!("unknown weight {k}"),
            }
        }
    }
}
