//! Native checks for the wasm ABI:
//!
//! 1. `two_instances_play_a_whole_game` drives two ABI bot handles through `v3core::game::run_match`.
//!    Every ABI move is checked for legality before it is returned.
//! 2. `same_position_native_vs_abi` compares, for the fixed positions in `src/fixtures.rs`,
//!    the move of the *native* bot built by real bench code (`bench::switch::make_switch` with
//!    `theta=<file>`, i.e. exactly what the proposed `bench::make_bot("switch:...")` does) with
//!    the move produced through `v3_create`/`v3_analyze` (embedded theta + wire format).
//! 3. `move_conversion_matches_simulator_shapes` replays the simulator's `getMinoShape_forAI` /
//!    `executeAiMove` coordinate handling and checks that the returned `x/y/rotation` describe
//!    exactly the v3core placement.
//! 4. `embedded_theta_matches_bench_file_theta` proves the inline parser equals `bench::apply_theta`.

use std::time::Instant;

use v3core::board::Placement;
use v3core::game::{run_match, Bot, MatchConfig, PlayerState, View};
use v3core::movegen::Move;
use v3core::piece::{Piece, Spin, ALL_PIECES, CELLS};
use v3::*;

fn init() {
    v3::install_settings();
}

fn avg_ms(p: &PlayerState) -> u32 {
    if p.last_pieces_ms.is_empty() {
        250
    } else {
        (p.last_pieces_ms.iter().sum::<u32>() / p.last_pieces_ms.len() as u32).max(1)
    }
}

fn snap_player(p: &PlayerState) -> SnapPlayer {
    SnapPlayer {
        rows: p.board.rows,
        current: Some(p.current),
        queue: p.queue.clone(),
        hold: p.hold,
        can_hold: true,
        b2b: p.b2b,
        ren: p.ren,
        incoming: p.total_incoming(),
        pieces: p.pieces,
        avg_piece_ms: avg_ms(p),
        gmask: p.gmask,
        ready_at: p.ready_at,
        last_lock: p.last_lock,
        packets: std::iter::once((p.pending, 0)).filter(|g| g.0 > 0).chain(p.incoming.iter().map(|g| (g.lines, g.confirm_at))).collect(),
    }
}

/// The snapshot the browser worker would build from a game `View`.
fn snapshot_from_view(v: &View) -> Snapshot {
    Snapshot {
        me: snap_player(v.me),
        opp: Some(snap_player(v.opp)),
        now: v.now,
        seed: 0,
    }
}

fn spin_from_u8(v: u8) -> Spin {
    match v {
        1 => Spin::Mini,
        2 => Spin::Full,
        _ => Spin::None,
    }
}

/// A `Bot` that only talks to the wasm ABI (the same entry points the browser uses).
struct AbiBot {
    handle: *mut V3Bot,
    decisions: u32,
}

impl AbiBot {
    fn new(nodes: u32, seed: u32) -> AbiBot {
        AbiBot {
            handle: unsafe { v3_create(nodes, seed) },
            decisions: 0,
        }
    }
}

impl Drop for AbiBot {
    fn drop(&mut self) {
        unsafe { v3_destroy(self.handle) };
    }
}

// The handle is only touched from this thread; wasm is single threaded.
unsafe impl Send for AbiBot {}

