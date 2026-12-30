/* ai-v3 REN AI worker. Same message protocol as cold-clear-wasm-worker.js, backed by ren-ai-look.wasm.
 *
 * Incoming:  analyze | commit | addNextPiece | reset | pause | stop | status
 * Outgoing:  debug | decisionWork | nodeCount | move | noLegalMove | error | status
 *
 * Two decision paths:
 *
 * - Untimed (`thinkTimeMs` absent or <= 0, or `background: false`): one complete blocking decision
 *   at the node budget, the `combined-v2` behaviour. This is the offline path
 *   (check_ren_worker.js, bench_parallel_wasm.js, bench_corpus_wasm.js); it is kept 100%
 *   bit-identical and never starts background thinking.
 * - Timed (`thinkTimeMs > 0` and `background !== false`, what the simulator sends): Cold
 *   Clear-style time slicing plus *full* thinking ahead.
 *     EVERY timed decision answers within `thinkTimeMs` (the simulator starts the piece at that moment anyway), however
 *     tense the position: each part searches as deep as fits in its share of the time (`job.due`, `v3_set_due`), and what
 *     needs longer is done ahead, while the piece before is still being moved.
 *     Normal: `v3_spec_begin_timed` (consumes and specializes the pre-rerooted `bg_next` tree of
 *     this turn's position), the search advances in ~4 ms slices. A decision that begins a stack gives its time to the
 *     stack search. There is no time for the deep confirmation of a search2p override: it goes ahead without.
 *     Stack: `v3_stack_step_begin(use_bg=1)` (specializes the pre-searched `bg_stack` tree on the
 *     new position), slices, and the exact plan tail. On a hit the search starts at 90k-120k nodes,
 *     so it tops up to the FULL node budget in a few ms.
 *     REN: ~0.4 ms, stays blocking.
 *   After every timed decision in Normal/Done/Stack mode, background thinking (`startBackground`)
 *   keeps expanding the *next* position's tree during the 250-800 ms piece-fall / line-clear
 *   animation. It deliberately keeps running through `commit` and the line-clear delay and is only
 *   stopped by `analyze`, `reset`, `pause` and `stop`.
 *
 * Multi-worker (Normal mode): the expensive `opp_forecast` that feeds the REN-start predictor is
 * computed by two helper workers while this worker runs the Normal search speculatively in
 * MessageChannel slices. The forecast is verified bit for bit (the RNG draws of sample 0 are
 * returned, and sample 1 is re-run if the speculative skip was wrong), so the untimed move is
 * identical to a single-worker `analyze`. When nested workers are unavailable the same steps run
 * synchronously on this worker.
 *
 * The helper pool has min(4, max(2, hardwareConcurrency - 1)) workers (up to 4). The deep
 * confirmation of a search2p override is split over all of them (status 3 from the main wasm
 * captures a serialized job; helpers run one rollout per message; the main worker applies the exact
 * early-end rule through the wasm and replays the decision with the verdict). Helpers are spawned and
 * their wasm is compiled at load time, so no startup cost is paid at confirmation. A missing helper
 * pool, a slow start or a crash falls back to the one-thread blocking confirmation; late helper
 * results of a cancelled job are ignored by job id and can never touch the next decision.
 */

/* This is the REN AI of ren-ai-worker.js plus a look-ahead while stacking: in a tense position the choices "stack on",
 * "start the REN now" and "hand the game to the normal bot" are each played on for 8 s in 8 futures (visible information
 * only) against an opponent that thinks 8k nodes a move, on the helper workers, while this worker searches the stacking move
 * and already while the piece before is still being moved. It acts only when one more move first would be too late. See `startLook`.
 */

'use strict';

importScripts('./ren-ai-look-wasm.js?v=ren-ai-look-11');

const WORKER_DEFAULT_SEED = 0x5eed1234;
// The tuned bot is `own30` (30k nodes); the simulator's Cold Clear node limits are much larger.
// A Cold Clear node is far cheaper than a v3 search node, so the simulator's limit is used as the
// search budget directly (the default 120k is the tuned-in-practice budget).
const V3_DEFAULT_NODES = 120000;

// Search expansions per MessageChannel slice (small enough to handle helper replies promptly).
// One expansion installs a whole leaf's children (~30 nodes), so 512 steps is ~10k-15k nodes.
const SPEC_CHUNK = 512;
// Timed path: the slice size adapts to the host so one slice is ~4 ms (a fixed expansion count is
// hugely machine-dependent: 256 expansions install ~10k-30k nodes, i.e. 4-60 ms).
const TIMED_SPEC_CHUNK = 64;
const TIMED_SPEC_MIN = 16;
const TIMED_SPEC_MAX = 512;
const TIMED_STACK_CHUNK = 64;
// A helper that has not answered by then no longer blocks the decision: compute the sample locally.
const SPEC_WATCHDOG_MS = 5000;
// Give up on the helper workers when they are not ready shortly after boot.
const SUB_READY_TIMEOUT_MS = 10000;
// If no helper makes progress on a confirmation for this long, treat it as failed and finish locally.
const CONFIRM_WATCHDOG_MS = 5000;
// Anytime deep confirmation: after this long decide on the future pairs finished so far (mean gain > 0 keeps
// the override); with fewer than CONFIRM_MIN_PAIRS the usual move is played. 0 = no cap (exact, for tests).
const CONFIRM_CAP_MS = 250;
const CONFIRM_CAP_SLOW_MS = 150;
const CONFIRM_MIN_PAIRS = 3;

// Background thinking between moves (Cold Clear uses 8 ms slices; ~14 ms keeps preemption <=15 ms
// while giving ~78% duty cycle under browser 4 ms timer clamping so 250 ms reaches full 120k nodes).
const BG_STEP = 128;
const BG_SLICE_MS = 14;

// nodes, opponent's thousand nodes, futures, horizon ms, margin, height (own rows + garbage on its way) from which to look,
// hand-over allowed, light rollouts, threads, "one move later" is asked too, fuel rows from which a REN that is as safe starts at once:
// the setting "fo" of the native test (runs/az/match95b.sh: 200 games, losses 17 -> 4)
const LOOK_SPEC = '1000,8,8,8000,0.12,12,1,1,1,1,12';
// a device too slow for that (a phone, a PC busy with something else): a lighter opponent (2k nodes) and 5 s; one future costs about 0.3 of the deep one
const LOOK_SPEC_LIGHT = '1000,2,8,5000,0.12,12,1,1,1,1,12';
const LIGHT_COST = 0.3;
// decide on what has been played by then (the futures normally end while the stacking move is still searched)
// (longer when stacking on is known to die in some future: then the other choices are worth the wait)
const LOOK_CAP_MS = 200;
const LOOK_CAP_DANGER_MS = 250;
const LOOK_PATIENCE_MS = 70;
// timed decisions: the answer leaves this long before `thinkTimeMs`; the search and the wait for the look-ahead end at these shares
// of the time (the rest: the gap rule's second search)
const REPLY_MARGIN_MS = 5;
const SEARCH_SHARE = 0.65;
const NORMAL_SHARE = 0.9; // a normal move: nothing long comes after its search,
const TENSE_SHARE = 0.3; // unless it is tense: then the two-player search
const LOOK_SHARE = 0.7;
const STAGE_SHARE = 0.95; // the helpers play the two-player search until then
// a look-ahead that could not be started early has this little time: the light one below this
const DEEP_LOOK_MIN_MS = 150;
/** ms from the start of the decision at which this share of its time is used up (untimed: never) */
const shareMs = (job, share) => job.timed ? Math.max(1, (job.thinkMs - REPLY_MARGIN_MS) * share) : Infinity;
/** When the decision began: when it was asked for (the message may have waited for a slice of thinking ahead), MIN_LEFT_MS always left. */
const MIN_LEFT_MS = 25;
const startOf = data => {
    const t = now(), sent = Number(data.sentAt) - performance.timeOrigin;
    return sent < t ? Math.max(sent, Math.min(t, t - (Number(data.thinkTimeMs) || 0) + MIN_LEFT_MS)) : t;
};
const setDue = job => bridge.setDue(job.timed ? Math.max(0.5, job.thinkMs - REPLY_MARGIN_MS - (now() - job.startedAt)) : 0);

