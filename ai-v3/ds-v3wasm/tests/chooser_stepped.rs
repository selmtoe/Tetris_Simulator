//! The stepped Stack path with the Arm C chooser on (see full_think_ahead.rs for the helpers' origin).
#![allow(dead_code, unused_imports)]

use std::time::Instant;

use v3core::board::Placement;
use v3core::game::{run_match, Bot, MatchConfig, PlayerState, View};
use v3core::movegen::Move;
use v3core::piece::{Piece, Spin};
use v3::*;

fn init() {
    v3::install_settings();
    // corpus_120k.txt was recorded before V3_PRED_THR_RE existed (re-stacks used V3_PRED_THR = 2). The static
    // replay needs the bot to follow the recorded game, so pin the setting it was recorded with; this file
    // tests the think-ahead machinery, not the start policy.
    v3core::cfg::set("V3_PRED_THR_RE", Some("2"));
    // the corpus was also recorded without the Arm C chooser; with it the Stack decisions go to the blocking
    // chooser path (`Switch::stack_step_begin` declines), so this file tests the stepped machinery with it off.
    // The chooser itself is checked against the native bench switch in tests/abi.rs (same_position_native_vs_abi).
    // the Arm C chooser stays ON in this file (it is on by default in install_settings)
}

// ---------------------------------------------------------------------------
// corpus / snapshot helpers
// ---------------------------------------------------------------------------

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    let b = hex.as_bytes();
    let mut out = Vec::with_capacity(b.len() / 2);
    let v = |c: u8| -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => panic!("bad hex digit {}", c as char),
        }
    };
    for i in (0..b.len()).step_by(2) {
        out.push(v(b[i]) << 4 | v(b[i + 1]));
    }
    out
}

struct CorpusCase {
    gseed: u32,
    idx: u32,
    bytes: Vec<u8>,
    snap: Snapshot,
}

fn corpus(limit: usize) -> Vec<CorpusCase> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus_120k.txt");
    let text = std::fs::read_to_string(path).expect("corpus_120k.txt");
    text.trim()
        .lines()
        .take(limit)
        .map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let gseed: u32 = f[0].parse().unwrap();
            let idx: u32 = f[1].parse().unwrap();
            let bytes = hex_to_bytes(f[4]);
            let snap = decode_snapshot(&bytes).unwrap_or_else(|| panic!("bad corpus snapshot {gseed}:{idx}"));
            CorpusCase { gseed, idx, bytes, snap }
        })
        .collect()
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

fn snapshot_from_view(v: &View) -> Snapshot {
    Snapshot { me: snap_player(v.me), opp: Some(snap_player(v.opp)), now: v.now, seed: 0 }
}

// ---------------------------------------------------------------------------
// ABI driver
// ---------------------------------------------------------------------------

struct Abi {
    h: *mut V3Bot,
}

unsafe impl Send for Abi {}

impl Abi {
    fn new(nodes: u32, seed: u32) -> Abi {
        Abi { h: v3_create(nodes, seed) }
    }
    fn mode(&self) -> u32 {
        unsafe { v3_mode(self.h) }
    }
    fn analyze(&mut self, bytes: &[u8]) -> (u32, V3Move) {
        let mut out = V3Move::default();
        let st = unsafe { v3_analyze(self.h, bytes.as_ptr(), bytes.len() as u32, &mut out) };
        (st, out)
    }
    fn bg_step(&mut self, steps: u32, max_nodes: u32) -> u32 {
        unsafe { v3_bg_step(self.h, steps, max_nodes) }
    }
    fn bg_nodes(&mut self) -> u32 {
        unsafe { v3_bg_node_count(self.h) }
    }
    fn bg_hit(&self) -> bool {
        (unsafe { v3_bg_hit_last(self.h) }) != 0
    }
    fn add_next_piece(&mut self, p: Option<Piece>) -> u32 {
        match p {
            Some(p) => unsafe { v3_add_next_piece(self.h, p.to_char() as u8) },
            None => 0,
        }
    }
    /// One *timed* decision, mirroring `simulator/workers/ren-ai-worker.js`: Normal uses
    /// `spec_begin_timed` + slices + `spec_finish_now`, Stack uses `stack_step_begin(use_bg)` +
    /// slices + `stack_step_finish(0)`, everything else (REN) is the blocking `analyze`.
    /// Returns (status, move, mode after the decision, nodes searched, bg_hit).
    fn decide_timed(&mut self, bytes: &[u8], use_bg: bool) -> (u32, V3Move, u32, u32, bool) {
        let mode = self.mode();
        let mut out = V3Move::default();
        let mut info = SpecInfo::default();
        let result = if mode == 1 {
            let began = unsafe { v3_stack_step_begin(self.h, bytes.as_ptr(), bytes.len() as u32, use_bg as u32) };
            if began == 1 {
                let mut n = 0u32;
                while n < 4000 && unsafe { v3_stack_step(self.h, 512) } != 0 {
                    n += 1;
                }
                let nodes = unsafe { v3_stack_step_nodes(self.h) };
                let st = unsafe { v3_stack_step_finish(self.h, 0, &mut out) };
                (st, out, nodes)
            } else {
                let (st, o) = self.analyze(bytes);
                (st, o, 0)
            }
        } else if mode == 0 || mode == 3 {
            let began = unsafe { v3_spec_begin_timed(self.h, bytes.as_ptr(), bytes.len() as u32, &mut info) };
            if began == 1 {
                let mut n = 0u32;
                while n < 4000 && unsafe { v3_spec_step(self.h, 512) } != 0 {
                    n += 1;
                }
                let nodes = unsafe { v3_spec_nodes(self.h) };
                let st = unsafe { v3_spec_finish_now(self.h, 0, 0.0, &mut out) };
                (st, out, nodes)
            } else {
                let (st, o) = self.analyze(bytes);
                (st, o, 0)
            }
        } else {
            let (st, o) = self.analyze(bytes);
            (st, o, 0)
        };
        (result.0, result.1, self.mode(), result.2, self.bg_hit())
    }
}