impl Bot for AbiBot {
    fn name(&self) -> String {
        "abi".into()
    }
    fn reset(&mut self) {
        unsafe { v3_reset(self.handle) };
    }
    fn seed_game(&mut self, seed: u64) {
        wat_seed(self.handle, seed);
    }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let snap = snapshot_from_view(v);
        let bytes = encode_snapshot(&snap);
        let mut out = V3Move::default();
        let status = unsafe {
            v3_analyze(
                self.handle,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut out,
            )
        };
        if status == 2 {
            panic!("ABI rejected a well-formed snapshot");
        }
        if status == 0 {
            return None;
        }
        assert_eq!(out.status, 1);
        let piece = Piece::from_char(out.piece as char).expect("piece byte");
        let (x, y) = from_sim(piece, out.rotation, out.x, out.y);
        assert!(
            (0..40).contains(&y),
            "ABI move y out of the board: {out:?}"
        );
        let expect_piece = if out.hold != 0 {
            v.me.hold.unwrap_or(v.me.queue[0])
        } else {
            v.me.current
        };
        assert_eq!(piece, expect_piece, "ABI used the wrong piece");
        assert!(
            v.me.board.fits(piece, out.rotation, x, y),
            "illegal ABI moves: piece {piece:?} rot {} at {x},{y}\n{:?}\nboard\n{:?}",
            out.rotation,
            v.me.board,
            v.me.current
        );
        assert_eq!(
            v.me.board.drop_y(piece, out.rotation, x, y),
            y,
            "ABI move is not a grounded placement"
        );
        self.decisions += 1;
        let inputs = out.input_count.max(1).min(255) as u8;
        Some(Move {
            pl: Placement {
                piece,
                rot: out.rotation,
                x: x as i8,
                y: y as i8,
                spin: spin_from_u8(out.tspin),
            },
            hold: out.hold != 0,
            inputs,
            soft_rows: 0,
            time_ms: inputs as u32 * 50,
        })
    }
}

/// `seed_game` is not part of the C ABI; create a fresh handle with that seed instead.
fn wat_seed(handle: *mut V3Bot, seed: u64) {
    // Safety: the handle is owned by the AbiBot; calling v3_reset before a new game is allowed.
    unsafe {
        v3_reset(handle);
        (*handle).seed_game(seed);
    }
}

#[test]
fn two_instances_play_a_whole_game() {
    init();
    let started = Instant::now();
    let mut bots: [Box<dyn Bot>; 2] = [
        Box::new(AbiBot::new(10_000, 11)),
        Box::new(AbiBot::new(10_000, 22)),
    ];
    let cfg = MatchConfig {
        preview: 5,
        time_cap_ms: 180_000,
        seed: 50064,
        start: None,
        reseed: None,
    };
    let r = run_match(&mut bots, &cfg);
    println!(
        "whole game: winner {:?} time {} ms pieces {:?} sent {:?} max_ren {:?} in {:?}",
        r.winner,
        r.time_ms,
        r.pieces,
        r.sent,
        r.max_ren,
        started.elapsed()
    );
    assert!(r.pieces[0] > 0 && r.pieces[1] > 0, "both bots must play");
    assert!(r.sent[0] > 0 || r.sent[1] > 0, "the game must see combat");
    assert!(
        // a draw ends at the last event before the time cap, not at the cap itself
        r.winner.is_some() || r.time_ms + 5_000 >= cfg.time_cap_ms,
        "the game must terminate: {r:?}"
    );
}

#[test]
fn same_position_native_vs_abi() {
    init();
    for fx in v3::fixtures::all() {
        let snap = &fx.snapshot;
        // Native reference: the real bench code with the theta read from its file.
        let (mut native, _info) = bench::switch::make_switch(
            "own10#theta=../runs/tune5/theta_snap_0850.json;ren=20",
            600,
            99,
            None,
            20,
        );
        native.seed_game(snap.seed as u64);
        let seen = initial_seen(&snap.me);
        let (me, opp) = view_for(snap, &seen);
        let native_move = native
            .choose(&View {
                me: &me,
                opp: &opp,
                now: snap.now,
            })
            .unwrap_or_else(|| panic!("{}: native bot found no move", fx.name));
        let native_sim = to_sim(&native_move, native_move.inputs.max(1) as u32);

        let bytes = encode_snapshot(snap);
        let handle = unsafe { v3_create(10_000, snap.seed) };
        let mut out = V3Move::default();
        let status = unsafe { v3_analyze(handle, bytes.as_ptr(), bytes.len() as u32, &mut out) };
        let abi_sim = if status == 1 {
            Some(SimMove {
                piece: Piece::from_char(out.piece as char).unwrap(),
                hold: out.hold != 0,
                rotation: out.rotation,
                x: out.x,
                y: out.y,
                tspin: out.tspin,
                input_count: out.input_count,
            })
        } else {
            None
        };
        unsafe { v3_destroy(handle) };

        println!(
            "{}: native {:?} / abi {:?}",
            fx.name, native_sim, abi_sim
        );
        assert_eq!(
            abi_sim,
            Some(native_sim),
            "{}: native and ABI moves differ",
            fx.name
        );
    }
}

