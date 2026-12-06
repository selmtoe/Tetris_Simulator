//! Feature vector for the learned value (hand features + stacking/plan features + opponent summary).
use crate::board::{Board, FULL};
use crate::eval::board_features;
use crate::piece::Piece;

pub const NF: usize = 48;

#[derive(Clone, Copy, Debug, Default)]
pub struct Plan { pub w: i32, pub s: i32, pub hf: i32, pub seeds: i32, pub intrude: i32, pub g: i32, pub centre: f32, pub out_bump: i32 }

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
            best = Some((key, Plan { w, s, hf, seeds, intrude, g, centre, out_bump: ob }));
        }
    }
    best.map(|b| b.1).unwrap_or_default()
}

pub struct SideSummary { pub max_h: f32, pub holes: f32, pub incoming: f32, pub b2b: f32, pub ren: f32, pub hf4: f32 }

pub fn side_summary(b: &Board, b2b: bool, ren: i32, incoming: u32) -> SideSummary {
    let f = board_features(b);
    let p = plan(b, 4);
    SideSummary { max_h: f.max_h as f32, holes: f.holes as f32, incoming: incoming as f32, b2b: b2b as u8 as f32, ren: ren.max(0) as f32, hf4: p.hf as f32 }
}

/// Feature vector of a state. `pending` = confirmed garbage, `queued` = unconfirmed garbage.
pub fn features(b: &Board, b2b: bool, ren: i32, hold: Option<Piece>, pending: u32, queued: u32, next: &[Piece], opp: &SideSummary, out: &mut [f32; NF]) {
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
}
