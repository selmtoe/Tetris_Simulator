//! AZ chooser-net tooling (AZ-PREP-TASKS P3-2..P3-4, P1 v3 Dueling net).
//!   azcheck layout                      -> the encoder layout as JSON (train/az_model.py reads it)
//!   azcheck check <net.az> <io> [...]   -> Rust net vs the PyTorch outputs in <io> (max abs difference of both the
//!                                          state-only head and the candidate head; any number of net/io pairs)
//!   azcheck speed <net.az> [cands]      -> eval_state and eval timings (default: both 32 and 64 candidates)
//!   azcheck rand <out.az> [seed]        -> a random-weights v3 net (smoke tests for V3_VNET)
use v3core::encode::*;
use v3core::vnet::{random_v3_bytes, Scratch, VNet};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(|s| s.as_str()) {
        Some("layout") => println!("{{\"ENCODE_VERSION\": {ENCODE_VERSION}, \"ROWS\": {ROWS}, \"COLS\": {COLS}, \"PLANE\": {PLANE}, \"COL_FEATS\": {COL_FEATS}, \"COLSUM\": {COLSUM}, \"SIDE\": {SIDE}, \"STATE\": {STATE}, \"CAND\": {CAND}, \"CAND_MODES\": {CAND_MODES}, \"TOOLS\": {TOOLS}, \"GLOBAL\": {GLOBAL}}}"),
        Some("check") => {
            let pairs = &a[2..];
            if pairs.len() < 2 || pairs.len() % 2 != 0 { eprintln!("usage: azcheck check <net.az> <io> [...]"); std::process::exit(2); }
            for pair in pairs.chunks_exact(2) {
                let net = VNet::load(&pair[0]).unwrap();
                let io = std::fs::read(&pair[1]).unwrap();
                if io.len() < 16 { eprintln!("{}: truncated .io header", pair[1]); std::process::exit(2); }
                let mut p = 0usize;
                let mut u = || { let x = u32::from_le_bytes(io[p..p + 4].try_into().unwrap()); p += 4; x };
                let io_ver = u();
                if io_ver != 3 {
                    eprintln!("{}: .io version {io_ver}, expected 3", pair[1]);
                    std::process::exit(2);
                }
                let (b, n, naux) = (u() as usize, u() as usize, u() as usize);
                if naux != net.naux {
                    eprintln!("{}: .io naux {naux}, net naux {}", pair[1], net.naux);
                    std::process::exit(2);
                }
                let mut f = |k: usize| -> Vec<f32> { let v = io[p..p + 4 * k].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect(); p += 4 * k; v };
                let st = f(b * STATE);
                let ca = f(n * CAND);
                let owner: Vec<u32> = f(n).iter().map(|x| x.to_bits()).collect();
                let want_state = f(b * (3 + naux));
                let want_cand = f(n * 4);
                let mut s = Scratch::default();
                let mut state_worst = 0f32;
                let mut cand_worst = 0f32;
                // state-only head: v_wdl (3) + v_aux (naux), once per state row
                let sos: Vec<_> = (0..b).map(|i| net.eval_state(&st[i * STATE..(i + 1) * STATE], &mut s)).collect();
                for i in 0..b {
                    let got: Vec<f32> = sos[i].v_wdl.iter().chain(sos[i].v_aux.iter()).copied().collect();
                    let w = &want_state[i * (3 + naux)..(i + 1) * (3 + naux)];
                    for (g, e) in got.iter().zip(w) { state_worst = state_worst.max((g - e).abs()); }
                }
                // candidate head: wdl (3) + policy logit (1)
                for i in 0..n {
                    let o = owner[i] as usize;
                    if o >= b { eprintln!("{}: owner {o} out of range (B = {b})", pair[1]); std::process::exit(2); }
                    let r = net.cand_out(&sos[o], &ca[i * CAND..(i + 1) * CAND], &mut s);
                    let got = [r.wdl[0], r.wdl[1], r.wdl[2], r.logit];
                    let w = &want_cand[i * 4..(i + 1) * 4];
                    for (g, e) in got.iter().zip(w) { cand_worst = cand_worst.max((g - e).abs()); }
                }
                if pairs.len() > 2 { print!("{}: ", pair[0]); }
                println!("state_max_diff {state_worst:.3e} cand_max_diff {cand_worst:.3e} over {b} states, {n} candidates");
                if state_worst > 1e-5 || cand_worst > 1e-5 { std::process::exit(1); }
            }
        }
        Some("speed") => {
            let net = VNet::load(&a[2]).unwrap();
            let ks: Vec<usize> = match a.get(3).and_then(|x| x.parse().ok()) { Some(k) => vec![k], None => vec![32, 64] };
            let st: Vec<f32> = (0..STATE).map(|i| ((i * 7) % 3) as f32 * 0.5).collect();
            let mut s = Scratch::default();
            println!("param_count {}", net.param_count());
            // eval_state alone: 500 reps
            let state_reps = 500u32;
            let _ = net.eval_state(&st, &mut s); // warm-up
            let mut acc = 0f32;
            let t0 = std::time::Instant::now();
            for _ in 0..state_reps { acc += net.eval_state(&st, &mut s).v_wdl[0]; }
            let ms_state = t0.elapsed().as_secs_f64() * 1000.0 / state_reps as f64;
            println!("eval_state {:.3} ms/pos ({state_reps} reps) [{acc}]", ms_state);
            // eval over K candidates: 200 reps per K
            let eval_reps = 200u32;
            for k in ks {
                let ca: Vec<f32> = (0..k * CAND).map(|i| ((i * 5) % 3) as f32 * 0.5).collect();
                let _ = net.eval(&st, &ca, &mut s); // warm-up
                let mut acc = 0f32;
                let t0 = std::time::Instant::now();
                for _ in 0..eval_reps { if k > 0 { acc += net.eval(&st, &ca, &mut s)[0].logit; } }
                let ms = t0.elapsed().as_secs_f64() * 1000.0 / eval_reps as f64;
                println!("eval {k} cands {:.3} ms/pos ({eval_reps} reps) [{acc}]", ms);
            }
        }
        Some("rand") => {
            let seed: u32 = a.get(3).and_then(|x| x.parse().ok()).unwrap_or(1);
            let b = random_v3_bytes(seed);
            std::fs::write(&a[2], &b).unwrap();
            println!("wrote {} bytes (random v3 Conv2d weights, seed {seed}) to {}", b.len(), a[2]);
        }
        _ => eprintln!("usage: azcheck layout | check <net.az> <io> | speed <net.az> [cands] | rand <out.az> [seed]"),
    }
}
