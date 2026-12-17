//! WAIT-THEORY test 3: 20 fixed matches between bots that never wait; prints a hash of every move and result.
//! The hash must not change when the wait machinery is added (`cargo run --release -p v3core --example fixed20`).
use v3core::ccsearch::CcStyleBot;
use v3core::game::{run_match, Bot, MatchConfig, View};
use v3core::movegen::Move;

struct Rec { b: CcStyleBot, h: std::sync::Arc<std::sync::Mutex<u64>> }
fn mix(h: &mut u64, x: u64) { *h = (*h ^ x).wrapping_mul(0x100000001B3).rotate_left(17); }
impl Bot for Rec {
    fn name(&self) -> String { "rec".into() }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let m = self.b.choose(v);
        let mut h = self.h.lock().unwrap();
        mix(&mut h, v.now as u64);
        mix(&mut h, v.me.last_pieces_ms.iter().fold(0u64, |a, &x| a.wrapping_mul(31).wrapping_add(x as u64)));
        if let Some(m) = m { mix(&mut h, ((m.pl.piece as u64) << 40) | ((m.pl.rot as u64) << 32) | ((m.pl.x as u8 as u64) << 24) | ((m.pl.y as u8 as u64) << 16) | ((m.hold as u64) << 8) | m.time_ms as u64); }
        m
    }
    fn reset(&mut self) { self.b.reset(); }
    fn seed_game(&mut self, s: u64) { self.b.seed_game(s); }
}

fn main() {
    let h = std::sync::Arc::new(std::sync::Mutex::new(0xcbf29ce484222325u64));
    let mut wins = [0u32; 3];
    for g in 0..20u64 {
        let mut bots: [Box<dyn Bot>; 2] = [Box::new(Rec { b: CcStyleBot::new(300), h: h.clone() }), Box::new(Rec { b: CcStyleBot::new(500), h: h.clone() })];
        let r = run_match(&mut bots, &MatchConfig { seed: 1000 + g, time_cap_ms: 60_000, ..Default::default() });
        let mut hh = h.lock().unwrap();
        mix(&mut hh, r.time_ms as u64); mix(&mut hh, r.winner.map_or(9, |w| w as u64));
        for s in 0..2 { mix(&mut hh, r.pieces[s] as u64); mix(&mut hh, r.sent[s] as u64); mix(&mut hh, r.received[s] as u64); }
        wins[r.winner.unwrap_or(2)] += 1;
    }
    println!("fixed20 hash {:016x} wins {:?}", *h.lock().unwrap(), wins);
}
