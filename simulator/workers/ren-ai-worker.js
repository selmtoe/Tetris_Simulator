/* ai-v3 REN AI worker. Same message protocol as cold-clear-wasm-worker.js, backed by ren-ai.wasm.
 *
 * Incoming:  analyze | commit | addNextPiece | reset | pause | stop
 * Outgoing:  debug | decisionWork | nodeCount | move | noLegalMove | error
 *
 * Unlike Cold Clear there is no incremental search tree: every `analyze` is one complete
 * decision, and `commit`/`addNextPiece` are accepted but have nothing to do. The bot object
 * still lives for the whole game because the switch/REN policy keeps its own counters.
 *
 * Multi-worker (Normal mode): the expensive `opp_forecast` that feeds the REN-start predictor is
 * computed by two helper workers while this worker runs the Normal search speculatively in
 * MessageChannel slices. The forecast is verified bit for bit (the RNG draws of sample 0 are
 * returned, and sample 1 is re-run if the speculative skip was wrong), so the move is identical to
 * a single-worker `analyze`. When nested workers are unavailable the same steps run synchronously
 * on this worker (still bit-identical, just not faster).
 */

'use strict';

importScripts('./ren-ai-wasm.js?v=ren-ai-10');

const WORKER_DEFAULT_SEED = 0x5eed1234;
// The tuned bot is `own30` (30k nodes); the simulator's Cold Clear node limits are much larger.
// A Cold Clear node is far cheaper than a v3 search node, so the simulator's limit is used as the
// search budget directly (the default 120k is the tuned-in-practice budget).
const V3_DEFAULT_NODES = 120000;

// Search expansions per MessageChannel slice (small enough to handle helper replies promptly).
const SPEC_CHUNK = 512;
// A helper that has not answered by then no longer blocks the decision: compute the sample locally.
const SPEC_WATCHDOG_MS = 5000;
// Give up on the helper workers when they are not ready shortly after boot.
const SUB_READY_TIMEOUT_MS = 4000;

let bridge = null;
let bot = 0;
let botNodes = 0;
let botSeed = 0;

// helper workers (2): [ { worker, ready, busy, dead } ] or null
let subs = null;
let subsReady = false;

// one in-flight analyze request
let active = null;
let requestSerial = 0;

const ready = V3WasmBridge.load().then(value => {
    bridge = value;
    spawnSubworkers();
    return value;
});

const V3_MIN_NODES = 5000;
const V3_MAX_NODES = 2000000;
function nodesFor(data) {
    const n = Math.floor(Number(data.nodeLimit));
    return Number.isFinite(n) && n > 0 ? Math.min(Math.max(n, V3_MIN_NODES), V3_MAX_NODES) : V3_DEFAULT_NODES;
}

function seedFor(data) {
    const s = Number(data.seed);
    return Number.isFinite(s) && s >= 0 ? (s >>> 0) : WORKER_DEFAULT_SEED;
}

function now() {
    return typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now();
}

/** True when the player's board has zero occupied cells (opening position: predictor starts Stack). */
function isEmptyBoard(board) {
    if (!Array.isArray(board)) return false;
    for (let y = 0; y < board.length; y++) {
        const row = board[y];
        if (!Array.isArray(row)) continue;
        for (let x = 0; x < row.length; x++) {
            const c = row[x];
            if (c !== null && c !== undefined && c !== 0 && c !== false && c !== '') return false;
        }
    }
    return true;
}

// --- cooperative yield -----------------------------------------------------
// A MessageChannel hop lets helper replies be processed immediately without the timer clamp.
const yieldChannel = typeof MessageChannel !== 'undefined' ? new MessageChannel() : null;
const yieldQueue = [];
if (yieldChannel) {
    yieldChannel.port1.onmessage = () => {
        const fn = yieldQueue.shift();
        if (fn) fn();
    };
}
function yieldNow(fn) {
    if (yieldChannel) {
        yieldQueue.push(fn);
        yieldChannel.port2.postMessage(0);
    } else {
        setTimeout(fn, 0);
    }
}

// --- helper workers --------------------------------------------------------

function spawnSubworkers() {
    if (!bridge || !bridge.supported() || typeof Worker === 'undefined') return;
    try {
        const qs = (typeof self !== 'undefined' && self.location && self.location.search) ? self.location.search : '?v=ren-ai-10';
        const make = () => {
            const worker = new Worker('./ren-ai-subworker.js' + qs);
            return { worker, ready: false, busy: false, dead: false };
        };
        const list = [make(), make()];
        for (const sub of list) {
            sub.worker.onmessage = event => onSubMessage(sub, event.data || {});
            sub.worker.onerror = () => killSubs();
            sub.worker.postMessage({ type: 'init', wasmUrl: './ren-ai.wasm' + qs });
        }
        subs = list;
        setTimeout(() => {
            if (!subsReady && subs) {
                // helper startup failed or is far too slow: keep the decision synchronous
                killSubs();
            }
        }, SUB_READY_TIMEOUT_MS);
    } catch (_) {
        // nested workers are not supported here (e.g. a test VM or a restrictive CSP)
        subs = null;
    }
}

