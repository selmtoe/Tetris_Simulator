//! postfork <me> <opp> <seed> <side> <t> <futures> <win_ms> <nodes,list> : plays the game (production Switch, env as
//! usual) up to the first move at time >= t, then for each normal-play node budget in the list replays `futures`
//! continuations (pieces after t redrawn, the same futures for every budget) up to t + win_ms with our normal
//! play set to that budget. Prints, per budget, losses / wins / draws and the mean attack diff from t.
use bench::make_bot;
use bench::switch::{make_switch, Switch};
use v3core::ccsearch::CcStyleBot;
use v3core::game::{match_run, match_start, Bot, MatchConfig};
fn sw_of(b: &mut Box<dyn Bot>) -> &mut Switch { b.as_any_mut().and_then(|a| a.downcast_mut::<Switch>()).expect("switch") }
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (me, opp) = (&a[1], &a[2]);
    let seed: u64 = a[3].parse().unwrap(); let side: usize = a[4].parse().unwrap(); let t: u32 = a[5].parse().unwrap();
    let fut: u64 = a[6].parse().unwrap(); let win: u32 = a[7].parse().unwrap();
    let budgets: Vec<usize> = a[8].split(',').map(|x| x.parse().unwrap()).collect();
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let (sw, _) = make_switch(me, 600, 99, None, max_h);
    let o = make_bot(opp);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
    let cfg = MatchConfig { seed, ..Default::default() };
    let mut st = match_start(&mut bots, &cfg);
    assert!(match_run(&mut bots, &cfg, &mut st, Some(t)).is_none(), "game ended before t");
    let (a0, o0) = (st.ps[side].attack_total as i64, st.ps[1 - side].attack_total as i64);
    for &nb in &budgets {
        let res: Vec<(i32, i64)> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..fut).map(|f| {
                let mut b: [Box<dyn Bot>; 2] = [bots[0].box_clone(), bots[1].box_clone()];
                let mut s = st.clone();
                sc.spawn(move || {
                    if let Some(c) = sw_of(&mut b[side]).normal.as_any_mut().and_then(|x| x.downcast_mut::<CcStyleBot>()) { c.nodes = nb; }
                    s.reseed = Some((t, 0xABCD_0000 + f * 7919));
                    let mut c = MatchConfig { seed, ..Default::default() }; c.time_cap_ms = t + win;
                    let r = match_run(&mut b, &c, &mut s, None).unwrap();
                    let o = match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 };
                    (o, (s.ps[side].attack_total as i64 - a0) - (s.ps[1 - side].attack_total as i64 - o0))
                })
            }).collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let l = res.iter().filter(|r| r.0 == -1).count(); let w = res.iter().filter(|r| r.0 == 1).count();
        println!("seed {seed} side {side} t {t} nodes {nb}: L {l} W {w} D {} atkdiff {:.1}", res.len() - l - w, res.iter().map(|r| r.1).sum::<i64>() as f64 / res.len() as f64);
    }
}
