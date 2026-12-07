//! Match runner: bench <botA> <botB> <games> [threads] [seed0]
//! bots: beamWxD, ccN (N = thousand nodes), stackW (4-wide stacker, later)
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use v3core::game::{run_match, Bot, MatchConfig};

use bench::make_bot;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let ba = a.get(1).cloned().unwrap_or("beam200x6".into());
    let bb = a.get(2).cloned().unwrap_or("cc50".into());
    let games: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(20);
    let threads: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(16);
    let seed0: u64 = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(1000);
    let next = Arc::new(AtomicUsize::new(0));
    let res = Arc::new(Mutex::new((0u32, 0u32, 0u32, 0u64, 0u64, 0u64, 0u64)));
    let t0 = Instant::now();
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (next, res, ba, bb) = (next.clone(), res.clone(), ba.clone(), bb.clone());
        hs.push(std::thread::spawn(move || loop {
            let g = next.fetch_add(1, Ordering::SeqCst);
            if g >= games { break; }
            let swap = g % 2 == 1;
            let seed = seed0 + (g / 2) as u64; // paired seeds: same pieces with sides swapped
            let mut bots: [Box<dyn Bot>; 2] = if swap { [make_bot(&bb), make_bot(&ba)] } else { [make_bot(&ba), make_bot(&bb)] };
            let r = run_match(&mut bots, &MatchConfig { seed, start: bench::start_for(seed), ..Default::default() });
            let a_idx = if swap { 1 } else { 0 };
            let mut s = res.lock().unwrap();
            match r.winner { Some(w) if w == a_idx => s.0 += 1, Some(_) => s.1 += 1, None => s.2 += 1 }
            s.3 += r.time_ms as u64; s.4 += r.pieces[a_idx] as u64 + r.pieces[1 - a_idx] as u64;
            s.5 += r.sent[a_idx] as u64; s.6 += r.sent[1 - a_idx] as u64;
            eprintln!("g{g} seed{seed} winner={:?} (A={}) t={}ms pieces={:?} sent={:?} attack={:?} maxren={:?} tspin={:?} tetris={:?} renA={:?}", r.winner, a_idx, r.time_ms, r.pieces, r.sent, r.attack, r.max_ren, r.tspins, r.tetrises, &r.ren_hist[a_idx][..10]);
        }));
    }
    for h in hs { h.join().unwrap(); }
    let s = res.lock().unwrap();
    let n = (s.0 + s.1 + s.2).max(1) as f64;
    println!("{ba} vs {bb}: W {} L {} D {}  score {:.3}  avg time {:.1}s  sent A {} B {}  elapsed {:.1}s",
             s.0, s.1, s.2, (s.0 as f64 + 0.5 * s.2 as f64) / n, s.3 as f64 / n / 1000.0, s.5, s.6, t0.elapsed().as_secs_f64());
}
