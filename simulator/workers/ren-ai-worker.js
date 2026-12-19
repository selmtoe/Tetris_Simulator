/* ai-v3 REN AI worker. Same message protocol as cold-clear-wasm-worker.js, backed by ren-ai.wasm.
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
 *     Normal: `v3_spec_begin_timed` (consumes and specializes the pre-rerooted `bg_next` tree of
 *     this turn's position), the two `opp_forecast` helpers run in parallel, the search advances in
 *     ~4 ms slices and finishes as soon as both halves are in and either the search is done or
 *     `thinkTimeMs` passed with `min(N, 15000)` nodes.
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
 */

'use strict';

importScripts('./ren-ai-wasm.js?v=ren-ai-29');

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
// A timed decision keeps searching until the deadline AND at least this many nodes (Cold Clear's
// `thinkTimeMs` alone would finish far too shallow on a cold root; the pre-searched tree usually
// makes this already true on the first slice).
const NORMAL_MIN_NODES = 15000;
const STACK_MIN_NODES = 20000;
// A helper that has not answered by then no longer blocks the decision: compute the sample locally.
const SPEC_WATCHDOG_MS = 5000;
// Give up on the helper workers when they are not ready shortly after boot.
const SUB_READY_TIMEOUT_MS = 4000;

// Background thinking between moves (Cold Clear uses 8 ms slices; ~14 ms keeps preemption <=15 ms
// while giving ~78% duty cycle under browser 4 ms timer clamping so 250 ms reaches full 120k nodes).
const BG_STEP = 128;
const BG_SLICE_MS = 14;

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

function spawnSubworkers() {
    if (!bridge || !bridge.supported() || typeof Worker === 'undefined') return;
    try {
        const qs = (typeof self !== 'undefined' && self.location && self.location.search) ? self.location.search : '?v=ren-ai-29';
        const make = () => {
            const worker = new Worker('./ren-ai-subworker.js' + qs);
            return { worker, ready: false, busy: false, dead: false };
        };
        const list = [make(), make()];
        for (const sub of list) {
            sub.worker.onmessage = event => onSubMessage(sub, event.data || {});
            sub.worker.onerror = () => killSubs();
            const init = { type: 'init', wasmUrl: './ren-ai.wasm' + qs };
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
    botNodes = nodes;
    botSeed = seed;
    botClearPen = pen;
    return true;
}

/** Drop the in-flight request and the pending speculative / stepped search (reset/pause/stop). */
function abortActive() {
    stopBackground();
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

    // dispatch both halves before the first slice
    job.wantGen = 0;
    if (!dispatchOfc(job, subs && subs[0], 0, 0, 0)) job.subFailed = true;
    if (!job.subFailed) dispatchOfc(job, subs && subs[1], 1, sb.guessDraws, 0);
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

        wireForecast(job, sb, () => job.searchDone, finish);
        step();
    });
}

