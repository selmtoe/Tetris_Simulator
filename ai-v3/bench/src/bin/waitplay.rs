//! WAIT-THEORY step 6 check: Switch vs Switch where side 0 picks wait candidates at random (and random answers when
//! woken). Checks that waits run end to end: plans are valid, wakes happen, games finish. Not a strength test.
//! Usage: waitplay <games> [seed0]
use bench::switch::{make_switch, Cand, Mode, ModeAt, ModeChooser};
use std::sync::{Arc, Mutex};
use v3core::encode::WaitKind;
use v3core::game::{run_match, Bot, MatchConfig, Rng, View};

#[derive(Default, Debug, Clone)]
struct Stats { decisions: u32, offered_w: u32, picked_w: u32, wake_turns: u32, wake_keep: u32, wake_lock: u32, kinds: [u32; 5] }

struct RandWait { rng: Rng, st: Arc<Mutex<Stats>>, last_n: Option<u32> }
impl ModeChooser for RandWait {
    fn choose_mode(&mut self, _v: &View, _at: ModeAt, _n: u32, rule: Mode) -> Mode { rule }
    fn wants_candidates(&self) -> bool { true }
    fn choose_candidate(&mut self, _v: &View, _tools: &v3core::encode::Tools, n: u32, cands: &[Cand], _rule: usize) -> Option<usize> {
        let mut st = self.st.lock().unwrap();
        let waits: Vec<usize> = (0..cands.len()).filter(|&i| cands[i].1.plan.is_some()).collect();
        let woken = self.last_n == Some(n);
        self.last_n = Some(n);
        if woken { st.wake_turns += 1; } else { st.decisions += 1; }
        st.offered_w += waits.len() as u32;
        for &i in &waits { st.kinds[cands[i].1.wait as usize] += 1; }
        if waits.is_empty() || !self.rng.chance(if woken { 0.5 } else { 0.3 }) {
            if woken { st.wake_lock += 1; }
            return Some(0);
        }
        let i = waits[self.rng.below(waits.len() as u32) as usize];
        if std::env::var("WP_DBG").is_ok() { let p = cands[i].1.plan.as_ref().unwrap(); eprintln!("n{n} woken {woken} now {} pick {:?} t_b {} lt {} dl {} L {}", _v.now, cands[i].1.wait, p.t_b, p.lt, p.deadline, p.mv.time_ms); }
        if woken { st.wake_keep += 1; } else { st.picked_w += 1; }
        let _ = WaitKind::None;
        Some(i)
    }
    fn box_clone(&self) -> Box<dyn ModeChooser> { Box::new(RandWait { rng: self.rng.clone(), st: self.st.clone(), last_n: self.last_n }) }
}

struct Logged { sw: bench::switch::Switch }
impl Bot for Logged {
    fn name(&self) -> String { "logged".into() }
    fn choose(&mut self, v: &View) -> Option<v3core::movegen::Move> { self.sw.choose(v) }
    fn choose_action(&mut self, v: &View) -> Option<v3core::game::Action> {
        let a = self.sw.choose_action(v);
        if std::env::var("WP_DBG").is_ok() { eprintln!("TURN now {} -> {}", v.now, desc(&a)); }
        a
    }
    fn on_wake(&mut self, v: &View, w: &v3core::game::WakeInfo) -> v3core::game::Action {
        let a = self.sw.on_wake(v, w);
        if std::env::var("WP_DBG").is_ok() { eprintln!("WAKE now {} (lock {} rose {} conf {}) plan lt {} -> {}", v.now, w.opp_locked, w.opp_rose, w.confirmed, w.plan.lt, desc(&Some(a.clone()))); }
        a
    }
    fn reset(&mut self) { self.sw.reset(); }
    fn seed_game(&mut self, s: u64) { self.sw.seed_game(s); }
}
fn desc(a: &Option<v3core::game::Action>) -> String {
    match a { None => "none".into(), Some(v3core::game::Action::Lock { mv, lt, .. }) => format!("lock {:?} x{} y{} at {lt}", mv.pl.piece, mv.pl.x, mv.pl.y),
              Some(v3core::game::Action::Wait(p)) => format!("WAIT {:?} x{} y{} t_b {} lt {}", p.mv.pl.piece, p.mv.pl.x, p.mv.pl.y, p.t_b, p.lt) }
}

fn main() {
    let av: Vec<String> = std::env::args().collect();
    let games: u64 = av.get(1).and_then(|x| x.parse().ok()).unwrap_or(4);
    let seed0: u64 = av.get(2).and_then(|x| x.parse().ok()).unwrap_or(1);
    let spec = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20";
    let st = Arc::new(Mutex::new(Stats::default()));
    let mut res = [0u32; 3];
    let t0 = std::time::Instant::now();
    for g in 0..games {
        let (mut a, _) = make_switch(spec, 600, 99, None, 20);
        a.chooser = Some(Box::new(RandWait { rng: Rng::new(seed0 + g), st: st.clone(), last_n: None }));
        let (b, _) = make_switch(spec, 600, 99, None, 20);
        let mut bots: [Box<dyn Bot>; 2] = [Box::new(Logged { sw: a }), Box::new(b)];
        let r = run_match(&mut bots, &MatchConfig { seed: seed0 + g, time_cap_ms: 90_000, ..Default::default() });
        res[r.winner.unwrap_or(2)] += 1;
        println!("game {g}: winner {:?} t {} pieces {:?} sent {:?} recv {:?} left {:?}", r.winner, r.time_ms, r.pieces, r.sent, r.received, r.left_end);
    }
    println!("results (side0 wins, side1 wins, draws) {res:?}  {:.1}s", t0.elapsed().as_secs_f64());
    println!("{:?}", st.lock().unwrap());
    println!("{}", bench::waitcand::times_report());
}
