//! DAG search in the style of Cold Clear, written from the prose specification
//! (ds-ccsearch-spec/SPEC.md §2-§7). No source code was copied.
//! - nodes per depth are merged by a board key (transpositions)
//! - leaf selection: random descent, child weight ((e - min) + 10)^2 / (rank^2 + 1)
//! - unknown next pieces: chance node averaged over the remaining bag
//! - backup: max over placements (value and spike separately), average at chance nodes
use crate::board::Board;
use crate::cceval::{reward, static_value, StdW};
use crate::game::{Bot, Rng, View};
use crate::movegen::{gen_piece, Move};
use crate::piece::{Piece, ALL_PIECES};
use crate::rules::score_lock;
use std::collections::HashMap;

#[derive(Clone)]
pub struct SB { pub board: Board, pub queue: Vec<Piece>, pub hold: Option<Piece>, pub b2b: bool, pub ren: i32, pub bag: u8, pub inc: u32 }

#[derive(Clone, Copy)]
struct Edge { mv: Move, rv: i32, atk: i32, child: u32 }

enum Kids { Known(Vec<Edge>), Spec(Vec<(Piece, Vec<Edge>)>) }

struct Node { val: i32, spike: i32, death: bool, kids: Option<Kids>, parents: Vec<u32>, depth: u16 }

pub struct NnCtx { pub mlp: std::sync::Arc<crate::nn::Mlp>, pub scale: f32, pub opp: crate::features::SideSummary, pub root_pending: u32 }

pub struct CcSearch { nodes: Vec<Node>, maps: Vec<HashMap<u64, u32>>, root: SB, pub w: StdW, rng: Rng, pub nn: Option<NnCtx> }

fn bag_after_push(bag: u8, p: Piece) -> u8 {
    let full = if bag == 0 { 127u8 } else { bag };
    full & !(1 << p as u8)
}

fn key(sb: &SB) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    sb.board.hash(&mut h);
    sb.hold.hash(&mut h);
    sb.queue.hash(&mut h);
    sb.bag.hash(&mut h);
    sb.b2b.hash(&mut h);
    sb.ren.min(12).hash(&mut h);
    h.finish()
}

/// Apply a move to a search board. Returns (lines, attack, b2b_bonus, pc).
pub fn advance(sb: &mut SB, mv: &Move) -> (u32, u32, bool, bool) {
    let cur = sb.queue.remove(0);
    if mv.hold {
        match sb.hold { Some(_) => { sb.hold = Some(cur); } None => { sb.hold = Some(cur); sb.queue.remove(0); } }
    }
    let p = mv.pl;
    let lines = sb.board.place(p.piece, p.rot, p.x as i32, p.y as i32);
    let info = score_lock(lines, p.spin, &sb.board, &mut sb.b2b, &mut sb.ren);
    sb.inc = sb.inc.saturating_sub(info.attack);
    (lines, info.attack, info.b2b_bonus, info.pc)
}

impl CcSearch {
    pub fn new(root: SB, w: StdW, seed: u64) -> CcSearch {
        let mut s = CcSearch { nodes: Vec::with_capacity(1 << 16), maps: vec![HashMap::new()], root, w, rng: Rng::new(seed), nn: None };
        s.nodes.push(Node { val: 0, spike: 0, death: false, kids: None, parents: Vec::new(), depth: 0 });
        s
    }

    fn ts_count(sb: &SB) -> u32 {
        // next_bag (spec 8.4): the bag that owns queue[0], including the queued pieces of it
        let mut b: u8 = if sb.bag == 0 { 127 } else { sb.bag };
        for &p in sb.queue.iter().rev() { if b == 127 { b = 0; } b |= 1 << p as u8; }
        (b >> Piece::T as u8 & 1) as u32 + (b.count_ones() <= 3) as u32 + (sb.hold == Some(Piece::T)) as u32
    }

