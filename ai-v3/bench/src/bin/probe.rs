//! probe: movegen + search on a board read from stdin ('#'/'.', top row first). Debug tool.
use std::io::Read;
use v3core::board::Board;
use v3core::piece::Piece;
fn main() {
    let mut s = String::new(); std::io::stdin().read_to_string(&mut s).unwrap();
    let lines: Vec<&str> = s.lines().filter(|l| l.len() == 10).collect();
    let mut b = Board::default();
    for (i, l) in lines.iter().rev().enumerate() { for (x, c) in l.chars().enumerate() { if c == '#' { b.rows[i] |= 1 << x; } } }
    for p in [Piece::I, Piece::O, Piece::T, Piece::S, Piece::Z, Piece::J, Piece::L] {
        let mut v = Vec::new(); v3core::movegen::gen_piece(&b, p, false, &mut v);
        println!("{p:?}: spawn {:?} moves {}", v3core::movegen::spawn(&b, p), v.len());
    }
    use v3core::ccsearch::{CcSearch, SB};
    let sb = SB { board: b, queue: vec![Piece::T, Piece::I, Piece::S, Piece::L, Piece::Z, Piece::O], hold: Some(Piece::J), b2b: false, ren: 0, bag: 0, inc: 12 };
    let mut s = CcSearch::new(sb, v3core::cceval::StdW::default(), 1);
    let mut ok = 0; for _ in 0..2000 { if s.think_once() { ok += 1; } }
    println!("think ok {ok} nodes {} cands {}", s.node_count(), s.candidates().len());
}
#[allow(dead_code)]
fn _unused() {}
