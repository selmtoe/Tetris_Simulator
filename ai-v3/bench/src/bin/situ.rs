//! Start-decision data: from one situation, how often does starting the REN stack now win, versus playing on?
//! situ <me> <opp> <stack_k> <seeds> <seed0> <points_per_seed> <futures> <threads> <out.csv>
//! For each seed the game is played normally once; candidate moments (V3_CANDTHR: low well floor, nothing
//! incoming) are recorded. At up to `points` of them, the game is replayed `futures` times with the pieces
//! after the visible queue (and garbage holes) redrawn from a new seed, once stacking from that decision
//! and once playing on (same futures, paired). One row per situation:
//! seed,side,n,t,futures,stack_w,stack_l,stack_d,play_w,play_l,play_d,stack_maxren_mean,stack_fuel_mean,stack_sent_diff_mean,play_sent_diff_mean,features...
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::make_bot;
use bench::switch::{make_switch, BranchInfo};
use v3core::game::{run_match, Bot, MatchConfig, MatchResult, Rng};

fn play(me: &str, opp: &str, k: i32, seed: u64, at: Option<u32>, side: usize, reseed: Option<(u32, u64)>, max_h: i32) -> (MatchResult, BranchInfo) {
    let (sw, info) = make_switch(me, k, 99, at, max_h);
    let o = make_bot(opp);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
    let res = run_match(&mut bots, &MatchConfig { seed, reseed, ..Default::default() });
    let i = info.lock().unwrap().clone();
    (res, i)
}
fn outcome(r: &MatchResult, side: usize) -> i32 { match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 } }

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let me = a[1].clone(); let opp = a[2].clone();
    let k: i32 = a[3].parse().unwrap();
    let seeds: u64 = a[4].parse().unwrap(); let seed0: u64 = a[5].parse().unwrap();
    let points: usize = a[6].parse().unwrap(); let futures: u64 = a[7].parse().unwrap();
    let threads: usize = a[8].parse().unwrap();
    let max_h: i32 = std::env::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let out = Arc::new(Mutex::new(std::fs::File::create(&a[9]).unwrap()));
    // jobs: (seed index, point slot) so the threads share the work evenly
    let next = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, next, out) = (me.clone(), opp.clone(), next.clone(), out.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst) as u64;
            if i >= seeds { break; }
            let seed = seed0 + i;
            let side = (i % 2) as usize;
            let (_, bi) = play(&me, &opp, k, seed, None, side, None, max_h);
            let mut cands = bi.cand.clone();
            let mut rng = Rng::new(seed ^ 0x51u64);
            for _ in 0..points {
                if cands.is_empty() { break; }
                let (n, t) = cands.swap_remove(rng.below(cands.len() as u32) as usize);
                let (mut sw, mut sl, mut sd, mut pw, mut pl, mut pd) = (0, 0, 0, 0, 0, 0);
                let (mut mr, mut fu, mut sdiff, mut pdiff) = (0f32, 0f32, 0f32, 0f32);
                let mut feats: Vec<f32> = Vec::new();
                for f in 0..futures {
                    let rs = Some((t + 1, seed.wrapping_mul(1_000_003) ^ (n as u64) << 20 ^ f));
                    let (r, ri) = play(&me, &opp, k, seed, Some(n), side, rs, max_h);
                    match outcome(&r, side) { 1 => sw += 1, -1 => sl += 1, _ => sd += 1 }
                    mr += r.max_ren[side] as f32; fu += ri.fuel_reached as f32;
                    sdiff += r.sent[side] as f32 - r.sent[1 - side] as f32;
                    if feats.is_empty() { feats = ri.f.clone(); }
                    let (q, _) = play(&me, &opp, k, seed, None, side, rs, max_h);
                    match outcome(&q, side) { 1 => pw += 1, -1 => pl += 1, _ => pd += 1 }
                    pdiff += q.sent[side] as f32 - q.sent[1 - side] as f32;
                }
                let nf = futures as f32;
                let fs: Vec<String> = feats.iter().map(|x| format!("{x:.4}")).collect();
                let line = format!("{seed},{side},{n},{t},{futures},{sw},{sl},{sd},{pw},{pl},{pd},{:.2},{:.2},{:.2},{:.2},{}\n",
                    mr / nf, fu / nf, sdiff / nf, pdiff / nf, fs.join(","));
                out.lock().unwrap().write_all(line.as_bytes()).unwrap();
                eprintln!("seed{seed} n{n} stack {sw}-{sl}-{sd} play {pw}-{pl}-{pd} maxren {:.1} fuel {:.1}", mr / nf, fu / nf);
            }
        }));
    }
    for h in hs { h.join().unwrap(); }
}
