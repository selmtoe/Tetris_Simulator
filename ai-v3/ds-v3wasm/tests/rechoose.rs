//! Native checks for `v3_rechoose`: the wasm export that re-decides the current piece from
//! its actual mid-board state (after an interrupted stall route).

use v3core::board::{Board, Placement};
use v3core::movegen::{gen_piece, gen_piece_from, Move};
use v3core::piece::{Piece, Spin, ALL_PIECES};
use v3::*;

fn snap(current: Piece, queue: &[Piece], hold: Option<Piece>, board: Board) -> Snapshot {
    let mut s = Snapshot::default();
    s.me = SnapPlayer {
        rows: board.rows,
        current: Some(current),
        queue: queue.to_vec(),
        hold,
        can_hold: true,
        b2b: false,
        ren: -1,
        incoming: 0,
        pieces: 0,
        avg_piece_ms: 0,
        gmask: 0,
        ready_at: u32::MAX,
        last_lock: u32::MAX,
        packets: Vec::new(),
    };
    s.now = 1000;
    s.seed = 7;
    s
}

fn sim_state(piece: Piece, cx: i32, cy: i32, rot: u8) -> (i32, i32, u8) {
    let mv = Move {
        pl: Placement { piece, rot, x: cx as i8, y: cy as i8, spin: Spin::None },
        hold: false,
        inputs: 1,
        soft_rows: 0,
        time_ms: 50,
    };
    let m = to_sim(&mv, 1);
    (m.x, m.y, m.rotation)
}

fn spin_from_u8(v: u8) -> Spin {
    match v {
        1 => Spin::Mini,
        2 => Spin::Full,
        _ => Spin::None,
    }
}

fn matches_move(ms: &[Move], piece: Piece, rot: u8, x: i32, y: i32, spin: Spin) -> bool {
    ms.iter().any(|m| m.pl.piece == piece && m.pl.rot == rot && m.pl.x as i32 == x
        && m.pl.y as i32 == y && m.pl.spin == spin)
}

fn assert_reachable_and_legal(case: &str, snapshot: &Snapshot, state: (i32, i32, u8), already_held: bool, out: &V3Move) {
    assert_eq!(out.status, 1, "{case}");
    let piece = Piece::from_char(out.piece as char).expect("piece byte");
    let rot = out.rotation;
    let (x, y) = from_sim(piece, rot, out.x, out.y);
    let board = Board { rows: snapshot.me.rows };
    let spin = spin_from_u8(out.tspin);
    assert!(board.fits(piece, rot, x, y), "{case}: returned placement does not fit: {piece:?} rot {rot} at {x},{y}");
    assert_eq!(board.drop_y(piece, rot, x, y), y, "{case}: returned placement is not grounded");
    let cur = snapshot.me.current.unwrap();
    let (sx, sy) = from_sim(cur, state.2, state.0, state.1);
    assert!(board.fits(cur, state.2, sx, sy), "{case}: mid state does not fit");
    let hold = out.hold != 0;
    if !hold {
        assert_eq!(piece, cur, "{case}: non-hold move must play the current piece");
        let mut ms = Vec::new();
        gen_piece_from(&board, cur, sx, sy, state.2, false, &mut ms);
        assert!(matches_move(&ms, piece, rot, x, y, spin),
            "{case}: returned placement is not reachable from the current piece state ({sx},{sy},r{})", state.2);
    } else {
        assert!(!already_held, "{case}: hold returned even though HOLD was already used");
        let alt = snapshot.me.hold.or_else(|| snapshot.me.queue.first().copied());
        let alt = alt.expect("hold piece or next piece");
        assert_eq!(piece, alt, "{case}: hold move must play the held/next piece");
        let mut ms = Vec::new();
        gen_piece(&board, alt, true, &mut ms);
        assert!(matches_move(&ms, piece, rot, x, y, spin),
            "{case}: hold placement is not reachable from spawn");
    }
}

fn run_rechoose(snapshot: &Snapshot, state: (i32, i32, u8), already_held: bool, nodes: u32) -> (u32, V3Move, *mut V3Bot) {
    let bytes = encode_snapshot(snapshot);
    let handle = v3_create(nodes, snapshot.seed);
    let mut out = V3Move::default();
    let status = unsafe {
        v3_rechoose(handle, bytes.as_ptr(), bytes.len() as u32, state.0, state.1, state.2 as u32,
            already_held as u32, &mut out)
    };
    (status, out, handle)
}

