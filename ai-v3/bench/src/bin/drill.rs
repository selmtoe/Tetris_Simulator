//! REN stacking drill against an attacking opponent. Our Switch bot is forced to start the 4-wide stack at its
//! first piece and stacks while the opponent (a normal attack bot) keeps sending garbage, so the stack has to read
//! the incoming attack (height stop, fire timing, garbage rising into the stack). The episode ends 1500 ms after
//! the Switch leaves REN mode (REN over, or it never started within 6 pieces), so the last REN attack can land;
//! or when someone dies, or at the time cap.
//! Our start board alternates by seed: even = opening (empty), odd = 2 garbage rows with holes in two different
//! random columns ("穴バラ"). The opponent always starts empty.
//! drill <me> <opp> <episodes> <seed0> <threads> <out.csv>
//! out: seed,kind,fuel,stack_pieces,stop_reason,ren,ren_started,dead_phase,opp_dead_phase,received,sent,pieces,t_end
//!   ren = longest REN (PPT count: 0 = one clear) during REN mode; dead_phase / opp_dead_phase: 0 alive,
//!   1 died while we stacked, 2 during our REN, 3 after it (settle window)
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::switch::{make_switch, Mode, Switch};
use v3core::game::{match_run, match_start, Bot, MatchConfig, View};
use v3core::movegen::Move;

#[derive(Default, Clone, Copy)]
struct Ep { phase: u8, done_at: Option<u32>, ren: i32, ren_started: bool }

/// Our switch plus the episode bookkeeping (phase = 1 stack, 2 REN, 3 after the REN).
struct Watch { sw: Switch, ep: Arc<Mutex<Ep>> }
impl Bot for Watch {
    fn name(&self) -> String { "watch".into() }
    fn reset(&mut self) { self.sw.reset() }
    fn seed_game(&mut self, s: u64) { self.sw.seed_game(s) }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let m = self.sw.choose(v);
        let mut e = self.ep.lock().unwrap();
        match self.sw.mode {
            Mode::Stack | Mode::Normal => if e.phase == 0 { e.phase = 1 },
            Mode::Ren => { e.phase = 2; e.ren = e.ren.max(self.sw.rmax); if self.sw.ren_started { e.ren_started = true; } }
            Mode::Done => if e.done_at.is_none() {
                e.phase = 3; e.done_at = Some(v.now); e.ren = e.ren.max(self.sw.rmax);
                if self.sw.ren_started { e.ren_started = true; }
            },
        }
        m
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let me = a[1].clone();
    // V3_DRILL_PRINTW=1: print the stacker's weights (name=value;...) and exit
    if v3core::cfg::var("V3_DRILL_PRINTW").is_ok() {
        let (mut b, _) = make_switch(&me, 600, 99, Some(0), 20);
        let w = &mut b.stack.w;
        let s: Vec<String> = v3core::cceval::StdW::names().iter().map(|k| format!("{k}={}", *w.named_mut(k).unwrap())).collect();
        println!("{}", s.join(";"));
        return;
    }
    if a.len() < 7 { eprintln!("drill <me> <opp> <episodes> <seed0> <threads> <out.csv>"); std::process::exit(2); }
    let opp = a[2].clone();
    let n: usize = a[3].parse().unwrap();
    let seed0: u64 = a[4].parse().unwrap();
    let threads: usize = a[5].parse().unwrap();
    let out = Arc::new(Mutex::new(std::fs::File::create(&a[6]).unwrap()));
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let next = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, next, out) = (me.clone(), opp.clone(), next.clone(), out.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst);
            if i >= n { break; }
            let seed = seed0 + i as u64;
            let kind = (seed % 2) as u32;
            let (sw, info) = make_switch(&me, 600, 99, Some(0), max_h);
            let ep = Arc::new(Mutex::new(Ep::default()));
            let w = Watch { sw, ep: ep.clone() };
            let mut bots: [Box<dyn Bot>; 2] = [Box::new(w), bench::make_bot(&opp)];
            let cfg = MatchConfig { seed, ..Default::default() };
            let mut st = match_start(&mut bots, &cfg);
            if kind == 1 {
                let mut r = v3core::game::Rng::new(seed ^ 0xc4ee5e);
                let h1 = r.below(10) as u8;
                let mut h2 = r.below(9) as u8; if h2 >= h1 { h2 += 1; }
                st.ps[0].board.rise(&[h1, h2]);
                st.ps[0].gmask = 0b11;
            }
            let mut t = 100u32;
            let mut t_end = cfg.time_cap_ms;
            loop {
                let ended = match_run(&mut bots, &cfg, &mut st, Some(t)).is_some();
                let e = *ep.lock().unwrap();
                if ended { t_end = t_end.min(t); break; }
                if let Some(d) = e.done_at { if t >= d + 1500 { t_end = t; break; } }
                if t >= cfg.time_cap_ms { break; }
                t += 100;
            }
            let e = *ep.lock().unwrap();
            let p = &st.ps;
            let ph = |alive: bool| if alive { 0 } else { e.phase.max(1) };
            let i = info.lock().unwrap();
            let line = format!("{seed},{kind},{},{},{},{},{},{},{},{},{},{},{t_end}\n", i.fuel_reached, i.stack_pieces, i.stop_reason,
                               e.ren.max(0), e.ren_started as u8, ph(p[0].alive), ph(p[1].alive), p[0].received, p[0].sent, p[0].pieces);
            out.lock().unwrap().write_all(line.as_bytes()).unwrap();
        }));
    }
    for h in hs { h.join().unwrap(); }
}
