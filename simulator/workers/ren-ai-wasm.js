/* Loader/bridge for the ai-v3 REN AI WebAssembly module (v3.wasm).
 *
 * Drop-in analogue of `cold-clear-wasm.js`: the worker talks to a small C ABI through this
 * class, and this file also owns the binary snapshot encoding (documented in src/lib.rs).
 *
 * The outgoing `move` object has the same shape as Cold Clear's:
 *   { piece, hold, rotation, tspin, x, y, inputs, nodes, depth, controllerInputs }
 * with the simulator's coordinate system (row 0 at the top, x from the left).
 */

'use strict';

const V3_MOVE_SIZE = 28;
const V3_SNAPSHOT_MAGIC = [0x56, 0x33, 0x53, 0x31]; // "V3S1"
const V3_SNAPSHOT_VERSION = 2;
const V3_UNKNOWN_MS = 0xffffffff;

function v3Timing(player) {
    const t = player && player.timing;
    const ms = v => (v === null || v === undefined || !Number.isFinite(Number(v))) ? V3_UNKNOWN_MS : (Math.max(0, Math.trunc(Number(v))) >>> 0);
    const packets = t && Array.isArray(t.packets) ? t.packets.filter(p => p && Number(p.lines) > 0).slice(0, 255) : [];
    return { readyAt: ms(t && t.readyAtMs), lastLock: ms(t && t.lastLockMs), packets };
}
const V3_DEFAULT_SEED = 0x5eed1234;

function v3PieceByte(value) {
    if (value === null || value === undefined) return 0;
    const s = String(value).trim().toUpperCase();
    if (!s || s === 'E' || s === 'NONE' || s === 'NULL') return 0;
    return s.charCodeAt(0);
}

function v3IncomingLines(value) {
    if (Array.isArray(value)) {
        return value.reduce((total, packet) => total + Math.max(0, Math.trunc(Number(packet && packet.lines) || 0)), 0);
    }
    const n = Number(value);
    return Number.isFinite(n) && n > 0 ? Math.trunc(n) : 0;
}

/** The simulator stores empty cells as null; accept 0/false/'' too (offline snapshots). */
function v3CellFilled(cell) {
    return cell !== null && cell !== undefined && cell !== 0 && cell !== false && cell !== '';
}

function v3SeedOf(snapshot) {
    const s = Number(snapshot && snapshot.seed);
    return Number.isFinite(s) && s >= 0 ? (s >>> 0) : V3_DEFAULT_SEED;
}

function v3PlayerSize(player) {
    const queue = Array.isArray(player && player.nextQueue) ? player.nextQueue : [];
    return 80 + 1 + 1 + Math.min(255, queue.length) + 1 + 1 + 1 + 16 + 4 + 4 + 1 + 6 * v3Timing(player).packets.length;
}