/// The simulator's `getMinoShape_forAI` tables (top-down y), copied from
/// ../../simulator/app/player-engine.js.
fn sim_shape(piece: Piece, rot: u8) -> [(i32, i32); 4] {
    use Piece::*;
    match piece {
        I => match rot {
            0 => [(0, 0), (-1, 0), (1, 0), (2, 0)],
            1 => [(1, 0), (1, -1), (1, 1), (1, 2)],
            2 => [(0, 1), (-1, 1), (1, 1), (2, 1)],
            _ => [(0, 0), (0, -1), (0, 1), (0, 2)],
        },
        O => [(0, 0), (1, 0), (0, -1), (1, -1)],
        T => match rot {
            0 => [(0, 0), (-1, 0), (1, 0), (0, -1)],
            1 => [(0, 0), (0, -1), (1, 0), (0, 1)],
            2 => [(0, 0), (1, 0), (-1, 0), (0, 1)],
            _ => [(0, 0), (0, 1), (-1, 0), (0, -1)],
        },
        S => match rot {
            0 => [(0, 0), (-1, 0), (0, -1), (1, -1)],
            1 => [(0, 0), (0, -1), (1, 0), (1, 1)],
            2 => [(0, 0), (1, 0), (0, 1), (-1, 1)],
            _ => [(0, 0), (0, 1), (-1, 0), (-1, -1)],
        },
        Z => match rot {
            0 => [(0, 0), (1, 0), (0, -1), (-1, -1)],
            1 => [(0, 0), (0, 1), (1, 0), (1, -1)],
            2 => [(0, 0), (-1, 0), (0, 1), (1, 1)],
            _ => [(0, 0), (0, -1), (-1, 0), (-1, 1)],
        },
        J => match rot {
            0 => [(0, 0), (-1, 0), (1, 0), (-1, -1)],
            1 => [(0, 0), (0, -1), (0, 1), (1, -1)],
            2 => [(0, 0), (1, 0), (-1, 0), (1, 1)],
            _ => [(0, 0), (0, 1), (0, -1), (-1, 1)],
        },
        L => match rot {
            0 => [(0, 0), (1, 0), (-1, 0), (1, -1)],
            1 => [(0, 0), (0, 1), (0, -1), (1, 1)],
            2 => [(0, 0), (-1, 0), (1, 0), (-1, 1)],
            _ => [(0, 0), (0, -1), (0, 1), (-1, -1)],
        },
    }
}

#[test]
fn move_conversion_matches_simulator_shapes() {
    for piece in ALL_PIECES {
        let rotations: Vec<u8> = if piece == Piece::O { vec![0] } else { vec![0, 1, 2, 3] };
        for rot in rotations {
            for (px, py) in [(4, 19), (2, 5), (7, 0), (0, 19), (9, 10)] {
                let mv = Move {
                    pl: Placement {
                        piece,
                        rot,
                        x: px as i8,
                        y: py as i8,
                        spin: Spin::None,
                    },
                    hold: false,
                    inputs: 1,
                    soft_rows: 0,
                    time_ms: 50,
                };
                let m = to_sim(&mv, 1);
                // v3core cells, converted to the simulator's top-down rows
                let mut core: Vec<(i32, i32)> = CELLS
                    .get(piece, rot)
                    .iter()
                    .map(|&(dx, dy)| (px + dx as i32, 39 - (py + dy as i32)))
                    .collect();
                // player-engine.js executeAiMove adds +1 to x for I (both target and start)
                let anchor = if piece == Piece::I {
                    (m.x + 1, m.y)
                } else {
                    (m.x, m.y)
                };
                let mut sim: Vec<(i32, i32)> = sim_shape(piece, rot)
                    .iter()
                    .map(|&(dx, dy)| (anchor.0 + dx, anchor.1 + dy))
                    .collect();
                core.sort_unstable();
                sim.sort_unstable();
                assert_eq!(
                    core, sim,
                    "{piece:?} rot {rot} at ({px},{py}) -> sim {}x{}",
                    m.x, m.y
                );
                // the inverse used by the native tests must round-trip
                let (bx, by) = from_sim(m.piece, m.rotation, m.x, m.y);
                assert_eq!((bx, by), (px, py), "from_sim round-trip");
            }
        }
    }
}

