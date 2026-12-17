//! Fixed-seed self-play move hash for the opponent-forecast cache change.
//! `fcache_check [games] [time_cap_ms] [seed0]` (defaults 20 30000 1).
//! Run with the production env from `runs/long1/env.sh`; prints every game's result,
//! the forecast search count, and one FNV-1a hash of all moves.
use std::sync::{Arc, Mutex};
use v3core::game::{run_match, Bot, MatchConfig, View};
use v3core::movegen::Move;

struct Rec {
    inner: bench::switch::Switch,
    h: Arc<Mutex<u64>>,
    side: u8,
    game: u32,
}

fn mix(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= b as u64;
        *h = h.wrapping_mul(1099511628211);
    }
}

impl Bot for Rec {
    fn name(&self) -> String { self.inner.name() }
    fn reset(&mut self) { self.inner.reset(); }
    fn seed_game(&mut self, s: u64) { self.inner.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let m = self.inner.choose(v);
        let mut h = self.h.lock().unwrap();
        mix(&mut *h, &self.game.to_le_bytes());
        mix(&mut *h, &[self.side]);
        mix(&mut *h, &v.now.to_le_bytes());
        match &m {
            Some(m) => {
                mix(&mut *h, &[1]);
                mix(&mut *h, &[m.pl.piece as u8, m.pl.rot, m.pl.x as u8, m.pl.y as u8, m.pl.spin as u8, m.hold as u8]);
                mix(&mut *h, &[m.inputs, m.soft_rows]);
                mix(&mut *h, &m.time_ms.to_le_bytes());
            }
            None => mix(&mut *h, &[0]),
        }
        m
    }
}

fn make_switch() -> bench::switch::Switch {
    let me = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20";
    bench::switch::make_switch(me, 600, 99, None, 20).0
}

/// Load the `V3_*` settings from `runs/long1/env.sh` into the in-process cfg (same values as the shell env).
fn load_production_env() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../runs/long1/env.sh");
    let text = std::fs::read_to_string(path).expect("runs/long1/env.sh");
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        for tok in line.split_whitespace() {
            let Some((k, v)) = tok.split_once('=') else { continue };
            if !k.starts_with("V3_") { continue; }
            let v = v.trim_matches('"');
            v3core::cfg::set(k, Some(v));
        }
    }
}

fn main() {
    load_production_env();
    let a: Vec<String> = std::env::args().collect();
    let games: u32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(20);
    let cap: u32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(30_000);
    let seed0: u64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(1);
    let hash = Arc::new(Mutex::new(0xcbf29ce484222325u64));
    let mut total_searches = 0u64;
    for g in 0..games {
        let seed = seed0 + g as u64;
        bench::switch::fc_searches_reset();
        let mut bots: [Box<dyn Bot>; 2] = [
            Box::new(Rec { inner: make_switch(), h: hash.clone(), side: 0, game: g }),
            Box::new(Rec { inner: make_switch(), h: hash.clone(), side: 1, game: g }),
        ];
        let r = run_match(&mut bots, &MatchConfig { seed, time_cap_ms: cap, start: bench::start_for(seed), ..Default::default() });
        let s = bench::switch::fc_searches();
        total_searches += s;
        mix(&mut *hash.lock().unwrap(), &r.time_ms.to_le_bytes());
        mix(&mut *hash.lock().unwrap(), &r.pieces[0].to_le_bytes());
        mix(&mut *hash.lock().unwrap(), &r.pieces[1].to_le_bytes());
        println!("g{g} seed{seed} winner={:?} t={} pieces={:?} sent={:?} maxren={:?} fc_searches={s}", r.winner, r.time_ms, r.pieces, r.sent, r.max_ren);
    }
    let h = *hash.lock().unwrap();
    println!("games={games} cap={cap} seed0={seed0} moves_hash={h:016x} ({h}) fc_searches={total_searches} avg={:.2}", total_searches as f64 / games.max(1) as f64);
}
