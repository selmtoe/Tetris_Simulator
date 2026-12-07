//! nncost <model> : time features() vs Mlp::forward on random mid-game boards.
use v3core::board::Board;
use v3core::features::{features_full, side_summary, NF};
use v3core::game::Rng;
use v3core::piece::Piece;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let m = v3core::nn::Mlp::load(&a[1]).unwrap();
    let mut rng = Rng::new(5);
    let mut boards = Vec::new();
    for _ in 0..2000 {
        let mut b = Board::default();
        let top = 2 + rng.below(10) as usize;
        for y in 0..top { b.rows[y] = (rng.next_u64() as u16) & 0x3FF; if b.rows[y] == 0x3FF { b.rows[y] &= !(1 << rng.below(10)); } }
        boards.push(b);
    }
    let opp = side_summary(&boards[0], false, -1, 0);
    let next = [Piece::T, Piece::I, Piece::O, Piece::S, Piece::Z];
    let mut f = [0f32; NF];
    let n = 200_000;
    let t = std::time::Instant::now();
    let mut acc = 0f32;
    for i in 0..n { features_full(&boards[i % 2000], None, &next, 0, false, -1, None, 0, 0, &next, &opp, &mut f); acc += f[3]; }
    let tf = t.elapsed().as_secs_f64() / n as f64 * 1e6;
    let t = std::time::Instant::now();
    for i in 0..n { f[0] = (i % 7) as f32; acc += m.forward(&f[..m.input_dim()])[0]; }
    let tm = t.elapsed().as_secs_f64() / n as f64 * 1e6;
    let t = std::time::Instant::now();
    for i in 0..n { f[0] = (i % 7) as f32; acc += m.forward1(&f[..m.input_dim()]); }
    let t1 = t.elapsed().as_secs_f64() / n as f64 * 1e6;
    println!("forward1 {t1:.2} us");
    println!("features {tf:.2} us, mlp forward {tm:.2} us (checksum {acc:.1})");
}
