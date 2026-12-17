//! Candidate line-length bias (adversarial review note 6).
//! linelen <me> <opp> <games> <seed0> <threads> <k> <stride> <max_per_game> <fresh_nodes|0> <out.csv>
//! Plays production switch games (side alternates by seed, the same bot/env as the production bench tools) and at
//! every <stride>-th Normal decision of our side records each candidate of `normal_cands(k)` with rank, line length,
//! search value and whether it was the played move; also runs the equalised option (line extended to the visible
//! queue) and records its line length. Prints the per-position time cost.
//! <fresh_nodes> = 0: measure the finished production Normal tree. Otherwise a comma list of node budgets
//! (e.g. 30000,120000): run a fresh production-weight Normal search from the position, measure at each budget in
//! turn (one search grown through the budgets), so the same positions see every budget.
//! <max_per_game> > 0 stops a game after that many recorded positions (the samples before it are untouched).
//! rows: budget,seed,side,decision,t,rank,line_len,value,chosen,eq_line_len,eq_dies,rose,eq_rose
use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::switch::{make_switch, Mode, Switch};
use v3core::ccsearch::{CcSearch, CcStyleBot};
use v3core::game::{run_match, Bot, MatchConfig, View};
use v3core::movegen::Move;

#[derive(Default)]
struct Stat { pos: u64, cands: u64, off_ns: u64, eq_ns: u64 }
type Stats = Mutex<BTreeMap<usize, Stat>>;

struct Probe {
    sw: Switch, seed: u64, side: usize, stride: u32, k: usize, normal_ix: u32, recorded: u32, max_per_game: u32,
    fresh_nodes: Vec<usize>,
    out: Arc<Mutex<std::io::BufWriter<std::fs::File>>>, stats: Arc<Stats>,
}

fn key(m: &Move) -> (u8, u8, i8, i8, u8, bool) { (m.pl.piece as u8, m.pl.rot, m.pl.x, m.pl.y, m.pl.spin as u8, m.hold) }

fn measure(s: &CcSearch, nodes: usize, seed: u64, side: usize, decision: u32, t: u32, played: Move,
           out: &Mutex<std::io::BufWriter<std::fs::File>>, stats: &Stats, k: usize) {
    let t0 = std::time::Instant::now();
    let off = { v3core::cfg::set("V3_CAND_EQ", None); bench::cands::search_cands(s, None, k, 600.0, v3core::encode::CandMode::Normal, true) };
    let dt_off = t0.elapsed().as_nanos() as u64;
    let t1 = std::time::Instant::now();
    let eq = { v3core::cfg::set("V3_CAND_EQ", Some("1")); let r = bench::cands::search_cands(s, None, k, 600.0, v3core::encode::CandMode::Normal, true); v3core::cfg::set("V3_CAND_EQ", None); r };
    let dt_eq = t1.elapsed().as_nanos() as u64;
    {
        let mut st = stats.lock().unwrap();
        let e = st.entry(nodes).or_default();
        e.pos += 1; e.cands += off.len() as u64; e.off_ns += dt_off; e.eq_ns += dt_eq;
    }
    let mut o = out.lock().unwrap();
    for (rank, (c, e)) in off.iter().zip(eq.iter()).enumerate() {
        debug_assert_eq!(key(&c.0), key(&e.0));
        let val = (c.1.search_value * 600.0).round() as i32;
        let chosen_flag = (c.0 == played) as u8;
        writeln!(o, "{nodes},{seed},{side},{decision},{t},{rank},{},{val},{chosen_flag},{},{},{},{}",
            c.1.line_len, e.1.line_len, e.1.dies as u8, c.1.rose, e.1.rose).unwrap();
    }
}

fn record(cc: &mut CcStyleBot, v: &View, seed: u64, side: usize, decision: u32, t: u32, played: Move,
          out: &Mutex<std::io::BufWriter<std::fs::File>>, stats: &Stats, k: usize, fresh_nodes: &[usize]) {
    let nodes = cc.nodes;
    if fresh_nodes.is_empty() {
        let fresh;
        let s: &CcSearch = if let Some(b) = cc.keep.as_ref() { &b.0 } else {
            // V3_REUSE off: rebuild the same Normal search
            let mut ns = CcSearch::new_with_cap(v3core::ccsearch::root_from_view(v), cc.w.clone(), seed ^ decision as u64 ^ 0xC0FFEE, nodes.min(1 << 17));
            ns.cancel = cc.cancel.clone();
            let mut fails = 0usize;
            while ns.node_count() < nodes && fails < 200 { if ns.think_once() { fails = 0 } else { fails += 1; } }
            fresh = ns;
            &fresh
        };
        measure(s, nodes, seed, side, decision, t, played, out, stats, k);
        return;
    }
    // fresh production-weight Normal search from this position, grown through the requested budgets
    let w = match cc.keep.as_ref() { Some(b) => b.0.w.clone(), None => { let mut w = cc.w.clone(); let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32; w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0); w } };
    let cap = *fresh_nodes.iter().max().unwrap();
    let mut s = CcSearch::new_with_cap(v3core::ccsearch::root_from_view(v), w, seed ^ decision as u64 ^ 0xC0FFEE, cap.min(1 << 17));
    s.cancel = cc.cancel.clone();
    let mut fails = 0usize;
    for &b in fresh_nodes {
        while s.node_count() < b && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
        measure(&s, b, seed, side, decision, t, played, out, stats, k);
    }
}

