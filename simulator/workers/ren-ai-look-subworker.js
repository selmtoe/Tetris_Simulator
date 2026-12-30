/* ai-v3 REN AI helper worker: computes one `opp_forecast` sample for the main worker.
 *
 * Protocol (all messages are plain structured clones):
 *   in : { type: 'init', wasmUrl? }
 *   out: { type: 'ready' } | { type: 'error', message }
 *   in : { type: 'ofc', id, gen?, smp, skipRng, bytes }   // bytes = now-patched snapshot
 *   out: { type: 'ofcResult', id, gen, smp, sent, draws }
 *
 * The forecast samples are independent: sample 0 always starts with `skipRng = 0`, sample 1 with
 * the exact number of RNG draws sample 0 made (the main worker sends its guess first and re-runs
 * with the true count if the guess was wrong). Nothing here depends on the main worker's search.
 */

'use strict';

importScripts('./ren-ai-look-wasm.js?v=ren-ai-look-11');

const DEFAULT_WASM = './ren-ai-look.wasm?v=ren-ai-look-11';

let bridge = null;
let lookLoaded = 0;
let stageLoaded = 0;
let loading = null;
let wasmUrl = DEFAULT_WASM;

// Simulator rule set (V3_RULES JSON, P0-3), shared with the main worker. Applied before the first
// forecast sample because the wasm instance fixes its rule set on first use.
let rulesJson = null;
let rulesApplied = null;

function applyRules(target, value) {
    if (value === null || value === undefined) return true;
    const text = typeof value === 'string' ? value : JSON.stringify(value);
    if (!text) return true;
    rulesJson = text;
    if (!target || rulesApplied === text) return true;
    if (!target.setSetting('V3_RULES', text)) {
        self.postMessage({ type: 'error', message: 'V3_RULES refused in helper worker: the rule set is already fixed' });
        return false;
    }
    rulesApplied = text;
    return true;
}

function readyWith(value) {
    bridge = value;
    if (rulesJson !== null) applyRules(bridge, rulesJson);
    self.postMessage({ type: 'ready' });
    return value;
}

function load() {
    if (!loading) {
        loading = V3WasmBridge.load(wasmUrl).then(readyWith, error => {
            self.postMessage({ type: 'error', message: String((error && error.stack) || error) });
            throw error;
        });
    }
    return loading;
}

/** `{ type: 'init', module }`: the parent already compiled the module (structured-cloneable). */
function loadModule(module) {
    if (!loading) {
        const imports = { env: { v3_now_ms: () => (typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now()) } };
        // given a compiled module, `instantiate` resolves to the instance itself (not to { module, instance })
        loading = WebAssembly.instantiate(module, imports).then(instance => readyWith(new V3WasmBridge(instance))).catch(error => {
            self.postMessage({ type: 'error', message: String((error && error.stack) || error) });
            throw error;
        });
    }
    return loading;
}

function bytesOf(value) {
    if (value instanceof Uint8Array) return value;
    if (value instanceof ArrayBuffer) return new Uint8Array(value);
    if (value && value.buffer instanceof ArrayBuffer) {
        return new Uint8Array(value.buffer, value.byteOffset | 0, value.byteLength | 0);
    }
    return new Uint8Array(value);
}

/**
 * `{ type: 'warm', module, ms }`: play the slow kinds of decisions on made-up positions, on an instance of our own. The compiled code
 * is shared by every instance of the module, so the browser has its optimized version ready when the game starts.
 */
async function warmUp(module, ms) {
    const t0 = performance.now();
    const b = new V3WasmBridge(await WebAssembly.instantiate(module, V3_WASM_IMPORTS));
    const cell = (y, x, rows, gap) => (39 - y < rows && !gap.includes(x) ? 'J' : null);
    const board = (rows, gap) => Array.from({ length: 40 }, (_, y) => Array.from({ length: 10 }, (_, x) => cell(y, x, rows, gap)));
    const queue = [...'SZJOTLI'];
    const timing = { clearEndMs: null, lastBaseMs: [200], lastLockMs: 9000, lastPiecesMs: [250], packets: [], pending: 0, pieces: 20, readyAtMs: 9000, seen: ['T', ...queue] };
    const side = brd => ({ board: brd, currentPiece: 'T', holdPiece: 'I', canHold: true, isB2B: false, ren: -1, incoming: 0, nextQueue: queue, timing });
    const at = (mine, theirs) => ({ ...side(mine), now: 9000, opponent: { ...side(theirs), pieces: 20, averagePieceMs: 250, phase: { kind: 'moving', startedMs: 9000 } } });
    const well = [3, 4, 5, 6];
    const stacking = at(board(8, well), board(6, [9]));
    const positions = [at(board(0, []), board(0, [])), stacking, stacking, at(board(12, [9]), board(8, [0]))];
    for (let round = 0; round < 20; round++) {
        const bot = b.create(5000, 7 + round);
        b.lookSet(bot, '1000,8,8,8000,0.12,8,1,1,1,1,12');
        for (const p of positions) {
            const n = b.lookBegin(bot, p);
            if (n && b.lookLoad(b.lookJob())) for (let i = 0; i < 5; i++) b.lookTask(i, 0);
            b.analyze(bot, p);
            if (performance.now() - t0 > ms) return;
        }
        b.destroy(bot);
    }
}

