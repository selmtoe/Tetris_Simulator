//! replay <botA> <botB> <seed> <out.json> [time_cap_ms]
//! Plays one game and writes, for every decision of player A, both boards and the chosen placement.
use bench::make_bot;
use std::sync::{Arc, Mutex};
use v3core::board::Board;
use v3core::game::{run_match, Bot, MatchConfig, View};
use v3core::movegen::Move;
use v3core::piece::CELLS;

struct Rec { inner: Box<dyn Bot>, out: Arc<Mutex<Vec<String>>> }

fn rows(b: &Board) -> String {
    let v: Vec<String> = b.rows[..24].iter().map(|r| r.to_string()).collect();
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
            "{{\"t\":{},\"me\":{},\"opp\":{},\"cur\":{},\"hold\":{},\"q\":[{}],\"ren\":{},\"b2b\":{},\"inc\":{},\"sent\":{},\"att\":{},\"osent\":{},\"oatt\":{},\"oinc\":{},\"oren\":{},\"piece\":{},\"cells\":{},\"spin\":{},\"usehold\":{}}}",
            v.now, rows(&me.board), rows(&op.board), pc(Some(me.current)), pc(me.hold), q.join(","), me.ren, me.b2b, inc,
            me.sent, me.attack_total, op.sent, op.attack_total, oinc, op.ren, piece, cells, spin, hold));
        m
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let seed: u64 = a[3].parse().unwrap();
    let cap: u32 = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(180_000);
    let out = Arc::new(Mutex::new(Vec::new()));
    let mut bots: [Box<dyn Bot>; 2] = [Box::new(Rec { inner: make_bot(&a[1]), out: out.clone() }), make_bot(&a[2])];
    let r = run_match(&mut bots, &MatchConfig { seed, time_cap_ms: cap, start: bench::start_for(seed), ..Default::default() });
    let frames = out.lock().unwrap().join(",\n");
    let winner = match r.winner { Some(w) => w.to_string(), None => "null".into() };
    let json = format!("{{\"a\":\"{}\",\"b\":\"{}\",\"seed\":{},\"winner\":{},\"time\":{},\"sent\":[{},{}],\"frames\":[\n{}]}}\n",
        a[1].replace('"', ""), a[2].replace('"', ""), seed, winner, r.time_ms, r.sent[0], r.sent[1], frames);
    std::fs::write(&a[4], json).unwrap();
    eprintln!("winner={:?} t={} sent={:?}", r.winner, r.time_ms, r.sent);
}
