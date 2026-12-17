//! Speed measurements for wake.rs: state_at, finish_from (all targets and one target), lock_by.
use std::time::Instant;
use stall_algo::wake::*;
use stall_algo::*;
use v3core::board::Board;
use v3core::piece::ALL_PIECES;

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Rng { Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03) }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u32) -> u32 { (self.next_u64() % n as u64) as u32 }
    fn f64(&mut self) -> f64 { (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64 }
}

fn random_board(rng: &mut Rng) -> Board {
    let mut b = Board::default();
    let h = rng.below(16) as usize;
    for y in 0..h {
        let mut row = (rng.next_u64() as u16) & v3core::board::FULL;
        if row == v3core::board::FULL { row &= !(1 << rng.below(10)); }
        if rng.below(2) == 0 {
            row = v3core::board::FULL;
            let holes = 1 + rng.below(2);
            for _ in 0..holes { row &= !(1 << rng.below(10)); }
        }
        b.rows[y] = row;
    }
    b
}

fn stats(name: &str, mut v: Vec<f64>) -> (f64, f64, f64) {
    if v.is_empty() {
        println!("{name}: no samples");
        return (0.0, 0.0, 0.0);
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = v[v.len() / 2];
    let p99 = v[((v.len() * 99 + 99) / 100).min(v.len()) - 1];
    let max = *v.last().unwrap();
    let avg = v.iter().sum::<f64>() / v.len() as f64;
    println!("{name}: n={} median {:.3} ms p99 {:.3} ms max {:.3} ms avg {:.3} ms", v.len(), med, p99, max, avg);
    (med, p99, max)
}

fn main() {
    let rules = StallRules::default();
    let n_cases: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(100);
    let cap: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(FINISH_STATE_CAP);
    let mut rng = Rng::new(0x77a4e_2026);
    let mut t_state = Vec::new();
    let mut t_fin_all = Vec::new();
    let mut t_fin_one = Vec::new();
    let mut t_lock = Vec::new();
    let mut lock_some = 0usize;
    let mut all_targets = 0usize;
    let mut all_found = 0usize;
    let mut all_capped = 0usize;
    let mut one_capped = 0usize;
    let mut states_all = Vec::new();
    let mut states_one = Vec::new();
    for case in 0..n_cases {
        let p = ALL_PIECES[case % 7];
        let (hold, next) = match case % 3 {
            0 => (None, None),
            1 => {
                let mut h = ALL_PIECES[rng.below(7) as usize];
                while h == p { h = ALL_PIECES[rng.below(7) as usize]; }
                (Some(h), None)
            }
            _ => {
                let mut nx = ALL_PIECES[rng.below(7) as usize];
                while nx == p { nx = ALL_PIECES[rng.below(7) as usize]; }
                (None, Some(nx))
            }
        };
        let b = random_board(&mut rng);
        let routes = stall_routes(&b, p, hold, next, &rules);
        if routes.is_empty() { continue; }
        let r = routes.iter().max_by_key(|r| r.lock_at_ms).unwrap();
        let lock_frame = frame_at(&rules, r.lock_at_ms);
        let frac = 0.2 + 0.6 * rng.f64();
        let t = tau_s(&rules, ((lock_frame as f64 * frac) as u32).max(1));
        let Some(now) = state_at(&b, p, hold, next, r, t, &rules).unwrap() else { continue };

        // state_at (repeat several times to get a time per call)
        let t0 = Instant::now();
        let calls = 5;
        for _ in 0..calls {
            let _ = state_at(&b, p, hold, next, r, t, &rules).unwrap();
        }
        t_state.push(t0.elapsed().as_secs_f64() * 1000.0 / calls as f64);

        let targets_one = [(r.placement, r.used_hold)];
        let t0 = Instant::now();
        let (res_one, st_one, cap_one) =
            finish_from_stats(&b, p, hold, next, r, &now, &targets_one, None, &rules, cap);
        t_fin_one.push(t0.elapsed().as_secs_f64() * 1000.0);
        states_one.push(st_one);
        if cap_one { one_capped += 1; }
        assert!(res_one.contains_key(&(place_key(&r.placement), r.used_hold)));

        let targets_all: Vec<(Placement, bool)> = routes.iter().map(|r| (r.placement, r.used_hold)).collect();
        all_targets += targets_all.len();
        let t0 = Instant::now();
        let (res_all, st_all, cap_all) =
            finish_from_stats(&b, p, hold, next, r, &now, &targets_all, None, &rules, cap);
        t_fin_all.push(t0.elapsed().as_secs_f64() * 1000.0);
        states_all.push(st_all);
        if cap_all { all_capped += 1; }
        all_found += res_all.len();

        // lock_by: a deadline before the original lock (and sometimes after it)
        let delta = if case % 5 == 0 {
            r.lock_at_ms
        } else {
            let df = frame_at(&rules, r.lock_at_ms).saturating_sub(1);
            let f_d = (df as f64 * (0.5 + 0.45 * rng.f64())) as u32;
            tau_e(&rules, f_d.max(1))
        };
        let now_ms = if delta / 3 < t { delta / 3 } else { t };
        let t0 = Instant::now();
        let lb = lock_by(&b, p, hold, next, r, delta, now_ms, &rules);
        t_lock.push(t0.elapsed().as_secs_f64() * 1000.0);
        if let Some((t_b, lt, jr)) = lb {
            lock_some += 1;
            assert!(lt <= delta && t_b <= lt);
            let (pl, t2) = simulate(&b, p, hold, &jr, &rules).unwrap();
            assert_eq!(place_key(&pl), place_key(&r.placement));
            assert_eq!(t2, lt);
        }
    }
    println!("cases {n_cases}, rules frame_ms {} lock_ms {} gravity_ms {}", rules.frame_ms, rules.lock_ms, rules.gravity_ms);
    stats("state_at per call", t_state);
    stats("finish_from all targets", t_fin_all);
    stats("finish_from one target", t_fin_one);
    stats("lock_by per call", t_lock);
    println!("cap {cap}: finish_from one-target capped {one_capped}/{n_cases} (avg states {:.0}), all-targets capped {all_capped}/{n_cases} (avg states {:.0})",
        states_one.iter().sum::<usize>() as f64 / states_one.len().max(1) as f64,
        states_all.iter().sum::<usize>() as f64 / states_all.len().max(1) as f64);
    println!("lock_by Some {lock_some}/{n_cases}; all-targets results {all_found} of {all_targets} requested (incl. duplicates)");
}
