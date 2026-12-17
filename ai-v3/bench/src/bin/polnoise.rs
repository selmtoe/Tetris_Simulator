//! Policy-label noise (AZ-PREP-TASKS, adversarial review point 1): are "fork rollout" policy labels signal or luck?
//! polnoise <me> <opp> <positions> <seed0> <threads> <cands> <redraws> <cap_ms> <out.csv>
//! For each game seed: play the production switch (side alternates) to a Normal decision of ours at a time picked
//! from the seed (15..60 s), take the top <cands> Normal moves of a fresh 30k search there, and for every candidate
//! play <redraws> futures (that move forced, then the bots as usual; unseen pieces and garbage holes redrawn, the SAME
//! redraw r for every candidate) up to <cap_ms> after the moment.
//! rows: seed,side,t,cand,redraw,outcome(-1/0/1),net(sent-received after the moment),end_ms
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::switch::{make_switch, Mode, Switch};
use v3core::ccsearch::{CcSearch, CcStyleBot};
use v3core::game::{match_run, match_start, Bot, MatchConfig, View};
use v3core::movegen::Move;

struct ForceFirst { inner: Box<dyn Bot>, mv: Option<Move> }
impl Bot for ForceFirst {
    fn name(&self) -> String { self.inner.name() }
    fn choose(&mut self, v: &View) -> Option<Move> { match self.mv.take() { Some(m) => Some(m), None => self.inner.choose(v) } }
}

fn sw_of(b: &mut Box<dyn Bot>) -> &mut Switch { b.as_any_mut().and_then(|a| a.downcast_mut::<Switch>()).expect("switch") }

fn main() {
    let a: Vec<String> = std::env::args().collect();
    assert!(a.len() >= 10, "usage: polnoise <me> <opp> <positions> <seed0> <threads> <cands> <redraws> <cap_ms> <out.csv>");
    let (me, opp) = (a[1].clone(), a[2].clone());
    let n: u64 = a[3].parse().unwrap(); let seed0: u64 = a[4].parse().unwrap();
    let threads: usize = a[5].parse().unwrap(); let nc: usize = a[6].parse().unwrap();
    let nr: u64 = a[7].parse().unwrap(); let cap: u32 = a[8].parse().unwrap();
    let out = Arc::new(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&a[9]).unwrap()));
    // work items: (position index, candidate, redraw); positions are built once per thread-local cache
    let next = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, out, next) = (me.clone(), opp.clone(), out.clone(), next.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst) as u64;
            if i >= n { break; }
            let seed = seed0 + i;
            let side = (i % 2) as usize;
            let mk = || {
                let (sw, _) = make_switch(&me, 600, 99, None, v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20));
                let o = bench::make_bot(&opp);
                let b: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
                b
            };
            let cfg = MatchConfig { seed, ..Default::default() };
            let mut bots = mk();
            let mut st = match_start(&mut bots, &cfg);
            // first moment at or after t0 where it is our Normal decision next
            let mut t = 15_000 + ((seed.wrapping_mul(7919)) % 45_000) as u32;
            let mut found = false;
            for _ in 0..200 {
                if match_run(&mut bots, &cfg, &mut st, Some(t)).is_some() { break; }
                let ours_next = st.planned[side].is_none() && st.rise_at[side].is_none() && st.ps[side].ready_at >= t
                    && (st.planned[1 - side].map_or(true, |p| p.0 >= st.ps[side].ready_at));
                if ours_next && sw_of(&mut bots[side]).mode == Mode::Normal { found = true; break; }
                t += 250;
            }
            if !found { eprintln!("seed {seed}: no Normal moment"); continue; }
            let t_dec = st.ps[side].ready_at;
            // candidates: a fresh Normal search with the switch's own Normal weights
            let w = sw_of(&mut bots[side]).normal.as_any_mut().and_then(|x| x.downcast_mut::<CcStyleBot>()).unwrap().w.clone();
            let (me_ps, op_ps) = (&st.ps[side], &st.ps[1 - side]);
            let v = View { me: me_ps, opp: op_ps, now: t_dec };
            let mut s = CcSearch::new(v3core::ccsearch::root_from_view(&v), w, seed ^ 0xC0FFEE);
            let mut fails = 0;
            while s.node_count() < 30_000 && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
            let cands = bench::cands::normal_cands(&v, 0, &s, None, nc, 600.0);
            let base_net = (st.ps[side].sent as i64) - (st.ps[side].received as i64) - ((st.ps[1 - side].sent as i64) - (st.ps[1 - side].received as i64));
            for (ci, (mv, _)) in cands.iter().take(nc).enumerate() {
                for r in 0..nr {
                    let mut b2: [Box<dyn Bot>; 2] = [bots[0].box_clone(), bots[1].box_clone()];
                    let inner = std::mem::replace(&mut b2[side], Box::new(CcStyleBot::new(1)));
                    b2[side] = Box::new(ForceFirst { inner, mv: Some(*mv) });
                    let mut s2 = st.clone();
                    s2.reseed = Some((t_dec + 1, seed.wrapping_mul(1_000_003).wrapping_add(r * 7777 + 1)));
                    let c2 = MatchConfig { seed, time_cap_ms: t_dec + cap, ..Default::default() };
                    let res = match_run(&mut b2, &c2, &mut s2, None).unwrap();
                    let o = match res.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 };
                    let net = (s2.ps[side].sent as i64) - (s2.ps[side].received as i64) - ((s2.ps[1 - side].sent as i64) - (s2.ps[1 - side].received as i64)) - base_net;
                    let line = format!("{seed},{side},{t_dec},{ci},{r},{o},{net},{}\n", res.time_ms.saturating_sub(t_dec));
                    out.lock().unwrap().write_all(line.as_bytes()).unwrap();
                }
            }
            eprintln!("seed {seed} done ({} cands)", cands.len().min(nc));
        }));
    }
    for h in hs { h.join().unwrap(); }
}
