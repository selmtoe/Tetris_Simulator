//! Beam search whose leaves are scored by accumulated reward + a learned value (MLP).
//! Cheap static eval pre-filters children; the MLP scores only the survivors.
use crate::board::Board;
use crate::eval::{eval_stack, Weights};
use crate::features::{side_summary, SideSummary, NF};
use crate::game::{Bot, Rng, View};
use crate::movegen::{gen_moves, Move};
use crate::nn::Mlp;
use crate::piece::Piece;
use crate::rules::score_lock;
use crate::search::reward;
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Clone)]
struct N { board: Board, idx: usize, hold: Option<Piece>, b2b: bool, ren: i32, acc: f32, first: u16, cheap: f32, value: f32, inc: u32 }

pub struct NnBot {
    pub mlp: Option<Arc<Mlp>>,
    pub w: Weights,
    pub width: usize,
    pub depth: usize,
    pub prefilter: usize,
    pub temp: f32,
    pub rng: Rng,
    pub label: String,
}

impl NnBot {
    pub fn new(mlp: Option<Arc<Mlp>>, width: usize, depth: usize, temp: f32, seed: u64) -> NnBot {
        NnBot { mlp, w: Weights::default(), width, depth, prefilter: 3, temp, rng: Rng::new(seed), label: format!("nn{width}x{depth}") }
    }
}

fn hash_n(n: &N) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    n.board.hash(&mut h); n.idx.hash(&mut h); n.hold.hash(&mut h); n.b2b.hash(&mut h); n.ren.hash(&mut h);
    h.finish()
}

impl NnBot {
    fn leaf_value(&self, n: &N, seq: &[Piece], opp: &SideSummary, pending: u32, queued: u32, buf: &mut [f32; NF]) -> f32 {
        match &self.mlp {
            Some(m) => {
                let next = if n.idx + 1 < seq.len() { &seq[n.idx + 1..] } else { &[][..] };
                let (p, q) = if n.inc == 0 { (0, 0) } else { (pending.min(n.inc), n.inc.saturating_sub(pending.min(n.inc)).min(queued)) };
                let ren_cur = if m.input_dim() > 43 { seq.get(n.idx).copied() } else { None };
                crate::features::features_full(&n.board, ren_cur, next, 0, n.b2b, n.ren, n.hold, p, q, next, opp, buf);
                m.forward(&buf[..m.input_dim()])[0]
            }
            None => n.cheap,
        }
    }

    pub fn search(&mut self, v: &View) -> Option<Move> {
        let me = v.me;
        let mut seq = vec![me.current];
        seq.extend_from_slice(&me.queue);
        let pending = me.pending;
        let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
        let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
        let depth = self.depth.min(seq.len());
        let mut firsts: Vec<Move> = Vec::new();
        let mut beam = vec![N { board: me.board, idx: 0, hold: me.hold, b2b: me.b2b, ren: me.ren, acc: 0.0, first: u16::MAX, cheap: 0.0, value: 0.0, inc: pending + queued }];
        let mut moves = Vec::with_capacity(128);
        let mut buf = [0f32; NF];
        for d in 0..depth {
            let mut next: Vec<N> = Vec::with_capacity(beam.len() * 40);
            let mut seen = HashSet::with_capacity(beam.len() * 40);
            for n in &beam {
                if n.idx >= seq.len() { continue; }
                let cur = seq[n.idx];
                gen_moves(&n.board, cur, n.hold, seq.get(n.idx + 1).copied(), true, &mut moves);
                for m in &moves {
                    let mut c = n.clone();
                    if m.hold { if c.hold.is_some() { c.idx += 1; } else { c.idx += 2; } c.hold = Some(cur); } else { c.idx += 1; }
                    let lines = c.board.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32);
                    let info = score_lock(lines, m.pl.spin, &c.board, &mut c.b2b, &mut c.ren);
                    c.acc += 0.97f32.powi(d as i32) * reward(&self.w, lines, info.attack, m.pl.spin, c.b2b, c.ren, m.time_ms);
                    c.inc = c.inc.saturating_sub(info.attack);
                    if lines == 0 && d == 0 && pending > 0 {
                        // confirmed garbage rises now; approximate with flat rows (unknown holes)
                        let holes: Vec<u8> = vec![0; pending.min(c.inc) as usize];
                        let mut b = c.board; if !b.rise(&holes) { c.acc -= 1000.0; } c.board = b;
                        c.inc = c.inc.saturating_sub(pending);
                    }
                    if c.first == u16::MAX { c.first = firsts.len() as u16; firsts.push(*m); }
                    c.cheap = c.acc + eval_stack(&c.board, &self.w, c.inc);
                    if c.board.height_max() > 20 { c.cheap -= 1000.0; c.acc -= 1000.0; }
                    if !seen.insert(hash_n(&c)) { continue; }
                    next.push(c);
                }
            }
            if next.is_empty() { break; }
            next.sort_unstable_by(|a, b| b.cheap.partial_cmp(&a.cheap).unwrap());
            let keep = if self.mlp.is_some() { (self.width * self.prefilter).min(next.len()) } else { self.width.min(next.len()) };
            next.truncate(keep);
            if self.mlp.is_some() {
                for n in next.iter_mut() { let lv = self.leaf_value(n, &seq, &opp, pending, queued, &mut buf); n.value = n.acc + lv; }
                next.sort_unstable_by(|a, b| b.value.partial_cmp(&a.value).unwrap());
                next.truncate(self.width);
            } else {
                for n in next.iter_mut() { n.value = n.cheap; }
            }
            beam = next;
        }
        if beam.is_empty() { return None; }
        // best value per first move
        let mut best: Vec<(f32, u16)> = Vec::new();
        for n in &beam {
            if let Some(e) = best.iter_mut().find(|e| e.1 == n.first) { if n.value > e.0 { e.0 = n.value; } } else { best.push((n.value, n.first)); }
        }
        best.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        let pick = if self.temp > 0.0 && best.len() > 1 {
            let top = best[0].0;
            let ws: Vec<f64> = best.iter().take(6).map(|e| (((e.0 - top) / self.temp) as f64).exp()).collect();
            let tot: f64 = ws.iter().sum();
            let mut r = (self.rng.next_u64() >> 11) as f64 / (1u64 << 53) as f64 * tot;
            let mut k = 0; for (i, wv) in ws.iter().enumerate() { if r < *wv { k = i; break; } r -= wv; k = i; }
            best[k].1
        } else { best[0].1 };
        Some(firsts[pick as usize])
    }
}

impl Bot for NnBot {
    fn name(&self) -> String { self.label.clone() }
    fn choose(&mut self, v: &View) -> Option<Move> { self.search(v) }
}
