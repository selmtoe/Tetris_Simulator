//! Benchmark-only bridge to the Cold Clear reference (MPL-2.0). Not part of the AI.
//! A fresh Cold Clear search is built for every move with a node budget.
use simulator_cold_clear_wasm as cc;
use v3core::board::Board;
use v3core::game::{Bot, View};
use v3core::movegen::{gen_moves, spawn, Move};
use v3core::piece::{kicks, Piece};

pub struct CcBot { pub nodes: u32, pub mismatches: u64, pub moves: u64, pub weights: String }

impl CcBot {
    pub fn new(nodes: u32) -> CcBot { CcBot { nodes, mismatches: 0, moves: 0, weights: String::new() } }
    /// Weight overrides as JSON (keys of Cold Clear's Standard evaluator), e.g. {"perfect_clear":0}.
    pub fn with_weights(nodes: u32, json: &str) -> CcBot { CcBot { nodes, mismatches: 0, moves: 0, weights: json.to_string() } }
}

fn byte(p: Piece) -> u8 { p.to_char() as u8 }

fn sim_board(b: &Board) -> [u8; 400] {
    let mut out = [0u8; 400];
    for y in 0..40 {
        let sy = 39 - y;
        for x in 0..10 { if b.rows[y] >> x & 1 == 1 { out[sy * 10 + x] = 1; } }
    }
    out
}

/// Replays Cold Clear's input list in our engine. Returns (piece, rot, x, y, last_rot, kick5).
fn replay(board: &Board, piece: Piece, inputs: &[u8]) -> Option<(u8, i32, i32, bool, bool)> {
    let (mut x, mut y) = spawn(board, piece)?;
    let mut r = 0u8;
    let mut last_rot = false;
    let mut k5 = false;
    for &c in inputs {
        match c {
            b'L' | b'R' => { let dx = if c == b'L' { -1 } else { 1 }; if board.fits(piece, r, x + dx, y) { x += dx; last_rot = false; } else { return None; } }
            b'C' | b'V' => {
                let to = if c == b'C' { (r + 1) % 4 } else { (r + 3) % 4 };
                let (ks, n) = kicks(piece, r, to);
                let mut ok = false;
                for (i, &(kx, ky)) in ks[..n].iter().enumerate() {
                    if board.fits(piece, to, x + kx as i32, y + ky as i32) { x += kx as i32; y += ky as i32; r = to; ok = true; last_rot = true; k5 = i == 4; break; }
                }
                if !ok { return None; }
            }
            b'D' => { let fy = board.drop_y(piece, r, x, y); if fy != y { last_rot = false; } y = fy; }
            _ => return None,
        }
    }
    let fy = board.drop_y(piece, r, x, y);
    if fy != y { last_rot = false; }
    Some((r, x, fy, last_rot, k5))
}

impl Bot for CcBot {
    fn name(&self) -> String { format!("cc{}k", self.nodes / 1000) }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let me = v.me;
        let board = sim_board(&me.board);
        let next: Vec<u8> = me.queue.iter().map(|&p| byte(p)).collect();
        let hold = me.hold.map(byte).unwrap_or(0);
        let mut mv = cc::CcMove::default();
        let ok = unsafe {
            let bot = cc::cc_create(board.as_ptr(), byte(me.current), next.as_ptr(), next.len() as u32, hold, 1,
                                    me.b2b as u8, me.ren, self.nodes.max(1000),
                                    if self.weights.is_empty() { std::ptr::null() } else { self.weights.as_ptr() }, self.weights.len() as u32);
            if bot.is_null() { return None; }
            let mut last = 0;
            loop {
                let n = cc::cc_think(bot, 4);
                if n >= self.nodes || n == last { break; }
                last = n;
            }
            let r = cc::cc_suggest(bot, me.total_incoming(), &mut mv);
            cc::cc_destroy(bot);
            r
        };
        if ok == 0 { return None; }
        let piece = Piece::from_char(mv.piece as char)?;
        let inputs = &mv.movements[..mv.movement_count as usize];
        let mut moves = Vec::new();
        gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut moves);
        self.moves += 1;
        if let Some((r, x, y, lr, k5)) = replay(&me.board, piece, inputs) {
            let spin = me.board.spin_status(piece, r, x, y, lr, k5);
            let cells = |p: Piece, r: u8, x: i32, y: i32| {
                let mut c: Vec<(i32, i32)> = v3core::piece::CELLS.get(p, r).iter().map(|&(a, b)| (x + a as i32, y + b as i32)).collect();
                c.sort(); c
            };
            let target = cells(piece, r, x, y);
            let hold_flag = mv.hold != 0;
            let mut best: Option<Move> = None;
            for m in &moves {
                if m.pl.piece == piece && m.hold == hold_flag && cells(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) == target {
                    if m.pl.spin == spin { return Some(*m); }
                    best = Some(*m);
                }
            }
            if best.is_some() { self.mismatches += 1; return best; }
        }
        self.mismatches += 1;
        // fall back: Cold Clear chose something our movegen did not produce; take our first move
        moves.into_iter().find(|m| m.pl.piece == piece)
    }
}

impl Drop for CcBot {
    fn drop(&mut self) {
        if self.moves > 0 && std::env::var("CC_STATS").is_ok() {
            eprintln!("ccstats moves={} mismatches={}", self.moves, self.mismatches);
        }
    }
}
