//! Start-decision data + the best result this decision can reach ("oracle").
//! oracle <me> <opp> <stack_k> <seeds> <seed0> <futures> <threads> <max_cands> <rows.csv> <games.csv>
//! The switch bot never starts a REN by itself (no V3_TRIG). Candidate moments come from V3_CANDTHR etc.
//! For each seed the game is followed decision by decision: at the next candidate moment the game is replayed
//! `futures` times with the pieces after the visible queue (and garbage holes) redrawn, once starting the REN
//! stack there (well chosen by the bot, V3_WCHOOSE) and once not (no REN later either: same continuation).
//! That gives one data row. The game then follows the better choice (wins - losses over the futures; ties: no
//! REN) and goes on to the next candidate. The final game = what perfect start decisions would reach.
//! rows: seed,side,n,t,futures,stack_w,stack_l,stack_d,stack_maxren,stack_fuel,stack_sent_diff,decided,xf...,features...
//! The REN branch is played only V3_OWIN ms (default 60000) past the decision; the decision = more wins than losses.
//! (rows since V3_OMARGIN: after stack_d come short_w,short_l = wins/losses within V3_OSHORT ms of the decision)
//! (rows since V3_OMAXL+dt: after short_w,short_l comes dt = decided futures as +secs/-secs after the decision, ';'-joined, '_' if none)
//! games: seed,side,never_result,never_sent_diff,oracle_result,oracle_sent_diff,decisions,stacks,oracle_time_ms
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
/// Move a kept prefix on to time t (our switch now forced at `force`): the same game as replaying it from the start,
/// since the forced moves all lie at or after the kept moment.
fn advance(mut pre: ([Box<dyn Bot>; 2], MatchState), seed: u64, force: &[u32], side: usize, t: u32) -> ([Box<dyn Bot>; 2], MatchState) {
    pre.0[side].as_any_mut().and_then(|a| a.downcast_mut::<Switch>()).expect("switch").force = force.to_vec();
    let cfg = MatchConfig { seed, ..Default::default() };
    let r = match_run(&mut pre.0, &cfg, &mut pre.1, Some(t));
    assert!(r.is_none(), "game ended before the candidate moment");
    pre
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
    let me = a[1].clone(); let opp = a[2].clone();
    let k: i32 = a[3].parse().unwrap();
    let seeds: u64 = a[4].parse().unwrap(); let seed0: u64 = a[5].parse().unwrap();
    let futures: u64 = a[6].parse().unwrap();
    let threads: usize = a[7].parse().unwrap();
    let max_cands: usize = a[8].parse().unwrap();
    // V3_OWIN: how long after the decision the REN branch is played (ms)
    let win: u32 = v3core::cfg::var("V3_OWIN").ok().and_then(|x| x.parse().ok()).unwrap_or(60_000);
    // V3_OMARGIN: stack only if wins - losses >= this (default 1); V3_OSHORT: also count results within this many ms (default 60000)
    let margin: i32 = v3core::cfg::var("V3_OMARGIN").ok().and_then(|x| x.parse().ok()).unwrap_or(1);
    // V3_OMAXL: and at most this many losses (default: no limit)
    let maxl: i32 = v3core::cfg::var("V3_OMAXL").ok().and_then(|x| x.parse().ok()).unwrap_or(i32::MAX);
    let short: u32 = v3core::cfg::var("V3_OSHORT").ok().and_then(|x| x.parse().ok()).unwrap_or(60_000);
    // V3_OCHECK: also replay every future from the start and assert the fork gives the same game
    let check = v3core::cfg::var("V3_OCHECK").is_ok();
    // V3_OSTOP=1: stop a row's futures once it can no longer be a take (more than V3_OMAXL losses, or wins - losses
    // can no longer reach V3_OMARGIN). The count loss of the predictor stays valid (the stopping depends only on
    // what was seen), and negative rows cost far less. The futures column then holds the futures actually played.
    let ostop = v3core::cfg::var("V3_OSTOP").map_or(false, |x| x == "1");
    // V3_OWELLS=3,4 + V3_OWELLF=k: when the chosen well is not in the list, play at most k futures (low prior rows)
    let owells: Option<Vec<i32>> = v3core::cfg::var("V3_OWELLS").ok().map(|x| x.split(',').filter_map(|y| y.trim().parse().ok()).collect());
    let owellf: u64 = v3core::cfg::var("V3_OWELLF").ok().and_then(|x| x.parse().ok()).unwrap_or(3);
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let rows = Arc::new(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&a[9]).unwrap()));
    let games = Arc::new(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&a[10]).unwrap()));
    let next = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, next, rows, games, owells) = (me.clone(), opp.clone(), next.clone(), rows.clone(), games.clone(), owells.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst) as u64;
            if i >= seeds { break; }
            let seed = seed0 + i;
            let side = (i % 2) as usize;
            let mut force: Vec<u32> = Vec::new();
            let mut last: Option<u32> = None;
            let mut decisions = 0usize;
            let mut never: Option<(i32, i32)> = None;
            let mut cur: Option<(MatchResult, BranchInfo)> = None;
            // V3_OKEEP=1: keep the prefix of the last candidate and play it on to the next one (no replay from the start)
            let keep_pre = v3core::cfg::var("V3_OKEEP").map_or(false, |x| x == "1");
            let mut kept: Option<([Box<dyn Bot>; 2], MatchState)> = None;
            loop {
                // the main game only changes when a stack was forced; after "no" it is the same game again
                let (r, bi) = match cur.take() { Some(x) => x, None => play(&me, &opp, k, seed, &force, side, None, max_h, None) };
                if never.is_none() { never = Some((outcome(&r, side), sdiff(&r, side))); }
                let cand = bi.cand.iter().copied().find(|c| last.map_or(true, |l| c.0 > l));
                let Some((n, t)) = cand.filter(|_| decisions < max_cands) else {
                    let (nv, nd) = never.unwrap();
                    let line = format!("{seed},{side},{nv},{nd},{},{},{decisions},{},{}\n", outcome(&r, side), sdiff(&r, side), force.len(), r.time_ms);
                    games.lock().unwrap().write_all(line.as_bytes()).unwrap();
                    eprintln!("GAME seed{seed} never {nv} oracle {} decisions {decisions} stacks {}", outcome(&r, side), force.len());
                    break;
                };
                // only the REN branch: start the stack here, play until `win` ms after the decision; did the REN
                // win the game, or did we die? (no-REN play mostly survives; draws = neither within the window)
                let (mut sw, mut sl, mut sd) = (0, 0, 0);
                let (mut w2, mut l2) = (0, 0);
                let mut dts: Vec<String> = Vec::new(); // decided futures: +secs (win) / -secs (loss) after the decision
                let (mut mr, mut fu, mut sdf) = (0f32, 0f32, 0f32);
                let mut feats: Vec<f32> = Vec::new();
                let mut fs = force.clone(); fs.push(n);
                // play the game once up to the candidate moment, then fork every future from there
                let pre = match kept.take() {
                    Some(p) if keep_pre => advance(p, seed, &force, side, t),
                    _ => prefix(&me, &opp, k, seed, &force, side, max_h, t),
                };
                // (V3_OCHECK replays every future from the start, so it also checks the kept prefix)
                let mut nrun: u64 = 0;
                for f in 0..futures {
                    if ostop && nrun > 0 {
                        let left = (futures - nrun) as i32;
                        if sl > maxl || sw + left - sl < margin { break; }
                        if let (Some(ws), Some(&w)) = (&owells, feats.first()) { if !ws.contains(&(w as i32)) && nrun >= owellf { break; } }
                    }
                    nrun += 1;
                    let rs = (t + 1, seed.wrapping_mul(1_000_003) ^ (n as u64) << 20 ^ f);
                    let (rr, ri) = branch(&pre, seed, &fs, side, rs, t + win);
                    if check {
                        let (ro, _) = play(&me, &opp, k, seed, &fs, side, Some(rs), max_h, Some(t + win));
                        assert!(ro.winner == rr.winner && ro.time_ms == rr.time_ms && ro.sent == rr.sent && ro.pieces == rr.pieces,
                            "fork differs from replay: seed{seed} n{n} f{f} fork {:?}/{}/{:?} replay {:?}/{}/{:?}", rr.winner, rr.time_ms, rr.sent, ro.winner, ro.time_ms, ro.sent);
                        eprintln!("CHECK ok seed{seed} n{n} f{f}");
                    }
                    match outcome(&rr, side) { 1 => sw += 1, -1 => sl += 1, _ => sd += 1 }
                    match outcome(&rr, side) { 1 => dts.push(format!("+{:.1}", (rr.time_ms - t) as f32 / 1000.0)), -1 => dts.push(format!("-{:.1}", (rr.time_ms - t) as f32 / 1000.0)), _ => {} }
                    if rr.time_ms <= t + short { match outcome(&rr, side) { 1 => w2 += 1, -1 => l2 += 1, _ => {} } }
                    mr += rr.max_ren[side] as f32; fu += ri.fuel_reached as f32; sdf += sdiff(&rr, side) as f32;
                    if feats.is_empty() { feats = ri.xf.iter().chain(ri.f.iter()).copied().collect(); }
                }
                let take = sw - sl >= margin && sw > 0 && sl <= maxl;
                let nf = nrun as f32;
                let fstr: Vec<String> = feats.iter().map(|x| format!("{x:.4}")).collect();
                let line = format!("{seed},{side},{n},{t},{nrun},{sw},{sl},{sd},{w2},{l2},{},{:.2},{:.2},{:.2},{},{}
",
                    if dts.is_empty() { "_".to_string() } else { dts.join(";") }, mr / nf, fu / nf, sdf / nf, take as u8, fstr.join(","));
                rows.lock().unwrap().write_all(line.as_bytes()).unwrap();
                eprintln!("seed{seed} n{n} stack {sw}-{sl}-{sd} -> {}", if take { "STACK" } else { "no" });
                if keep_pre { kept = Some(pre); }
                if take { force.push(n); } else { cur = Some((r, bi)); }
                last = Some(n);
                decisions += 1;
            }
        }));
    }
    for h in hs { h.join().unwrap(); }
}