let bridge = null;
let bot = 0;
let botNodes = 0;
let botSeed = 0;

// background-thinking loop (= cold-clear-wasm-worker.js: stopBackground/startBackground)
let backgroundTimer = null;
let backgroundToken = 0;

// helper workers (2): [ { worker, ready, busy, dead } ] or null
let subs = null;
let subsReady = false;

// Simulator rule set (V3_RULES JSON, P0-3). The wasm instance fixes its rules on first use, so this
// is set before the first bot is created and pushed to every helper worker before its first forecast.
let rulesJson = null;
let rulesApplied = null;

// one in-flight analyze request
let active = null;
let requestSerial = 0;
// one in-flight external confirmation job (see runConfirmPhase)
let currentConfirm = null;
let confirmSerial = 0;
// diagnostics of the last completed external confirmation (status message / tests / benchmarks)
let lastConfirm = null;
// incremented by abortActive() (analyze/reset/pause/stop/rechoose) so an async decision that
// blocked in wasm (search2p) can notice that a control message arrived meanwhile and drop its move
let controlEpoch = 0;
// one look-ahead at a time
let currentLook = null;
let lookSerial = 0;
// the two-player search of the decision being made, on the helpers (see runStage)
let currentStage = null;
let stageSerial = 0;
// the look-ahead at the next decision, started early (see startNextLook)
let nextLook = null;
// running mean of one look-ahead future on a helper; a phone needs far longer than a PC
let lookTaskMs = 0; // of a light one: a deep one counts LIGHT_COST of its time
const SLOW_TASK_MS = 45;
const TOO_SLOW_FOR_DEEP_MS = 75;
let lookDeep = true;
const isSlow = () => lookTaskMs > SLOW_TASK_MS;

