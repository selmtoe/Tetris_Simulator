/* Single-worker baseline for `bench_parallel_wasm.js`, written as a browser-style worker so it
 * runs through the same `worker_shim.js` host as the production worker (identical vm / message
 * overhead, no helper workers). `analyze` is exactly the pre-speculation path: `v3_analyze`.
 */

'use strict';

importScripts('./ren-ai-wasm.js?v=ren-ai-8');

let bridge = null;
let bot = 0;
let botNodes = 0;
let botSeed = 0;
const queue = [];

function handle(data) {
    if (data.type === 'reset') {
        if (bot) bridge.destroy(bot);
        bot = 0;
        botNodes = 0;
        botSeed = 0;
        return;
    }
    if (data.type !== 'analyze') return;
    try {
        const nodes = data.nodeLimit >>> 0;
        const seed = data.seed >>> 0;
        if (!bot || nodes !== botNodes || seed !== botSeed) {
            if (bot) bridge.destroy(bot);
            bot = bridge.create(nodes, seed);
            botNodes = nodes;
            botSeed = seed;
        }
        const move = bridge.analyze(bot, data);
        const mode = bridge.mode(bot);
        if (!move) {
            self.postMessage({ type: 'noLegalMove', requestId: data.requestId, mode, forecast: null });
            return;
        }
        self.postMessage({
            type: 'move',
            requestId: data.requestId,
            mode,
            forecast: null,
            piece: move.piece,
            hold: move.hold,
            rotation: move.rotation,
            tspin: move.tspin,
            x: move.x,
            y: move.y,
            inputCount: move.inputCount
        });
    } catch (error) {
        self.postMessage({
            type: 'error',
            requestId: data.requestId,
            message: String((error && error.stack) || error)
        });
    }
}

// Install the handler synchronously (the host may send immediately after `shimReady`) and replay
// anything that arrived while the wasm module was loading.
self.onmessage = event => {
    if (bridge) handle(event.data || {});
    else queue.push(event.data || {});
};

V3WasmBridge.load().then(value => {
    bridge = value;
    for (const pending of queue.splice(0)) handle(pending);
}, error => {
    self.postMessage({ type: 'error', message: String((error && error.stack) || error) });
});
