use stall_algo::{stall_routes, simulate, StallRules, StallRoute};
use v3core::board::Board;
use v3core::piece::Piece;
fn main() {
    let b = Board { rows: [0; 40] };
    let rules = StallRules::default();
    let rs = stall_routes(&b, Piece::I, None, Some(Piece::J), &rules);
    let r = rs.iter().find(|r| r.used_hold && r.placement.piece == Piece::J && r.placement.rot == 0 && r.placement.x == 1).unwrap();
    // replay prefixes: the first k steps, then nothing (the piece falls and locks by lock-down)
    let hold_i = r.steps.iter().position(|s| format!("{:?}", s.action) == "HOLD").unwrap();
    for k in [hold_i + 1, hold_i + 2, hold_i + 3, r.steps.len()] {
        let mut p: StallRoute = r.clone();
        p.steps.truncate(k);
        let sim = simulate(&b, Piece::I, Some(Piece::J), &p, &rules);
        println!("first {k} steps (last {:?} at {}): {:?}", p.steps[k - 1].action, p.steps[k - 1].at_ms, sim.map(|(pl, t)| (pl.piece, pl.x, pl.y, pl.rot, t)));
    }
}
