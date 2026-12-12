/* ai-v3 REN AI worker. Same message protocol as cold-clear-wasm-worker.js, backed by v3.wasm.
 *
 * Incoming:  analyze | commit | addNextPiece | reset | pause | stop
 * Outgoing:  debug | decisionWork | nodeCount | move | noLegalMove | error
 *
 * Unlike Cold Clear there is no incremental search tree: every `analyze` is one complete
 * decision, and `commit`/`addNextPiece` are accepted but have nothing to do. The bot object
 * still lives for the whole game because the switch/REN policy keeps its own counters.
 */

'use strict';

importScripts('./ren-ai-wasm.js?v=ren-ai-8');

const WORKER_DEFAULT_SEED = 0x5eed1234;
// The tuned bot is `own10` (10k nodes). The simulator's Cold Clear node limits are much
// larger; a Cold Clear node is far cheaper than a v3 search node, so scale 12:1 and clamp
// to the tuned budget.
const V3_NODE_SCALE = 12;
const V3_MIN_NODES = 1000;
const V3_MAX_NODES = 10000;

let bridge = null;
let bot = 0;
let botNodes = 0;
let botSeed = 0;

const ready = V3WasmBridge.load().then(value => {
    bridge = value;
    return value;
});

// The REN AI follows the simulator's AI node limit like Cold Clear (default 120k). (Its start predictor
// and stacking parameters were tuned at 30k nodes; a larger budget searches deeper with the same weights.)
const V3_DEFAULT_NODES = 120000;
function nodesFor(data) {
    const n = Math.floor(Number(data.nodeLimit));
    return Number.isFinite(n) && n > 0 ? Math.min(Math.max(n, 5000), 2000000) : V3_DEFAULT_NODES;
}

function seedFor(data) {
    const s = Number(data.seed);
    return Number.isFinite(s) && s >= 0 ? (s >>> 0) : WORKER_DEFAULT_SEED;
}

/** Create (or keep) the long-lived bot. Returns true when a new bot was created. */
function ensureBot(data) {
    const nodes = nodesFor(data);
    const seed = seedFor(data);
    if (bot && nodes === botNodes && seed === botSeed) return false;
    if (bot) bridge.destroy(bot);
    bot = bridge.create(nodes, seed);
    botNodes = nodes;
    botSeed = seed;
    return true;
}

function postAnalysis(data) {
    const reset = ensureBot(data);
    const move = bridge.analyze(bot, data);
    self.postMessage({
        type: 'debug',
        message: `${reset ? 'Tree RESET' : 'Tree REUSED'} (v3 REN AI); node budget=${botNodes}; mode=${['normal', 'STACK', 'REN', 'normal (after REN)'][bridge.mode(bot)] || '?'}`
    });
    self.postMessage({
        type: 'decisionWork',
        nodesAdded: botNodes,
        absoluteLimit: botNodes,
        budget: Math.max(1, Math.floor(Number(data.nodeLimit) || 1))
    });
    self.postMessage({ type: 'nodeCount', count: bridge.nodeCount(bot), template: null, shift: 0 });
    if (!move) {
        self.postMessage({
            type: 'noLegalMove',
            requestId: data.requestId ?? null,
            reason: 'no-legal-placement'
        });
        return;
    }
    self.postMessage({ type: 'move', requestId: data.requestId ?? null, ...move });
}

function handle(data) {
    if (data.type === 'analyze') {
        postAnalysis(data);
    } else if (data.type === 'commit') {
        // No retained tree to re-root. The next analyze carries the authoritative position.
        if (bot) bridge.commit(bot);
    } else if (data.type === 'addNextPiece') {
        // The next analyze snapshot already contains the full visible queue.
        if (bot) bridge.addNextPiece(bot, data.piece);
    } else if (data.type === 'reset') {
        // The simulator sends `reset` on every garbage rise (invalidateAiSearch) as well as at
        // the start of a game; a new game also gets a brand-new Worker. Therefore this is a soft
        // reset: keep the bot's mode/counters so a garbage rise does not abort a REN plan.
        // `{ type: 'reset', hard: true }` is accepted as an explicit hard reset (test tooling).
        if (data.hard && bot) {
            bridge.destroy(bot);
            bot = 0;
            botNodes = 0;
            botSeed = 0;
        }
    } else if (data.type === 'pause' || data.type === 'stop') {
        // Nothing runs in the background.
    }
}

self.onmessage = event => {
    ready.then(() => handle(event.data || {})).catch(error => {
        self.postMessage({ type: 'error', message: String(error && error.stack || error) });
    });
};