function killSubs() {
    if (subs) {
        for (const sub of subs) {
            sub.dead = true;
            try { sub.worker.terminate(); } catch (_) { /* ignore */ }
        }
    }
    subs = null;
    subsReady = false;
    if (active) {
        active.subFailed = true;
        if (active.onWake) active.onWake();
    }
}

function onSubMessage(sub, message) {
    if (message.type === 'ready') {
        sub.ready = true;
        subsReady = Boolean(subs) && subs.every(s => s.ready);
        return;
    }
    if (message.type === 'error') {
        sub.dead = true;
        if (active) {
            active.subFailed = true;
            if (active.onWake) active.onWake();
        }
        return;
    }
    if (message.type === 'ofcResult') {
        sub.busy = false;
        if (!active || active.id !== message.id) return; // stale request
        active.onOfc(message);
    }
}

function idleSub() {
    if (!subs) return null;
    return subs.find(s => !s.dead && !s.busy) || null;
}

function dispatchOfc(job, sub, smp, skipRng, gen) {
    if (!sub || sub.dead) return false;
    sub.busy = true;
    sub.worker.postMessage({
        type: 'ofc',
        id: job.id,
        gen,
        smp,
        skipRng: skipRng >>> 0,
        bytes: job.sb.bytes
    });
    return true;
}

// --- bot lifecycle ---------------------------------------------------------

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

/** Drop the in-flight request and the pending speculative search (reset/pause/stop). */
function abortActive() {
    if (active) {
        active.aborted = true;
        if (bot && bridge.supported()) bridge.specCancel(bot);
        active = null;
    }
    requestSerial++;
}

// --- speculative decision --------------------------------------------------

function runSpecSync(job) {
    const bytes = job.sb.bytes;
    const sample0 = bridge.oppForecastSample(bytes, 0, 0);
    const sample1 = bridge.oppForecastSample(bytes, 1, sample0.draws);
    const ofc = bridge.oppForecastCombine(sample0.sent, sample1.sent);
    return bridge.specFinish(bot, true, ofc);
}

/**
 * Run the speculative decision with the helper workers.
 *
 * sample 0 (skip 0) goes to sub0 and sample 1 (skip = guess) to sub1 immediately. When sample 0
 * reports a different draw count, sample 1 is re-run with the true skip and the stale speculative
 * reply is ignored. As soon as both halves are in, `specFinish` completes any remaining search
 * synchronously, so the result never depends on which worker finishes first.
 */
function runSpec(job) {
    return new Promise((resolve, reject) => {
        const sb = job.sb;
        let settled = false;
        const settle = move => {
            if (settled) return;
            settled = true;
            if (job.watchdog) clearTimeout(job.watchdog);
            resolve(move);
        };
        const fail = error => {
            if (settled) return;
            settled = true;
            if (job.watchdog) clearTimeout(job.watchdog);
            reject(error);
        };

        job.onOfc = message => {
            if (message.smp === 0) {
                if (job.s0) return;
                job.s0 = { sent: message.sent, draws: message.draws };
                if (message.draws !== sb.guessDraws) {
                    // the speculative sample 1 used the wrong RNG position: re-run it exactly
                    job.wantGen += 1;
                    job.s1 = null;
                    const target = idleSub() || (subs && subs[0]);
                    if (!dispatchOfc(job, target, 1, message.draws, job.wantGen)) job.subFailed = true;
                }
            } else if (message.gen === job.wantGen) {
                job.s1 = { sent: message.sent, draws: message.draws };
            }
            if (job.s0 && job.s1) {
                job.bothReady = true;
                if (job.searchDone && !settled) finish();
            }
        };

        job.onWake = () => {
            if (job.searchDone && (job.bothReady || job.subFailed) && !settled) finish();
        };

        const finish = () => {
            if (settled) return;
            if (job.aborted) return settle(null);
            try {
                if (!job.s0 || !job.s1) {
                    // a helper died or timed out: compute the missing halves here (bit-identical)
                    if (!job.s0) job.s0 = bridge.oppForecastSample(sb.bytes, 0, 0);
                    if (!job.s1) job.s1 = bridge.oppForecastSample(sb.bytes, 1, job.s0.draws);
                }
                const ofc = bridge.oppForecastCombine(job.s0.sent, job.s1.sent);
                settle(bridge.specFinish(bot, true, ofc));
            } catch (error) {
                fail(error);
            }
        };

        const step = () => {
            if (settled) return;
            if (job.aborted) return settle(null);
            if (job.subFailed) return finish();
            if (job.bothReady) return finish();
            let more = false;
            try {
                more = bridge.specStep(bot, SPEC_CHUNK);
            } catch (error) {
                return fail(error);
            }
            if (!more) job.searchDone = true;
            if (job.bothReady || job.subFailed) return finish();
            if (!job.searchDone) {
                yieldNow(step);
            }
            // If job.searchDone is true, wait event-driven for onOfc / onWake / watchdog (zero busy-poll).
        };

        job.watchdog = setTimeout(() => {
            job.subFailed = true;
            finish();
        }, SPEC_WATCHDOG_MS);

        // dispatch both halves before the first slice
        job.wantGen = 0;
        if (!dispatchOfc(job, subs && subs[0], 0, 0, 0)) job.subFailed = true;
        if (!job.subFailed) dispatchOfc(job, subs && subs[1], 1, sb.guessDraws, 0);
        if (job.skipSpecSteps) {
            // Opening empty board: predictor almost always switches straight to Stack (discarding
            // any speculative Normal search). Wait event-driven for the two parallel forecast halves
            // without contending for CPU; specFinish still completes Normal synchronously if needed
            // (100% bit-identical).
            job.searchDone = true;
            if (job.bothReady || job.subFailed) finish();
        } else {
            step();
        }
    });
}

