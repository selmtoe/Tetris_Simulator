//! Baseline search: beam search over the known pieces (current + preview, with hold).
use crate::board::Board;
use crate::eval::{eval_board, Weights};
use crate::game::{Bot, View};
use crate::movegen::{gen_moves, Move};
use crate::piece::{Piece, Spin};
use crate::rules::score_lock;
use std::collections::HashSet;

#[derive(Clone)]
pub struct Node {
    pub board: Board,
    pub idx: usize,          // index of the piece to play in seq
    pub hold: Option<Piece>,
    pub b2b: bool,
    pub ren: i32,
    pub acc: f32,            // accumulated reward
    pub first: Option<Move>,
    pub value: f32,
    pub time: u32,
    pub attack: u32,
}

pub struct BeamBot { pub w: Weights, pub width: usize, pub depth: usize, pub label: String }

impl BeamBot {
    pub fn new(width: usize, depth: usize) -> BeamBot { BeamBot { w: Weights::default(), width, depth, label: format!("beam{width}x{depth}") } }
}

fn hash_node(n: &Node) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    n.board.hash(&mut h); n.idx.hash(&mut h); n.hold.hash(&mut h); n.b2b.hash(&mut h);
    h.finish()
}

pub fn reward(w: &Weights, lines: u32, attack: u32, spin: Spin, b2b_after: bool, ren: i32, time_ms: u32) -> f32 {
    let mut r = w.attack * attack as f32;
    if lines > 0 && attack == 0 { r += w.clear_noattack; }
    if spin == Spin::Mini && attack == 0 { r -= 0.5; }
    if b2b_after { r += w.b2b * 0.1; }
    r += w.ren * ren.max(0) as f32;
    r += w.time * time_ms as f32;
    r
}

pub fn beam_search(root: &Node, seq: &[Piece], w: &Weights, width: usize, depth: usize, incoming: u32) -> Option<Move> {
    let mut beam = vec![root.clone()];
    let mut best: Option<Node> = None;
    let mut moves = Vec::with_capacity(128);
    for d in 0..depth {
        let mut next: Vec<Node> = Vec::with_capacity(beam.len() * 40);
        let mut seen = HashSet::with_capacity(beam.len() * 40);
        for n in &beam {
            if n.idx >= seq.len() { continue; }
            let cur = seq[n.idx];
            let nextp = seq.get(n.idx + 1).copied();
            gen_moves(&n.board, cur, n.hold, nextp, true, &mut moves);
            for m in &moves {
                let mut c = n.clone();
                if m.hold {
                    match c.hold { Some(_) => { c.hold = Some(cur); c.idx += 1; } None => { c.hold = Some(cur); c.idx += 2; } }
                } else { c.idx += 1; }
                let lines = c.board.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32);
                let info = score_lock(lines, m.pl.spin, &c.board, &mut c.b2b, &mut c.ren);
                let disc = 0.95f32.powi(d as i32);
                c.acc += disc * reward(w, lines, info.attack, m.pl.spin, c.b2b, c.ren, m.time_ms);
                c.attack += info.attack;
                c.time += m.time_ms + if lines > 0 { crate::rules::rules().line_clear_ms } else { 0 };
                if c.first.is_none() { c.first = Some(*m); }
                let inc = if d == 0 && lines == 0 { incoming } else { incoming.saturating_sub(info.attack) };
                c.value = c.acc + eval_board(&c.board, w, inc);
                if c.board.height_max() > 20 { c.value -= 100.0; }
                let h = hash_node(&c);
                if !seen.insert(h) { continue; }
                next.push(c);
            }
        }
        if next.is_empty() { break; }
        next.sort_unstable_by(|a, b| b.value.partial_cmp(&a.value).unwrap());
        next.truncate(width);
        if best.as_ref().map_or(true, |b| next[0].value > b.value) || d + 1 == depth { best = Some(next[0].clone()); }
        beam = next;
    }
    // choose by best final-depth leaf
    beam.first().or(best.as_ref()).and_then(|n| n.first)
}

impl Bot for BeamBot {
    fn name(&self) -> String { self.label.clone() }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let me = v.me;
        let mut seq = vec![me.current];
        seq.extend_from_slice(&me.queue);
        let root = Node { board: me.board, idx: 0, hold: me.hold, b2b: me.b2b, ren: me.ren, acc: 0.0, first: None, value: 0.0, time: 0, attack: 0 };
        beam_search(&root, &seq, &self.w, self.width, self.depth.min(seq.len()), me.total_incoming())
    }
}
