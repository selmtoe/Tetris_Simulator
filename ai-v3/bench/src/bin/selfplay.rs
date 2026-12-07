//! selfplay <botA> <botB> <games> <threads> <seed0> <out.csv>
//! Records every decision of both sides: game,side,step,t,attack_total,received,pieces,result,f0..fN
//! result: +1 this side won, -1 lost, 0 draw (time cap).
use bench::make_bot;
use bench::rec::{Recorder, Row};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use v3core::game::{run_match, Bot, MatchConfig};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (ba, bb) = (a[1].clone(), a[2].clone());
    let games: usize = a[3].parse().unwrap();
    let threads: usize = a[4].parse().unwrap();
    let seed0: u64 = a[5].parse().unwrap();
    let out = Arc::new(Mutex::new(std::io::BufWriter::new(std::fs::File::create(&a[6]).unwrap())));
    let next = Arc::new(AtomicUsize::new(0));
    let score = Arc::new(Mutex::new((0u32, 0u32, 0u32)));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (out, next, score, ba, bb) = (out.clone(), next.clone(), score.clone(), ba.clone(), bb.clone());
        hs.push(std::thread::spawn(move || loop {
            let g = next.fetch_add(1, Ordering::SeqCst);
            if g >= games { break; }
            let swap = g % 2 == 1;
            let seed = seed0 + (g / 2) as u64;
            let ra = Arc::new(Mutex::new(Vec::<Row>::new()));
            let rb = Arc::new(Mutex::new(Vec::<Row>::new()));
            let (sa, sb) = if swap { (bb.clone(), ba.clone()) } else { (ba.clone(), bb.clone()) };
            let mut bots: [Box<dyn Bot>; 2] = [Box::new(Recorder { inner: make_bot(&sa), rows: ra.clone() }),
                                               Box::new(Recorder { inner: make_bot(&sb), rows: rb.clone() })];
            let r = run_match(&mut bots, &MatchConfig { seed, start: bench::start_for(seed), ..Default::default() });
            let a_idx = if swap { 1 } else { 0 };
            {
                let mut s = score.lock().unwrap();
                match r.winner { Some(w) if w == a_idx => s.0 += 1, Some(_) => s.1 += 1, None => s.2 += 1 }
            }
            let mut o = out.lock().unwrap();
            for (side, rows) in [(0usize, ra), (1usize, rb)] {
                let res: i32 = match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 };
                let rows = rows.lock().unwrap();
                // final pseudo-row with totals so returns can be closed
                for (k, row) in rows.iter().enumerate() {
                    write!(o, "{g},{side},{k},{},{},{},{},{res}", row.t, row.attack, row.received, row.pieces).unwrap();
                    for v in row.f.iter() { write!(o, ",{v:.4}").unwrap(); }
                    writeln!(o).unwrap();
                }
                let fin_attack = r.sent[side]; // net sent (for logging only)
                let _ = fin_attack;
            }
            eprintln!("g{g} winner={:?} A={a_idx} t={} pieces={:?}", r.winner, r.time_ms, r.pieces);
        }));
    }
    for h in hs { h.join().unwrap(); }
    let s = score.lock().unwrap();
    println!("{ba} vs {bb}: W {} L {} D {}", s.0, s.1, s.2);
}
