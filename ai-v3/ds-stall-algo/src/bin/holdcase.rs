//! The simulator check's "hold from an empty hold" case (simulator/stall-check, id live-hold-gravity): empty board,
//! current I, empty hold, next J; the longest route that holds and places J at rot 0, x 1, y 0. Printed as one
//! fixture JSON object (checked with the independent `simulate` first).
use stall_algo::*;
use v3core::board::Board;
use v3core::piece::Piece;

fn main() {
    let rules = StallRules::default();
    let b = Board::default();
    let routes = stall_routes(&b, Piece::I, None, Some(Piece::J), &rules);
    let r = routes.iter()
        .filter(|r| r.used_hold && r.placement.piece == Piece::J && r.placement.rot == 0 && r.placement.x == 1 && r.placement.y == 0)
        .max_by_key(|r| r.lock_at_ms).expect("route");
    match simulate(&b, Piece::I, None, r, &rules) {
        Ok((pl, t)) if pl == r.placement && t == r.lock_at_ms => {}
        other => panic!("route check failed: {other:?}"),
    }
    let steps: Vec<String> = r.steps.iter().map(|s| format!("{{\"at_ms\":{},\"action\":\"{}\"}}", s.at_ms, s.action.as_str())).collect();
    println!("{{\"id\":\"live-hold-gravity\",\"note\":\"hold from an empty hold (the next J comes out): the held-out piece starts a fresh gravity countdown, as measured in Puyo Puyo Tetris 2 (ai-v3/runs/p64, 2026-12-17)\",\"board\":[],\"piece\":\"I\",\"hold\":null,\"next\":\"J\",\"rules\":{{\"lock_ms\":{},\"max_resets\":{},\"gravity_ms\":{},\"soft_ms\":{},\"input_ms\":{},\"frame_ms\":{},\"margin_ms\":{}}},\"routes\":[{{\"placement\":{{\"piece\":\"J\",\"rot\":0,\"x\":1,\"y\":0,\"spin\":\"none\"}},\"used_hold\":true,\"lock_at_ms\":{},\"steps\":[{}]}}]}}",
        rules.lock_ms, rules.max_resets, rules.gravity_ms, rules.soft_ms, rules.input_ms, rules.frame_ms, rules.margin_ms, r.lock_at_ms, steps.join(","));
}
