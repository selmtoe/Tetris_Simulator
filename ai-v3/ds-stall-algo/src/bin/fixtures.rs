use std::fs::File;
use std::io::{BufWriter, Write};
use stall_algo::*;
use v3core::board::Board;
use v3core::piece::{Spin, ALL_PIECES, CELLS};

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Rng { Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03) }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u32) -> u32 { (self.next_u64() % n as u64) as u32 }
}

fn spin_str(s: Spin) -> &'static str {
    match s { Spin::None => "none", Spin::Mini => "mini", Spin::Full => "full" }
}

fn cell_key(pl: &v3core::board::Placement) -> u64 {
    let mut cs = [0u64; 4];
    for (i, &(dx, dy)) in CELLS.get(pl.piece, pl.rot).iter().enumerate() {
        cs[i] = ((pl.y as i32 + dy as i32) as u64 & 63) * 16 + ((pl.x as i32 + dx as i32) as u64 & 15);
    }
    cs.sort_unstable();
    cs[0] | (cs[1] << 10) | (cs[2] << 20) | (cs[3] << 30)
        | ((pl.piece as u64) << 40) | ((pl.spin as u64) << 43)
}

fn main() {
    let rules = StallRules::default();
    let mut rng = Rng::new(0x5a11_2026_1217);
    let mut file = BufWriter::new(File::create("stall-fixtures.json").expect("create stall-fixtures.json"));
    write!(file, "[").unwrap();
    let mut total_routes = 0u32;
    let mut max_lock = 0u32;
    for case in 0..200u32 {
        let piece = ALL_PIECES[(case as usize) % 7];
        let with_hold = case % 2 == 1;
        let hold = if with_hold {
            let mut h = ALL_PIECES[rng.below(7) as usize];
            while h == piece { h = ALL_PIECES[rng.below(7) as usize]; }
            Some(h)
        } else { None };
        let mut b;
        let mut routes;
        let mut tries = 0u32;
        loop {
            b = Board::default();
            let pattern = rng.below(3);
            let h = if tries < 20 { rng.below(16) as usize } else { rng.below(8) as usize };
            if pattern == 0 {
                for x in 0..10 {
                    let ch = if rng.below(4) == 0 { rng.below(16) } else { h as u32 };
                    for y in 0..ch as usize { b.rows[y] |= 1 << x; }
                }
            } else {
                let top = h;
                for y in 0..top {
                    let mut row = (rng.next_u64() as u16) & v3core::board::FULL;
                    if row == v3core::board::FULL { row &= !(1 << rng.below(10)); }
                    if pattern == 1 && rng.below(3) != 0 {
                        row = v3core::board::FULL;
                        let holes = 1 + rng.below(2);
                        for _ in 0..holes { row &= !(1 << rng.below(10)); }
                    }
                    b.rows[y] = row;
                }
            }
            for y in 0..b.rows.len() {
                if b.rows[y] == v3core::board::FULL { b.rows[y] &= !(1 << 0); }
            }
            if b.height_max() > 15 {
                for y in 15..b.rows.len() { b.rows[y] = 0; }
            }
            routes = stall_routes(&b, piece, hold, None, &rules);
            // Keep routes below ~78s so the JS frame simulator's gravity-timer drift
            // (< one frame for the first 83 falls) cannot diverge from the fixture check.
            let good = routes.iter().filter(|r| r.lock_at_ms <= 78_000).count();
            if good >= 3 || tries >= 100 { break; }
            tries += 1;
        }
        assert!(!routes.is_empty(), "no routes for case {case}");
        let mut idx: Vec<usize> = (0..routes.len()).filter(|&i| routes[i].lock_at_ms <= 78_000).collect();
        if idx.len() < 3 { idx = (0..routes.len()).collect(); }
        idx.sort_by_key(|&i| {
            let r = &routes[i];
            (std::cmp::Reverse(r.lock_at_ms), cell_key(&r.placement), r.used_hold)
        });
        let mut chosen = Vec::new();
        let mut seen = Vec::new();
        for i in idx {
            let r = &routes[i];
            let k = cell_key(&r.placement);
            if seen.iter().any(|&(sk, sh): &(u64, bool)| sk == k && sh == r.used_hold) { continue; }
            // verify with the independent checker
            match simulate(&b, piece, hold, r, &rules) {
                Ok((pl, t)) if pl == r.placement && t == r.lock_at_ms => {}
                other => panic!("route check failed case {case} piece {:?} hold {:?} exp {:?} {} got {:?} board {:?} steps_len {}", piece, hold, r.placement, r.lock_at_ms, other, b, r.steps.len()),
            }
            seen.push((k, r.used_hold));
            chosen.push(r);
            if chosen.len() == 3 { break; }
        }
        assert_eq!(chosen.len(), 3);
        if case > 0 { write!(file, ",").unwrap(); }
        write!(file, "\n{{\"id\":\"case-{:03}\",\"board\":[", case).unwrap();
        for y in 0..40 { if y > 0 { write!(file, ",").unwrap(); } write!(file, "{}", b.rows[y]).unwrap(); }
        write!(file, "],\"piece\":\"{}\",\"hold\":", piece.to_char()).unwrap();
        match hold { Some(hp) => write!(file, "\"{}\"", hp.to_char()).unwrap(), None => write!(file, "null").unwrap() }
        write!(file, ",\"rules\":{{\"lock_ms\":{},\"max_resets\":{},\"gravity_ms\":{},\"soft_ms\":{},\"input_ms\":{},\"frame_ms\":{},\"margin_ms\":{}}},\"routes\":[",
            rules.lock_ms, rules.max_resets, rules.gravity_ms, rules.soft_ms, rules.input_ms, rules.frame_ms, rules.margin_ms).unwrap();
        for (ri, r) in chosen.iter().enumerate() {
            if ri > 0 { write!(file, ",").unwrap(); }
            write!(file, "{{\"placement\":{{\"piece\":\"{}\",\"rot\":{},\"x\":{},\"y\":{},\"spin\":\"{}\"}},\"used_hold\":{},\"lock_at_ms\":{},\"steps\":[",
                r.placement.piece.to_char(), r.placement.rot, r.placement.x, r.placement.y,
                spin_str(r.placement.spin), r.used_hold, r.lock_at_ms).unwrap();
            for (si, s) in r.steps.iter().enumerate() {
                if si > 0 { write!(file, ",").unwrap(); }
                write!(file, "{{\"at_ms\":{},\"action\":\"{}\"}}", s.at_ms, s.action.as_str()).unwrap();
            }
            write!(file, "]}}").unwrap();
            total_routes += 1;
            max_lock = max_lock.max(r.lock_at_ms);
        }
        write!(file, "]}}").unwrap();
    }
    writeln!(file, "\n]").unwrap();
    println!("wrote stall-fixtures.json: 200 cases, {} routes, max lock_at_ms {}", total_routes, max_lock);
}
