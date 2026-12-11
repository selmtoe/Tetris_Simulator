//! REN stacking drill: solo episodes (no opponent, no incoming garbage). The Switch bot is forced to start the
//! 4-wide stack at the first piece, stacks until its stop rule (height cap V3_MAXH), then the REN executor fires;
//! the episode ends when that REN ends (or no REN starts within 12 pieces, or the bot dies / gives up).
//! Start boards alternate by seed: even = opening (empty board), odd = 2 garbage rows with holes in two
//! different random columns ("穴バラ").
//! drill <me> <episodes> <seed0> <threads> <out.csv>
//! out: seed,kind,fuel,stack_pieces,stop_reason,maxren,ren_attack,dead,pieces
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use v3core::game::{apply_move, Bot, PlayerState, Rng, View};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 6 { eprintln!("drill <me> <episodes> <seed0> <threads> <out.csv>"); std::process::exit(2); }
    let me = a[1].clone();
    // V3_DRILL_PRINTW=1: print the stacker's weights (name=value;...) and exit
    if v3core::cfg::var("V3_DRILL_PRINTW").is_ok() {
        let (mut b, _) = bench::switch::make_switch(&me, 600, 99, Some(0), 20);
        let w = &mut b.stack.w;
        let s: Vec<String> = v3core::cceval::StdW::names().iter().map(|k| format!("{k}={}", *w.named_mut(k).unwrap())).collect();
        println!("{}", s.join(";"));
        return;
    }
    let n: usize = a[2].parse().unwrap();
    let seed0: u64 = a[3].parse().unwrap();
    let threads: usize = a[4].parse().unwrap();
    let out = Arc::new(Mutex::new(std::fs::File::create(&a[5]).unwrap()));
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let next = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, next, out) = (me.clone(), next.clone(), out.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst);
            if i >= n { break; }
            let seed = seed0 + i as u64;
            let kind = (seed % 2) as u32;
            let (mut bot, info) = bench::switch::make_switch(&me, 600, 99, Some(0), max_h);
            bot.seed_game(seed);
            let mut st = PlayerState::new(seed, 5);
            let opp = PlayerState::new(seed ^ 0x0dd, 5);
            if kind == 1 {
                let mut r = Rng::new(seed ^ 0xc4ee5e);
                let h1 = r.below(10) as u8;
                let mut h2 = r.below(9) as u8; if h2 >= h1 { h2 += 1; }
                st.board.rise(&[h1, h2]);
                st.gmask = 0b11;
            }
            let (mut t, mut ren_seen, mut since_stack_end, mut ren_attack) = (0u32, false, 0u32, 0u32);
            let mut dead = false;
            for _ in 0..200 {
                let mv = { let v = View { me: &st, opp: &opp, now: t }; bot.choose(&v) };
                let Some(mv) = mv else { dead = true; break };
                let (ci, tl) = apply_move(&mut st, &mv, t);
                t = tl;
                if !st.alive { dead = true; break; }
                if st.ren >= 1 { ren_seen = true; ren_attack += ci.attack; }
                else if ren_seen { break; }
                let stop = info.lock().unwrap().stop_reason;
                if stop != 0 && !ren_seen { since_stack_end += 1; if since_stack_end > 12 { break; } }
            }
            let i = info.lock().unwrap();
            let line = format!("{seed},{kind},{},{},{},{},{ren_attack},{},{}\n", i.fuel_reached, i.stack_pieces, i.stop_reason, st.max_ren.max(0), dead as u8, st.pieces);
            out.lock().unwrap().write_all(line.as_bytes()).unwrap();
        }));
    }
    for h in hs { h.join().unwrap(); }
}
