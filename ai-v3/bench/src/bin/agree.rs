//! agree <playerA> <playerB> <probes,list> <games> <cap_ms> : A plays B; at every move of A, each probe spec is
//! asked for its move on the same view (fresh bot per game). Prints, per probe, how often its placement
//! (resulting board) equals A's and equals the first probe's.
use v3core::game::{run_match, Bot, MatchConfig, View};
use v3core::movegen::Move;
use std::sync::{Arc, Mutex};
fn after(v: &View, m: &Move) -> [u16; 40] { let mut b = v.me.board.clone(); b.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32); b.rows }
struct P { a: Box<dyn Bot>, probes: Vec<Box<dyn Bot>>, st: Arc<Mutex<(u64, Vec<u64>, Vec<u64>)>> }
impl Bot for P {
    fn name(&self) -> String { self.a.name() }
    fn seed_game(&mut self, s: u64) { self.a.seed_game(s); for (i, p) in self.probes.iter_mut().enumerate() { p.seed_game(s ^ (i as u64 + 1) * 0x51); } }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let m = self.a.choose(v)?;
        let ba = after(v, &m);
        let pm: Vec<Option<[u16; 40]>> = self.probes.iter_mut().map(|p| p.choose(v).map(|x| after(v, &x))).collect();
        let mut s = self.st.lock().unwrap();
        s.0 += 1;
        for (i, b) in pm.iter().enumerate() { if *b == Some(ba) { s.1[i] += 1; } if pm[0].is_some() && *b == pm[0] { s.2[i] += 1; } }
        Some(m)
    }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let probes: Vec<String> = a[3].split(',').map(|s| s.to_string()).collect();
    let (games, cap): (u64, u32) = (a[4].parse().unwrap(), a[5].parse().unwrap());
    let st = Arc::new(Mutex::new((0u64, vec![0u64; probes.len()], vec![0u64; probes.len()])));
    std::thread::scope(|sc| {
        for g in 0..games {
            let (a, probes, st) = (a.clone(), probes.clone(), st.clone());
            sc.spawn(move || {
                let p = P { a: bench::make_bot(&a[1]), probes: probes.iter().map(|s| bench::make_bot(s)).collect(), st };
                let mut bots: [Box<dyn Bot>; 2] = [Box::new(p), bench::make_bot(&a[2])];
                for (i, b) in bots.iter_mut().enumerate() { b.seed_game(g * 2 + i as u64); }
                let cfg = MatchConfig { preview: 5, time_cap_ms: cap, seed: 6000 + g, start: None, reseed: None };
                let _ = run_match(&mut bots, &cfg);
            });
        }
    });
    let s = st.lock().unwrap();
    println!("A = {} ({} moves)", a[1], s.0);
    for (i, p) in probes.iter().enumerate() { println!("  {p}: same as A {:.1}%  same as {} {:.1}%", 100.0 * s.1[i] as f64 / s.0 as f64, probes[0], 100.0 * s.2[i] as f64 / s.0 as f64); }
}
