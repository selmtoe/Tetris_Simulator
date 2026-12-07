//! probe2 <board rows json> <piece> : static value of every placement under the stacker weights (debug).
use v3core::board::Board;
use v3core::piece::{Piece, CELLS};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rows: Vec<u16> = a[1].trim_matches(|c| c == '[' || c == ']').split(',').map(|x| x.trim().parse().unwrap()).collect();
    let mut b = Board::default(); for (i, r) in rows.iter().enumerate() { b.rows[i] = *r; }
    let p = match a[2].as_str() { "I" => Piece::I, "O" => Piece::O, "T" => Piece::T, "L" => Piece::L, "J" => Piece::J, "S" => Piece::S, _ => Piece::Z };
    let base = bench::make_own("10#theta=runs/tune5/theta_snap_0850.json;ren=20");
    let mut st = bench::switch::stacker(&base, 600); st.w.st_well = 3;
    let mut v = Vec::new(); v3core::movegen::gen_piece(&b, p, false, &mut v);
    let mut out = Vec::new();
    for m in &v {
        let mut c = b; c.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32);
        let ts: u32 = std::env::var("TS").ok().and_then(|x| x.parse().ok()).unwrap_or(1);
        let sv = v3core::cceval::static_value(&st.w, &c, false, ts);
        let pl = v3core::features::plan_floor(&c, 4, Some(3));
        let cells: Vec<(i32, i32)> = CELLS.get(m.pl.piece, m.pl.rot).iter().map(|&(dx, dy)| (m.pl.x as i32 + dx as i32, m.pl.y as i32 + dy as i32)).collect();
        out.push((sv, pl.hf, pl.intrude, cells));
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    if let Ok(q) = std::env::var("SEARCH") {
        // SEARCH="cur,hold,q1q2q3.."  e.g. "Z,T,JOZLJ"
        let pc = |c: char| match c { 'I' => Piece::I, 'O' => Piece::O, 'T' => Piece::T, 'L' => Piece::L, 'J' => Piece::J, 'S' => Piece::S, _ => Piece::Z };
        let parts: Vec<&str> = q.split(',').collect();
        let mut queue = vec![pc(parts[0].chars().next().unwrap())];
        queue.extend(parts[2].chars().map(pc));
        let hold = parts[1].chars().next().map(pc);
        let sb = v3core::ccsearch::SB { board: b, queue, hold, b2b: false, ren: -1, bag: 0, inc: 0 };
        let nodes: usize = std::env::var("NODES").ok().and_then(|x| x.parse().ok()).unwrap_or(10000);
        let mut s = v3core::ccsearch::CcSearch::new(sb, st.w.clone(), 7);
        let mut fails = 0; while s.node_count() < nodes && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
        for c in s.candidates().iter().take(8) {
            let cells: Vec<(i32, i32)> = CELLS.get(c.0.pl.piece, c.0.pl.rot).iter().map(|&(dx, dy)| (c.0.pl.x as i32 + dx as i32, c.0.pl.y as i32 + dy as i32)).collect();
            println!("search value {:6} piece {:?} hold {} cells {:?}", c.1, c.0.pl.piece, c.0.hold, cells);
        }
        return;
    }
    for o in out.iter().take(std::env::var("TOP").ok().and_then(|x| x.parse().ok()).unwrap_or(8)) { println!("value {:6} fuel {:2} intrude {:2} cells {:?}", o.0, o.1, o.2, o.3); }
}
