/*
 * v3ai-worker.js - main AI Worker for the simulator (clean-room v3core engine).
 *
 * Implements the "main AI worker protocol" from INTERFACE.md section 3:
 *   analyze / commit / addNextPiece / reset / pause|stop
 *   -> move / noLegalMove / nodeCount / debug / decisionWork / error
 *
 * The worker is a classic Worker. It loads ./v3ai-wasm.js (via importScripts) and ./v3ai.wasm
 * (fetch + instantiate). Search never blocks the message loop: it runs in short slices with a
 * MessageChannel yield between slices, bounded by thinkTimeMs and nodeLimit, so commit / reset /
 * pause / addNextPiece / the next analyze are handled immediately. After a move the retained DAG
 * keeps growing in the background until commit/reset/pause; commit re-roots it on the engine side.
 */
'use strict';

importScripts('v3ai-wasm.js');

const PIECES = new Set(['I', 'O', 'T', 'L', 'J', 'S', 'Z']);
const ABI = {
    board: 0,      // 400 bytes
    queue: 512,    // up to 64 piece letters
    out: 640,      // 64 bytes (move record)
    candidates: 1024,
    plan: 3072,
    weights: 4096
};
const SCRATCH_WEIGHTS = 12288;

let engine = null;
let scratch = 0;
let handle = 0;
let generation = 0;
let timer = 0;
let decision = null;
let background = null;
let lastDebug = '';

function post(msg) {
    self.postMessage(msg);
}

function postError(err) {
    const message = err && err.stack ? String(err.stack) : String(err);
    post({ type: 'error', message: message });
}

// Slice scheduling. `setTimeout(..., 0)` is clamped to ~4 ms by browsers after a few nested
// calls, which would waste a large part of a 50 ms budget. A MessageChannel task has no clamp,
// still yields to the message loop (so commit/reset/pause/analyze are processed immediately), and
// is available in every classic Worker. setTimeout is only a fallback.
let pending = null;
let channel = null;
function runPending() {
    const fn = pending;
    pending = null;
    if (fn) fn();
}
if (typeof MessageChannel === 'function') {
    channel = new MessageChannel();
    channel.port1.onmessage = runPending;
}
function schedule(fn) {
    pending = fn;
    if (channel) {
        channel.port2.postMessage(0);
    } else {
        if (timer) clearTimeout(timer);
        timer = setTimeout(runPending, 0);
    }
}

function cancelWork() {
    generation++;
    decision = null;
    background = null;
    pending = null;
    if (timer) {
        clearTimeout(timer);
        timer = 0;
    }
}

// ---------------------------------------------------------------------------
// input marshalling
// ---------------------------------------------------------------------------

function isPiece(p) {
    return typeof p === 'string' && p.length === 1 && PIECES.has(p);
}

function parseSnapshot(msg) {
    const board = msg.board;
    if (!Array.isArray(board) || board.length !== 40) {
        throw new Error('v3ai: analyze.board must be 40 rows (got ' + (Array.isArray(board) ? board.length : typeof board) + ')');
    }
    for (let y = 0; y < 40; y++) {
        if (!Array.isArray(board[y]) || board[y].length !== 10) {
            throw new Error('v3ai: analyze.board[' + y + '] must have 10 columns');
        }
    }
    if (!isPiece(msg.currentPiece)) {
        throw new Error('v3ai: invalid currentPiece "' + msg.currentPiece + '"');
    }
    if (msg.nextQueue !== undefined && !Array.isArray(msg.nextQueue)) {
        throw new Error('v3ai: analyze.nextQueue must be an array');
    }
    const next = [];
    for (const p of (msg.nextQueue || [])) {
        // 'E' and any other non-piece value end the known future (INTERFACE.md 2.2 / 3.2).
        if (!isPiece(p)) break;
        next.push(p);
        if (next.length >= 30) break;
    }
    let hold = null;
    if (isPiece(msg.holdPiece)) hold = msg.holdPiece;
    const ren = Number.isFinite(msg.ren) ? Math.trunc(msg.ren) : -1;
    const incoming = Number.isFinite(msg.incoming) ? Math.max(0, Math.trunc(msg.incoming)) : 0;
    return {
        board: board,
        current: msg.currentPiece,
        next: next,
        hold: hold,
        canHold: msg.canHold !== false,
        isB2B: msg.isB2B === true,
        ren: ren,
        incoming: incoming
    };
}