// --- protocol --------------------------------------------------------------

function postOutputs(data, reset, move, job) {
    const elapsed = now() - job.startedAt;
    const modeName = ['normal', 'STACK', 'REN', 'normal (after REN)'][bridge.mode(bot)] || '?';
    self.postMessage({
        type: 'debug',
        message: `${reset ? 'Tree RESET' : 'Tree REUSED'} (v3 REN AI); node budget=${botNodes}; mode=${modeName}` +
            (job.speculated ? `; forecast=${job.speculated} (${job.usedSubs ? '2 helpers' : 'local'}), think=${elapsed.toFixed(1)} ms` : '')
    });
    self.postMessage({
        type: 'decisionWork',
        nodesAdded: botNodes,
        absoluteLimit: botNodes,
        budget: Math.max(1, Math.floor(Number(data.nodeLimit) || 1))
    });
    self.postMessage({ type: 'nodeCount', count: bridge.nodeCount(bot), template: null, shift: 0 });
    // `mode` and `forecast` are extra fields (the simulator ignores them; diagnostics use them).
    const mode = bridge.mode(bot);
    const forecast = job.speculated ? (job.usedSubs ? 'helpers' : 'local') : null;
    if (!move) {
        self.postMessage({
            type: 'noLegalMove',
            requestId: data.requestId ?? null,
            mode,
            forecast,
            reason: 'no-legal-placement'
        });
        return;
    }
    self.postMessage({ type: 'move', requestId: data.requestId ?? null, mode, forecast, ...move });
}

async function postAnalysis(data) {
    // a second analyze before this one finished replaces it (the simulator sends one at a time)
    abortActive();
    const reset = ensureBot(data);
    const job = {
        id: ++requestSerial,
        startedAt: now(),
        sb: null,
        s0: null,
        s1: null,
        wantGen: 0,
        bothReady: false,
        searchDone: false,
        subFailed: false,
        aborted: false,
        speculated: 0,
        usedSubs: false,
        watchdog: null,
        onOfc: null
    };
    active = job;
    let move = null;
    try {
        // Speculation is only worthwhile when helper workers are ready AND we are in Normal mode.
        const useHelpers = Boolean(subsReady && subs && !subs.some(s => s.dead));
        const maySpeculate = useHelpers && bridge.supported() && bridge.mode(bot) === 0;
        job.sb = maySpeculate ? bridge.specBegin(bot, data) : null;
        if (job.sb) {
            job.speculated = 1;
            job.usedSubs = true;
            job.skipSpecSteps = isEmptyBoard(data.board);
            move = await runSpec(job);
        } else {
            // not a speculatable decision or helpers unavailable: run single-worker analyze directly
            move = bridge.analyze(bot, data);
        }
    } finally {
        if (job.watchdog) clearTimeout(job.watchdog);
        if (active === job) active = null;
    }
    if (job.aborted) return;
    postOutputs(data, reset, move, job);
}

function handle(data) {
    if (data.type === 'analyze') {
        postAnalysis(data).catch(error => {
            self.postMessage({ type: 'error', message: String((error && error.stack) || error) });
        });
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
        abortActive();
        if (data.hard && bot) {
            bridge.destroy(bot);
            bot = 0;
            botNodes = 0;
            botSeed = 0;
        }
    } else if (data.type === 'pause' || data.type === 'stop') {
        abortActive();
    } else if (data.type === 'status') {
        // diagnostics / benchmark: are the helper workers ready and is a decision in flight?
        self.postMessage({
            type: 'status',
            requestId: data.requestId ?? null,
            subs: subs ? subs.length : 0,
            subsReady,
            bot: Boolean(bot),
            nodes: botNodes
        });
    }
}

self.onmessage = event => {
    ready.then(() => handle(event.data || {})).catch(error => {
        self.postMessage({ type: 'error', message: String(error && error.stack || error) });
    });
};
