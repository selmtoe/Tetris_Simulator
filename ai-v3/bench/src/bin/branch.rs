//! Branch experiment: does starting a 4-wide stack *now* win more than playing on?
//! branch <me> <opp> <stack_k> <target_fuel> <seeds> <seed0> <points_per_seed> <threads> <out.csv>
//! For each seed the game is played once normally (baseline). Then, for several decision indices N,
//! the same game (same pieces, deterministic bots, so identical up to N) is replayed with the
//! `me` side switching to forced 4-wide stacking at decision N until the fuel reaches the target.
//! One CSV row per (seed, N): outcome of the branch vs the baseline, plus the features at N.
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::switch::{renner, stacker, BranchInfo, Mode, Switch};
use bench::{make_bot, make_own};
use v3core::game::{run_match, Bot, MatchConfig, MatchResult, Rng};

struct Out { res: MatchResult, info: BranchInfo }

fn play(me: &str, opp: &str, k: i32, target: i32, seed: u64, at: Option<u32>, side: usize) -> Out {
    let base = make_own(me.strip_prefix("own").expect("me must be ownK..."));
    let st = stacker(&base, k);
    let rn = renner(&base);
    let info = Arc::new(Mutex::new(BranchInfo::default()));
    let sw = Switch { quiet: false, normal: Box::new(base), stack: st, renner: rn, ren_started: false, ren_wait: 0, restarts: 0, e_max: 0.0, last_end: 0, force_stop: None, at, target, enforce_target: false, max_pieces: 60, max_h: std::env::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(18), max_h0: std::env::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(18), mode: Mode::Normal, n: 0, gseed: 0, rmax: 0, fuel0: 0, sp: 0, force: Vec::new(), abort_at: Vec::new(), pred_thr: None, skip_at: Vec::new(), info: info.clone(), bg_next: None, bg_stack: None, last_stack_seed_plan: None, cx_on: false, cx_terms: false, oatt: Vec::new(), otl: None, surv_left: -1, surv_off: false, chooser: None, wake_allow: None, wake_ctx: None, picked_wait: None, pre_stack: None, surv_pre: None, surv_bg: None, surv_bg_hit: false, surv_bg_miss: 0 };
    let o = make_bot(opp);
    let mut bots: [Box<dyn Bot>; 2] = if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] };
    let res = run_match(&mut bots, &MatchConfig { seed, start: bench::start_for(seed), ..Default::default() });
    let info = info.lock().unwrap().clone();
    Out { res, info }
}

fn outcome(r: &MatchResult, side: usize) -> i32 { match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 } }

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let me = a[1].clone(); let opp = a[2].clone();
    let k: i32 = a[3].parse().unwrap(); let target: i32 = a[4].parse().unwrap();
    let seeds: u64 = a[5].parse().unwrap(); let seed0: u64 = a[6].parse().unwrap();
    let points: usize = a[7].parse().unwrap(); let threads: usize = a[8].parse().unwrap();
    let out = Arc::new(Mutex::new(std::fs::File::create(&a[9]).unwrap()));
    // jobs: for each seed, one baseline then `points` branches (baseline needed first for the piece count)
    let next = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, next, out) = (me.clone(), opp.clone(), next.clone(), out.clone());
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst) as u64;
            if i >= seeds { break; }
            let seed = seed0 + i;
            let side = (i % 2) as usize;
            let b = play(&me, &opp, k, target, seed, None, side);
            let pieces = b.res.pieces[side];
            let mut rng = Rng::new(seed ^ 0xB4A7);
            let bo = outcome(&b.res, side);
            let bdiff = b.res.sent[side] as i32 - b.res.sent[1 - side] as i32;
            let mut cands = b.info.cand.clone();
            let use_cand = std::env::var("V3_CANDTHR").is_ok();
            for _ in 0..points {
                if pieces < 40 && std::env::var("V3_TRIG").is_err() { break; }
                if use_cand && cands.is_empty() { break; }
                let n = if use_cand { cands.swap_remove(rng.below(cands.len() as u32) as usize).0 }
                    else { match std::env::var("V3_AT").ok().and_then(|x| x.parse::<u32>().ok()) { Some(a) => a, None => 15 + rng.below(pieces.max(31) - 30) } };
                let r = play(&me, &opp, k, target, seed, if std::env::var("V3_TRIG").is_ok() { None } else { Some(n) }, side);
                let ro = outcome(&r.res, side);
                let rdiff = r.res.sent[side] as i32 - r.res.sent[1 - side] as i32;
                let fs: Vec<String> = r.info.f.iter().map(|x| format!("{x:.4}")).collect();
                let line = format!("{seed},{side},{n},{},{bo},{ro},{bdiff},{rdiff},{},{},{},{},{},{},{},{}\n",
                    r.info.t, b.res.max_ren[side], r.res.max_ren[side], r.info.stack_pieces, r.info.fuel_reached, r.info.stop_reason,
                    b.res.time_ms, r.res.time_ms, fs.join(","));
                out.lock().unwrap().write_all(line.as_bytes()).unwrap();
                eprintln!("seed{seed} n{n} base {bo} ({bdiff:+}) branch {ro} ({rdiff:+}) maxren {}->{} stacked {} fuel {} stop {}",
                    b.res.max_ren[side], r.res.max_ren[side], r.info.stack_pieces, r.info.fuel_reached, r.info.stop_reason);
            }
        }));
    }
    for h in hs { h.join().unwrap(); }
}
