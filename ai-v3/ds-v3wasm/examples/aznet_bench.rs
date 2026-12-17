//! Native chooser-net / candidate-list benchmark (AZ-PREP-TASKS P5-3, P3-4 rest).
//!   cargo run --release --example aznet_bench --features vnet
//! Mirrors `azcheck speed` for the VNet and uses the same fixed 120k search as the wasm ABI.
use std::time::Instant;

use v3::az;
use v3core::vnet::Scratch;

fn main() {
    let k: usize = 64;
    let reps = 200usize;
    let net = az::net();
    let (st, ca) = az::synthetic_inputs(k);
    let mut s = Scratch::default();
    let one = az::eval_checksum(net, &st, &ca, &mut s);
    let mut acc = 0f32;
    let t = Instant::now();
    for _ in 0..reps { acc += az::eval_checksum(net, &st, &ca, &mut s); }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / reps as f64;
    println!("vnet native: {ms:.3} ms/position ({k} candidates, {reps} reps) checksum1 {one:.6} checksum {acc:.6} weight {} bytes", az::WEIGHT.len());

    let t = Instant::now();
    let search = az::cands_search(120_000);
    let build_ms = t.elapsed().as_secs_f64() * 1000.0;
    let cands = bench::cands::normal_cands(&search, None, k, 600.0);
    let hash = az::cands_checksum(&cands);
    let creps = 200usize;
    let t = Instant::now();
    let mut h = 0u32;
    for _ in 0..creps { h = az::cands_checksum(&bench::cands::normal_cands(&search, None, k, 600.0)); }
    let cms = t.elapsed().as_secs_f64() * 1000.0 / creps as f64;
    println!("normal_cands native: {cms:.4} ms/call (k={k}, {} candidates, {} nodes, build {build_ms:.1} ms) checksum {hash:#010x} / {h:#010x}", cands.len(), search.node_count());
}