/**
 * Timed Normal decision (`thinkTimeMs > 0`): the two forecast halves run on the helpers while the
 * search advances in slices. `specBeginTimed` first specializes the pre-rerooted background tree of
 * this turn's position, so on a hit the search starts at 90k-115k nodes and reaches the full node
 * budget within a few milliseconds. It finishes as soon as both halves are in AND either the
 * search is complete or the deadline has passed with `min(botNodes, 15000)` nodes searched.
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
            try { return resolve(bridge.analyze(bot, data)); } catch (error) { return reject(error); }
        }
        job.sb = sb;
        job.speculated = 1;
        job.bgHit = bridge.bgHitLast(bot) === 1;
        job.minNodes = Math.min(botNodes, NORMAL_MIN_NODES);
        const useHelpers = Boolean(subsReady && subs && !subs.some(s => s.dead));
        job.usedSubs = useHelpers;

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

        const finish = () => {
            if (settled) return;
            if (job.aborted) return settle(null);
            try {
                if (!job.s0 || !job.s1) {
                    if (!job.s0) job.s0 = bridge.oppForecastSample(sb.bytes, 0, 0);
                    if (!job.s1) job.s1 = bridge.oppForecastSample(sb.bytes, 1, job.s0.draws);
                }
                const ofc = bridge.oppForecastCombine(job.s0.sent, job.s1.sent);
                const t0 = now();
                const move = bridge.specFinishNow(bot, true, ofc);
                job.timing.finishMs = now() - t0;
                settle(move);
            } catch (error) {
                fail(error);
            }
        };

        // the time budget is spent once the deadline passed with the minimum node count searched
        const budgetUsed = () => now() - job.startedAt >= job.thinkMs && bridge.specNodes(bot) >= job.minNodes;
        const canFinish = () => job.searchDone || budgetUsed();

        if (useHelpers) {
            job.watchdog = setTimeout(() => {
                job.subFailed = true;
                finish();
            }, SPEC_WATCHDOG_MS);
            wireForecast(job, sb, canFinish, finish);
        } else {
            // single-worker host: the forecast first (it is the serial part of a 3-worker
            // decision), then the search fills what is left of the time slice
            try {
                job.s0 = bridge.oppForecastSample(sb.bytes, 0, 0);
                job.s1 = bridge.oppForecastSample(sb.bytes, 1, job.s0.draws);
            } catch (error) {
                return fail(error);
            }
            job.bothReady = true;
        }

        if (isEmptyBoard(data.board)) {
            // Opening empty board: the predictor almost always switches straight to Stack
            // (discarding any speculative Normal search). Wait event-driven for the two parallel
            // forecast halves without wasting CPU on a search that will be dropped; the finish
            // still completes Normal synchronously if the trigger does not fire.
            job.searchDone = true;
            if (job.bothReady || job.subFailed) finish();
            return;
        }

        // One slice is sized so it takes ~4 ms on this host: 256 expansions install thousands of
        // nodes at once, which would blow a 50 ms budget by 10-60 ms on a slow machine.
        let chunk = TIMED_SPEC_CHUNK;
        const step = () => {
            if (settled) return;
            if (job.aborted) return settle(null);
            if ((job.bothReady || job.subFailed) && canFinish()) return finish();
            // No more searching: either the search is complete (wait event-driven for the helper
            // replies, onOfc / onWake / the watchdog finish it) or the budget is spent (pause and
            // let the helpers have the CPU; their reply finishes the decision).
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
            // If the search is complete but the helpers are still out, wait event-driven for
            // onOfc / onWake / the watchdog (they call `canFinish` and finish the decision).
        };
        step();
    });
}

/**
 * Timed Stack decision: the stepped plan search (`v3_stack_step_begin(use_bg=1)/step/finish`).
 * `use_bg=1` consumes the pre-searched Stack tree (the position after the previous move, with the
 * plan shifted by one lock) and specializes it on this position, so a hit starts at 90k-120k
 * nodes. It stops at `thinkTimeMs` once `min(botNodes, 20000)` nodes are searched, and otherwise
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
            try { return resolve(bridge.analyze(bot, data)); } catch (error) { return reject(error); }
        }
        job.bgHit = bridge.bgHitLast(bot) === 1;
        job.minNodes = Math.min(botNodes, STACK_MIN_NODES);
        let settled = false;
        const settle = move => { if (settled) return; settled = true; resolve(move); };
        const fail = error => { if (settled) return; settled = true; reject(error); };
        const finish = () => {
            if (settled) return;
            if (job.aborted) {
                bridge.stackStepCancel(bot);
                return settle(null);
            }
            try {
                const t0 = now();
                const move = bridge.stackStepFinish(bot, false);
                job.timing.finishMs = now() - t0;
                settle(move);
            } catch (error) {
                fail(error);
            }
        };
        // the slice adapts to the host like the Normal path (target ~4 ms per slice)
        let chunk = TIMED_STACK_CHUNK;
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
            if (now() - job.startedAt >= job.thinkMs && bridge.stackStepNodes(bot) >= job.minNodes) return finish();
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
        onOfc: null,
        onWake: null,
        timed: false,
        thinkMs: 0,
        minNodes: 0,
        bgHit: false,
        timing: { beginMs: 0, finishMs: 0, preNodes: 0 },
        bg: data.background !== false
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
        if (!timed) {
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
                move = bridge.analyze(bot, data);
            }
        } else if (mode === 0) {
            move = await runTimedNormal(data, job);
        } else if (mode === 1) {
            move = await runTimedStack(data, job);
        } else {
            // REN executor: ~0.4 ms median, nothing to slice
            move = bridge.analyze(bot, data);
        }
    } finally {
        if (job.watchdog) clearTimeout(job.watchdog);
        if (active === job) active = null;
    }
    if (job.aborted) return;
    postOutputs(data, reset, move, job);
    // Start thinking ahead while the simulator animates the piece. Only a timed decision leaves a
    // pre-searchable position; an untimed (offline) decision must stay bit-identical, so it never
    // starts the loop even when the caller did not say `background: false`.
    if (job.timed && job.bg) {
        const m = bridge.mode(bot);
        if (m === 0 || m === 1 || m === 3) startBackground(data);
    }
}

// A Rust panic traps the wasm instance (RuntimeError: unreachable) and leaves its memory unusable: every later
// call fails (memory access out of bounds). Load a fresh instance; the next analyze builds a new bot.
let recovering = null;
function recoverWasm() {
    if (recovering) return recovering;
    stopBackground();
    active = null;
    bot = 0; botNodes = 0; botSeed = 0; botClearPen = null;
    rulesApplied = null;
    recovering = V3WasmBridge.load().then(value => { bridge = value; recovering = null; return value; },
        error => { recovering = null; throw error; });
    return recovering;
}

/**
 * Re-decide a piece that is already in play at `data.state = { x, y, rotation }` (e.g. after an
 * interrupted stall route). Blocking normal search restricted to the placements reachable from
 * that state; replies with the same `move` message shape (plus `rechoose: true`).
 */
function postRechoose(data) {
    stopBackground();
    abortActive();
    ensureBot(data);
    if (!bot) {
        self.postMessage({ type: 'error', message: 'rechoose: no bot' });
        return;
    }
    bridge.bgClear(bot);
    const state = data.state || {};
    const move = bridge.rechoose(bot, data, {
        x: state.x,
        y: state.y,
        rotation: state.rotation,
        alreadyHeld: data.alreadyHeld === true || state.alreadyHeld === true
    });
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
        postRechoose(data);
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
        self.postMessage({
            type: 'status',
            requestId: data.requestId ?? null,
            subs: subs ? subs.length : 0,
            subsReady,
            bot: Boolean(bot),
            nodes: botNodes,
            timed: bridge.timedSupported(),
            background: backgroundTimer !== null,
            bgNodes: bot ? bridge.bgNodeCount(bot) : 0,
            busy: Boolean(active)
        });
    }
}

self.onmessage = event => {
    ready.then(() => recovering || null).then(() => handle(event.data || {})).catch(error => {
        self.postMessage({ type: 'error', message: String(error && error.stack || error) });
    });
};
