//! Tiny pool check: plays 2 short games of production (`pool:prod`) against every pool member and prints
//! W/D/L and attack per minute, plus the behaviour each member is named for (opening REN time, PCs).
//! Usage: poolcheck [cap_ms] [seed0] [seed1] [member ...]
use std::sync::{Arc, Mutex};
use v3core::game::{run_match, Bot, MatchConfig, View};
use v3core::movegen::Move;
use bench::pool::MEMBERS;
use bench::switch::{Mode, Switch};
use v3core::game::apply_move;

#[derive(Default)]
struct Obs {
    first_ren_mode: Option<u32>,
    first_ren_clear: Option<u32>,
    pc_seen: u32,
}

struct Probe { inner: Box<dyn Bot>, obs: Arc<Mutex<Obs>> }

impl Bot for Probe {
    fn name(&self) -> String { format!("probe({})", self.inner.name()) }
    fn reset(&mut self) { self.inner.reset(); }
    fn seed_game(&mut self, s: u64) { self.inner.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let m = self.inner.choose(v);
        let mut o = self.obs.lock().unwrap();
        if o.first_ren_mode.is_none() {
            if let Some(sw) = self.inner.as_any_mut().and_then(|a| a.downcast_mut::<Switch>()) {
                if matches!(sw.mode, Mode::Ren) { o.first_ren_mode = Some(v.now); }
            }
        }
        if o.first_ren_clear.is_none() && v.me.ren >= 1 { o.first_ren_clear = Some(v.now); }
        if v.me.pieces > 0 && v.me.board.height_max() == 0 { o.pc_seen += 1; }
        m
    }
}

/// An "easy opening": one row with a 4-cell gap and an I piece, so the PC planner has a 1-piece PC.
fn easy_pc_probe() -> bool {
    let mut me = v3core::game::PlayerState::new(7, 5);
    me.board.rows[0] = 0x3ff ^ 0b0111100000;
    me.current = v3core::piece::Piece::I;
    let op = v3core::game::PlayerState::new(8, 5);
    let mut bot = bench::make_bot("pool:pc");
    let m = bot.choose(&View { me: &me, opp: &op, now: 0 });
    match m {
        Some(m) => { let mut after = me.clone(); apply_move(&mut after, &m, 0); after.board.height_max() == 0 }
        None => false,
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let cap_ms: u32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(20_000);
    let seeds: Vec<u64> = vec![
        a.get(2).and_then(|s| s.parse().ok()).unwrap_or(1001),
        a.get(3).and_then(|s| s.parse().ok()).unwrap_or(1002),
    ];
    let only: Vec<String> = a.iter().skip(4).map(|s| s.trim_start_matches("pool:").to_string()).collect();
    println!("poolcheck: 2 games x {} ms, seeds {:?} (W/D/L from production's side; prod/min vs opponent/member attack/min)", cap_ms, seeds);
    println!("{:<14} {:>5} {:>10} {:>10} {:>7} {:>6} {:>4} {:>8} {:>8}", "member", "W/D/L", "prod/min", "opp/min", "maxREN", "tspins", "PCs", "firstREN", "renClr");
    let mut failures: Vec<String> = Vec::new();
    for &name in &MEMBERS {
        if !only.is_empty() && !only.iter().any(|x| x == name) { continue; }
        let (mut w, mut d, mut l) = (0u32, 0u32, 0u32);
        let mut atk_prod = 0.0f64; let mut atk_mem = 0.0f64;
        let mut max_ren = -1i32; let mut tspins = 0u32; let mut pc_seen = 0u32;
        let mut first_ren: Option<u32> = None; let mut first_clr: Option<u32> = None;
        for (g, &seed) in seeds.iter().enumerate() {
            let prod_side = g % 2;
            let mem_side = 1 - prod_side;
            let obs = Arc::new(Mutex::new(Obs::default()));
            let prod = Probe { inner: bench::make_bot("pool:prod"), obs: Arc::new(Mutex::new(Obs::default())) };
            let mem = Probe { inner: bench::make_bot(&format!("pool:{name}")), obs: obs.clone() };
            let mut bots: [Box<dyn Bot>; 2] = if prod_side == 0 { [Box::new(prod), Box::new(mem)] } else { [Box::new(mem), Box::new(prod)] };
            let r = run_match(&mut bots, &MatchConfig { seed, time_cap_ms: cap_ms, start: bench::start_for(seed), ..Default::default() });
            match r.winner {
                Some(side) if side == prod_side => w += 1,
                Some(_) => l += 1,
                None => d += 1,
            }
            let min = (r.time_ms.max(1) as f64) / 60_000.0;
            atk_prod += r.attack[prod_side] as f64 / min;
            atk_mem += r.attack[mem_side] as f64 / min;
            max_ren = max_ren.max(r.max_ren[mem_side]);
            tspins += r.tspins[mem_side];
            let o = obs.lock().unwrap();
            pc_seen += o.pc_seen;
            if let Some(t) = o.first_ren_mode { first_ren = Some(first_ren.map_or(t, |x| x.min(t))); }
            if let Some(t) = o.first_ren_clear { first_clr = Some(first_clr.map_or(t, |x| x.min(t))); }
        }
        let n = seeds.len() as f64;
        let fr = first_ren.map_or("-".to_string(), |t| format!("{:.1}s", t as f64 / 1000.0));
        let fc = first_clr.map_or("-".to_string(), |t| format!("{:.1}s", t as f64 / 1000.0));
        println!("{:<14} {:>2}/{}/{} {:>10.1} {:>10.1} {:>7} {:>6} {:>4} {:>8} {:>8}",
                 format!("pool:{name}"), w, d, l, atk_prod / n, atk_mem / n, max_ren, tspins, pc_seen, fr, fc);
        if name == "openren" {
            match first_ren {
                Some(t) if t <= 15_000 => {}
                Some(t) => failures.push(format!("openren first REN at {t} ms > 15000 ms")),
                None => failures.push("openren never entered REN mode".into()),
            }
        }
    }
    let pc_ok = easy_pc_probe();
    println!("easy PC probe: pool:pc completes a 1-piece perfect clear on a 1-row 4-cell-gap opening: {}", if pc_ok { "ok" } else { "FAIL" });
    if !pc_ok { failures.push("pc bot did not take the easy 1-line PC".into()); }
    if !failures.is_empty() {
        for f in &failures { eprintln!("FAIL: {f}"); }
        std::process::exit(1);
    }
    println!("ok: openren starts a REN within 15 s; pc bot takes the easy opening PC");
}