    /// Children of a board whose queue[0] is the piece to play (and queue[1] known if hold empty).
    fn make_children(&self, sb: &SB) -> Vec<(Move, SB, i32, i32, i32)> {
        let mut out = Vec::new();
        if sb.queue.is_empty() { return out; }
        let cur = sb.queue[0];
        if crate::movegen::spawn(&sb.board, cur).is_none() { return out; }
        let mut moves = Vec::with_capacity(80);
        gen_piece(&sb.board, cur, false, &mut moves);
        let alt = match sb.hold { Some(h) => Some(h), None => sb.queue.get(1).copied() };
        if let Some(a) = alt { if a != cur { gen_piece(&sb.board, a, true, &mut moves); } }
        for m in &moves {
            let mut c = sb.clone();
            let (lines, attack, b2b_bonus, pc) = advance(&mut c, m);
            // useless mini t-spin filter: a zero-line mini while floating above a low stack
            if lines == 0 && m.pl.spin == crate::piece::Spin::Mini {
                let h0 = sb.board.heights();
                let above = crate::piece::CELLS.get(m.pl.piece, m.pl.rot).iter()
                    .all(|&(dx, dy)| m.pl.y as i32 + dy as i32 >= h0[(m.pl.x as i32 + dx as i32) as usize] as i32);
                if above && h0.iter().all(|&h| (h as i32) < 18) { continue; }
            }
            let hmax = c.board.height_max();
            if hmax > 22 { continue; }
            let ticks = m.inputs as i32 + 2 * m.soft_rows as i32;
            let rv = reward(&self.w, lines, m.pl.spin, pc, b2b_bonus, c.ren, ticks, m.pl.piece, hmax);
            let mut sv = static_value(&self.w, &c.board, c.b2b, Self::ts_count(&c));
            if let Some(nn) = &self.nn {
                let mut f = [0f32; crate::features::NF];
                let pend = c.inc.min(nn.root_pending);
                let next = if c.queue.len() > 1 { &c.queue[1..] } else { &[][..] };
                crate::features::features(&c.board, c.b2b, c.ren, c.hold, pend, c.inc - pend, next, &nn.opp, &mut f);
                let v = nn.mlp.forward(&f[..nn.mlp.input_dim()])[0];
                sv += (nn.scale * v) as i32;
            }
            out.push((*m, c, sv, rv, if lines > 0 { attack as i32 } else { -1 }));
        }
        out
    }

    fn install(&mut self, parent: u32, depth: u16, list: Vec<(Move, SB, i32, i32, i32)>) -> Vec<Edge> {
        let mut list = list;
        list.sort_by(|a, b| (b.2 + b.3).cmp(&(a.2 + a.3)));
        if self.maps.len() <= depth as usize { self.maps.push(HashMap::new()); }
        let mut edges = Vec::with_capacity(list.len());
        for (mv, sb, sv, rv, atk) in list {
            let k = key(&sb);
            let id = match self.maps[depth as usize].get(&k) {
                Some(&id) => id,
                None => {
                    let id = self.nodes.len() as u32;
                    self.nodes.push(Node { val: sv, spike: 0, death: false, kids: None, parents: Vec::new(), depth });
                    self.maps[depth as usize].insert(k, id);
                    id
                }
            };
            if !self.nodes[id as usize].parents.contains(&parent) { self.nodes[id as usize].parents.push(parent); }
            edges.push(Edge { mv, rv, atk, child: id });
        }
        edges
    }

    fn expand(&mut self, id: u32, sb: &SB) {
        let depth = self.nodes[id as usize].depth + 1;
        let need_spec = sb.queue.is_empty() || (sb.hold.is_none() && sb.queue.len() < 2);
        let kids = if need_spec {
            let bag = if sb.bag == 0 { 127u8 } else { sb.bag };
            let mut groups = Vec::new();
            for p in ALL_PIECES {
                if bag >> p as u8 & 1 == 0 { continue; }
                let mut c = sb.clone();
                c.queue.push(p);
                c.bag = bag_after_push(sb.bag, p);
                let list = self.make_children(&c);
                let e = self.install(id, depth, list);
                groups.push((p, e));
            }
            Kids::Spec(groups)
        } else {
            let list = self.make_children(sb);
            Kids::Known(self.install(id, depth, list))
        };
        self.nodes[id as usize].kids = Some(kids);
        self.backup(id);
    }

