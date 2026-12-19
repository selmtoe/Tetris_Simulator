//! SPSA tuning of the own search's evaluation weights by head-to-head self-play.
//! tune <out_dir> <iterations> <pairs_per_iter> <threads> <nodes_k> [theta.json]
//! Each iteration: delta = random ±1 per parameter; theta+ = theta + c*delta, theta- = theta - c*delta;
//! play `pairs` seed-paired games (each seed twice with sides swapped);
//! fitness f = 30*(wins+ - wins-) + (attack+ - attack-) per game; theta += a * f / (2c) * delta.
//! Every 10 iterations theta plays 16 games vs Cold Clear (20k) and the result is logged.
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use v3core::cceval::StdW;
use v3core::ccsearch::CcStyleBot;
use v3core::game::{run_match, Bot, MatchConfig, Rng};

const NAMES: [&str; 26] = ["back_to_back", "bumpiness", "bumpiness_sq", "row_transitions", "height", "top_half", "top_quarter",
    "jeopardy", "cavity_cells", "overhang_cells", "covered_cells", "tslot1", "tslot2", "tslot3", "well_depth",
    "b2b_clear", "clear4", "tspin2", "tspin3", "combo_garbage", "wasted_t", "st_hf", "st_intrude", "st_seed3", "kill", "ren_root"];

fn to_w(t: &[f64]) -> StdW {
    let mut w = StdW::default();
    let g = |i: usize| t[i].round() as i32;
    w.back_to_back = g(0); w.bumpiness = g(1); w.bumpiness_sq = g(2); w.row_transitions = g(3); w.height = g(4);
    w.top_half = g(5); w.top_quarter = g(6); w.jeopardy = g(7); w.cavity_cells = g(8); w.overhang_cells = g(9);
    w.covered_cells = g(10); w.tslot[1] = g(11); w.tslot[2] = g(12); w.tslot[3] = g(13); w.well_depth = g(14);
    w.b2b_clear = g(15); w.clear[4] = g(16); w.tspin[2] = g(17); w.tspin[3] = g(18); w.combo_garbage = g(19);
    w.wasted_t = g(20); w.st_hf = g(21); w.st_intrude = g(22); w.st_seed3 = g(23); w.kill = g(24); w.ren_root = g(25);
    w
}
fn default_theta() -> Vec<f64> {
    let w = StdW::default();
    vec![w.back_to_back, w.bumpiness, w.bumpiness_sq, w.row_transitions, w.height, w.top_half, w.top_quarter, w.jeopardy,
         w.cavity_cells, w.overhang_cells, w.covered_cells, w.tslot[1], w.tslot[2], w.tslot[3], w.well_depth, w.b2b_clear,
         w.clear[4], w.tspin[2], w.tspin[3], w.combo_garbage, w.wasted_t, 0, 0, 0, 0, 0].into_iter().map(|v| v as f64).collect()
}

struct Job { a: StdW, b: Option<StdW>, cc: bool, seed: u64, swap: bool }

fn play(job: &Job, nodes: usize) -> (i32, i32, u32, u32) {
    let mut ba = CcStyleBot::new(nodes); ba.w = job.a.clone(); ba.seed = job.seed * 7 + 1;
    let bb: Box<dyn Bot> = if job.cc {
        #[cfg(feature = "cc")]
        { Box::new(ccbridge::CcBot::new(20_000)) }
        #[cfg(not(feature = "cc"))]
        { panic!("tune: Cold Clear baseline requested without the `cc` feature") }
    } else {
        let mut b = CcStyleBot::new(nodes); b.w = job.b.clone().unwrap(); b.seed = job.seed * 7 + 2; Box::new(b) };
    let mut bots: [Box<dyn Bot>; 2] = if job.swap { [bb, Box::new(ba)] } else { [Box::new(ba), bb] };
    let cfg = MatchConfig { seed: job.seed, time_cap_ms: 120_000, ..Default::default() };
    let r = run_match(&mut bots, &cfg);
    let ai = if job.swap { 1 } else { 0 };
    let win = match r.winner { Some(w) if w == ai => 1, Some(_) => -1, None => 0 };
    // attack: use net sent + received of the other side as gross proxy
    (win, r.sent[ai] as i32 - r.sent[1 - ai] as i32, r.sent[ai], r.sent[1 - ai])
}

