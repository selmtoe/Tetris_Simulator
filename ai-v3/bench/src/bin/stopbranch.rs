//! When to start the REN: stop stacking now, or keep stacking?
//! stopbranch <me> <opp> <stack_k> <seeds> <seed0> <points_per_seed> <threads> <out.csv>
//! Every game stacks a centre 4-wide from the opening (decision 0) and starts the REN when the stack can no
//! longer grow safely (V3_MAXH, default 20) — the baseline. Then the same game (same pieces, deterministic
//! bots) is replayed with the REN forced to start after j stacked pieces, for a few j < baseline length.
//! One row per (seed, j): baseline vs early-stop outcome and the features at the stop point.
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::make_bot;
use bench::switch::{make_switch, BranchInfo};
use v3core::game::{run_match, Bot, MatchConfig, MatchResult, Rng};

fn play(me: &str, opp: &str, k: i32, seed: u64, stop: Option<u32>, side: usize, max_h: i32) -> (MatchResult, BranchInfo) {
    let (mut sw, info) = make_switch(me, k, 99, Some(0), max_h);
    sw.force_stop = stop;
    let o = make_bot(opp);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
    let res = run_match(&mut bots, &MatchConfig { seed, start: bench::start_for(seed), ..Default::default() });
    let i = info.lock().unwrap().clone();
    (res, i)
}

fn outcome(r: &MatchResult, side: usize) -> i32 { match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 } }

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let me = a[1].clone(); let opp = a[2].clone();
    let k: i32 = a[3].parse().unwrap();
    let seeds: u64 = a[4].parse().unwrap(); let seed0: u64 = a[5].parse().unwrap();
    let points: usize = a[6].parse().unwrap(); let threads: usize = a[7].parse().unwrap();
    let max_h: i32 = std::env::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let out = Arc::new(Mutex::new(std::fs::File::create(&a[8]).unwrap()));
    let next = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, next, out) = (me.clone(), opp.clone(), next.clone(), out.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst) as u64;
            if i >= seeds { break; }
            let seed = seed0 + i;
            let side = (i % 2) as usize;
            let (b, bi) = play(&me, &opp, k, seed, None, side, max_h);
            let total = bi.stack_pieces;
            let bo = outcome(&b, side);
            let bdiff = b.sent[side] as i32 - b.sent[1 - side] as i32;
            let mut rng = Rng::new(seed ^ 0x5709);
            let mut done = std::collections::HashSet::new();
            for _ in 0..points {
                if total < 6 { break; }
                let j = 4 + rng.below(total - 4);
                if !done.insert(j) { continue; }
                let (r, ri) = play(&me, &opp, k, seed, Some(j), side, max_h);
                let ro = outcome(&r, side);
                let rdiff = r.sent[side] as i32 - r.sent[1 - side] as i32;
                let fs: Vec<String> = ri.stop_f.iter().map(|x| format!("{x:.4}")).collect();
                let line = format!("{seed},{side},{j},{total},{bo},{ro},{bdiff},{rdiff},{},{},{},{},{},{},{},{}\n",
                    b.max_ren[side], r.max_ren[side], bi.fuel_reached, ri.fuel_reached, ri.stack_end_t, b.time_ms, r.time_ms, fs.join(","));
                out.lock().unwrap().write_all(line.as_bytes()).unwrap();
                eprintln!("seed{seed} stop@{j}/{total} base {bo} ren{} fuel{}  early {ro} ren{} fuel{}", b.max_ren[side], bi.fuel_reached, r.max_ren[side], ri.fuel_reached);
            }
        }));
    }
    for h in hs { h.join().unwrap(); }
}
