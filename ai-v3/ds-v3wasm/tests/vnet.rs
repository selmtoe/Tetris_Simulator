//! Native checks for the feature-gated chooser-net benchmark ABI (run with `--features vnet`).
#![cfg(feature = "vnet")]

use v3::az;
use v3core::vnet::{Scratch, VNet};

#[test]
fn embedded_weight_loads_and_evaluates() {
    let net = VNet::from_bytes(az::WEIGHT).expect("embedded weight file loads");
    let k = 64usize;
    let (st, ca) = az::synthetic_inputs(k);
    let mut s = Scratch::default();
    let direct = az::eval_checksum(&net, &st, &ca, &mut s);
    let abi = az::v3_vnet_speed(1, k as u32);
    assert_eq!(direct.to_bits(), abi.to_bits(), "native ABI checksum differs from direct eval");
    assert_eq!(az::v3_vnet_weight_len() as usize, az::WEIGHT.len());
    assert_eq!(az::v3_vnet_available(), 1);
    println!("vnet weight {} bytes, checksum {direct:.6}", az::WEIGHT.len());
}

#[test]
fn cands_search_reaches_120k_and_is_deterministic() {
    let s1 = az::cands_search(120_000);
    assert!(s1.node_count() >= 120_000, "search stalled at {} nodes", s1.node_count());
    let a = bench::cands::normal_cands(&s1, None, 64, 600.0);
    let b = bench::cands::normal_cands(&s1, None, 64, 600.0);
    assert!(!a.is_empty());
    assert_eq!(az::cands_checksum(&a), az::cands_checksum(&b));
    let s2 = az::cands_search(120_000);
    let c = bench::cands::normal_cands(&s2, None, 64, 600.0);
    assert_eq!(az::cands_checksum(&a), az::cands_checksum(&c), "fixed search differs across runs");
    let n = unsafe { az::v3_cands_build(120_000) };
    assert!(n >= 120_000);
    assert_eq!(unsafe { az::v3_cands_run(64, 2) }, az::cands_checksum(&a));
    println!("cands: {} candidates from {} nodes, checksum {:#010x}", a.len(), s1.node_count(), az::cands_checksum(&a));
}
