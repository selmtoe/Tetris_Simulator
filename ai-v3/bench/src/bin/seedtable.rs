//! seedtable [fuel_rows] [samples] : REN strength of every centre 4-wide seed (residue) shape.
//! Board: sides (cols 0-2, 7-9) full for `fuel_rows` rows, centre well (cols 3-6) empty except the residue
//! in its bottom two rows. Each sample draws a random 7-bag sequence (current + 5 previews + unknown rest)
//! and a random hold, then plays the REN with the virtual-next REN search (ren.rs) and records its length.
use v3core::board::Board;
use v3core::game::Rng;
use v3core::piece::{Piece, ALL_PIECES};
use v3core::ren::{draw_from_bag, ren_expect};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let fuel: usize = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(18);
    let samples: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(2000);
    let side: u16 = 0b1110000111;
    let mut shapes: Vec<(u16, u16)> = Vec::new(); // (row0 well bits 0..4, row1 well bits)
    for m in 0u16..256 {
        let (r0, r1) = (m & 15, m >> 4);
        let n = (r0.count_ones() + r1.count_ones()) as i32;
        if !(n == 0 || n == 3 || n == 6) { continue; }
        if r0 == 15 || r1 == 15 { continue; }
        if r1 & !r0 != 0 { continue; } // row-1 cells must stand on row-0 cells
        if n == 3 && r1 != 0 && r0.count_ones() == 3 { continue; }
        shapes.push((r0, r1));
    }
    let mut rows = Vec::new();
    for &(r0, r1) in &shapes {
        let mut b = Board::default();
        for y in 0..fuel { b.rows[y] = side; }
        b.rows[0] |= r0 << 3; b.rows[1] |= r1 << 3;
        let mut rng = Rng::new(12345);
        let mut hist = [0u32; 32];
        let mut sum = 0u64;
        for _ in 0..samples {
            let mut bag = 0u8;
            let cur = draw_from_bag(&mut bag, &mut rng);
            let q: Vec<Piece> = (0..5).map(|_| draw_from_bag(&mut bag, &mut rng)).collect();
            let hold = Some(ALL_PIECES[rng.below(7) as usize]);
            let (c, _) = ren_expect(&b, cur, &q, hold, -1, false, bag, 1, &mut rng);
            let ren = (c as i32 - 1).max(0) as usize; // REN count = clears - 1 (as shown in game)
            if std::env::var("FAILS").is_ok() && ren <= 1 && r0 == 0b1100 && r1 == 0b1000 { eprintln!("fail ren {ren}: cur {cur:?} q {q:?} hold {hold:?}"); }
            hist[ren.min(31)] += 1; sum += ren as u64;
        }
        let ge = |k: usize| hist[k..].iter().sum::<u32>() as f64 / samples as f64;
        rows.push((sum as f64 / samples as f64, ge(13), ge(15), r0, r1, hist));
    }
    rows.sort_by(|x, y| y.2.partial_cmp(&x.2).unwrap().then(y.0.partial_cmp(&x.0).unwrap()));
    println!("fuel {fuel} rows, {samples} samples per shape (well cols 3-6, bottom row last)");
    for (mean, p13, p15, r0, r1, hh) in rows {
        let draw = |r: u16| (0..4).map(|i| if r >> i & 1 == 1 { '#' } else { '.' }).collect::<String>();
        let n = r0.count_ones() + r1.count_ones();
        println!("seed{n}  {} / {}  mean REN {:5.2}  P(>=13) {:4.2}  P(>=15) {:4.2}", draw(r1), draw(r0), mean, p13, p15);
        if std::env::var("HIST").is_ok() { println!("   hist {:?}", &hh[..20]); }
    }
}
