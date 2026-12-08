//! Start-decision data + the best result this decision can reach ("oracle").
//! oracle <me> <opp> <stack_k> <seeds> <seed0> <futures> <threads> <max_cands> <rows.csv> <games.csv>
//! The switch bot never starts a REN by itself (no V3_TRIG). Candidate moments come from V3_CANDTHR etc.
//! For each seed the game is followed decision by decision: at the next candidate moment the game is replayed
//! `futures` times with the pieces after the visible queue (and garbage holes) redrawn, once starting the REN
//! stack there (well chosen by the bot, V3_WCHOOSE) and once not (no REN later either: same continuation).
//! That gives one data row. The game then follows the better choice (wins - losses over the futures; ties: no
//! REN) and goes on to the next candidate. The final game = what perfect start decisions would reach.
//! rows: seed,side,n,t,futures,stack_w,stack_l,stack_d,play_w,play_l,play_d,stack_maxren,stack_fuel,stack_sent_diff,play_sent_diff,decided,xf...,features...
//! games: seed,side,never_result,never_sent_diff,oracle_result,oracle_sent_diff,decisions,stacks,oracle_time_ms
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::make_bot;
use bench::switch::{make_switch, BranchInfo};
use v3core::game::{run_match, Bot, MatchConfig, MatchResult};

fn play(me: &str, opp: &str, k: i32, seed: u64, force: &[u32], side: usize, reseed: Option<(u32, u64)>, max_h: i32) -> (MatchResult, BranchInfo) {
    let (mut sw, info) = make_switch(me, k, 99, None, max_h);
    sw.force = force.to_vec();
    let o = make_bot(opp);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
    let res = run_match(&mut bots, &MatchConfig { seed, reseed, ..Default::default() });
    let i = info.lock().unwrap().clone();
    (res, i)
}
fn outcome(r: &MatchResult, side: usize) -> i32 { match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 } }
fn sdiff(r: &MatchResult, side: usize) -> i32 { r.sent[side] as i32 - r.sent[1 - side] as i32 }

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let me = a[1].clone(); let opp = a[2].clone();
    let k: i32 = a[3].parse().unwrap();
    let seeds: u64 = a[4].parse().unwrap(); let seed0: u64 = a[5].parse().unwrap();
    let futures: u64 = a[6].parse().unwrap();
    let threads: usize = a[7].parse().unwrap();
    let max_cands: usize = a[8].parse().unwrap();
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let rows = Arc::new(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&a[9]).unwrap()));
    let games = Arc::new(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&a[10]).unwrap()));
    let next = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, next, rows, games) = (me.clone(), opp.clone(), next.clone(), rows.clone(), games.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst) as u64;
            if i >= seeds { break; }
            let seed = seed0 + i;
            let side = (i % 2) as usize;
            let mut force: Vec<u32> = Vec::new();
            let mut last: Option<u32> = None;
            let mut decisions = 0usize;
            let mut never: Option<(i32, i32)> = None;
            loop {
                let (r, bi) = play(&me, &opp, k, seed, &force, side, None, max_h);
                if never.is_none() { never = Some((outcome(&r, side), sdiff(&r, side))); }
                let cand = bi.cand.iter().copied().find(|c| last.map_or(true, |l| c.0 > l));
                let Some((n, t)) = cand.filter(|_| decisions < max_cands) else {
                    let (nv, nd) = never.unwrap();
                    let line = format!("{seed},{side},{nv},{nd},{},{},{decisions},{},{}\n", outcome(&r, side), sdiff(&r, side), force.len(), r.time_ms);
                    games.lock().unwrap().write_all(line.as_bytes()).unwrap();
                    eprintln!("GAME seed{seed} never {nv} oracle {} decisions {decisions} stacks {}", outcome(&r, side), force.len());
                    break;
                };
                let (mut sw, mut sl, mut sd, mut pw, mut pl, mut pd) = (0, 0, 0, 0, 0, 0);
                let (mut mr, mut fu, mut sdf, mut pdf) = (0f32, 0f32, 0f32, 0f32);
                let mut feats: Vec<f32> = Vec::new();
                let mut fs = force.clone(); fs.push(n);
                for f in 0..futures {
                    let rs = Some((t + 1, seed.wrapping_mul(1_000_003) ^ (n as u64) << 20 ^ f));
                    let (rr, ri) = play(&me, &opp, k, seed, &fs, side, rs, max_h);
                    match outcome(&rr, side) { 1 => sw += 1, -1 => sl += 1, _ => sd += 1 }
                    mr += rr.max_ren[side] as f32; fu += ri.fuel_reached as f32; sdf += sdiff(&rr, side) as f32;
                    if feats.is_empty() { feats = ri.xf.iter().chain(ri.f.iter()).copied().collect(); }
                    let (q, _) = play(&me, &opp, k, seed, &force, side, rs, max_h);
                    match outcome(&q, side) { 1 => pw += 1, -1 => pl += 1, _ => pd += 1 }
                    pdf += sdiff(&q, side) as f32;
                }
                let take = sw - sl > pw - pl;
                let nf = futures as f32;
                let fstr: Vec<String> = feats.iter().map(|x| format!("{x:.4}")).collect();
                let line = format!("{seed},{side},{n},{t},{futures},{sw},{sl},{sd},{pw},{pl},{pd},{:.2},{:.2},{:.2},{:.2},{},{}\n",
                    mr / nf, fu / nf, sdf / nf, pdf / nf, take as u8, fstr.join(","));
                rows.lock().unwrap().write_all(line.as_bytes()).unwrap();
                eprintln!("seed{seed} n{n} stack {sw}-{sl}-{sd} play {pw}-{pl}-{pd} -> {}", if take { "STACK" } else { "no" });
                if take { force.push(n); }
                last = Some(n);
                decisions += 1;
            }
        }));
    }
    for h in hs { h.join().unwrap(); }
}
