//! ophase <me> <opp> <stack_k> <list.txt> <threads> <out.csv> : for each line "seed side n t force|-" replay the 12 oracle
//! futures (stack forced at n) and write seed,side,n,f,outcome,mode_at_end(0 normal 1 stack 2 ren),stack_end_t,end_t,maxren,fuel
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::make_bot;
use bench::switch::{make_switch, BranchInfo, Switch};
use v3core::game::{match_run, match_start, run_match, Bot, MatchConfig, MatchState, MatchResult};

/// The game with `force` played up to (not including) the first move asked at time >= t: bots + state, to fork from.
fn prefix(me: &str, opp: &str, k: i32, seed: u64, force: &[u32], side: usize, max_h: i32, t: u32) -> ([Box<dyn Bot>; 2], MatchState) {
    let (mut sw, _) = make_switch(me, k, 99, None, max_h);
    sw.force = force.to_vec();
    let o = make_bot(opp);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
    let cfg = MatchConfig { seed, ..Default::default() };
    let mut st = match_start(&mut bots, &cfg);
    let r = match_run(&mut bots, &cfg, &mut st, Some(t));
    assert!(r.is_none(), "game ended before the candidate moment");
    (bots, st)
}
/// One future from the prefix: our switch also forced at `fs`, pieces redrawn from time `reseed.0`, cap ms.
fn branch(pre: &([Box<dyn Bot>; 2], MatchState), seed: u64, fs: &[u32], side: usize, reseed: (u32, u64), cap: u32) -> (MatchResult, BranchInfo) {
    let mut bots: [Box<dyn Bot>; 2] = [pre.0[0].box_clone(), pre.0[1].box_clone()];
    let info = {
        let sw = bots[side].as_any_mut().and_then(|a| a.downcast_mut::<Switch>()).expect("switch");
        sw.force = fs.to_vec();
        sw.info.clone()
    };
    let mut st = pre.1.clone();
    st.reseed = Some(reseed);
    let mut cfg = MatchConfig { seed, ..Default::default() };
    cfg.time_cap_ms = cfg.time_cap_ms.min(cap);
    let r = match_run(&mut bots, &cfg, &mut st, None).unwrap();
    let i = info.lock().unwrap().clone();
    (r, i)
}

fn play(me: &str, opp: &str, k: i32, seed: u64, force: &[u32], side: usize, reseed: Option<(u32, u64)>, max_h: i32, cap: Option<u32>) -> (MatchResult, BranchInfo) {
    let (mut sw, info) = make_switch(me, k, 99, None, max_h);
    sw.force = force.to_vec();
    let o = make_bot(opp);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
    let mut cfg = MatchConfig { seed, reseed, ..Default::default() };
    if let Some(c) = cap { cfg.time_cap_ms = cfg.time_cap_ms.min(c); }
    let res = run_match(&mut bots, &cfg);
    let i = info.lock().unwrap().clone();
    (res, i)
}
fn outcome(r: &MatchResult, side: usize) -> i32 { match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 } }
fn sdiff(r: &MatchResult, side: usize) -> i32 { r.sent[side] as i32 - r.sent[1 - side] as i32 }


fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (me, opp) = (a[1].clone(), a[2].clone());
    let k: i32 = a[3].parse().unwrap();
    let lines: Vec<String> = std::fs::read_to_string(&a[4]).unwrap().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    let threads: usize = a[5].parse().unwrap();
    let out = Arc::new(Mutex::new(std::fs::File::create(&a[6]).unwrap()));
    let win: u32 = v3core::cfg::var("V3_OWIN").ok().and_then(|x| x.parse().ok()).unwrap_or(60_000);
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let lines = Arc::new(lines);
    let next = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, lines, next, out) = (me.clone(), opp.clone(), lines.clone(), next.clone(), out.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst);
            if i >= lines.len() { break; }
            let p: Vec<&str> = lines[i].split_whitespace().collect();
            let (seed, side, n, t): (u64, usize, u32, u32) = (p[0].parse().unwrap(), p[1].parse().unwrap(), p[2].parse().unwrap(), p[3].parse().unwrap());
            let force: Vec<u32> = if p[4] == "-" { vec![] } else { p[4].split(',').map(|x| x.parse().unwrap()).collect() };
            let mut fs = force.clone(); fs.push(n);
            let pre = prefix(&me, &opp, k, seed, &force, side, max_h, t);
            for f in 0..12u64 {
                let rs = (t + 1, seed.wrapping_mul(1_000_003) ^ (n as u64) << 20 ^ f);
                let (r, bi) = branch(&pre, seed, &fs, side, rs, t + win);
                let o = match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 };
                let line = format!("{seed},{side},{n},{f},{o},{},{},{},{},{}
", bi.mode_now, bi.stack_end_t, r.time_ms, r.max_ren[side], bi.fuel_reached);
                out.lock().unwrap().write_all(line.as_bytes()).unwrap();
            }
            eprintln!("done {seed} n{n}");
        }));
    }
    for h in hs { h.join().unwrap(); }
}