    fn edge_val(&self, e: &Edge) -> Option<(i32, i32)> {
        let c = &self.nodes[e.child as usize];
        if c.death { return None; }
        Some((c.val + e.rv, c.spike + if e.atk >= 0 { e.atk } else { 0 }))
    }

    fn process(&self, edges: &mut Vec<Edge>) -> Option<(i32, i32)> {
        edges.sort_by(|a, b| {
            let va = self.edge_val(a); let vb = self.edge_val(b);
            match (va, vb) { (Some(x), Some(y)) => y.cmp(&x), (Some(_), None) => std::cmp::Ordering::Less, (None, Some(_)) => std::cmp::Ordering::Greater, _ => std::cmp::Ordering::Equal }
        });
        while let Some(last) = edges.last() { if self.edge_val(last).is_none() { edges.pop(); } else { break; } }
        let mut best: Option<(i32, i32)> = None;
        for e in edges.iter() {
            let v = self.edge_val(e).unwrap();
            best = Some(match best { None => v, Some(b) => (b.0.max(v.0), b.1.max(v.1)) });
        }
        best
    }

    fn recompute(&mut self, id: u32) -> bool {
        let Some(kids) = self.nodes[id as usize].kids.take() else { return false };
        let (newv, kids) = match kids {
            Kids::Known(mut e) => { let v = self.process(&mut e); (v, Kids::Known(e)) }
            Kids::Spec(mut gs) => {
                let n = gs.len() as i32;
                let (mut tot, mut deaths, mut worst): ((i32, i32), i32, Option<(i32, i32)>) = ((0, 0), 0, None);
                for (_, e) in gs.iter_mut() {
                    match self.process(e) {
                        None => deaths += 1,
                        Some(v) => { tot = (tot.0 + v.0, tot.1 + v.1); if worst.map_or(true, |w| v < w) { worst = Some(v); } }
                    }
                }
                let v = worst.map(|w| ((tot.0 + deaths * (w.0 - 1000)) / n.max(1), tot.1 / n.max(1)));
                (v, Kids::Spec(gs))
            }
        };
        let node = &mut self.nodes[id as usize];
        node.kids = Some(kids);
        let changed = match newv {
            None => { let c = !node.death; node.death = true; c }
            Some(v) => { let c = node.death || node.val != v.0 || node.spike != v.1; node.death = false; node.val = v.0; node.spike = v.1; c }
        };
        changed
    }

    fn backup(&mut self, start: u32) {
        let mut cur = vec![start];
        while !cur.is_empty() {
            let mut next: Vec<u32> = Vec::new();
            for &id in &cur {
                if self.recompute(id) {
                    for &p in &self.nodes[id as usize].parents.clone() { if !next.contains(&p) { next.push(p); } }
                }
            }
            cur = next;
        }
    }

