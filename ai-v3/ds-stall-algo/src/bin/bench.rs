use std::time::Instant;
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
}

fn main() {
    let rules = StallRules::default();
    let mut rng = Rng::new(0xbe7c_2026);
    let n_cases: u32 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(200);
    let mut times: Vec<f64> = Vec::with_capacity(n_cases as usize);
    let mut max_locks: Vec<u32> = Vec::with_capacity(n_cases as usize);
    let mut total_routes = 0usize;
    for case in 0..n_cases {
        let p = ALL_PIECES[(case as usize) % 7];
        let hold = if case % 2 == 1 {
            let mut h = ALL_PIECES[rng.below(7) as usize];
            while h == p { h = ALL_PIECES[rng.below(7) as usize]; }
            Some(h)
        } else { None };
        let mut b = Board::default();
        let h = rng.below(16) as usize;
        for y in 0..h {
            let mut row = (rng.next_u64() as u16) & v3core::board::FULL;
            if row == v3core::board::FULL { row &= !(1 << rng.below(10)); }
            if rng.below(2) == 0 {
                row = v3core::board::FULL;
                row &= !(1 << rng.below(10));
            }
            b.rows[y] = row;
        }
        let t0 = Instant::now();
        let routes = stall_routes(&b, p, hold, None, &rules);
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
        total_routes += routes.len();
        max_locks.push(routes.iter().map(|r| r.lock_at_ms).max().unwrap_or(0));
    }
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let avg = times.iter().sum::<f64>() / times.len() as f64;
    let p50 = sorted[sorted.len() / 2];
    let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
    let worst = *sorted.last().unwrap();
    println!("rules: {:?}", rules);
    println!("cases {} routes {} avg {:.2} ms p50 {:.2} ms p95 {:.2} ms worst {:.2} ms",
        n_cases, total_routes, avg, p50, p95, worst);
    let mut ml = max_locks.clone();
    ml.sort_unstable();
    println!("max stall per case: min {} ms median {} ms max {} ms",
        ml.first().copied().unwrap_or(0), ml[ml.len() / 2], ml.last().copied().unwrap_or(0));
    // empty board max stall times for reference
    let e = Board::default();
    for &p in ALL_PIECES.iter() {
        let t0 = Instant::now();
        let rs = stall_routes(&e, p, None, None, &rules);
        let mx = rs.iter().map(|r| r.lock_at_ms).max().unwrap_or(0);
        println!("empty {:?}: routes {} max_lock {} ms ({:.2} ms)",
            p, rs.len(), mx, t0.elapsed().as_secs_f64() * 1000.0);
    }
}
