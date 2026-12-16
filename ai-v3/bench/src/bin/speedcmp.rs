//! speedcmp <specA> <specB> <games> <cap_ms> : plays A vs B single-threaded and prints the wall time each spends in choose().
use v3core::game::{run_match, Bot, MatchConfig, View};
use v3core::movegen::Move;
struct T { b: Box<dyn Bot>, t: f64, n: u64 }
impl Bot for T {
    fn name(&self) -> String { self.b.name() }
    fn reset(&mut self) { self.b.reset(); }
    fn seed_game(&mut self, s: u64) { self.b.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> { let s = std::time::Instant::now(); let m = self.b.choose(v); self.t += s.elapsed().as_secs_f64(); self.n += 1; m }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (games, cap): (u64, u32) = (a[3].parse().unwrap(), a[4].parse().unwrap());
    let (mut ta, mut tb, mut na, mut nb) = (0.0, 0.0, 0, 0);
    for g in 0..games {
        let mut bots: [Box<dyn Bot>; 2] = [Box::new(T { b: bench::make_bot(&a[1]), t: 0.0, n: 0 }), Box::new(T { b: bench::make_bot(&a[2]), t: 0.0, n: 0 })];
        for (i, b) in bots.iter_mut().enumerate() { b.seed_game(g * 2 + i as u64); }
        let cfg = MatchConfig { preview: 5, time_cap_ms: cap, seed: 5000 + g, start: None, reseed: None };
        let _ = run_match(&mut bots, &cfg);
        // the wrappers are behind Box<dyn Bot>; read back through raw pointers
        let pa = &*bots[0] as *const dyn Bot as *const T; let pb = &*bots[1] as *const dyn Bot as *const T;
        unsafe { ta += (*pa).t; na += (*pa).n; tb += (*pb).t; nb += (*pb).n; }
    }
    println!("A {} : {:.2} ms/move ({} moves)", a[1], ta * 1000.0 / na as f64, na);
    println!("B {} : {:.2} ms/move ({} moves)", a[2], tb * 1000.0 / nb as f64, nb);
}