fn run_jobs(jobs: Vec<Job>, threads: usize, nodes: usize) -> Vec<(i32, i32, u32, u32)> {
    let jobs = Arc::new(jobs);
    let next = Arc::new(AtomicUsize::new(0));
    let out = Arc::new(Mutex::new(vec![(0, 0, 0, 0); jobs.len()]));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (jobs, next, out) = (jobs.clone(), next.clone(), out.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst);
            if i >= jobs.len() { break; }
            let r = play(&jobs[i], nodes);
            out.lock().unwrap()[i] = r;
        }));
    }
    for h in hs { h.join().unwrap(); }
    Arc::try_unwrap(out).ok().unwrap().into_inner().unwrap()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = a[1].clone();
    let iters: usize = a[2].parse().unwrap();
    let pairs: usize = a[3].parse().unwrap();
    let threads: usize = a[4].parse().unwrap();
    let nodes: usize = a[5].parse::<usize>().unwrap() * 1000;
    let mut theta = default_theta();
    let winw: f64 = std::env::var("V3_WINW").ok().and_then(|s| s.parse().ok()).unwrap_or(30.0);
    let mut start = 0usize;
    if let Some(p) = a.get(6) {
        let s = std::fs::read_to_string(p).unwrap();
        let v: Vec<f64> = s.split(|c: char| c == '[' || c == ']' || c == ',').filter_map(|x| x.trim().parse().ok()).collect();
        for (i, x) in v.iter().take(theta.len()).enumerate() { theta[i] = *x; } // shorter files keep defaults for new params
        if let Some(it) = a.get(7) { start = it.parse().unwrap_or(0); }
    }
    std::fs::create_dir_all(&dir).unwrap();
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(format!("{dir}/tune.log")).unwrap();
    let mut rng = Rng::new(12345 + start as u64);
    let mut scale: Vec<f64> = default_theta().iter().map(|v| v.abs().max(20.0)).collect();
    for i in 21..26 { scale[i] = 30.0; } // own terms start at 0
    let mut seed_base = 100_000u64 + start as u64 * 1000;
    if start == 0 { eval_cc(&theta, usize::MAX, threads, nodes, &mut log, &dir); }
    for it in start..start + iters {
        let k = it as f64 + 1.0;
        let ck = 0.12 / k.powf(0.101);          // relative perturbation
        let ak = 0.03 / (k + 10.0).powf(0.602); // relative step (per-iteration change ~ 4% of scale at most)
        let delta: Vec<f64> = (0..theta.len()).map(|_| if rng.below(2) == 0 { -1.0 } else { 1.0 }).collect();
        let tp: Vec<f64> = theta.iter().zip(&delta).zip(&scale).map(|((t, d), s)| t + ck * s * d).collect();
        let tm: Vec<f64> = theta.iter().zip(&delta).zip(&scale).map(|((t, d), s)| t - ck * s * d).collect();
        let (wp, wm) = (to_w(&tp), to_w(&tm));
        let mut jobs = Vec::new();
        for p in 0..pairs {
            let seed = seed_base + p as u64;
            jobs.push(Job { a: wp.clone(), b: Some(wm.clone()), cc: false, seed, swap: false });
            jobs.push(Job { a: wp.clone(), b: Some(wm.clone()), cc: false, seed, swap: true });
        }
        seed_base += pairs as u64;
        let res = run_jobs(jobs, threads, nodes);
        let n = res.len() as f64;
        let wins: i32 = res.iter().map(|r| r.0).sum();
        let diff: i32 = res.iter().map(|r| r.1).sum();
        let f = (winw * wins as f64 + diff as f64) / n; // per game, + side minus - side (V3_WINW, default 30)
        for i in 0..theta.len() {
            theta[i] += ak * scale[i] * (f / 20.0).clamp(-3.0, 3.0) * delta[i] / (2.0 * ck);
            // keep signs of penalty / bonus weights sensible
        }
        writeln!(log, "it {it} f {f:.2} wins {wins} diff {diff} ck {ck:.3} ak {ak:.4} theta {:?}", theta.iter().map(|v| v.round() as i32).collect::<Vec<_>>()).unwrap();
        log.flush().unwrap();
        std::fs::write(format!("{dir}/theta.json"), format!("{:?}", theta)).unwrap();
        if it % 10 == 9 { eval_cc(&theta, it, threads, nodes, &mut log, &dir); }
    }
    let _ = NAMES;
}

fn eval_cc(theta: &[f64], it: usize, threads: usize, nodes: usize, log: &mut std::fs::File, dir: &str) {
    let w = to_w(theta);
    let mut jobs = Vec::new();
    for p in 0..8u64 {
        jobs.push(Job { a: w.clone(), b: None, cc: true, seed: 900_000 + p, swap: false });
        jobs.push(Job { a: w.clone(), b: None, cc: true, seed: 900_000 + p, swap: true });
    }
    let res = run_jobs(jobs, threads, nodes);
    let (w_, l_) = (res.iter().filter(|r| r.0 > 0).count(), res.iter().filter(|r| r.0 < 0).count());
    let (sa, sb): (u32, u32) = (res.iter().map(|r| r.2).sum(), res.iter().map(|r| r.3).sum());
    let tag = if it == usize::MAX { "base".to_string() } else { it.to_string() };
    writeln!(log, "EVAL it {tag} vs cc20: W {w_} L {l_} D {} sent {sa} vs {sb} (diff/game {:.1})", res.len() - w_ - l_, (sa as f64 - sb as f64) / res.len() as f64).unwrap();
    log.flush().unwrap();
    std::fs::write(format!("{dir}/theta_it{tag}.json"), format!("{:?}", theta)).unwrap();
}
