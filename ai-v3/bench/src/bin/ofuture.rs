//! ofuture <me> <opp> <stack_k> <seed> <side> <t> <force,list> <win_ms> <rec_from_ms> <out.json>
//! Replays the oracle futures of one candidate moment (stack forced at the last force entry, pieces redrawn
//! from t+1 with the oracle reseed, cap t+win) for f = 0..11 and writes the first one we WIN (frames of our side from rec_from).
//! old header:
//! botA may be `switch:k:target:at:maxh|ownK...` (forced 4-wide stacking from decision `at`, then REN); frames get a mode.
//! Plays one game and writes, for every decision of player A, both boards and the chosen placement.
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
    let t: u32 = a[6].parse().unwrap();
    let force: Vec<u32> = a[7].split(',').map(|x| x.parse().unwrap()).collect();
    let win: u32 = a[8].parse().unwrap();
    let from: u32 = a[9].parse().unwrap();
    let n = *force.last().unwrap();
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    for f in 0..12u64 {
        let out = Arc::new(Mutex::new(Vec::new()));
        let (mut sw, info) = make_switch(me, k, 99, None, max_h);
        sw.force = force.clone();
        let rec: Box<dyn Bot> = Box::new(Rec { inner: Box::new(sw), out: out.clone(), info: Some(info), from });
        let o = make_bot(opp);
        let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [rec, o] } else { [o, rec] };
        let rs = (t + 1, seed.wrapping_mul(1_000_003) ^ (n as u64) << 20 ^ f);
        let mut cfg = MatchConfig { seed, reseed: Some(rs), ..Default::default() };
        cfg.time_cap_ms = cfg.time_cap_ms.min(t + win);
        let r = run_match(&mut bots, &cfg);
        eprintln!("f{f} winner={:?} t={}", r.winner, r.time_ms);
        if r.winner != Some(side) { continue; }
        let frames = out.lock().unwrap().join(",
");
        let json = format!("{{\"a\":\"me\",\"b\":\"opp\",\"seed\":{},\"f\":{},\"start_t\":{},\"winner\":0,\"time\":{},\"sent\":[{},{}],\"frames\":[
{}]}}
",
            seed, f, t, r.time_ms, r.sent[side], r.sent[1 - side], frames);
        std::fs::write(&a[10], json).unwrap();
        return;
    }
    eprintln!("no winning future");
}
