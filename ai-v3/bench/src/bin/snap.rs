//! snap <me> <opp> <stack_k> <seed> <side> <t> <force,list|-> : the oracle game (forced stack starts) up to the
//! first move asked at time >= t; prints both players (side first): JSON lines {board:[rows bottom-up], cur, queue, hold, pending, incoming, b2b, ren}
use bench::make_bot;
use bench::switch::make_switch;
use v3core::game::{match_run, match_start, Bot, MatchConfig, PlayerState};

fn js(p: &PlayerState) -> String {
    let rows: Vec<String> = p.board.rows[..24].iter().map(|r| r.to_string()).collect();
    let q: Vec<String> = p.queue.iter().map(|x| format!("\"{:?}\"", x)).collect();
    let inc: u32 = p.incoming.iter().map(|g| g.lines).sum();
    format!("{{\"board\":[{}],\"cur\":\"{:?}\",\"queue\":[{}],\"hold\":{},\"pending\":{},\"incoming\":{},\"b2b\":{},\"ren\":{}}}",
        rows.join(","), p.current, q.join(","), p.hold.map_or("null".to_string(), |h| format!("\"{:?}\"", h)), p.pending, inc, p.b2b, p.ren)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (me, opp) = (&a[1], &a[2]);
    let k: i32 = a[3].parse().unwrap();
    let seed: u64 = a[4].parse().unwrap();
    let side: usize = a[5].parse().unwrap();
    let t: u32 = a[6].parse().unwrap();
    let force: Vec<u32> = if a[7] == "-" { vec![] } else { a[7].split(',').map(|x| x.parse().unwrap()).collect() };
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let (mut sw, _) = make_switch(me, k, 99, None, max_h);
    sw.force = force;
    let o = make_bot(opp);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
    let cfg = MatchConfig { seed, ..Default::default() };
    let mut st = match_start(&mut bots, &cfg);
    assert!(match_run(&mut bots, &cfg, &mut st, Some(t)).is_none());
    println!("{}", js(&st.ps[side]));
    println!("{}", js(&st.ps[1 - side]));
}