impl Drop for Abi {
    fn drop(&mut self) {
        unsafe { v3_destroy(self.h) };
    }
}

fn spin_from_u8(v: u8) -> Spin {
    match v {
        1 => Spin::Mini,
        2 => Spin::Full,
        _ => Spin::None,
    }
}

fn move_string(out: &V3Move) -> String {
    if out.status != 1 {
        return "NONE".into();
    }
    format!("{},{},{},{},{},{},{}", out.piece as char, out.hold, out.rotation, out.x, out.y, out.tspin, out.input_count)
}

fn fnv(strings: &[String]) -> u32 {
    let mut h: u32 = 2166136261;
    for s in strings {
        for b in s.as_bytes() {
            h ^= *b as u32;
            h = h.wrapping_mul(16777619);
        }
    }
    h
}

/// Verify that the returned ABI move is a legal, grounded placement of the expected piece.
fn assert_legal(out: &V3Move, snap: &Snapshot, label: &str) {
    assert_eq!(out.status, 1, "{label}: no move");
    let piece = Piece::from_char(out.piece as char).unwrap_or_else(|| panic!("{label}: bad piece byte"));
    let (x, y) = from_sim(piece, out.rotation, out.x, out.y);
    let p = &snap.me;
    let board = v3core::board::Board { rows: p.rows };
    let expect = if out.hold != 0 {
        p.hold.unwrap_or(p.queue[0])
    } else {
        p.current.expect("current piece")
    };
    assert_eq!(piece, expect, "{label}: wrong piece");
    assert!(
        board.fits(piece, out.rotation, x, y),
        "{label}: illegal placement {:?} rot {} at {x},{y}",
        piece,
        out.rotation
    );
    assert_eq!(board.drop_y(piece, out.rotation, x, y), y, "{label}: not grounded");
}

/// A `v3core` Move from an ABI move (used by the self-play bot).
fn core_move(out: &V3Move) -> Move {
    let piece = Piece::from_char(out.piece as char).expect("piece");
    let (x, y) = from_sim(piece, out.rotation, out.x, out.y);
    let inputs = out.input_count.max(1).min(255) as u8;
    Move {
        pl: Placement { piece, rot: out.rotation, x: x as i8, y: y as i8, spin: spin_from_u8(out.tspin) },
        hold: out.hold != 0,
        inputs,
        soft_rows: 0,
        time_ms: inputs as u32 * 50,
    }
}

// ---------------------------------------------------------------------------
// (a) bit identity of the stepped Stack path without background
// ---------------------------------------------------------------------------


/// With the Arm C chooser on, the stepped Stack path (`v3_stack_step_begin` / `step` / `finish`, no background,
/// finish to the node target) hands its tree to the chooser (`Switch::pre_stack`) and must play exactly the moves of
/// the blocking `v3_analyze` on the whole corpus.
#[test]
fn chooser_stepped_stack_matches_blocking() {
    init();
    assert!(v3core::cfg::var("V3_VNET").map_or(false, |x| !x.is_empty()), "the chooser must be on here");
    let cases = corpus(97);
    let mut reference = Abi::new(120_000, 0x5eed1234);
    let mut stepped = Abi::new(120_000, 0x5eed1234);
    let (mut stack_moves, mut stepped_moves) = (0, 0);
    for c in cases.iter() {
        let mode = reference.mode();
        assert_eq!(mode, stepped.mode(), "corpus {}:{}: modes differ", c.gseed, c.idx);
        let (st_ref, m_ref) = reference.analyze(&c.bytes);
        let (st_step, m_step) = if mode == 1 {
            stack_moves += 1;
            let began = unsafe { v3_stack_step_begin(stepped.h, c.bytes.as_ptr(), c.bytes.len() as u32, 0) };
            if began == 1 {
                stepped_moves += 1;
                for _ in 0..3 { unsafe { v3_stack_step(stepped.h, 256) }; }
                let mut out = V3Move::default();
                let st = unsafe { v3_stack_step_finish(stepped.h, 1, &mut out) };
                (st, out)
            } else {
                stepped.analyze(&c.bytes)
            }
        } else {
            stepped.analyze(&c.bytes)
        };
        assert_eq!(st_ref, st_step, "corpus {}:{}: status differs", c.gseed, c.idx);
        assert_eq!(move_string(&m_ref), move_string(&m_step), "corpus {}:{} (mode {mode}): moves differ", c.gseed, c.idx);
    }
    println!("chooser on: Stack decisions {stack_moves}, through the stepped path {stepped_moves}");
    assert!(stepped_moves * 2 >= stack_moves, "the stepped path should take most Stack decisions: {stepped_moves}/{stack_moves}");
}