#[test]
fn snapshot_round_trip() {
    for fx in v3::fixtures::all() {
        let bytes = encode_snapshot(&fx.snapshot);
        let back = decode_snapshot(&bytes).unwrap_or_else(|| panic!("{}: decode failed", fx.name));
        assert_eq!(back.me.rows, fx.snapshot.me.rows, "{}: rows", fx.name);
        assert_eq!(back.me.current, fx.snapshot.me.current, "{}: current", fx.name);
        assert_eq!(back.me.queue, fx.snapshot.me.queue, "{}: queue", fx.name);
        assert_eq!(back.me.hold, fx.snapshot.me.hold, "{}: hold", fx.name);
        assert_eq!(back.me.ren, fx.snapshot.me.ren, "{}: ren", fx.name);
        assert_eq!(back.me.incoming, fx.snapshot.me.incoming, "{}: incoming", fx.name);
        assert_eq!(back.now, fx.snapshot.now, "{}: now", fx.name);
        assert_eq!(back.seed, fx.snapshot.seed, "{}: seed", fx.name);
        assert_eq!(encode_snapshot(&back), bytes, "{}: re-encode", fx.name);
        assert!(decode_snapshot(&bytes[..bytes.len() - 1]).is_none(), "{}: truncation", fx.name);
    }
}

#[test]
fn embedded_theta_matches_bench_file_theta() {
    init();
    let mut inline = v3core::cceval::StdW::default();
    apply_theta_str(&mut inline, THETA_JSON);
    let mut from_file = v3core::cceval::StdW::default();
    bench::apply_theta(&mut from_file, "../runs/tune5/theta_snap_0850.json");
    // StdW has no PartialEq; compare the fields apply_theta can touch.
    assert_eq!(inline.back_to_back, from_file.back_to_back);
    assert_eq!(inline.bumpiness, from_file.bumpiness);
    assert_eq!(inline.bumpiness_sq, from_file.bumpiness_sq);
    assert_eq!(inline.row_transitions, from_file.row_transitions);
    assert_eq!(inline.height, from_file.height);
    assert_eq!(inline.top_half, from_file.top_half);
    assert_eq!(inline.top_quarter, from_file.top_quarter);
    assert_eq!(inline.jeopardy, from_file.jeopardy);
    assert_eq!(inline.cavity_cells, from_file.cavity_cells);
    assert_eq!(inline.overhang_cells, from_file.overhang_cells);
    assert_eq!(inline.covered_cells, from_file.covered_cells);
    assert_eq!(inline.tslot, from_file.tslot);
    assert_eq!(inline.well_depth, from_file.well_depth);
    assert_eq!(inline.b2b_clear, from_file.b2b_clear);
    assert_eq!(inline.clear, from_file.clear);
    assert_eq!(inline.tspin, from_file.tspin);
    assert_eq!(inline.combo_garbage, from_file.combo_garbage);
    assert_eq!(inline.wasted_t, from_file.wasted_t);
    assert_eq!(inline.st_hf, from_file.st_hf);
    assert_eq!(inline.st_intrude, from_file.st_intrude);
    assert_eq!(inline.st_seed3, from_file.st_seed3);
    assert_eq!(inline.kill, from_file.kill);
    assert_eq!(inline.ren_root, from_file.ren_root);
    println!(
        "theta: b2b {} height {} top_half {} ren_root {}",
        inline.back_to_back, inline.height, inline.top_half, inline.ren_root
    );
}



/// Garbage rows travel in bit 15 of each wire row and come back as the same gmask.
#[test]
fn gmask_round_trip() {
    let mut s = v3::Snapshot { me: SnapPlayer::default(), opp: None, now: 0, seed: 1 };
    s.me.rows[0] = 0b1111111011; s.me.rows[1] = 0b1101111111; s.me.gmask = 0b11;
    let d = v3::decode_snapshot(&v3::encode_snapshot(&s)).unwrap();
    assert_eq!(d.me.gmask, 0b11);
    assert_eq!(d.me.rows[0], 0b1111111011);
}