/** Stable JSON for the engine (sorted top-level keys; the engine applies only changed values). */
function serializeWeights(w) {
    if (!w || typeof w !== 'object' || Array.isArray(w)) return '';
    const keys = Object.keys(w).sort();
    if (!keys.length) return '';
    const ordered = {};
    for (const k of keys) ordered[k] = w[k];
    try {
        return JSON.stringify(ordered);
    } catch (e) {
        return '';
    }
}

function writeBoard(board) {
    const u8 = engine.bytes();
    let i = scratch + ABI.board;
    for (let y = 0; y < 40; y++) {
        const row = board[y];
        for (let x = 0; x < 10; x++) {
            const cell = row[x];
            u8[i++] = (cell === null || cell === undefined) ? 0 : 1;
        }
    }
}

function writeQueue(next) {
    const u8 = engine.bytes();
    for (let i = 0; i < next.length; i++) u8[scratch + ABI.queue + i] = next[i].charCodeAt(0);
}

function writeWeights(json) {
    const bytes = new TextEncoder().encode(json);
    let ptr = 0;
    if (bytes.length <= SCRATCH_WEIGHTS) {
        engine.write(scratch + ABI.weights, bytes);
        ptr = scratch + ABI.weights;
    } else {
        ptr = engine.alloc(bytes.length);
        engine.write(ptr, bytes);
    }
    return { ptr: ptr, len: bytes.length, temp: ptr !== scratch + ABI.weights };
}

function pieceCode(p) {
    return p ? p.charCodeAt(0) : 0;
}

function callCreate(snap, weights, nodeLimit) {
    const w = writeWeights(weights);
    writeBoard(snap.board);
    writeQueue(snap.next);
    const id = engine.exports.cc_bot_create(
        scratch + ABI.board,
        pieceCode(snap.current),
        scratch + ABI.queue,
        snap.next.length,
        pieceCode(snap.hold),
        snap.canHold ? 1 : 0,
        snap.isB2B ? 1 : 0,
        snap.ren,
        snap.incoming,
        nodeLimit,
        w.ptr,
        w.len
    );
    if (w.temp) engine.free(w.ptr, w.len);
    return id >>> 0;
}

function callAnalyze(id, snap, weights, nodeLimit) {
    const w = writeWeights(weights);
    writeBoard(snap.board);
    writeQueue(snap.next);
    const out = engine.exports.cc_bot_analyze(
        id,
        scratch + ABI.board,
        pieceCode(snap.current),
        scratch + ABI.queue,
        snap.next.length,
        pieceCode(snap.hold),
        snap.canHold ? 1 : 0,
        snap.isB2B ? 1 : 0,
        snap.ren,
        snap.incoming,
        nodeLimit,
        w.ptr,
        w.len
    );
    if (w.temp) engine.free(w.ptr, w.len);
    return out >>> 0;
}

function readMove() {
    const p = scratch + ABI.out;
    return {
        piece: String.fromCharCode(engine.u32(p)),
        hold: engine.u32(p + 4) !== 0,
        rotation: engine.u32(p + 8),
        tspin: engine.u32(p + 12),
        x: engine.i32(p + 16),
        y: engine.i32(p + 20),
        nodes: engine.u32(p + 24)
    };
}

// ---------------------------------------------------------------------------
// debug text
// ---------------------------------------------------------------------------

function debugForOutcome(outcome, nodes) {
    switch (outcome) {
        case 1: return 'Tree REUSED (v3core retained DAG, ' + nodes + ' nodes)';
        case 2: return 'Tree RESET (no retained tree from the last decision; rebuilt from analyze)';
        case 3: return 'Tree RESET (snapshot mismatch; rebuilt from analyze)';
        default: return 'Tree RESET (new position)';
    }
}

