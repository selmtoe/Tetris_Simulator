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

importScripts('./ren-ai-wasm.js?v=ren-ai-23');

const DEFAULT_WASM = './ren-ai.wasm?v=ren-ai-23';

let bridge = null;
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
        loading = WebAssembly.instantiate(module, {}).then(result => readyWith(new V3WasmBridge(result.instance)), error => {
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

self.onmessage = event => {
    const data = event.data || {};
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
    if (data.type === 'close') {
        try { self.close(); } catch (_) { /* not available in every host */ }
    }
};