const ready = V3WasmBridge.load().then(value => {
    bridge = value;
    // without helpers the confirmation runs on this worker, sliced and with the same time cap
    setExternalConfirmEnabled(true);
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

// --- simulator rules -------------------------------------------------------

function setRules(value) {
    if (value === null || value === undefined) return true;
    const text = typeof value === 'string' ? value : JSON.stringify(value);
    if (!text) return true;
    if (rulesApplied === text) return true;
    if (!bridge) throw new Error('V3_RULES was sent before the wasm module loaded');
    if (!bridge.setSetting('V3_RULES', text)) {
        throw new Error('V3_RULES was refused: this worker already used a different rule set (start a new game / restart the worker)');
    }
    rulesApplied = text;
    rulesJson = text;
    pushRulesToSubs();
    return true;
}

function pushRulesToSubs() {
    if (!subs || rulesJson === null) return;
    for (const sub of subs) {
        if (sub.dead) continue;
        try { sub.worker.postMessage({ type: 'rules', rules: rulesJson }); } catch (_) { /* ignore */ }
    }
}

// --- helper workers --------------------------------------------------------

// Production helper count: min(4, max(2, hardwareConcurrency - 1)), 8 on 16 or more hardware threads. A host may override this for
// benchmarks/tests through self.__REN_AI_HELPERS__.
function desiredHelperCount() {
    if (typeof self !== 'undefined' && self && self.__REN_AI_HELPERS__ !== undefined) {
        const n = Math.floor(Number(self.__REN_AI_HELPERS__));
        if (Number.isFinite(n) && n >= 1) return Math.min(16, n);
    }
    const hc = (typeof self !== 'undefined' && self.navigator) ? Math.floor(Number(self.navigator.hardwareConcurrency)) : 0;
    // 16 or more hardware threads: one helper per future, so "stack on" is over in one round; from 24 the other choices go faster too
    if (hc >= 24) return 12;
    if (hc >= 16) return 8;
    if (Number.isFinite(hc) && hc > 0) return Math.min(4, Math.max(2, hc - 1));
    return 2;
}

function setExternalConfirmEnabled(on) {
    if (bridge && bridge.setExternalConfirm && bridge.externalConfirmSupported && bridge.externalConfirmSupported()) {
        try { bridge.setExternalConfirm(Boolean(on)); } catch (_) { /* ignore */ }
    }
}

function spawnSubworkers() {
    if (!bridge || !bridge.supported() || typeof Worker === 'undefined') return;
    try {
        const qs = (typeof self !== 'undefined' && self.location && self.location.search) ? self.location.search : '?v=ren-ai-look-11';
        const make = () => {
            const worker = new Worker('./ren-ai-look-subworker.js' + qs);
            return {
                worker, ready: false, busy: false, dead: false, busyKind: null,
                confirmLoadedJobId: 0, pendingLoadJobId: 0, confirmJobId: 0, confirmTaskK: -1
            };
        };
        const list = [];
        const count = desiredHelperCount();
        for (let i = 0; i < count; i++) list.push(make());
        for (const sub of list) {
            sub.worker.onmessage = event => onSubMessage(sub, event.data || {});
            sub.worker.onerror = () => onHelperWorkerError(sub);
            const init = { type: 'init', wasmUrl: './ren-ai-look.wasm' + qs, module: bridge.module };
            if (rulesJson !== null) init.rules = rulesJson;
            sub.worker.postMessage(init);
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

/** Terminate every helper; later confirmations run on this worker (runConfirmLocally). */
function terminateSubs() {
    if (subs) {
        for (const sub of subs) {
            sub.dead = true;
            try { sub.worker.terminate(); } catch (_) { /* ignore */ }
        }
    }
    subs = null;
    subsReady = false;
    if (currentStage) endStage(currentStage); // the decision plays the rest itself, as time allows
    if (currentLook && currentLook.job) playLookHere(currentLook);
    else if (currentLook) { currentLook = null; nextLook = null; }
}

function killSubs() {
    terminateSubs();
    if (active) {
        active.subFailed = true;
        if (active.onWake) active.onWake();
    }
}

function onHelperWorkerError(sub) {
    sub.dead = true;
    // A helper crash makes the worker fall back to one thread (current confirmation finishes
    // locally on the main wasm instance, future decisions run the blocking path).
    if (currentConfirm && !currentConfirm.finished) {
        currentConfirm.failed = true;
        terminateSubs();
        confirmWake(currentConfirm, 'failed');
    } else {
        terminateSubs();
        if (active) {
            active.subFailed = true;
            if (active.onWake) active.onWake();
        }
    }
}

function onSubMessage(sub, message) {
    if (message.type === 'ready') {
        sub.ready = true;
        subsReady = Boolean(subs) && subs.every(s => s.ready);
        if (subsReady) setExternalConfirmEnabled(true);
        if (subsReady) warmUpCode();
        return;
    }
    if (message.type === 'lookResult') {
        if (sub.busyKind === 'look') { sub.busy = false; sub.busyKind = null; }
        lookTaskMs += ((Number(message.ms) || 0) * (sub.lookDeep ? LIGHT_COST : 1) - lookTaskMs) * 0.2;
        const look = currentLook;
        if (look && look.jobId === message.jobId) recordLook(look, message.act, message.i, message.res);
        if (currentLook) pumpLook(currentLook);
        return;
    }
    if (message.type === 'stageResult') {
        if (sub.busyKind === 'stage') { sub.busy = false; sub.busyKind = null; }
        const st = currentStage;
        if (st && st.jobId === message.jobId) {
            st.out--;
            st.played++;
            st.taskMs = Math.max(st.taskMs, Number(message.ms) || 0);
            bridge.stageGive(message.k, message.res);
            pumpStage(st);
        }
        if (currentLook) pumpLook(currentLook);
        return;
    }
    if (message.type === 'confirmLoaded') {
        if (sub.pendingLoadJobId === message.jobId) sub.pendingLoadJobId = 0;
        if (message.ok) {
            sub.confirmLoadedJobId = message.jobId;
            if (currentConfirm && !currentConfirm.finished) {
                armConfirmWatchdog(currentConfirm);
                confirmWake(currentConfirm, 'loaded');
            }
        } else {
            sub.dead = true;
            onHelperWorkerError(sub);
        }
        return;
    }
    if (message.type === 'confirmResult') {
        if (sub.busyKind === 'confirm' && sub.confirmJobId === message.jobId && sub.confirmTaskK === message.k) {
            sub.busy = false;
            sub.busyKind = null;
            sub.confirmTaskK = -1;
        }
        if (currentConfirm && !currentConfirm.finished && currentConfirm.jobId === message.jobId) {
            onConfirmResult(currentConfirm, message);
        }
        if (currentLook) pumpLook(currentLook); // this helper was still busy with an older confirmation
        return;
    }
    if (message.type === 'error') {
        sub.dead = true;
        if (message.phase || message.jobId) {
            onHelperWorkerError(sub);
            return;
        }
        if (active) {
            active.subFailed = true;
            if (active.onWake) active.onWake();
        }
        return;
    }
    if (message.type === 'ofcResult') {
        sub.busy = false;
        sub.busyKind = null;
        if (!active || active.id !== message.id) return; // stale request
        active.onOfc(message);
    }
}

let warmed = null;
/** One extra worker for about a second: see warmUp in ren-ai-look-subworker.js. The game does not wait for it. */
function warmUpCode() {
    if (warmed || !bridge.module) return;
    warmed = 'running';
    const qs = (self.location && self.location.search) ? self.location.search : '?v=ren-ai-look-11';
    const w = new Worker('./ren-ai-look-subworker.js' + qs);
    const end = result => { warmed = result; w.terminate(); };
    w.onmessage = e => { if (e.data && e.data.type === 'warmed') end(e.data); };
    w.onerror = e => end({ error: String(e.message) });
    w.postMessage({ type: 'warm', module: bridge.module, ms: 1200 });
}

function idleSub() {
    if (!subs) return null;
    return subs.find(s => !s.dead && !s.busy) || null;
}

function dispatchOfc(job, sub, smp, skipRng, gen) {
    if (!sub || sub.dead) return false;
    sub.busy = true;
    sub.busyKind = 'ofc';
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
// Debug-mode stacking clear penalty (V3_STACK_CLEARPEN, tenths of the fuel weight k; engine default 30).
let botClearPen = null;
function clearPenFor(data) {
    const n = Math.floor(Number(data.stackClearPen));
    return Number.isFinite(n) && n >= 0 ? Math.min(n, 200) : 30;
}

function ensureBot(data) {
    if (data.rules !== undefined && data.rules !== null) setRules(data.rules);
    else if (rulesJson !== null && rulesApplied !== rulesJson) setRules(rulesJson);
    const nodes = nodesFor(data);
    const seed = seedFor(data);
    const pen = clearPenFor(data);
    if (bot && nodes === botNodes && seed === botSeed && pen === botClearPen) return false;
    stopBackground();
    if (bot) bridge.destroy(bot);
    // the stacker weights are built when the bot is created
    bridge.setSetting('V3_STACK_CLEARPEN', String(pen));
    bot = bridge.create(nodes, seed);
    lookDeep = lookTaskMs <= TOO_SLOW_FOR_DEEP_MS;
    bridge.lookSet(bot, lookDeep ? LOOK_SPEC : LOOK_SPEC_LIGHT);
    botNodes = nodes;
    botSeed = seed;
    botClearPen = pen;
    return true;
}

/** Drop the in-flight request and the pending speculative / stepped search (reset/pause/stop). */
function abortActive() {
    stopBackground();
    controlEpoch++;
    // A pending external confirmation must never resume / apply an old move after a control message.
    if (currentConfirm) cancelConfirmState(currentConfirm);
    if (currentLook && currentLook !== nextLook) endLook(currentLook);
    if (currentStage) endStage(currentStage);
    if (bridge && bridge.confirmCancel) { try { bridge.confirmCancel(); } catch (_) { /* ignore */ } }
    if (active) {
        active.aborted = true;
        if (bot) {
            bridge.specCancel(bot);
            bridge.stackStepCancel(bot);
        }
        active = null;
    }
    requestSerial++;
}

// --- look-ahead while stacking ----------------------------------------------

/** Start the look-ahead of this stacking decision; `job.look` resolves when the bot knows the answer. */
function startLook(job, data) {
    const early = nextLook;
    nextLook = null;
    if (early && bridge.lookNextOk(bot, data)) {
        // played (or still being played) since the last move: usually nothing left to wait for
        early.job = job;
        early.t0 = now();
        job.look = new Promise(resolve => { early.resolve = resolve; });
        if (early.done) finishLook(early);
        else capLook(early);
        return;
    }
    if (early && currentLook === early) currentLook = null;
    if (job.timed && job.thinkMs < DEEP_LOOK_MIN_MS) {
        if (lookDeep) { lookDeep = false; bridge.lookSet(bot, LOOK_SPEC_LIGHT); }
    } else setLookDepth(SLOW_TASK_MS); // the decision waits for all of it: light already on a device that is somewhat slow
    const n = bridge.lookBegin(bot, data); // also resets the answer to "stack on"
    // unforeseen position on a very slow device: the survival check alone; the look-ahead comes back with the next piece
    const look = n && lookTaskMs <= TOO_SLOW_FOR_DEEP_MS ? newLook(n) : null;
    if (!look) return;
    look.job = job;
    look.ren = bridge.mode(bot) === 2;
    job.look = new Promise(resolve => { look.resolve = resolve; });
    capLook(look);
    if (usableHelperCount()) pumpLook(look); else playLookHere(look);
}

/** From here on the decision waits: end the look-ahead at the cap with what has been played. */
function capLook(look) {
    if (look.job.timed) {
        // a REN move itself takes no time, a stacking move needs the rest for its own search
        const end = shareMs(look.job, bridge.mode(bot) === 2 ? 1 : LOOK_SHARE);
        look.timer = setTimeout(() => endLook(look), Math.max(0, end - (now() - look.job.startedAt)));
        return;
    }
    look.timer = setTimeout(() => {
        if (look.asked.size > 1) look.timer = setTimeout(() => endLook(look), LOOK_CAP_DANGER_MS - LOOK_CAP_MS);
        else endLook(look);
    }, LOOK_CAP_MS);
}

function newLook(n) {
    const look = {
        jobId: ++lookSerial, job: null, n, deep: lookDeep, bytes: bridge.lookJob(), res: new Uint32Array(5 * n).fill(0xffffffff),
        queue: [], out: 0, asked: new Set([0]), local: false, early: false, done: false, t0: now(), timer: null, resolve: null
    };
    if (!look.bytes) return null;
    for (let i = 0; i < n; i++) look.queue.push([0, i]);
    currentLook = look;
    return look;
}

/** Deep or light, by the time the last futures took here (back to deep only when clearly fast enough). */
function setLookDepth(limit = TOO_SLOW_FOR_DEEP_MS) {
    const deep = lookTaskMs <= limit * (lookDeep ? 1 : 0.7);
    if (deep === lookDeep) return;
    lookDeep = deep;
    bridge.lookSet(bot, deep ? LOOK_SPEC : LOOK_SPEC_LIGHT);
}

/** After a stacking move: the helpers look ahead at the next decision while this piece is still being moved. */
function startNextLook() {
    nextLook = null;
    if (!usableHelperCount()) return;
    setLookDepth();
    const n = bridge.lookNextBegin(bot);
    const look = n ? newLook(n) : null;
    if (!look) return;
    look.early = true;
    look.ren = bridge.mode(bot) === 2;
    nextLook = look;
    pumpLook(look);
}

function recordLook(look, act, i, res) {
    look.res[act * look.n + i] = res;
    look.out--;
    // stacking on dies somewhere: play the other two choices as well, in the same futures, then (nearly always asked next) "hand over
    // one move later"
    if (act === 0 && res >>> 31) askFor(look, look.ren ? [2, 4] : [1, 2, 4]); // a running REN cannot be started
    if (look.queue.length || look.out > 0) return lookEnough(look);
    const next = bridge.lookStep(bot, look.res, false);
    if (next.need && askFor(look, next.need)) { if (!look.local) pumpLook(look); } else endLook(look);
}

/** Queue every future of these choices that is not asked for yet; false when there was none. */
function askFor(look, choices) {
    let added = false;
    for (const pair of [choices.filter(c => c < 3), choices.filter(c => c >= 3)]) {
        const fresh = pair.filter(c => !look.asked.has(c));
        for (let k = 0; k < look.n; k++) for (const c of fresh) { look.queue.push([c, k]); added = true; }
        for (const c of fresh) look.asked.add(c);
    }
    return added;
}

/** The decision waits only for this look-ahead, for a while now, and half of the futures all live: that is enough to stack on. */
function lookEnough(look) {
    if (!look.job || look.job.timed || !look.job.waitsForLook || currentLook !== look || now() - look.job.startedAt < LOOK_PATIENCE_MS) return;
    let played = 0;
    for (let i = 0; i < look.n; i++) {
        if (look.res[i] === 0xffffffff) continue;
        if (look.res[i] >>> 31) return;
        played++;
    }
    if (2 * played >= look.n) endLook(look);
}

function pumpLook(look) {
    if (!subs || look.local) return;
    for (const sub of subs) {
        if (!look.queue.length) return;
        if (sub.dead || !sub.ready || sub.busy) continue;
        const [act, i] = look.queue.shift();
        sub.busy = true;
        sub.busyKind = 'look';
        sub.lookDeep = look.deep;
        look.out++;
        sub.worker.postMessage({ type: 'lookTask', jobId: look.jobId, act, i, bytes: look.bytes });
    }
}

/**
 * A tense normal move: the helpers play the futures of the two-player search, from the normal search as it is now. Resolves when all
 * are back or at STAGE_SHARE of the time; what is missing then is left out (or played here, as far as time allows).
 */
function runStage(job) {
    if (!usableHelperCount()) return null;
    const bytes = bridge.stageBegin(bot);
    if (!bytes) return null;
    const st = { jobId: ++stageSerial, bytes, asked: new Set(), out: 0, played: 0, taskMs: 0, t0: now(), timer: null, resolve: null };
    currentStage = st;
    const done = new Promise(resolve => { st.resolve = resolve; });
    st.timer = setTimeout(() => endStage(st), Math.max(0, shareMs(job, STAGE_SHARE) - (now() - job.startedAt)));
    pumpStage(st);
    return done.then(() => { job.timing.stage = { ms: now() - st.t0, played: st.played, asked: st.asked.size, taskMs: st.taskMs }; });
}

function pumpStage(st) {
    const open = bridge.stageWant().filter(k => !st.asked.has(k));
    if (!open.length && st.out <= 0) return endStage(st);
    for (const sub of subs || []) {
        if (!open.length) return;
        if (sub.dead || !sub.ready || sub.busy) continue;
        const k = open.shift();
        st.asked.add(k);
        sub.busy = true;
        sub.busyKind = 'stage';
        st.out++;
        sub.worker.postMessage({ type: 'stageTask', jobId: st.jobId, k, bytes: st.bytes });
    }
}

function endStage(st) {
    if (currentStage !== st) return;
    currentStage = null;
    clearTimeout(st.timer);
    st.resolve();
}

/** No (more) helpers: play the rest on this worker, one future per turn of the event loop, until the cap. */
function playLookHere(look) {
    if (look.local) return;
    look.local = true;
    // what a lost helper was playing stays unplayed: `lookStep` ignores it
    look.out = 0;
    if (!bridge.lookLoad(look.bytes)) return endLook(look);
    const step = () => {
        if (currentLook !== look) return;
        if (!look.queue.length || now() - look.t0 >= LOOK_CAP_MS) return endLook(look);
        const [act, i] = look.queue.shift();
        look.out++;
        bridge.setDue(0);
        const res = bridge.lookTask(act, i);
        if (look.job) setDue(look.job);
        recordLook(look, act, i, res);
        setTimeout(step, 0);
    };
    setTimeout(step, 0);
}

function endLook(look) {
    if (currentLook !== look) return;
    currentLook = null;
    clearTimeout(look.timer);
    look.done = true;
    if (look.job) finishLook(look); // else the decision it is for has not come yet
}

function finishLook(look) {
    if (!look.job.aborted && bot) {
        const { act } = bridge.lookStep(bot, look.res, true);
        look.job.timing.look = {
            act: ['stack', 'fire', 'hand'][act], ms: now() - look.t0, here: look.local, early: look.early, deep: look.deep,
            played: look.res.reduce((s, x) => s + (x !== 0xffffffff), 0),
            deaths: [0, 1, 2, 3, 4].map(a => look.res.slice(a * look.n, (a + 1) * look.n).reduce((s, x) => s + (x !== 0xffffffff && x >>> 31), 0))
        };
    }
    look.resolve();
}

// --- external deep confirmation (helper workers + exact early-end rule) ----

function confirmWake(state, why) {
    if (state.watchdog) {
        clearTimeout(state.watchdog);
        state.watchdog = null;
    }
    const w = state.wake;
    if (w) {
        state.wake = null;
        w(why);
    }
}

function armConfirmWatchdog(state) {
    if (state.watchdog) clearTimeout(state.watchdog);
    state.watchdog = setTimeout(() => {
        state.watchdog = null;
        if (state.finished || state.aborted || state.verdict) return;
        state.failed = true;
        terminateSubs();
        confirmWake(state, 'timeout');
    }, CONFIRM_WATCHDOG_MS);
}

function cancelConfirmState(state) {
    if (!state) return;
    state.aborted = true;
    if (state.watchdog) {
        clearTimeout(state.watchdog);
        state.watchdog = null;
    }
    const w = state.wake;
    if (w) {
        state.wake = null;
        w('abort');
    }
    if (currentConfirm === state) currentConfirm = null;
}

function waitConfirm(state) {
    if (state.verdict || state.failed || state.aborted || state.job.aborted) {
        return Promise.resolve('ready');
    }
    return new Promise(resolve => { state.wake = resolve; });
}

function confirmCapMs() {
    const o = (typeof self !== 'undefined' && self) ? self.__REN_AI_CONFIRM_CAP_MS__ : undefined;
    return o !== undefined ? Math.max(0, Number(o) || 0) : isSlow() ? CONFIRM_CAP_SLOW_MS : CONFIRM_CAP_MS;
}

/** Time is up: decide on the finished pairs (slot 2i = usual move, 2i + 1 = override, same future). */
function confirmDecideNow(state) {
    if (state.verdict || state.finished || state.aborted) return;
    const u = new Float32Array(state.utils.buffer);
    let gain = 0;
    let pairs = 0;
    for (let i = 0; i < state.nf; i++) {
        if (((state.doneMask >>> (2 * i)) & 3) !== 3) continue;
        gain += u[2 * i + 1] - u[2 * i];
        pairs++;
    }
    state.capped = true;
    state.pairs = pairs;
    state.verdict = pairs >= CONFIRM_MIN_PAIRS && gain > 0 ? 1 : 2;
    confirmWake(state, 'cap');
}

function confirmCheck(state) {
    if (state.verdict) return state.verdict;
    const v = bridge.confirmCheckJob(state.utils, state.doneMask);
    if (v === 1 || v === 2) state.verdict = v;
    return state.verdict;
}

function recordConfirmResult(state, k, utilityBits) {
    if (k < 0 || k >= state.total) return false;
    const bit = (1 << k) >>> 0;
    if ((state.doneMask & bit) !== 0) return false;
    state.utils[k] = utilityBits >>> 0;
    state.doneMask = (state.doneMask | bit) >>> 0;
    state.doneCount++;
    return true;
}

function onConfirmResult(state, message) {
    if (state.finished || state.aborted || state.verdict) return;
    if (!recordConfirmResult(state, message.k | 0, message.utilityBits)) return;
    const k = message.k | 0;
    if (state.taskMs) state.taskMs[k] = Number(message.ms) || 0;
    armConfirmWatchdog(state);
    confirmCheck(state);
    confirmWake(state, 'result');
}

function dispatchConfirmTasks(state) {
    if (!subs || state.finished || state.aborted || state.failed || state.verdict) return;
    for (const sub of subs) {
        if (sub.dead || sub.busyKind === 'ofc' || sub.busy) continue;
        if (sub.pendingLoadJobId === state.jobId) continue;
        if (sub.confirmLoadedJobId !== state.jobId) continue;
        if (state.nextK >= state.total) break;
        const k = state.nextK++;
        sub.busy = true;
        sub.busyKind = 'confirm';
        sub.confirmJobId = state.jobId;
        sub.confirmTaskK = k;
        try {
            sub.worker.postMessage({ type: 'confirmTask', jobId: state.jobId, k });
        } catch (_) {
            sub.busy = false;
            sub.busyKind = null;
            sub.dead = true;
            onHelperWorkerError(sub);
            return;
        }
    }
}

/** Finish the remaining rollouts on the main wasm instance (crash/timeout fallback). */
async function runConfirmLocally(state) {
    if (subs) terminateSubs();
    for (let k = 0; k < state.total && !state.verdict; k++) {
        const bit = (1 << k) >>> 0;
        if ((state.doneMask & bit) !== 0) continue;
        if (state.aborted || state.job.aborted) return;
        if (state.capMs > 0 && now() - state.t0 >= state.capMs) { confirmDecideNow(state); return; }
        let r = null;
        try {
            r = bridge.confirmLocalTask(k);
        } catch (_) {
            r = null;
        }
        if (!r) { state.localError = true; return; }
        state.localTasks++;
        recordConfirmResult(state, k, r.utilityBits);
        confirmCheck(state);
        // let reset / pause / stop / retry messages in between two rollouts
        if (!state.verdict) await new Promise(resolve => setTimeout(resolve, 0));
    }
}

async function fallbackOneThread(job, callFn) {
    // Drop the captured job and run the same decision synchronously on one thread (bit-identical).
    if (bridge && bridge.confirmCancel) bridge.confirmCancel();
    const supported = Boolean(bridge && bridge.externalConfirmSupported && bridge.externalConfirmSupported());
    if (supported) bridge.setExternalConfirm(false);
    let move;
    try {
        move = callFn();
        if (bridge && bridge.lastNeedsConfirm) {
            // defensive: should never happen with external confirmation disabled
            bridge.confirmCancel();
            move = callFn();
        }
    } finally {
        if (supported) {
            // helpers were deliberately disabled only for this one decision
            if (bridge.externalConfirmSupported()) bridge.setExternalConfirm(true);
        }
    }
    return move;
}

function usableHelperCount() {
    if (!subs || !subsReady) return 0;
    let n = 0;
    for (const s of subs) if (!s.dead && s.ready) n++;
    return n;
}

async function runConfirmPhase(job, callFn) {
    let state = null;
    try {
        const bytes = bridge.pendingConfirmJob();
        const info = bridge.pendingConfirmInfo();
        const helpers = usableHelperCount();
        if (!bytes || !info || !info.nf || !info.total || !bridge.externalConfirmSupported || !bridge.externalConfirmSupported()) {
            return await fallbackOneThread(job, callFn);
        }
        state = {
            job, jobId: ++confirmSerial, bytes, nf: info.nf, total: info.total,
            utils: new Uint32Array(128), doneMask: 0, doneCount: 0, verdict: 0,
            failed: helpers === 0, aborted: false, finished: false, nextK: 0,
            capMs: confirmCapMs(), capTimer: null, capped: false, pairs: 0,
            wake: null, watchdog: null, localTasks: 0, localError: false,
            helperCount: helpers, taskMs: new Array(info.total).fill(0), t0: now()
        };
        job.confirmState = state;
        currentConfirm = state;
        // Send the job to every healthy helper; busy helpers receive it right after their old task.
        if (state.capMs > 0) state.capTimer = setTimeout(() => confirmDecideNow(state), state.capMs);
        for (const sub of (helpers ? subs : [])) {
            if (sub.dead) continue;
            try {
                sub.pendingLoadJobId = state.jobId;
                sub.worker.postMessage({ type: 'confirmLoad', jobId: state.jobId, bytes });
            } catch (_) {
                sub.dead = true;
            }
        }
        armConfirmWatchdog(state);
        for (;;) {
            if (state.aborted || job.aborted) break;
            if (state.verdict) break;
            if (state.failed) {
                await runConfirmLocally(state);
                if (state.aborted || job.aborted) break;
                if (!state.verdict && state.localError) {
                    // could not finish locally: rerun the decision one-thread from the restored snapshot
                    break;
                }
                if (!state.verdict && state.doneCount >= state.total) confirmCheck(state);
                if (!state.verdict) state.localError = true; // force fallback below if still undecided
                break;
            }
            dispatchConfirmTasks(state);
            if (state.verdict) break;
            const why = await waitConfirm(state);
            if (why === 'timeout') state.failed = true;
        }
        if (state.capTimer) { clearTimeout(state.capTimer); state.capTimer = null; }
        if (state.watchdog) { clearTimeout(state.watchdog); state.watchdog = null; }
        if (state.wake) { const w = state.wake; state.wake = null; w('done'); }
        state.finished = true;
        if (currentConfirm === state) currentConfirm = null;
        job.confirmState = null;
        if (state.aborted || job.aborted) return null;
        if (state.verdict === 1 || state.verdict === 2) {
            const keep = state.verdict === 1;
            lastConfirm = {
                jobId: state.jobId, verdict: keep ? 'keep' : 'veto', rolls: state.doneCount,
                helpers: state.helperCount, localTasks: state.localTasks, total: state.total,
                doneMask: state.doneMask >>> 0, capped: state.capped, pairs: state.pairs,
                utils: Array.from(state.utils).slice(0, state.total),
                taskMs: state.taskMs ? state.taskMs.slice() : [],
                wallMs: now() - state.t0
            };
            if (job.timed) bridge.setDue(job.thinkMs); // the decision is played again up to here, then takes the verdict
            const ok = bridge.confirmResume(keep, state.doneCount);
            if (!ok) return await fallbackOneThread(job, callFn);
            let move = callFn();
            if (bridge && bridge.lastNeedsConfirm) {
                // Unexpected second confirmation request: cancel and run the one-thread path.
                bridge.confirmCancel();
                return await fallbackOneThread(job, callFn);
            }
            return move;
        }
        return await fallbackOneThread(job, callFn);
    } catch (error) {
        if (state) {
            if (state.capTimer) clearTimeout(state.capTimer);
            if (state.watchdog) clearTimeout(state.watchdog);
            state.finished = true;
            if (currentConfirm === state) currentConfirm = null;
            job.confirmState = null;
        }
        if (job.aborted) return null;
        if (bridge && bridge.confirmCancel) { try { bridge.confirmCancel(); } catch (_) { /* ignore */ } }
        // last resort: run the decision as one-thread
        try {
            const supported = Boolean(bridge && bridge.externalConfirmSupported && bridge.externalConfirmSupported());
            if (supported) bridge.setExternalConfirm(false);
            return callFn();
        } catch (_) {
            throw error;
        }
    }
}

async function decideCall(job, callFn) {
    let move = callFn();
    if (bridge && bridge.lastNeedsConfirm) {
        bridge.lastNeedsConfirm = false;
        job.confirmRan = true;
        bridge.setDue(0);
        const t0 = now();
        move = await runConfirmPhase(job, callFn);
        if (job.timing) job.timing.confirmMs = now() - t0;
        if (job.aborted) return null;
    }
    return move;
}

// --- background thinking ---------------------------------------------------

function postNodeCount(count) {
    self.postMessage({ type: 'nodeCount', count: count >>> 0, template: null, shift: 0 });
}

/** Cancel the between-move thinking loop and invalidate its token. */
function stopBackground() {
    backgroundToken++;
    if (backgroundTimer !== null) {
        clearTimeout(backgroundTimer);
        backgroundTimer = null;
    }
}

/**
 * Cold Clear-style thinking ahead: while the simulator runs the piece-fall / line-clear animation
 * after our reply, expand the pre-searched tree of the position the game will hand us next, up to
 * `botNodes`, in ~14 ms slices (`v3_bg_step`). Works for BOTH Normal/Done and Stack mode. Only the
 * tree is touched: the saved move and the bot's counters stay as they are, and the next decision
 * specializes the tree on the real position.
 *
 * Uses `setTimeout(..., 0)` (not MessageChannel) so incoming cross-thread `analyze`/`reset`/`pause`
 * messages are never starved behind same-thread port callbacks; `BG_SLICE_MS = 14` keeps preemption
 * under ~15 ms while sustaining ~78% duty cycle in browsers (reaching 120k within a 250 ms gap).
 */
function startBackground(data) {
    if (!bot || !bridge.timedSupported()) return;
    if (data.background === false) return;
    stopBackground();
    const maxNodes = botNodes;
    const token = ++backgroundToken;
    const slice = () => {
        backgroundTimer = setTimeout(() => {
            backgroundTimer = null;
            if (token !== backgroundToken || !bot) return;
            if (active) return; // never race a decision
            const mode = bridge.mode(bot);
            if (mode !== 0 && mode !== 1 && mode !== 3) return; // only Normal/Done and Stack keep a reusable tree
            const deadline = now() + BG_SLICE_MS;
            let added = 0;
            for (;;) {
                const n = bridge.bgStep(bot, BG_STEP, maxNodes);
                added += n;
                if (n === 0) break;
                if (now() >= deadline) break;
                if (bridge.bgNodeCount(bot) >= maxNodes) break;
            }
            if (added > 0) postNodeCount(bridge.bgNodeCount(bot));
            if (token === backgroundToken && added > 0 && bridge.bgNodeCount(bot) < maxNodes) slice();
        }, 0);
    };
    slice();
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
 * Dispatch both `opp_forecast` halves for an in-flight speculative decision and wire the replies.
 *
 * sample 0 (skip 0) goes to sub0 and sample 1 (skip = guess) to sub1 immediately. When sample 0
 * reports a different draw count, sample 1 is re-run with the true skip and the stale speculative
 * reply is ignored. `canFinish()` decides when the decision may be completed (the untimed path
 * waits for the full search, the timed path also accepts a spent time budget); `finish` is called
 * the moment that is true and both halves are in.
 */
function wireForecast(job, sb, canFinish, finish) {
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
            if (canFinish()) finish();
        }
    };

    job.onWake = () => {
        if ((job.bothReady || job.subFailed) && canFinish()) finish();
    };

    // dispatch both halves before the first slice (with a single helper both halves queue on it)
    job.wantGen = 0;
    if (!dispatchOfc(job, subs && subs[0], 0, 0, 0)) job.subFailed = true;
    if (!job.subFailed) {
        const sub1 = (subs && subs[1]) || (subs && subs[0]);
        if (!dispatchOfc(job, sub1, 1, sb.guessDraws, 0)) job.subFailed = true;
    }
}

/**
 * Run the untimed speculative decision with the helper workers (combined-v2 path, bit-identical).
 * Every step is synchronous with `v3_analyze`: the same search to the same node budget.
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

        let finishing = false;
        const finish = () => {
            if (settled || finishing) return;
            if (job.aborted) return settle(null);
            try {
                if (!job.s0 || !job.s1) {
                    // a helper died or timed out: compute the missing halves here (bit-identical)
                    if (!job.s0) job.s0 = bridge.oppForecastSample(sb.bytes, 0, 0);
                    if (!job.s1) job.s1 = bridge.oppForecastSample(sb.bytes, 1, job.s0.draws);
                }
                const ofc = bridge.oppForecastCombine(job.s0.sent, job.s1.sent);
                finishing = true;
                decideCall(job, () => bridge.specFinish(bot, true, ofc)).then(move => {
                    finishing = false;
                    settle(move);
                }, error => {
                    finishing = false;
                    fail(error);
                });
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

        wireForecast(job, sb, () => job.searchDone, finish);
        step();
    });
}

/**
 * Timed Normal decision (`thinkTimeMs > 0`): `specBeginTimed` first specializes the pre-rerooted background tree of this
 * turn's position, so on a hit the search starts at 90k-115k nodes and is complete within a few milliseconds; otherwise it goes as
 * deep as fits in NORMAL_SHARE (TENSE_SHARE) of the time.
 */
function runTimedNormal(data, job) {
    return new Promise((resolve, reject) => {
        let sb = null;
        const tBegin0 = now();
        job.timing.preNodes = bridge.bgNodeCount(bot);
        try {
            sb = bridge.specBeginTimed(bot, data);
        } catch (error) {
            return reject(error);
        }
        job.timing.beginMs = now() - tBegin0;
        if (!sb) {
            // not a speculatable Normal decision (forced stack start, ...): the blocking path is
            // the only exact one, so this single decision pays the full budget
            try {
                decideCall(job, () => bridge.analyze(bot, data)).then(move => resolve(move), error => reject(error));
            } catch (error) { reject(error); }
            return;
        }
        job.sb = sb;
        job.speculated = 1;
        job.bgHit = bridge.bgHitLast(bot) === 1;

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

        let finishing = false;
        const finish = () => {
            if (settled || finishing) return;
            if (job.aborted) return settle(null);
            try {
                // no forecast of the opponent's attack: only the old start rule read it, the learned start does not
                finishing = true;
                let t0 = now();
                Promise.resolve(tense && !job.timing.starts ? runStage(job) : null).then(() => {
                    t0 = now();
                    if (job.aborted) return null;
                    return decideCall(job, () => bridge.specFinishNow(bot, true, 0)).finally(() => bridge.stageClear());
                }).then(move => {
                    finishing = false;
                    job.timing.finishMs = now() - t0;
                    settle(move);
                }, error => {
                    finishing = false;
                    fail(error);
                });
            } catch (error) {
                fail(error);
            }
        };

        const tense = bridge.specTense(bot);
        job.timing.tense = tense;
        const budgetUsed = () => now() - job.startedAt >= shareMs(job, tense ? TENSE_SHARE : NORMAL_SHARE);
        const canFinish = () => job.searchDone || budgetUsed();
        job.bothReady = true;

        // this decision begins a stack: all of its time for the stack search
        if (bridge.specStarts(bot)) {
            job.timing.starts = true;
            finish();
            return;
        }

        // One slice is sized so it takes ~4 ms on this host: 256 expansions install thousands of
        // nodes at once, which would blow a 50 ms budget by 10-60 ms on a slow machine.
        let chunk = TIMED_SPEC_CHUNK;
        const step = () => {
            if (settled) return;
            if (job.aborted) return settle(null);
            if ((job.bothReady || job.subFailed) && canFinish()) return finish();
            if (job.searchDone || budgetUsed()) return;
            const t0 = now();
            let more = false;
            try {
                more = bridge.specStep(bot, chunk);
            } catch (error) {
                return fail(error);
            }
            const dt = now() - t0;
            if (dt < 2 && chunk < TIMED_SPEC_MAX) chunk = Math.min(TIMED_SPEC_MAX, chunk * 2);
            else if (dt > 8 && chunk > TIMED_SPEC_MIN) chunk = Math.max(TIMED_SPEC_MIN, chunk >> 1);
            if (!more) job.searchDone = true;
            // re-check with the new node count / elapsed time: the slice may have spent the budget
            if ((job.bothReady || job.subFailed) && canFinish()) return finish();
            if (!job.searchDone && !budgetUsed()) return yieldNow(step);
        };
        step();
    });
}

/**
 * Timed Stack decision: the stepped plan search (`v3_stack_step_begin(use_bg=1)/step/finish`).
 * `use_bg=1` consumes the pre-searched Stack tree (the position after the previous move, with the
 * plan shifted by one lock) and specializes it on this position, so a hit starts at 90k-120k
 * nodes. It stops at SEARCH_SHARE of `thinkTimeMs`, and otherwise
 * runs to the full node budget. The finish runs the exact stack tail (abort model, plan fire ->
 * REN, strict stop).
 */
function runTimedStack(data, job) {
    return new Promise((resolve, reject) => {
        let began = false;
        const tBegin0 = now();
        job.timing.preNodes = bridge.bgNodeCount(bot);
        try {
            began = bridge.stackStepBegin(bot, data, true);
        } catch (error) {
            return reject(error);
        }
        job.timing.beginMs = now() - tBegin0;
        const survBg = bridge.survBgHitLast(bot);
        job.timing.survBgHit = (survBg & 1) === 1;
        job.timing.survBgMiss = survBg >>> 1;
        if (!began) {
            // an early Stack exit (broken stack, V3_SABORT, piece cap): the blocking path handles it
            Promise.resolve(job.look).then(() => (job.aborted ? null : decideCall(job, () => bridge.analyze(bot, data)))).then(resolve, reject);
            return;
        }
        job.bgHit = bridge.bgHitLast(bot) === 1;
        let settled = false;
        const settle = move => { if (settled) return; settled = true; resolve(move); };
        const fail = error => { if (settled) return; settled = true; reject(error); };
        let finishing = false;
        const finish = () => {
            if (settled || finishing) return;
            if (job.aborted) {
                bridge.stackStepCancel(bot);
                return settle(null);
            }
            try {
                let t0 = now();
                finishing = true;
                job.waitsForLook = true;
                if (currentLook) lookEnough(currentLook);
                Promise.resolve(job.look).then(() => {
                    job.timing.lookWaitMs = now() - t0;
                    t0 = now();
                    return job.aborted ? null : decideCall(job, () => bridge.stackStepFinish(bot, false));
                }).then(move => {
                    finishing = false;
                    job.timing.finishMs = now() - t0;
                    settle(move);
                }, error => {
                    finishing = false;
                    fail(error);
                });
            } catch (error) {
                fail(error);
            }
        };
        // the slice adapts to the host like the Normal path (target ~4 ms per slice). When getting ready took long (a survival check
        // that was not played ahead), still half of what is left is for the search
        let chunk = TIMED_STACK_CHUNK;
        const ready = now() - job.startedAt;
        const searchEnd = Math.max(shareMs(job, SEARCH_SHARE), ready + (shareMs(job, 1) - ready) * 0.55);
        const step = () => {
            if (settled) return;
            if (job.aborted) {
                bridge.stackStepCancel(bot);
                return settle(null);
            }
            const t0 = now();
            let more = false;
            try {
                more = bridge.stackStep(bot, chunk);
            } catch (error) {
                return fail(error);
            }
            const dt = now() - t0;
            if (dt < 2 && chunk < TIMED_SPEC_MAX) chunk = Math.min(TIMED_SPEC_MAX, chunk * 2);
            else if (dt > 8 && chunk > TIMED_SPEC_MIN) chunk = Math.max(TIMED_SPEC_MIN, chunk >> 1);
            if (!more) return finish();
            if (now() - job.startedAt >= searchEnd) return finish();
            yieldNow(step);
        };
        step();
    });
}

// --- protocol --------------------------------------------------------------

function postOutputs(data, reset, move, job) {
    const elapsed = now() - job.startedAt;
    const modeName = ['normal', 'STACK', 'REN', 'normal (after REN)'][bridge.mode(bot)] || '?';
    const nodes = move && move.nodes ? move.nodes : bridge.nodeCount(bot);
    self.postMessage({
        type: 'debug',
        message: `${reset ? 'Tree RESET' : 'Tree REUSED'} (v3 REN AI); node budget=${botNodes}; mode=${modeName}` +
            (job.timed ? `; timed ${job.thinkMs.toFixed(1)} ms, searched=${nodes} nodes${job.bgHit ? ' (background hit)' : ''}` : '') +
            (job.timing.look ? `; look-ahead: ${job.timing.look.act}, deaths ${job.timing.look.deaths.join('/')}, ${job.timing.look.ms.toFixed(0)} ms` : '') +
            (job.speculated ? `; forecast=${job.speculated} (${job.usedSubs ? '2 helpers' : 'local'}), think=${elapsed.toFixed(1)} ms` : '')
    });
    self.postMessage({
        type: 'decisionWork',
        nodesAdded: nodes,
        absoluteLimit: botNodes,
        budget: Math.max(1, Math.floor(Number(data.nodeLimit) || 1))
    });
    self.postMessage({ type: 'nodeCount', count: bridge.nodeCount(bot), template: null, shift: 0 });
    // `mode`, `forecast` and `timed` are extra fields (the simulator ignores them; diagnostics use them).
    const mode = bridge.mode(bot);
    const forecast = job.speculated ? (job.usedSubs ? 'helpers' : 'local') : null;
    const timed = job.timed ? { thinkMs: job.thinkMs, nodes, bgHit: Boolean(job.bgHit), ...job.timing, totalMs: elapsed } : null;
    if (!move) {
        self.postMessage({
            type: 'noLegalMove',
            requestId: data.requestId ?? null,
            mode,
            forecast,
            timed,
            reason: 'no-legal-placement'
        });
        return;
    }
    // debug (window.RenAiDebug.waitMax with Extended lock-down): play the move as late as the lock-down rules allow
    const wait = data.waitMax ? bridge.waitRoute(bot) : null;
    if (wait) {
        self.postMessage({ type: 'debug', message: `wait route: lock at ${wait.lockAtMs} ms, ${wait.route.length} inputs` });
        self.postMessage({ type: 'move', requestId: data.requestId ?? null, mode, forecast, timed, ...move, route: wait.route, lockAtMs: wait.lockAtMs });
        return;
    }
    self.postMessage({ type: 'move', requestId: data.requestId ?? null, mode, forecast, timed, ...move });
}

async function postAnalysis(data) {
    // a second analyze before this one finished replaces it (the simulator sends one at a time)
    stopBackground();
    abortActive();
    const reset = ensureBot(data);
    const job = {
        id: ++requestSerial,
        startedAt: startOf(data),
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
        onOfc: null,
        onWake: null,
        timed: false,
        thinkMs: 0,
        bgHit: false,
        timing: { beginMs: 0, finishMs: 0, preNodes: 0 },
        bg: data.background !== false,
        confirmRan: false,
        confirmState: null
    };
    active = job;
    let move = null;
    try {
        const thinkMs = Number(data.thinkTimeMs);
        // `background: false` explicitly asks for the blocking reference path: no time slicing and
        // no thinking ahead. The recorded simulator snapshots carry thinkTimeMs=180 with
        // background:false, and the offline checks must stay 100% bit-identical, so this gate is
        // what separates "played at simulator pacing" from "the combined-v2 blocking decision".
        const timed = Number.isFinite(thinkMs) && thinkMs > 0 &&
            data.background !== false && bridge.timedSupported();
        job.timed = timed;
        job.thinkMs = timed ? thinkMs : 0;
        const mode = bridge.mode(bot);
        job.look = null;
        setDue(job);
        // also while a REN runs (go on or hand over): in 200 PC games leaving that out lost 12 instead of 7
        if (mode === 1 || mode === 2) startLook(job, data);
        else if (nextLook) { if (currentLook === nextLook) currentLook = null; nextLook = null; }
        if (!timed) {
            await job.look;
            if (job.aborted) return;
            // EXACT combined-v2 path: one blocking decision at the node budget, no background
            const useHelpers = Boolean(subsReady && subs && !subs.some(s => s.dead));
            const maySpeculate = useHelpers && bridge.supported() && mode === 0;
            job.sb = maySpeculate ? bridge.specBegin(bot, data) : null;
            if (job.sb) {
                job.speculated = 1;
                job.usedSubs = true;
                job.skipSpecSteps = isEmptyBoard(data.board);
                move = await runSpec(job);
            } else {
                // not a speculatable decision or helpers unavailable: single-worker analyze
                move = await decideCall(job, () => bridge.analyze(bot, data));
            }
        } else if (mode === 0) {
            move = await runTimedNormal(data, job);
        } else if (mode === 1) {
            move = await runTimedStack(data, job);
        } else {
            // REN executor: ~0.4 ms median, nothing to slice; at a dangerous height it waits for the look-ahead
            const t0 = now();
            job.waitsForLook = true;
            if (currentLook) lookEnough(currentLook);
            await job.look;
            job.timing.lookWaitMs = now() - t0;
            if (job.aborted) return;
            move = await decideCall(job, () => bridge.analyze(bot, data));
        }
    } finally {
        bridge.setDue(0); // thinking ahead has no such limit
        if (job.watchdog) clearTimeout(job.watchdog);
        // NOTE: `active` stays set here until after the optional control-message yield below, so
        // reset/pause/stop/new-analyze arriving while a blocking search2p was running mark this job
        // aborted instead of letting an old move be posted.
    }
    // The search2p confirmation runs as one blocking wasm call inside finish(); control messages
    // that arrive meanwhile are queued by the worker event loop.  Yield one task before posting
    // the reply so queued reset/pause/stop/analyze messages are processed first; abortActive() then
    // sets job.aborted and the stale move is dropped.  Only decisions that actually ran search2p
    // pay the (one-task) yield; all other decisions keep their existing timing.
    let s2pTriggered = false;
    if (bot && !job.aborted) {
        try {
            const m = bridge.mode(bot);
            if ((m === 0 || m === 3) && bridge.lastTiming) {
                const t = bridge.lastTiming(bot);
                s2pTriggered = Boolean(t && t[5]);
                job.timing.engine = t; // diagnostics
            }
        } catch (_) { s2pTriggered = false; }
    }
    if (s2pTriggered || job.confirmRan) await new Promise(resolve => setTimeout(resolve, 0));
    if (active === job) active = null;
    if (job.aborted) return;
    postOutputs(data, reset, move, job);
    // Start thinking ahead while the simulator animates the piece. Only a timed decision leaves a
    // pre-searchable position; an untimed (offline) decision must stay bit-identical, so it never
    // starts the loop even when the caller did not say `background: false`.
    if (job.timed && job.bg) {
        const m = bridge.mode(bot);
        if (m === 1 || m === 2) startNextLook();
        if (m === 0 || m === 1 || m === 3) startBackground(data);
    }
}

// A Rust panic traps the wasm instance (RuntimeError: unreachable) and leaves its memory unusable: every later
// call fails (memory access out of bounds). Load a fresh instance; the next analyze builds a new bot.
let recovering = null;
function recoverWasm() {
    if (recovering) return recovering;
    stopBackground();
    if (currentConfirm) cancelConfirmState(currentConfirm);
    currentConfirm = null;
    active = null;
    bot = 0; botNodes = 0; botSeed = 0; botClearPen = null;
    rulesApplied = null;
    recovering = V3WasmBridge.load().then(value => {
        bridge = value;
        setExternalConfirmEnabled(true);
        recovering = null;
        return value;
    }, error => { recovering = null; throw error; });
    return recovering;
}

/**
 * Re-decide a piece that is already in play at `data.state = { x, y, rotation }` (e.g. after an
 * interrupted stall route). Blocking normal search restricted to the placements reachable from
 * that state; replies with the same `move` message shape (plus `rechoose: true`).
 */
async function postRechoose(data) {
    stopBackground();
    abortActive();
    const epoch = controlEpoch;
    ensureBot(data);
    if (!bot) {
        self.postMessage({ type: 'error', message: 'rechoose: no bot' });
        return;
    }
    bridge.bgClear(bot);
    const state = data.state || {};
    bridge.lookBegin(bot, data); // no look-ahead in a re-decision: the answer is "stack on"
    const job = {
        id: ++requestSerial, startedAt: now(), aborted: false, confirmRan: false, confirmState: null
    };
    active = job;
    const move = await decideCall(job, () => bridge.rechoose(bot, data, {
        x: state.x,
        y: state.y,
        rotation: state.rotation,
        alreadyHeld: data.alreadyHeld === true || state.alreadyHeld === true
    }));
    // v3_rechoose can also block on search2p: same control-message yield as postAnalysis.
    let s2pTriggered = false;
    if (bot) {
        try {
            const t = bridge.lastTiming ? bridge.lastTiming(bot) : null;
            s2pTriggered = Boolean(t && t[5]);
        } catch (_) { s2pTriggered = false; }
    }
    if (s2pTriggered || job.confirmRan) await new Promise(resolve => setTimeout(resolve, 0));
    if (active === job) active = null;
    if (job.aborted || controlEpoch !== epoch) return; // reset/pause/stop/new analyze arrived meanwhile
    if (!move) {
        self.postMessage({
            type: 'noLegalMove',
            requestId: data.requestId ?? null,
            reason: 'no-legal-placement'
        });
        return;
    }
    self.postMessage({ type: 'move', requestId: data.requestId ?? null, ...move, rechoose: true });
}

function handle(data) {
    if (data.type === 'setRules') {
        setRules(data.rules);
    } else if (data.type === 'rechoose') {
        postRechoose(data).catch(error => {
            self.postMessage({ type: 'error', message: String((error && error.stack) || error) });
        });
    } else if (data.type === 'analyze') {
        if (data.rules !== undefined && data.rules !== null) setRules(data.rules);
        postAnalysis(data).catch(error => {
            self.postMessage({ type: 'error', message: String((error && error.stack) || error) });
            if (error instanceof WebAssembly.RuntimeError) recoverWasm().catch(() => {});
        });
    } else if (data.type === 'commit') {
        // IMPORTANT: `commit` does NOT stop the thinking ahead. The simulator commits the move and
        // then spends the line-clear delay (500 ms) before the next analyze; that whole window is
        // background search time. The background loop is only stopped by analyze/reset/pause/stop.
        if (bot) bridge.commit(bot);
    } else if (data.type === 'addNextPiece') {
        // The piece-fall animation reveals the next piece: specialize the pre-searched tree on the
        // real next position immediately (a no-op when nothing is pre-searched).
        if (bot) bridge.addNextPiece(bot, data.piece);
    } else if (data.type === 'reset') {
        // The simulator sends `reset` on every garbage rise (invalidateAiSearch) as well as at
        // the start of a game; a new game also gets a brand-new Worker. Therefore this is a soft
        // reset: keep the bot's mode/counters so a garbage rise does not abort a REN plan, but
        // drop any stale pre-search (the board changed under it).
        // `{ type: 'reset', hard: true }` is accepted as an explicit hard reset (test tooling).
        stopBackground();
        abortActive();
        if (bot) bridge.bgClear(bot);
        if (data.hard && bot) {
            bridge.destroy(bot);
            bot = 0;
            botNodes = 0;
            botSeed = 0;
        }
    } else if (data.type === 'pause' || data.type === 'stop') {
        stopBackground();
        abortActive();
    } else if (data.type === 'status') {
        // diagnostics / benchmark: are the helper workers ready and is a decision in flight?
        const full = data.full === true;
        self.postMessage({
            type: 'status',
            requestId: data.requestId ?? null,
            subs: subs ? subs.length : 0,
            subsReady,
            warmed,
            bot: Boolean(bot),
            nodes: botNodes,
            timed: bridge.timedSupported(),
            background: backgroundTimer !== null,
            bgNodes: bot ? bridge.bgNodeCount(bot) : 0,
            busy: Boolean(active),
            confirmBusy: Boolean(currentConfirm),
            confirmJobId: currentConfirm ? currentConfirm.jobId : 0,
            lastConfirm,
            lastInternalConfirm: full && bot && bridge.lastSequentialConfirm ? bridge.lastSequentialConfirm() : null,
            timing: full && bot && bridge.lastTiming ? bridge.lastTiming(bot) : null
        });
    }
}

self.onmessage = event => {
    ready.then(() => recovering || null).then(() => handle(event.data || {})).catch(error => {
        self.postMessage({ type: 'error', message: String(error && error.stack || error) });
    });
};