    /// One descent + expansion.
    pub fn think_once(&mut self) -> bool {
        let mut sb = self.root.clone();
        let mut id = 0u32;
        loop {
            let node = &self.nodes[id as usize];
            if node.death { return false; }
            let Some(kids) = &node.kids else { self.expand(id, &sb); return true; };
            let edges: &Vec<Edge> = match kids {
                Kids::Known(e) => e,
                Kids::Spec(gs) => {
                    if gs.is_empty() { return false; }
                    let g = self.rng.below(gs.len() as u32) as usize;
                    let p = gs[g].0;
                    sb.queue.push(p);
                    sb.bag = bag_after_push(sb.bag, p);
                    &gs[g].1
                }
            };
            if edges.is_empty() { return false; }
            // weights
            let vals: Vec<Option<(i32, i32)>> = edges.iter().map(|e| self.edge_val(e)).collect();
            let minv = vals.iter().rev().flatten().next().map(|v| v.0);
            let Some(minv) = minv else { return false };
            let ws: Vec<u64> = vals.iter().enumerate().map(|(i, v)| match v {
                None => 0,
                Some(v) => { let d = (v.0 - minv) as i64 + 10; ((d * d) / (i as i64 * i as i64 + 1)) as u64 }
            }).collect();
            let tot: u64 = ws.iter().sum();
            if tot == 0 { return false; }
            let mut r = self.rng.next_u64() % tot;
            let mut k = 0;
            for (i, wv) in ws.iter().enumerate() { if r < *wv { k = i; break; } r -= wv; }
            let e = edges[k];
            advance(&mut sb, &e.mv);
            id = e.child;
        }
    }

    pub fn node_count(&self) -> usize { self.nodes.len() }

    /// Candidates best-first: (move, value, spike, attack, board after).
    pub fn candidates(&self) -> Vec<(Move, i32, i32, i32, Board)> {
        let mut out = Vec::new();
        if let Some(Kids::Known(edges)) = &self.nodes[0].kids {
            for e in edges {
                if let Some(v) = self.edge_val(e) {
                    let mut sb = self.root.clone();
                    advance(&mut sb, &e.mv);
                    out.push((e.mv, v.0, v.1, e.atk, sb.board));
                }
            }
        }
        out
    }
}

pub struct CcStyleBot { pub nodes: usize, pub w: StdW, pub seed: u64, pub label: String, pub mlp: Option<std::sync::Arc<crate::nn::Mlp>>, pub nn_scale: f32 }

impl CcStyleBot { pub fn new(nodes: usize) -> CcStyleBot { CcStyleBot { nodes, w: StdW::default(), seed: 7, label: format!("own{}k", nodes / 1000), mlp: None, nn_scale: 100.0 } } }

pub fn root_from_view(v: &View) -> SB {
    let me = v.me;
    let mut queue = vec![me.current];
    queue.extend_from_slice(&me.queue);
    // remaining pieces of the current bag after the last known piece
    let k = me.seen.len() % 7;
    let bag = if k == 0 { 0 } else {
        let mut m = 127u8;
        for p in &me.seen[me.seen.len() - k..] { m &= !(1 << *p as u8); }
        m
    };
    SB { board: me.board, queue, hold: me.hold, b2b: me.b2b, ren: me.ren, bag, inc: me.total_incoming() }
}

impl Bot for CcStyleBot {
    fn name(&self) -> String { self.label.clone() }
    fn choose(&mut self, v: &View) -> Option<Move> {
        self.seed = self.seed.wrapping_add(1);
        let mut w = self.w.clone();
        let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
        w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
        let mut s = CcSearch::new(root_from_view(v), w, self.seed);
        if let Some(m) = &self.mlp {
            let opp = crate::features::side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
            s.nn = Some(NnCtx { mlp: m.clone(), scale: self.nn_scale, opp, root_pending: v.me.pending });
        }
        let mut fails = 0;
        while s.node_count() < self.nodes && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
        let cands = s.candidates();
        if cands.is_empty() { return None; }
        let incoming = v.me.total_incoming() as i32;
        let mut backup: Option<&(Move, i32, i32, i32, Board)> = None;
        for c in &cands {
            if incoming == 0 { return Some(c.0); }
            let h = c.4.heights();
            let sent = c.3.max(0);
            if (3..=5).all(|x| incoming - sent + h[x] <= 20) { return Some(c.0); }
            if backup.map_or(true, |b| b.2 < c.2) { backup = Some(c); }
        }
        backup.map(|c| c.0)
    }
}
