//! AZ chooser-net tooling (AZ-PREP-TASKS P3-2..P3-4).
//!   azcheck layout                      -> the encoder layout as JSON (train/az_model.py reads it)
//!   azcheck check <net.az> <io> [...]   -> Rust net vs the PyTorch outputs in <io> (max abs difference; any number
//!                                          of net/io pairs, e.g. both the 1-D and 2-D selftest files)
//!   azcheck speed <net.az> [cands=64]   -> ms per position (state + cands candidates)
//!   azcheck rand <out.az> [seed]        -> a random-weights net (smoke tests for V3_VNET)
use v3core::encode::*;
use v3core::vnet::{Scratch, VNet};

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
                let mut p = 0usize;
                let mut u = || { let x = u32::from_le_bytes(io[p..p + 4].try_into().unwrap()); p += 4; x };
                let (b, n, naux) = (u() as usize, u() as usize, u() as usize);
                let mut f = |k: usize| -> Vec<f32> { let v = io[p..p + 4 * k].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect(); p += 4 * k; v };
                let st = f(b * STATE);
                let ca = f(n * CAND);
                let owner: Vec<u32> = f(n).iter().map(|x| x.to_bits()).collect();
                let want = f(n * (3 + naux + 1));
                let mut s = Scratch::default();
                let mut worst = 0f32;
                for i in 0..n {
                    let o = owner[i] as usize;
                    let hs = net.state_features(&st[o * STATE..(o + 1) * STATE], &mut s);
                    let r = net.cand_out(&hs, &ca[i * CAND..(i + 1) * CAND], &mut s);
                    let got: Vec<f32> = r.wdl.iter().chain(r.aux.iter()).chain(std::iter::once(&r.logit)).copied().collect();
                    let w = &want[i * (4 + naux)..(i + 1) * (4 + naux)];
                    for (g, e) in got.iter().zip(w) { worst = worst.max((g - e).abs()); }
                }
                if pairs.len() > 2 { print!("{}: ", pair[0]); }
                println!("max abs diff {worst:.3e} over {n} candidates");
                if worst > 1e-5 { std::process::exit(1); }
            }
        }
        Some("speed") => {
            let net = VNet::load(&a[2]).unwrap();
            let k: usize = a.get(3).and_then(|x| x.parse().ok()).unwrap_or(64);
            let st: Vec<f32> = (0..STATE).map(|i| ((i * 7) % 3) as f32 * 0.5).collect();
            let ca: Vec<f32> = (0..k * CAND).map(|i| ((i * 5) % 3) as f32 * 0.5).collect();
            let mut s = Scratch::default();
            let reps = 200;
            let t0 = std::time::Instant::now();
            let mut acc = 0f32;
            for _ in 0..reps { acc += net.eval(&st, &ca, &mut s)[0].logit; }
            println!("{:.3} ms per position ({k} candidates) [{acc}]", t0.elapsed().as_secs_f64() * 1000.0 / reps as f64);
        }
        Some("rand") => {
            let seed: u32 = a.get(3).and_then(|x| x.parse().ok()).unwrap_or(1);
            let b = bench::chooser::random_weights_bytes(seed);
            std::fs::write(&a[2], &b).unwrap();
            println!("wrote {} bytes (random weights, seed {seed}) to {}", b.len(), a[2]);
        }
        _ => eprintln!("usage: azcheck layout | check <net.az> <io> | speed <net.az> [cands] | rand <out.az> [seed]"),
    }
}
