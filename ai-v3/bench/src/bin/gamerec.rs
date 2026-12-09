//! gamerec <me> <opp> <stack_k> <seed> <side> <out.json> : plays one oracle-style main game (the switch follows its
//! env triggers, e.g. V3_PRED) from the start and writes every decision of our side (viewer frames, as ofuture).
use bench::make_bot;
use std::sync::{Arc, Mutex};
use v3core::board::Board;
use v3core::game::{run_match, Bot, MatchConfig, View};
use bench::switch::make_switch;
use v3core::movegen::Move;
use v3core::piece::CELLS;

struct Rec { inner: Box<dyn Bot>, out: Arc<Mutex<Vec<String>>>, info: Option<Arc<Mutex<bench::switch::BranchInfo>>>, from: u32 }

fn rows(b: &Board) -> String {
    let v: Vec<String> = b.rows[..30].iter().map(|r| r.to_string()).collect();
    format!("[{}]", v.join(","))
}
fn pc(p: Option<v3core::piece::Piece>) -> String {
    match p { Some(p) => format!("\"{}\"", "IOTLJSZ".as_bytes()[p as usize] as char), None => "null".into() }
}

impl Bot for Rec {
    fn name(&self) -> String { self.inner.name() }
    fn reset(&mut self) { self.inner.reset(); }
    fn seed_game(&mut self, s: u64) { self.inner.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let m = self.inner.choose(v);
        if v.now < self.from { return m; }
        let mode = self.info.as_ref().map_or(0, |i| i.lock().unwrap().mode_now);
        let me = v.me; let op = v.opp;
        let q: Vec<String> = me.queue.iter().map(|&p| pc(Some(p))).collect();
        let cells = match &m {
            Some(m) => {
                let c: Vec<String> = CELLS.get(m.pl.piece, m.pl.rot).iter()
                    .map(|&(dx, dy)| format!("[{},{}]", m.pl.x as i32 + dx as i32, m.pl.y as i32 + dy as i32)).collect();
                format!("[{}]", c.join(","))
            }
            None => "[]".into(),
        };
        let (piece, spin, hold) = match &m { Some(m) => (pc(Some(m.pl.piece)), m.pl.spin as u8, m.hold), None => ("null".into(), 0, false) };
        let inc: u32 = me.incoming.iter().map(|g| g.lines).sum::<u32>() + me.pending;
        let oinc: u32 = op.incoming.iter().map(|g| g.lines).sum::<u32>() + op.pending;
        self.out.lock().unwrap().push(format!(
            "{{\"t\":{},\"me\":{},\"opp\":{},\"cur\":{},\"hold\":{},\"q\":[{}],\"ren\":{},\"b2b\":{},\"inc\":{},\"sent\":{},\"att\":{},\"osent\":{},\"oatt\":{},\"oinc\":{},\"oren\":{},\"piece\":{},\"cells\":{},\"spin\":{},\"usehold\":{},\"mode\":{}}}",
            v.now, rows(&me.board), rows(&op.board), pc(Some(me.current)), pc(me.hold), q.join(","), me.ren, me.b2b, inc,
            me.sent, me.attack_total, op.sent, op.attack_total, oinc, op.ren, piece, cells, spin, hold, mode));
        m
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (me, opp) = (&a[1], &a[2]);
    let k: i32 = a[3].parse().unwrap();
    let seed: u64 = a[4].parse().unwrap();
    let side: usize = a[5].parse().unwrap();
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let out = Arc::new(Mutex::new(Vec::new()));
    let (sw, info) = make_switch(me, k, 99, None, max_h);
    let rec: Box<dyn Bot> = Box::new(Rec { inner: Box::new(sw), out: out.clone(), info: Some(info), from: 0 });
    let o = make_bot(opp);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [rec, o] } else { [o, rec] };
    let cfg = MatchConfig { seed, ..Default::default() };
    let r = run_match(&mut bots, &cfg);
    let res = match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 };
    eprintln!("seed{seed} side{side} result {res} t={}", r.time_ms);
    let frames = out.lock().unwrap().join(",
");
    let json = format!("{{\"seed\":{},\"side\":{},\"result\":{},\"time\":{},\"sent\":[{},{}],\"maxren\":{},\"frames\":[
{}]}}
",
        seed, side, res, r.time_ms, r.sent[side], r.sent[1 - side], r.max_ren[side], frames);
    std::fs::write(&a[6], json).unwrap();
}