impl Bot for Probe {
    fn name(&self) -> String { self.sw.name() }
    fn reset(&mut self) { self.sw.reset(); }
    fn seed_game(&mut self, s: u64) { self.sw.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> {
        if self.max_per_game > 0 && self.recorded >= self.max_per_game { return None; }
        let before = self.sw.mode;
        let decision = self.sw.n;
        let m = self.sw.choose(v);
        if before == Mode::Normal && self.sw.mode == Mode::Normal {
            if let Some(mv) = m {
                self.normal_ix += 1;
                if self.normal_ix % self.stride == 0 {
                    let cc = self.sw.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()).expect("normal CcStyleBot");
                    record(cc, v, self.seed, self.side, decision, v.now, mv, &self.out, &self.stats, self.k, &self.fresh_nodes);
                    self.recorded += 1;
                }
            }
        }
        m
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    assert!(a.len() >= 11, "usage: linelen <me> <opp> <games> <seed0> <threads> <k> <stride> <max_per_game> <fresh_nodes|0> <out.csv>");
    let (me, opp) = (a[1].clone(), a[2].clone());
    let games: u64 = a[3].parse().unwrap(); let seed0: u64 = a[4].parse().unwrap();
    let threads: usize = a[5].parse().unwrap(); let k: usize = a[6].parse().unwrap();
    let stride: u32 = a[7].parse().unwrap(); let max_per_game: u32 = a[8].parse().unwrap();
    let mut fresh_nodes: Vec<usize> = if a[9] == "0" || a[9].is_empty() { Vec::new() }
        else { a[9].split(',').map(|x| x.trim().parse().expect("fresh nodes")).collect() };
    fresh_nodes.sort_unstable();
    let f = std::fs::File::create(&a[10]).unwrap();
    let mut w = std::io::BufWriter::new(f);
    writeln!(w, "budget,seed,side,decision,t,rank,line_len,value,chosen,eq_line_len,eq_dies,rose,eq_rose").unwrap();
    let out = Arc::new(Mutex::new(w));
    let stats = Arc::new(Stats::default());
    let next = Arc::new(AtomicUsize::new(0));
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, out, stats, next, max_per_game, fresh_nodes) = (me.clone(), opp.clone(), out.clone(), stats.clone(), next.clone(), max_per_game, fresh_nodes.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst) as u64;
            if i >= games { break; }
            let seed = seed0 + i;
            let side = (i % 2) as usize;
            let (sw, _) = make_switch(&me, 600, 99, None, max_h);
            let o = bench::make_bot(&opp);
            let probe = Probe { sw, seed, side, stride, k, normal_ix: 0, recorded: 0, max_per_game, fresh_nodes: fresh_nodes.clone(), out: out.clone(), stats: stats.clone() };
            let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(probe), o] } else { [o, Box::new(probe)] };
            let r = run_match(&mut bots, &MatchConfig { seed, ..Default::default() });
            eprintln!("seed {seed} side {side} winner {:?} t {} pieces {:?}", r.winner, r.time_ms, r.pieces);
        }));
    }
    for h in hs { h.join().unwrap(); }
    let st = stats.lock().unwrap();
    for (nodes, s) in st.iter() {
        if s.pos == 0 { continue; }
        let n = s.pos as f64;
        println!("budget {}: positions {} candidates {} | normal_cands off {:.1} us/pos, equalise {:.1} us/pos (+{:.1} us/pos, x{:.2})",
            nodes, s.pos, s.cands, s.off_ns as f64 / 1000.0 / n, s.eq_ns as f64 / 1000.0 / n,
            (s.eq_ns as f64 - s.off_ns as f64) / 1000.0 / n, s.eq_ns as f64 / s.off_ns.max(1) as f64);
    }
}