function v3WritePlayer(view, bytes, offset, player) {
    let o = offset;
    const board = player && Array.isArray(player.board) ? player.board : [];
    for (let y = 0; y < 40; y++) {
        // v3core rows are bottom-up; the simulator's board row 0 is the top.
        const row = board[39 - y];
        let bits = 0;
        if (Array.isArray(row)) {
            for (let x = 0; x < 10; x++) {
                if (v3CellFilled(row[x])) bits |= 1 << x;
            }
            // bit 15: a garbage row (has 'G' cells), so the AI knows where the latest garbage hole is
            if (row.indexOf('G') >= 0) bits |= 0x8000;
        }
        view.setUint16(o, bits, true);
        o += 2;
    }
    view.setUint8(o, v3PieceByte(player && (player.currentPiece !== undefined ? player.currentPiece : player.current)));
    o += 1;
    const queue = player && Array.isArray(player.nextQueue) ? player.nextQueue : [];
    const n = Math.min(255, queue.length);
    view.setUint8(o, n);
    o += 1;
    for (let i = 0; i < n; i++) {
        view.setUint8(o, v3PieceByte(queue[i]));
        o += 1;
    }
    view.setUint8(o, v3PieceByte(player && (player.holdPiece !== undefined ? player.holdPiece : player.hold)));
    o += 1;
    view.setUint8(o, player && player.canHold === false ? 0 : 1);
    o += 1;
    view.setUint8(o, player && player.isB2B ? 1 : 0);
    o += 1;
    const ren = Number(player && player.ren);
    view.setInt32(o, Number.isFinite(ren) ? Math.trunc(ren) : -1, true);
    o += 4;
    view.setUint32(o, v3IncomingLines(player && player.incoming), true);
    o += 4;
    view.setUint32(o, Math.max(0, Math.trunc(Number(player && player.pieces) || 0)), true);
    o += 4;
    const avg = Number(player && (player.averagePieceMs !== undefined ? player.averagePieceMs : player.avgPieceMs));
    view.setUint32(o, Number.isFinite(avg) && avg > 0 ? Math.trunc(avg) : 0, true);
    o += 4;
    // wire v2: ready_at, last_lock (game ms, 0xffffffff = unknown), garbage packets (u16 lines, u32 confirm ms)
    const tm = v3Timing(player);
    view.setUint32(o, tm.readyAt, true);
    o += 4;
    view.setUint32(o, tm.lastLock, true);
    o += 4;
    view.setUint8(o, tm.packets.length);
    o += 1;
    for (const p of tm.packets) {
        view.setUint16(o, Math.min(65535, Math.trunc(Number(p.lines))), true);
        o += 2;
        view.setUint32(o, Math.max(0, Math.trunc(Number(p.confirmMs) || 0)) >>> 0, true);
        o += 4;
    }
    return o;
}

/** Encode one analyze snapshot. Must match `v3::decode_snapshot` byte for byte. */
function v3EncodeSnapshot(snapshot) {
    const data = snapshot || {};
    const opponent = data.opponent || data.opp || null;
    const size = 4 + 4 + 1 + v3PlayerSize(data) + (opponent ? v3PlayerSize(opponent) : 0) + 4 + 4;
    const buffer = new ArrayBuffer(size);
    const view = new DataView(buffer);
    const bytes = new Uint8Array(buffer);
    let o = 0;
    bytes.set(V3_SNAPSHOT_MAGIC, 0);
    o = 4;
    view.setUint32(o, V3_SNAPSHOT_VERSION, true);
    o += 4;
    view.setUint8(o, opponent ? 1 : 0);
    o += 1;
    o = v3WritePlayer(view, bytes, o, data);
    if (opponent) o = v3WritePlayer(view, bytes, o, opponent);
    const now = Number(data.now);
    view.setUint32(o, Number.isFinite(now) && now > 0 ? Math.trunc(now) : 0, true);
    o += 4;
    view.setUint32(o, v3SeedOf(data), true);
    o += 4;
    return new Uint8Array(buffer, 0, o);
}

/** Copy the encoded snapshot and replace its trailing `now` field (the last 8 bytes are now, seed). */
function v3PatchSnapshotNow(bytes, now) {
    const out = new Uint8Array(bytes.length);
    out.set(bytes);
    if (out.length >= 8) {
        new DataView(out.buffer).setUint32(out.length - 8, Number(now) >>> 0, true);
    }
    return out;
}

class V3WasmBridge {
    constructor(instance) {
        this.instance = instance;
        this.exports = instance.exports;
        this.memory = this.exports.memory;
        this.moveSize = this.exports.v3_move_size ? this.exports.v3_move_size() >>> 0 : V3_MOVE_SIZE;
        if (!this.memory || !this.exports.v3_create || !this.exports.v3_alloc || !this.exports.v3_analyze) {
            throw new Error('v3 WASM ABI is incomplete.');
        }
        this.movePtr = this.exports.v3_alloc(this.moveSize);
        if (!this.movePtr) throw new Error('v3 WASM move buffer allocation failed.');
        // 8 bytes: SpecInfo { effective_now, guess_draws }; 4 bytes: out_draws of a forecast sample
        this.specInfoPtr = this.exports.v3_spec_begin ? this.exports.v3_alloc(8) : 0;
        this.drawsPtr = this.exports.v3_opp_forecast_sample ? this.exports.v3_alloc(4) : 0;
    }