self.onmessage = event => {
    const data = event.data || {};
    if (data.type === 'warm') {
        const t0 = performance.now();
        warmUp(data.module, data.ms).then(() => null, error => String((error && error.stack) || error))
            .then(error => self.postMessage({ type: 'warmed', ms: performance.now() - t0, error }));
        return;
    }
    if (data.type === 'init') {
        if (data.rules !== undefined) applyRules(bridge, data.rules);
        if (data.module) {
            loadModule(data.module).catch(() => {});
            return;
        }
        if (data.wasmUrl) wasmUrl = data.wasmUrl;
        load().catch(() => {});
        return;
    }
    if (data.type === 'rules') {
        applyRules(bridge, data.rules);
        return;
    }
    if (data.type === 'ofc') {
        const id = data.id;
        const gen = data.gen | 0;
        const smp = data.smp | 0;
        (bridge ? Promise.resolve(bridge) : load()).then(b => {
            if (rulesJson !== null && rulesApplied !== rulesJson) applyRules(b, rulesJson);
            const result = b.oppForecastSample(bytesOf(data.bytes), smp, data.skipRng >>> 0);
            self.postMessage({
                type: 'ofcResult',
                id,
                gen,
                smp,
                sent: result.sent,
                draws: result.draws
            });
        }).catch(error => {
            self.postMessage({ type: 'error', id, message: String((error && error.stack) || error) });
        });
        return;
    }
    if (data.type === 'lookTask') {
        // one future of one choice of the look-ahead while stacking; the job comes with every task and is loaded once
        const { jobId, act, i } = data;
        (bridge ? Promise.resolve(bridge) : load()).then(b => {
            if (rulesJson !== null && rulesApplied !== rulesJson) applyRules(b, rulesJson);
            if (lookLoaded !== jobId) {
                if (!b.lookLoad(bytesOf(data.bytes))) throw new Error('look-ahead job refused');
                lookLoaded = jobId;
            }
            const t0 = performance.now();
            const res = b.lookTask(act, i);
            self.postMessage({ type: 'lookResult', jobId, act, i, res, ms: performance.now() - t0 });
        }).catch(error => {
            self.postMessage({ type: 'error', jobId, phase: 'look', message: String((error && error.stack) || error) });
        });
        return;
    }
    if (data.type === 'stageTask') {
        // one future of one candidate of the two-player search; the job comes with every task and is loaded once
        const { jobId, k } = data;
        (bridge ? Promise.resolve(bridge) : load()).then(b => {
            if (rulesJson !== null && rulesApplied !== rulesJson) applyRules(b, rulesJson);
            if (stageLoaded !== jobId) {
                if (!b.confirmWorkerLoad(bytesOf(data.bytes))) throw new Error('two-player search job refused');
                stageLoaded = jobId;
            }
            const t0 = performance.now();
            const res = b.confirmWorkerTask(k);
            if (!res) throw new Error('two-player search task failed');
            self.postMessage({ type: 'stageResult', jobId, k, res, ms: performance.now() - t0 });
        }).catch(error => {
            self.postMessage({ type: 'error', jobId, phase: 'stage', message: String((error && error.stack) || error) });
        });
        return;
    }
    if (data.type === 'confirmLoad') {
        stageLoaded = 0; // the same slot
        const jobId = data.jobId | 0;
        (bridge ? Promise.resolve(bridge) : load()).then(b => {
            if (rulesJson !== null && rulesApplied !== rulesJson) applyRules(b, rulesJson);
            const bytes = bytesOf(data.bytes);
            const ok = b.confirmWorkerLoad(bytes);
            self.postMessage({ type: 'confirmLoaded', jobId, ok });
        }).catch(error => {
            self.postMessage({ type: 'error', jobId, phase: 'confirmLoad', message: String((error && error.stack) || error) });
        });
        return;
    }
    if (data.type === 'confirmTask') {
        const jobId = data.jobId | 0;
        const k = data.k | 0;
        (bridge ? Promise.resolve(bridge) : load()).then(b => {
            if (rulesJson !== null && rulesApplied !== rulesJson) applyRules(b, rulesJson);
            const t0 = (typeof performance !== 'undefined' && performance.now) ? performance.now() : Date.now();
            const r = b.confirmWorkerTask(k);
            const ms = ((typeof performance !== 'undefined' && performance.now) ? performance.now() : Date.now()) - t0;
            if (!r) {
                self.postMessage({ type: 'error', jobId, k, phase: 'confirmTask', message: 'confirmation task failed' });
                return;
            }
            self.postMessage({
                type: 'confirmResult', jobId, k, ms,
                utilityBits: r.utilityBits, pWinBits: r.pWinBits, pLossBits: r.pLossBits,
                term: r.term, stillWait: r.stillWait
            });
        }).catch(error => {
            self.postMessage({ type: 'error', jobId, k, phase: 'confirmTask', message: String((error && error.stack) || error) });
        });
        return;
    }
    if (data.type === 'close') {
        try { self.close(); } catch (_) { /* not available in every host */ }
    }
};