#[test]
fn rechoose_from_mid_states_is_reachable_for_every_piece_and_rotation() {
    let board = Board::default();
    let queue = [Piece::I, Piece::O, Piece::T, Piece::L, Piece::J, Piece::S];
    for piece in ALL_PIECES {
        for rot in 0..4u8 {
            let (cx, cy) = if piece == Piece::I { (4, 8) } else { (4, 8) };
            assert!(board.fits(piece, rot, cx, cy), "test setup: {piece:?} r{rot}");
            let s = snap(piece, &queue, Some(Piece::Z), board);
            let state = sim_state(piece, cx, cy, rot);
            let (status, out, handle) = run_rechoose(&s, state, false, 5000);
            unsafe { v3_destroy(handle) };
            assert_eq!(status, 1, "{piece:?} r{rot}: no move");
            assert_reachable_and_legal(&format!("{piece:?} r{rot}"), &s, state, false, &out);
        }
    }
}

#[test]
fn rechoose_ignores_an_already_used_hold() {
    let board = Board::default();
    let s = snap(Piece::T, &[Piece::L, Piece::J], Some(Piece::I), board);
    let state = sim_state(Piece::T, 5, 7, 2);
    let (status, out, handle) = run_rechoose(&s, state, true, 5000);
    unsafe { v3_destroy(handle) };
    assert_eq!(status, 1);
    assert_eq!(out.hold, 0, "already_held must suppress the hold alternative");
    assert_eq!(Piece::from_char(out.piece as char), Some(Piece::T));
    assert_reachable_and_legal("already_held", &s, state, true, &out);
}

#[test]
fn rechoose_works_when_the_spawn_is_blocked_but_the_piece_is_in_play() {
    // rows 19 and 20 block the spawn columns (x = 3..6); a vertical I at x = 0 can clear them.
    let mut board = Board::default();
    for y in 0..19 { board.rows[y] = 1; }
    board.rows[19] = v3core::board::FULL & !1;
    board.rows[20] = v3core::board::FULL & !1;
    let s = snap(Piece::I, &[Piece::T, Piece::L, Piece::J, Piece::S], Some(Piece::Z), board);
    let bytes = encode_snapshot(&s);
    let handle = v3_create(5000, s.seed);
    let mut out = V3Move::default();
    let normal = unsafe { v3_analyze(handle, bytes.as_ptr(), bytes.len() as u32, &mut out) };
    assert_eq!(normal, 0, "spawn-based analyze must find no move when the spawn is blocked");

    let state = sim_state(Piece::I, 0, 21, 1);
    assert!(board.fits(Piece::I, 1, 0, 21));
    let mut out2 = V3Move::default();
    let status = unsafe {
        v3_rechoose(handle, bytes.as_ptr(), bytes.len() as u32, state.0, state.1, state.2 as u32, 0, &mut out2)
    };
    unsafe { v3_destroy(handle) };
    assert_eq!(status, 1, "rechoose from the mid-board state must still find a placement");
    assert_reachable_and_legal("spawn_blocked", &s, state, false, &out2);
}

#[test]
fn rechoose_from_a_tuck_under_an_overhang() {
    // A T piece tucked under an overhang where the spawn-based search cannot reach it from above.
    let board = Board::from_strings(&[
        "#########.",
        "#########.",
        "#########.",
        "..........",
        "#.........",
        "#.........",
    ]);
    let s = snap(Piece::T, &[Piece::L, Piece::J], None, board);
    // (x=2, y=1) sits in the open pocket under the overhang
    let state = sim_state(Piece::T, 2, 1, 0);
    let (status, out, handle) = run_rechoose(&s, state, false, 5000);
    unsafe { v3_destroy(handle) };
    assert_eq!(status, 1);
    assert_reachable_and_legal("tuck", &s, state, false, &out);
}

#[test]
fn rechoose_from_the_top_of_an_empty_board() {
    // the simulator's state while a stall route hovers near the top: S at sim (4, 20) rot 0
    let s = snap(Piece::S, &[Piece::T, Piece::I, Piece::O, Piece::L, Piece::J], None, Board::default());
    for st in [(4, 20, 0u8), (4, 19, 0), (3, 21, 0), (4, 20, 1)] {
        let (status, out, _h) = run_rechoose(&s, st, false, 3000);
        eprintln!("state {st:?} -> status {status} piece {} x {} y {} r {}", out.piece as char, out.x, out.y, out.rotation);
    }
}