    static async load(wasmPath = './ren-ai.wasm?v=ren-ai-27') {
        const url = new URL(wasmPath, self.location.href);
        const response = await fetch(url);
        if (!response.ok) throw new Error(`v3 WASM HTTP ${response.status}`);
        const bytes = await response.arrayBuffer();
        // The module is freestanding (no wasi/env imports).
        const result = await WebAssembly.instantiate(bytes, {});
        return new V3WasmBridge(result.instance);
    }

    /** Build a bridge from wasm bytes (used by the Node benchmark; the browser uses `load`). */
    static async fromBytes(bytes) {
        const result = await WebAssembly.instantiate(bytes, {});
        return new V3WasmBridge(result.instance);
    }

    /**
     * The last decision delayed to its latest lock (Extended Placement Lock Down): `{ lockAtMs, route }` with
     * `route = [{ at_ms, action }]` timed from the moment the piece is controllable, or null.
     */
    waitRoute(handle) {
        if (!handle || !this.exports.v3_wait_route) return null;
        const cap = 1024;
        if (!this.routePtr) this.routePtr = this.exports.v3_alloc(cap * 4);
        if (!this.routePtr) return null;
        const n = this.exports.v3_wait_route(handle, this.routePtr, cap);
        if (n < 0) return null;
        const words = new Uint32Array(this.memory.buffer, this.routePtr, n + 1);
        const names = ['L', 'R', 'CW', 'CCW', 'SOFT1', 'HOLD', 'HARD'];
        const route = [];
        for (let i = 0; i < n; i++) route.push({ at_ms: words[1 + i] >>> 3, action: names[words[1 + i] & 7] });
        return { lockAtMs: words[0], route };
    }

    /** Fill the outgoing move object from `movePtr` (fresh views: memory can grow during a search). */
    readMove() {
        const view = new DataView(this.memory.buffer, this.movePtr, this.moveSize);
        const raw = new Uint8Array(this.memory.buffer, this.movePtr, this.moveSize);
        return {
            piece: String.fromCharCode(raw[4]),
            hold: raw[5] !== 0,
            rotation: raw[6],
            tspin: raw[7] === 2 ? 'full' : (raw[7] === 1 ? 'mini' : null),
            x: view.getInt32(8, true),
            y: view.getInt32(12, true),
            inputs: [],
            inputCount: view.getUint32(24, true),
            nodes: view.getUint32(16, true),
            depth: view.getUint32(20, true),
            controllerInputs: null
        };
    }

    allocBytes(bytes) {
        const ptr = this.exports.v3_alloc(bytes.length);
        if (!ptr) throw new Error(`v3 WASM allocation failed (${bytes.length}).`);
        new Uint8Array(this.memory.buffer, ptr, bytes.length).set(bytes);
        return ptr;
    }

    free(ptr, length) {
        if (ptr) this.exports.v3_dealloc(ptr, length);
    }

    /** Set an in-process engine setting for bots created afterwards (false when the wasm lacks the export). */
    setSetting(key, value) {
        if (!this.exports.v3_set_setting) return false;
        const enc = new TextEncoder();
        const k = enc.encode(String(key));
        const v = enc.encode(value === null || value === undefined ? '' : String(value));
        const kp = this.allocBytes(k);
        const vp = v.length ? this.allocBytes(v) : 0;
        try {
            return this.exports.v3_set_setting(kp, k.length, vp, v.length) === 1;
        } finally {
            this.free(kp, k.length);
            if (vp) this.free(vp, v.length);
        }
    }

    create(nodes, seed) {
        const handle = this.exports.v3_create(nodes >>> 0, seed >>> 0);
        if (!handle) throw new Error('v3 WASM could not create a bot.');
        return handle;
    }

    destroy(handle) {
        if (handle) this.exports.v3_destroy(handle);
    }

    reset(handle) {
        if (handle) this.exports.v3_reset(handle);
    }

    commit(handle) {
        return Boolean(handle) && this.exports.v3_commit(handle) !== 0;
    }

    addNextPiece(handle, piece) {
        if (!handle) return false;
        return this.exports.v3_add_next_piece(handle, piece ? v3PieceByte(piece) : 0) !== 0;
    }

    nodeCount(handle) {
        return handle ? this.exports.v3_node_count(handle) >>> 0 : 0;
    }

