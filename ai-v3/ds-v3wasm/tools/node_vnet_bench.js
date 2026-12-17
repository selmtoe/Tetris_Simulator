/* Node/V8 benchmark for the feature-gated chooser-net ABI (AZ-PREP-TASKS P5-3, P3-4 rest).
 *
 *   node tools/node_vnet_bench.js [path/to/v3-vnet.wasm]
 *
 * Build the module first with the `vnet` feature (cargo build --release --target
 * wasm32-unknown-unknown --features vnet) and point this script at the wasm.
 * Times `v3_cands::vnet::VNet::eval` on STATE + 64 candidates and `bench::cands::normal_cands`
 * on the fixed 120k-node search; prints the checksums that must match the native benchmark.
 */
'use strict';

const fs = require('fs');
const path = require('path');

const wasmPath = process.argv[2] || path.resolve(__dirname, '..', 'target', 'wasm32-unknown-unknown', 'release', 'v3.wasm');
const K = 64;
const VNET_REPS = 200;
const CANDS_REPS = 200;
const TRIALS = 5;

function time(fn) {
    const t0 = process.hrtime.bigint();
    const ret = fn();
    const ms = Number(process.hrtime.bigint() - t0) / 1e6;
    return { ms, ret };
}

(async () => {
    const bytes = fs.readFileSync(wasmPath);
    const { instance } = await WebAssembly.instantiate(bytes, {});
    const e = instance.exports;
    if (!e.v3_vnet_available || e.v3_vnet_available() !== 1) {
        throw new Error('wasm was not built with --features vnet (v3_vnet_available missing)');
    }
    const weightLen = e.v3_vnet_weight_len() >>> 0;
    const one = e.v3_vnet_speed(1, K);
    e.v3_vnet_speed(10, K); // warm up
    let best = Infinity;
    let total = 0;
    let chk = 0;
    for (let i = 0; i < TRIALS; i++) {
        const r = time(() => e.v3_vnet_speed(VNET_REPS, K));
        best = Math.min(best, r.ms / VNET_REPS);
        total += r.ms / VNET_REPS;
        chk = r.ret;
    }
    console.log(`wasm: ${wasmPath} (${bytes.length} bytes), weight ${weightLen} bytes`);
    console.log(`vnet wasm: ${(total / TRIALS).toFixed(3)} ms/position (best ${best.toFixed(3)} ms, ${K} candidates, ${VNET_REPS} reps x ${TRIALS}) checksum1 ${one.toFixed(6)} checksum ${chk.toFixed(6)}`);

    const build = time(() => e.v3_cands_build(120_000) >>> 0);
    const hash = e.v3_cands_run(K, 1) >>> 0;
    let cBest = Infinity;
    let cTotal = 0;
    let cHash = 0;
    for (let i = 0; i < TRIALS; i++) {
        const r = time(() => e.v3_cands_run(K, CANDS_REPS) >>> 0);
        cBest = Math.min(cBest, r.ms / CANDS_REPS);
        cTotal += r.ms / CANDS_REPS;
        cHash = r.ret;
    }
    console.log(`normal_cands wasm: ${(cTotal / TRIALS).toFixed(4)} ms/call (best ${cBest.toFixed(4)} ms, k=${K}, ${build.ret} nodes, build ${build.ms.toFixed(1)} ms) checksum ${hash.toString(16).padStart(8, '0')} / ${cHash.toString(16).padStart(8, '0')}`);
})().catch(err => {
    console.error(err && err.stack || err);
    process.exit(1);
});