function postNodeCount() {
    post({ type: 'nodeCount', count: engine.exports.cc_bot_total_nodes(handle) >>> 0, template: null, shift: 0 });
}

// ---------------------------------------------------------------------------
// decision search (incremental slices)
// ---------------------------------------------------------------------------

function startDecision(msg) {
    cancelWork();
    if (!engine) throw new Error('v3ai: engine is not loaded');
    const snap = parseSnapshot(msg);
    const thinkTimeMs = Number.isFinite(msg.thinkTimeMs) ? Math.max(0, Math.min(60000, msg.thinkTimeMs)) : 50;
    const nodeLimit = Number.isFinite(msg.nodeLimit) ? Math.max(1, Math.min(1000000, Math.trunc(msg.nodeLimit))) : 120000;
    const weights = serializeWeights(msg.weights);

    let outcome;
    if (!handle) {
        handle = callCreate(snap, weights, nodeLimit);
        if (!handle) throw new Error('v3ai: cc_bot_create rejected the snapshot');
        outcome = 4;
    } else {
        outcome = callAnalyze(handle, snap, weights, nodeLimit);
        if (!outcome) {
            // Invalid handle (destroyed by an earlier failure): rebuild once.
            engine.exports.cc_bot_destroy(handle);
            handle = callCreate(snap, weights, nodeLimit);
            if (!handle) throw new Error('v3ai: cc_bot_create rejected the snapshot');
            outcome = 4;
        }
    }
    const nodes = engine.exports.cc_bot_total_nodes(handle) >>> 0;
    lastDebug = debugForOutcome(outcome, nodes);
    post({ type: 'debug', message: lastDebug });

    decision = {
        token: generation,
        requestId: msg.requestId === undefined ? null : msg.requestId,
        thinkTimeMs: thinkTimeMs,
        nodeLimit: nodeLimit,
        incoming: snap.incoming,
        background: msg.background !== false,
        deadline: performance.now() + thinkTimeMs,
        nodesBefore: nodes
    };
    schedule(decisionStep);
}


function decisionStep() {
    const d = decision;
    if (!d || d.token !== generation) return;
    try {
        const now = performance.now();
        const left = d.deadline - now;
        if (left <= 0) return finishDecision();
        const until = now + Math.min(4, left);
        const added = engine.exports.cc_bot_think(handle, 64, d.nodeLimit, until) >>> 0;
        if (added === 0) return finishDecision();
        if ((engine.exports.cc_bot_nodes(handle) >>> 0) >= d.nodeLimit) return finishDecision();
        schedule(decisionStep);
    } catch (e) {
        postError(e);
    }
}

function finishDecision() {
    const d = decision;
    decision = null;
    if (!d || d.token !== generation) return;
    try {
        const ok = engine.exports.cc_bot_suggest(handle, d.incoming, scratch + ABI.out) >>> 0;
        const nodes = engine.exports.cc_bot_total_nodes(handle) >>> 0;
        post({
            type: 'decisionWork',
            nodesAdded: Math.max(0, nodes - d.nodesBefore),
            absoluteLimit: d.nodeLimit,
            budget: d.nodeLimit
        });
        post({ type: 'nodeCount', count: nodes, template: null, shift: 0 });
        if (!ok) {
            if (engine.exports.cc_bot_has_legal_move(handle) >>> 0) {
                postError(new Error('v3ai: engine has a legal move but produced no suggestion'));
            } else {
                post({ type: 'noLegalMove', requestId: d.requestId, reason: 'no-legal-placement' });
            }
            return;
        }
        const mv = readMove();
        const tspin = mv.tspin === 2 ? 'full' : (mv.tspin === 1 ? 'mini' : null);
        post({
            type: 'move',
            requestId: d.requestId,
            piece: mv.piece,
            hold: mv.hold,
            rotation: mv.rotation,
            x: mv.x,
            y: mv.y,
            tspin: tspin,
            nodes: Math.max(0, nodes - d.nodesBefore),
            depth: 0
        });
        if (d.background) startBackground(d.nodeLimit);
    } catch (e) {
        postError(e);
    }
}