    /** 0 normal, 1 stacking, 2 REN, 3 normal after a REN (0 if the module has no v3_mode). */
    mode(handle) {
        return handle && this.exports.v3_mode ? this.exports.v3_mode(handle) >>> 0 : 0;
    }

    /** Run one decision. Returns a Cold Clear shaped move or null when nothing fits. */
    analyze(handle, snapshot) {
        return this.analyzeBytes(handle, v3EncodeSnapshot(snapshot));
    }

    /** [`V3WasmBridge.analyze`] on an already-encoded snapshot (benchmark / tools). */
    analyzeBytes(handle, bytes) {
        const ptr = this.allocBytes(bytes);
        try {
            const status = this.exports.v3_analyze(handle, ptr, bytes.length, this.movePtr) >>> 0;
            if (status === 0) return null;
            if (status !== 1) throw new Error(`v3 WASM rejected the snapshot (status ${status}).`);
            // Memory can grow during analyze(): take fresh views of the move buffer.
            return this.readMove();
        } finally {
            this.free(ptr, bytes.length);
        }
    }

    /**
     * Re-decide a piece that is already in play at `state = { x, y, rotation }` (the same
     * simulator coordinates as the returned move), e.g. after an interrupted stall route.
     * Only placements reachable from that state are considered; `alreadyHeld` suppresses the
     * hold alternative. Returns a Cold Clear shaped move or null (also null on older modules).
     */
    rechoose(handle, snapshot, state) {
        if (!handle || !this.exports.v3_rechoose) return null;
        const s = state || {};
        const x = Math.trunc(Number(s.x));
        const y = Math.trunc(Number(s.y));
        const rotation = ((Math.trunc(Number(s.rotation)) % 4) + 4) % 4;
        if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(rotation)) {
            throw new Error('v3 WASM rejected the piece state (non-finite x/y/rotation).');
        }
        const bytes = v3EncodeSnapshot(snapshot);
        const ptr = this.allocBytes(bytes);
        try {
            const held = s.alreadyHeld ? 1 : 0;
            const status = this.exports.v3_rechoose(handle, ptr, bytes.length, x, y, rotation, held, this.movePtr) >>> 0;
            if (status === 0) return null;
            if (status !== 1) throw new Error(`v3 WASM rejected the state snapshot (status ${status}).`);
            return this.readMove();
        } finally {
            this.free(ptr, bytes.length);
        }
    }

    // -----------------------------------------------------------------------
    // Speculative Normal decision (multi-worker path). Every one of these is a
    // thin wrapper over a new export; old modules simply report `supported()`
    // false and the worker falls back to `analyze`.
    // -----------------------------------------------------------------------

    supported() {
        return Boolean(this.exports.v3_spec_begin && this.exports.v3_spec_step &&
            this.exports.v3_spec_finish && this.exports.v3_spec_cancel &&
            this.exports.v3_opp_forecast_sample);
    }

    /**
     * Start a speculative Normal decision.
     * Returns null when the decision cannot be speculated (use `analyze`), else
     * `{ effectiveNow, guessDraws, bytes }` where `bytes` is the snapshot with its
     * `now` field patched to the decision's effective now (what the helper workers
     * must use for `oppForecastSample`).
     */
    specBegin(handle, snapshot) {
        return this.specBeginBytes(handle, v3EncodeSnapshot(snapshot));
    }

    /** [`V3WasmBridge.specBegin`] on an already-encoded snapshot (benchmark / tools). */
    specBeginBytes(handle, bytes) {
        if (!handle || !this.exports.v3_spec_begin) return null;
        const ptr = this.allocBytes(bytes);
        try {
            const status = this.exports.v3_spec_begin(handle, ptr, bytes.length, this.specInfoPtr) >>> 0;
            if (status !== 1) return null;
            const info = new DataView(this.memory.buffer, this.specInfoPtr, 8);
            const effectiveNow = info.getUint32(0, true) >>> 0;
            const guessDraws = info.getUint32(4, true) >>> 0;
            return { effectiveNow, guessDraws, bytes: v3PatchSnapshotNow(bytes, effectiveNow) };
        } finally {
            this.free(ptr, bytes.length);
        }
    }

    /** Advance the pending speculative search. True while work remains. */
    specStep(handle, maxSteps) {
        if (!handle) return false;
        return this.exports.v3_spec_step(handle, maxSteps >>> 0) !== 0;
    }

    /** Finish the pending speculative decision with (or without) a precomputed forecast. */
    specFinish(handle, hasOfc, ofc) {
        if (!handle) return null;
        const status = this.exports.v3_spec_finish(handle, hasOfc ? 1 : 0, Number(ofc) || 0, this.movePtr) >>> 0;
        if (status === 0) return null;
        if (status !== 1) throw new Error(`v3_spec_finish rejected the pending decision (status ${status}).`);
        return this.readMove();
    }

    /** Drop a pending speculative decision without changing bot state. */
    specCancel(handle) {
        if (handle && this.exports.v3_spec_cancel) this.exports.v3_spec_cancel(handle);
    }

    // -----------------------------------------------------------------------
    // Time-sliced decisions + background thinking (Cold-Clear-style thinkTimeMs).
    // `timedSupported()` is false on an older module; the worker then keeps the
    // blocking untimed path, so the two are safely interchangeable.
    // -----------------------------------------------------------------------

    timedSupported() {
        return Boolean(this.exports.v3_spec_begin_timed && this.exports.v3_spec_finish_now &&
            this.exports.v3_spec_nodes && this.exports.v3_bg_step && this.exports.v3_bg_node_count &&
            this.exports.v3_stack_step_begin && this.exports.v3_stack_step &&
            this.exports.v3_stack_step_finish && this.exports.v3_stack_step_nodes &&
            this.exports.v3_stack_step_cancel);
    }

    /**
     * Start a *timed* speculative Normal decision: it consumes and specializes the background
     * pre-search of this turn's position when it matches. Same return shape as `specBegin`.
     */
    specBeginTimed(handle, snapshot) {
        return this.specBeginTimedBytes(handle, v3EncodeSnapshot(snapshot));
    }

    /** [`V3WasmBridge.specBeginTimed`] on an already-encoded snapshot (benchmark / tools). */
    specBeginTimedBytes(handle, bytes) {
        if (!handle || !this.exports.v3_spec_begin_timed) return null;
        const ptr = this.allocBytes(bytes);
        try {
            const status = this.exports.v3_spec_begin_timed(handle, ptr, bytes.length, this.specInfoPtr) >>> 0;
            if (status !== 1) return null;
            const info = new DataView(this.memory.buffer, this.specInfoPtr, 8);
            const effectiveNow = info.getUint32(0, true) >>> 0;
            const guessDraws = info.getUint32(4, true) >>> 0;
            return { effectiveNow, guessDraws, bytes: v3PatchSnapshotNow(bytes, effectiveNow) };
        } finally {
            this.free(ptr, bytes.length);
        }
    }

    /** Node count of the pending speculative Normal search. */
    specNodes(handle) {
        if (!handle || !this.exports.v3_spec_nodes) return 0;
        return this.exports.v3_spec_nodes(handle) >>> 0;
    }

    /** Finish the pending speculative decision at the nodes already searched (no node top-up). */
    specFinishNow(handle, hasOfc, ofc) {
        if (!handle) return null;
        const status = this.exports.v3_spec_finish_now(handle, hasOfc ? 1 : 0, Number(ofc) || 0, this.movePtr) >>> 0;
        if (status === 0) return null;
        if (status !== 1) throw new Error(`v3_spec_finish_now rejected the pending decision (status ${status}).`);
        return this.readMove();
    }

    /** Expand the pre-searched tree (Normal *or* Stack) by at most `maxSteps` nodes. Returns nodes added. */
    bgStep(handle, maxSteps, maxNodes) {
        if (!handle || !this.exports.v3_bg_step) return 0;
        return this.exports.v3_bg_step(handle, maxSteps >>> 0, maxNodes >>> 0) >>> 0;
    }

    /** Node count of the pre-searched tree (0 when nothing is pre-searched). */
    bgNodeCount(handle) {
        if (!handle || !this.exports.v3_bg_node_count) return 0;
        return this.exports.v3_bg_node_count(handle) >>> 0;
    }

    /** 1 when the last timed decision hit and specialized a background tree, else 0. */
    survBgHitLast(handle) {
        if (!handle || !this.exports.v3_surv_bg_hit_last) return 0;
        return this.exports.v3_surv_bg_hit_last(handle) >>> 0;
    }
    bgHitLast(handle) {
        if (!handle || !this.exports.v3_bg_hit_last) return 0;
        return this.exports.v3_bg_hit_last(handle) >>> 0;
    }

    /** Drop any pre-searched tree without touching the bot's mode / counters (soft reset). */
    bgClear(handle) {
        if (handle && this.exports.v3_bg_clear) this.exports.v3_bg_clear(handle);
    }

    /**
     * Prepare a stepped Stack decision. `useBg` consumes the pre-searched Stack tree when it
     * matches this position. False = use `analyze` for this decision.
     */
    stackStepBegin(handle, snapshot, useBg) {
        if (!handle || !this.exports.v3_stack_step_begin) return false;
        const bytes = v3EncodeSnapshot(snapshot);
        const ptr = this.allocBytes(bytes);
        try {
            return this.exports.v3_stack_step_begin(handle, ptr, bytes.length, useBg ? 1 : 0) >>> 0 === 1;
        } finally {
            this.free(ptr, bytes.length);
        }
    }

    /** Advance the pending stepped Stack search. True while work remains. */
    stackStep(handle, maxSteps) {
        if (!handle || !this.exports.v3_stack_step) return false;
        return this.exports.v3_stack_step(handle, maxSteps >>> 0) !== 0;
    }

    /** Current node count of the pending stepped Stack search. */
    stackStepNodes(handle) {
        if (!handle || !this.exports.v3_stack_step_nodes) return 0;
        return this.exports.v3_stack_step_nodes(handle) >>> 0;
    }

    /** Commit the pending stepped Stack decision. `finishToTarget` = the full node budget. */
    stackStepFinish(handle, finishToTarget) {
        if (!handle) return null;
        const status = this.exports.v3_stack_step_finish(handle, finishToTarget ? 1 : 0, this.movePtr) >>> 0;
        if (status === 0) return null;
        if (status !== 1) throw new Error(`v3_stack_step_finish rejected the pending decision (status ${status}).`);
        return this.readMove();
    }

    /** Drop the pending stepped Stack decision without changing bot state. */
    stackStepCancel(handle) {
        if (handle && this.exports.v3_stack_step_cancel) this.exports.v3_stack_step_cancel(handle);
    }

    /**
     * One `opp_forecast` sample. `bytes` must be the (now-patched) snapshot from `specBegin`.
     * `skipRng` = RNG draws of all earlier samples. Returns `{ sent, draws }`.
     */
    oppForecastSample(bytes, smp, skipRng) {
        if (!this.exports.v3_opp_forecast_sample) throw new Error('v3 WASM has no v3_opp_forecast_sample.');
        const ptr = this.allocBytes(bytes);
        try {
            const sent = this.exports.v3_opp_forecast_sample(ptr, bytes.length, smp >>> 0, skipRng >>> 0, this.drawsPtr) >>> 0;
            const draws = new DataView(this.memory.buffer, this.drawsPtr, 4).getUint32(0, true) >>> 0;
            return { sent, draws };
        } finally {
            this.free(ptr, bytes.length);
        }
    }

    /** Exact f32 `0.5 * (sent0 + sent1)` of `opp_forecast(v, 15, 2, ...)`. */
    oppForecastCombine(sent0, sent1) {
        if (this.exports.v3_opp_forecast_combine) {
            return +this.exports.v3_opp_forecast_combine(sent0 >>> 0, sent1 >>> 0);
        }
        return (Number(sent0) + Number(sent1)) / 2;
    }
}

if (typeof self !== 'undefined') {
    self.V3WasmBridge = V3WasmBridge;
    self.v3EncodeSnapshot = v3EncodeSnapshot;
    self.v3PatchSnapshotNow = v3PatchSnapshotNow;
}
// Node (benchmark / tools): allow `require('./ren-ai-wasm.js')`.
if (typeof module !== 'undefined' && module.exports) {
    module.exports = { V3WasmBridge, v3EncodeSnapshot, v3PatchSnapshotNow };
}
