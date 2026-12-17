//! swfixed [games] [seed0] [threads]: production Switch vs production Switch (pc=0 opponent), fixed seeds,
//! start positions from `bench::start_for`, 180 s cap. Prints every game's result and a hash of every move of both
//! sides, so two builds can be compared move by move (WAIT-THEORY 11.3: count what a value change alters).
use bench::switch::make_switch;
use std::sync::{Arc, Mutex};
use v3core::game::{match_run, match_start, Bot, MatchConfig, View};
use v3core::movegen::Move;

struct Hashed { sw: bench::switch::Switch, side: usize, log: Arc<Mutex<Vec<(u32, u64)>>> }
impl Bot for Hashed {
    fn name(&self) -> String { self.sw.name() }
    fn reset(&mut self) { self.sw.reset(); }
    fn seed_game(&mut self, s: u64) { self.sw.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let m = self.sw.choose(v);
        let h = m.map_or(0, |m| (m.pl.x as u64) | (m.pl.y as u64) << 8 | (m.pl.rot as u64) << 16 | (m.pl.piece as u64) << 20 | (m.hold as u64) << 24 | (m.time_ms as u64) << 32);
        self.log.lock().unwrap().push((v.now, h ^ (self.side as u64) << 63));
        m
    }
}

fn main() {
    let av: Vec<String> = std::env::args().collect();
    let games: u64 = av.get(1).and_then(|x| x.parse().ok()).unwrap_or(20);
    let seed0: u64 = av.get(2).and_then(|x| x.parse().ok()).unwrap_or(2000);
    let threads: u64 = av.get(3).and_then(|x| x.parse().ok()).unwrap_or(8);
    let me = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20";
    let opp = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20;pc=0";
    let out = Arc::new(Mutex::new(vec![String::new(); games as usize]));
    let next = Arc::new(Mutex::new(0u64));
    let hs: Vec<_> = (0..threads).map(|_| { let out = out.clone(); let next = next.clone(); std::thread::spawn(move || loop {
        let g = { let mut n = next.lock().unwrap(); let g = *n; *n += 1; g };
        if g >= games { break; }
        let seed = seed0 + g;
        let log = Arc::new(Mutex::new(Vec::new()));
        let (a, _) = make_switch(me, 600, 99, None, 20);
        let (b, _) = make_switch(opp, 600, 99, None, 20);
        let mut bots: [Box<dyn Bot>; 2] = [Box::new(Hashed { sw: a, side: 0, log: log.clone() }), Box::new(Hashed { sw: b, side: 1, log: log.clone() })];
        let cfg = MatchConfig { seed, start: bench::start_for(seed), ..Default::default() };
        let mut st = match_start(&mut bots, &cfg);
        let r = match_run(&mut bots, &cfg, &mut st, None).expect("match ends");
        let l = log.lock().unwrap();
        let h = l.iter().fold(0xcbf29ce484222325u64, |a, &(t, x)| (a ^ x ^ (t as u64) << 40).wrapping_mul(0x100000001b3));
        out.lock().unwrap()[g as usize] = format!("g{g} seed {seed} winner {:?} t {} moves {} hash {h:016x}", r.winner, r.time_ms, l.len());
    }) }).collect();
    for h in hs { h.join().unwrap(); }
    let o = out.lock().unwrap();
    let mut w = [0u32; 3];
    for s in o.iter() { println!("{s}"); w[if s.contains("Some(0)") { 0 } else if s.contains("Some(1)") { 1 } else { 2 }] += 1; }
    println!("side0 wins {} side1 wins {} draws {}", w[0], w[1], w[2]);
}
