//! Chooser-net (`v3core::vnet`) benchmark ABI (AZ-PREP-TASKS P5-3, P3-4 rest), behind the non-default
//! `vnet` feature. Off by default so the production `v3.wasm` carries neither the weights nor these exports.
//!
//! `weights/az_selftest.az` is deterministic random weights with the shapes of `train/az_model.py`'s
//! AzNet defaults (the real net is not trained in this copy): regenerate with `tools/gen_vnet_weights.py`.
//! The synthetic inputs match `bench/src/bin/azcheck.rs speed` so native and wasm numbers are comparable.
use std::sync::{Mutex, OnceLock};

use bench::cands::normal_cands;
use v3core::ccsearch::{root_from_view, CcSearch};
use v3core::cceval::StdW;
use v3core::encode::{CAND, STATE};
use v3core::game::View;
use v3core::movegen::Move;
use v3core::encode::CandInfo;
use v3core::vnet::{Scratch, VNet};

/// Embedded VNet weight file (included only when `feature = "vnet"`).
pub const WEIGHT: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/weights/az_selftest.az"));

/// Load the embedded net once.
pub fn net() -> &'static VNet {
    static NET: OnceLock<VNet> = OnceLock::new();
    NET.get_or_init(|| VNet::from_bytes(WEIGHT).expect("embedded VNet weight file"))
}

/// Inputs identical to `azcheck speed`: STATE pattern values and `k * CAND` pattern values.
pub fn synthetic_inputs(k: usize) -> (Vec<f32>, Vec<f32>) {
    let st: Vec<f32> = (0..STATE).map(|i| ((i * 7) % 3) as f32 * 0.5).collect();
    let ca: Vec<f32> = (0..k * CAND).map(|i| ((i * 5) % 3) as f32 * 0.5).collect();
    (st, ca)
}

/// Sum of every output of one `eval` call (kept order-stable so native and wasm can be compared).
pub fn eval_checksum(net: &VNet, st: &[f32], ca: &[f32], s: &mut Scratch) -> f32 {
    let outs = net.eval(st, ca, s);
    let mut acc = 0f32;
    for o in &outs {
        acc += o.wdl[0] + o.wdl[1] + o.wdl[2];
        for &a in &o.aux { acc += a; }
        acc += o.logit;
    }
    acc
}

#[no_mangle]
pub extern "C" fn v3_vnet_available() -> u32 { 1 }

#[no_mangle]
pub extern "C" fn v3_vnet_weight_len() -> u32 { WEIGHT.len() as u32 }

/// Run `reps` evaluations of one position (`STATE` + `n_cands` candidates); returns the summed checksum.
#[no_mangle]
pub extern "C" fn v3_vnet_speed(reps: u32, n_cands: u32) -> f32 {
    let net = net();
    let (st, ca) = synthetic_inputs(n_cands as usize);
    let mut s = Scratch::default();
    let mut acc = 0f32;
    for _ in 0..reps.max(1) { acc += eval_checksum(net, &st, &ca, &mut s); }
    acc
}

/// The fixed 120k-node search used for the candidate-list benchmark: fixture "stack-midgame" with default
/// eval weights, search seed 0xC0FFEE (same position/weights/seed natively and in wasm).
pub const CANDS_SEED: u64 = 0xC0FFEE;

#[path = "fixtures.rs"]
mod fixtures;

pub fn cands_search(nodes: usize) -> CcSearch {
    let f = fixtures::all().into_iter().find(|f| f.name == "stack-midgame").expect("fixture stack-midgame");
    let snap = f.snapshot;
    let seen = crate::initial_seen(&snap.me);
    let (me, opp) = crate::view_for(&snap, &seen);
    let v = View { me: &me, opp: &opp, now: snap.now };
    let mut s = CcSearch::new_with_cap(root_from_view(&v), StdW::default(), CANDS_SEED, nodes);
    let mut fails = 0u32;
    while s.node_count() < nodes && fails < 200 {
        if s.think_once() { fails = 0; } else { fails += 1; }
    }
    s
}

/// Small deterministic hash of a candidate list (for native/wasm agreement checks).
pub fn cands_checksum(cands: &[(Move, CandInfo)]) -> u32 {
    let mut h = 2166136261u32;
    let mut mix = |x: u32| { h ^= x; h = h.wrapping_mul(16777619); };
    mix(cands.len() as u32);
    for (m, c) in cands {
        mix(m.pl.piece as u32); mix(m.pl.rot as u32); mix(m.pl.x as u32); mix(m.pl.y as u32);
        mix(m.pl.spin as u32); mix(m.hold as u32);
        mix(c.mode as u32); mix(c.time_ms); mix(c.lines as u32); mix(c.attack);
        mix(c.line_len as u32); mix(c.rose as u32); mix(c.dies as u32);
        for &row in c.after.rows.iter() { mix(row as u32); }
    }
    h
}

static CAND_SEARCH: Mutex<Option<CcSearch>> = Mutex::new(None);

/// Build the fixed search once and store it; returns its node count.
#[no_mangle]
pub unsafe extern "C" fn v3_cands_build(nodes: u32) -> u32 {
    let s = cands_search(nodes.max(1) as usize);
    let n = s.node_count() as u32;
    *CAND_SEARCH.lock().unwrap() = Some(s);
    n
}

/// Run `normal_cands` `reps` times on the stored search; returns the candidate checksum of the last call.
#[no_mangle]
pub unsafe extern "C" fn v3_cands_run(k: u32, reps: u32) -> u32 {
    let guard = CAND_SEARCH.lock().unwrap();
    let Some(s) = guard.as_ref() else { return 0; };
    let mut last = 0u32;
    for _ in 0..reps.max(1) {
        let cands = normal_cands(s, None, k as usize, 600.0);
        last = cands_checksum(&cands);
    }
    last
}
