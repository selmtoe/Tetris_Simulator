//! lossfork <me> <opp> <losses.csv> <back_ms> <futures> <after_ms> <out.csv>
//! Loss-scene A/B: for each lost game (losses.csv rows: seed,side,death_ms) replay the game with the production
//! Switch up to death_ms - back_ms, then play on twice from that same position: A = as is, B = with the variant
//! (V3_LF_B: weight overrides for our normal play, default "cxrise=1"). Futures: f = 0 keeps the real pieces (A
//! must lose again: the replay check), f = 1.. redraw the unseen pieces and garbage holes (the same redraw for A and
//! B). Each branch runs to death_ms + after_ms at most. Out rows: seed,side,t,f,resA,endA,resB,endB (res -1/0/1).
use std::io::Write;
use bench::make_bot;
use bench::switch::{make_switch, Switch};
use v3core::ccsearch::CcStyleBot;
use v3core::game::{match_run, match_start, Bot, MatchConfig};
fn sw_of(b: &mut Box<dyn Bot>) -> &mut Switch { b.as_any_mut().and_then(|a| a.downcast_mut::<Switch>()).expect("switch") }
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (me, opp) = (a[1].clone(), a[2].clone());
    let rows: Vec<(u64, usize, u32)> = std::fs::read_to_string(&a[3]).unwrap().lines().filter(|l| !l.trim().is_empty()).map(|l| {
        let f: Vec<&str> = l.split(',').collect(); (f[0].trim().parse().unwrap(), f[1].trim().parse().unwrap(), f[2].trim().parse().unwrap())
    }).collect();
    let back: u32 = a[4].parse().unwrap(); let fut: u64 = a[5].parse().unwrap(); let after: u32 = a[6].parse().unwrap();
    let variant = v3core::cfg::var("V3_LF_B").unwrap_or("cxrise=1".into());
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let out = std::sync::Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&a[7]).unwrap());
    let threads: usize = v3core::cfg::var("V3_LF_THREADS").ok().and_then(|x| x.parse().ok()).unwrap_or(22);
    let jobs: Vec<(usize, u64)> = (0..rows.len()).flat_map(|i| (0..=fut).map(move |f| (i, f))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    // the prefix of each game is shared by its futures: computed once per game, on demand
    type Pre = Option<([Box<dyn Bot>; 2], v3core::game::MatchState, u32)>;
    let pres: Vec<std::sync::Mutex<Option<Pre>>> = (0..rows.len()).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let j = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if j >= jobs.len() { break; }
                let (i, f) = jobs[j];
                let (seed, side, death) = rows[i];
                let cloned: Pre = {
                    let mut g = pres[i].lock().unwrap();
                    if g.is_none() {
                        let t = death.saturating_sub(back);
                        let (sw, _) = make_switch(&me, 600, 99, None, max_h);
                        let o = make_bot(&opp);
                        let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
                        let cfg = MatchConfig { seed, ..Default::default() };
                        let mut st = match_start(&mut bots, &cfg);
                        *g = Some(if match_run(&mut bots, &cfg, &mut st, Some(t)).is_some() { None } else { Some((bots, st, t)) });
                    }
                    g.as_ref().unwrap().as_ref().map(|(b, st, t)| ([b[0].box_clone(), b[1].box_clone()], st.clone(), *t))
                };
                let Some((bots, st, t)) = cloned else { writeln!(out.lock().unwrap(), "{seed},{side},-1,{f},x,0,x,0").unwrap(); continue; };
                let t = &t;
                let run = |b_variant: bool| {
                    let mut b: [Box<dyn Bot>; 2] = [bots[0].box_clone(), bots[1].box_clone()];
                    if b_variant {
                        let sw = sw_of(&mut b[side]);
                        if let Some(c) = sw.normal.as_any_mut().and_then(|x| x.downcast_mut::<CcStyleBot>()) {
                            for kv in variant.split(';').filter(|x| !x.is_empty()) { match kv.split_once('=') { Some(("cxrise", v)) => c.w.cx_rise = v != "0", _ => c.w.apply_named(kv) } }
                            let w = &c.w;
                            sw.cx_on = w.cx_on();
                            sw.cx_terms = w.cx_own != 0 || w.cx_reach != 0 || w.cx_wait != 0 || w.cx_ocan != 0;
                        }
                    }
                    let mut s = st.clone();
                    if f > 0 { s.reseed = Some((*t, 0xABCD_0000 + f * 7919)); }
                    let mut c = MatchConfig { seed, ..Default::default() }; c.time_cap_ms = death + after;
                    let r = match_run(&mut b, &c, &mut s, None).unwrap();
                    (match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 }, r.time_ms)
                };
                let (ra, ta) = run(false);
                let (rb, tb) = run(true);
                writeln!(out.lock().unwrap(), "{seed},{side},{t},{f},{ra},{ta},{rb},{tb}").unwrap();
            });
        }
    });
}