function startBackground(nodeLimit) {
    const token = generation;
    const state = { token: token, nodeLimit: nodeLimit, lastPost: performance.now() };
    background = state;
    function backgroundStep() {
        if (!background || background !== state || token !== generation) return;
        try {
            const added = engine.exports.cc_bot_think(handle, 128, state.nodeLimit, performance.now() + 3) >>> 0;
            if (added === 0) {
                background = null;
                return;
            }
            const now = performance.now();
            if (now - state.lastPost >= 80) {
                state.lastPost = now;
                postNodeCount();
            }
            schedule(backgroundStep);
        } catch (e) {
            background = null;
            postError(e);
        }
    }
    schedule(backgroundStep);
}

// ---------------------------------------------------------------------------
// control messages
// ---------------------------------------------------------------------------

function onCommit() {
    cancelWork();
    if (!handle) return;
    try {
        // No reply required. false = nothing pending (e.g. a second commit): harmless.
        engine.exports.cc_bot_commit(handle);
    } catch (e) {
        postError(e);
    }
}

function onAddNextPiece(msg) {
    if (!handle || !isPiece(msg.piece)) return;
    try {
        if (engine.exports.cc_bot_add_next(handle, pieceCode(msg.piece)) >>> 0) {
            postNodeCount();
        }
    } catch (e) {
        postError(e);
    }
}

function onReset() {
    cancelWork();
    if (handle) {
        try { engine.exports.cc_bot_destroy(handle); } catch (e) { /* ignore */ }
        handle = 0;
    }
}

function onPause() {
    cancelWork();
}

function dispatch(msg) {
    switch (msg.type) {
        case 'analyze':
            startDecision(msg);
            break;
        case 'commit':
            onCommit();
            break;
        case 'addNextPiece':
            onAddNextPiece(msg);
            break;
        case 'reset':
            onReset();
            break;
        case 'pause':
        case 'stop':
            onPause();
            break;
        default:
            // Legacy selfTest/start are not part of the main protocol; ignore unknown types.
            break;
    }
}

// ---------------------------------------------------------------------------
// boot
// ---------------------------------------------------------------------------

function wasmUrl() {
    const url = new URL('v3ai.wasm', self.location.href);
    url.search = self.location.search; // keep the cache-bust token of the worker URL
    return url.href;
}

let lastLoadError = 'unknown error';

const ready = (async function boot() {
    engine = await V3AIWasm.load(wasmUrl());
    scratch = engine.alloc(16384);
    // Warm-up: the first calls into a freshly instantiated module pay V8's lazy compilation
    // cost (~20-30 ms). Do that here, before any analyze, so the first decision keeps its budget.
    try {
        const id = engine.exports.cc_bot_create(
            scratch, 'T'.charCodeAt(0), scratch + ABI.queue, 0, 0, 1, 0, -1, 0, 2000,
            scratch + ABI.weights, 0
        );
        if (id) {
            for (let i = 0; i < 2; i++) {
                engine.exports.cc_bot_think(id, 64, 2000, performance.now() + 4);
            }
            engine.exports.cc_bot_suggest(id, 0, scratch + ABI.out);
            engine.exports.cc_bot_destroy(id);
        }
    } catch (e) {
        // Warm-up is optional; keep booting.
    }
})().catch(function (e) {
    // Remember it; every later `analyze` reports the error (Player retries each frame).
    lastLoadError = (e && e.message) ? e.message : String(e);
    engine = null;
});

self.onmessage = function (ev) {
    const msg = ev.data;
    if (!msg || typeof msg !== 'object' || typeof msg.type !== 'string') return;
    ready.then(function () {
        if (!engine) {
            if (msg.type === 'analyze') post({ type: 'error', message: 'v3ai: engine failed to load: ' + lastLoadError });
            return;
        }
        try {
            dispatch(msg);
        } catch (e) {
            postError(e);
        }
    });
};









