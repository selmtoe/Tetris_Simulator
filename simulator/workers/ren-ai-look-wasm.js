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
const V3_SNAPSHOT_VERSION_3 = 3;
const V3_UNKNOWN_MS = 0xffffffff;
const V3_PIECE_CHARS = 'IOTLJSZ';

function v3Timing(player, version, now) {
    const t = player && player.timing;
    const ms = v => (v === null || v === undefined || !Number.isFinite(Number(v))) ? V3_UNKNOWN_MS : (Math.max(0, Math.trunc(Number(v))) >>> 0);
    const rawPackets = t && Array.isArray(t.packets) ? t.packets.filter(p => p && Number(p.lines) > 0) : [];
    const packet = p => ({
        lines: Math.min(65535, Math.max(1, Math.trunc(Number(p.lines)))),
        confirmMs: Math.max(0, Math.trunc(Number(p.confirmMs) || 0)) >>> 0
    });
    const readyAt = ms(t && t.readyAtMs);
    const lastLock = ms(t && t.lastLockMs);
    const hasPending = t && t.pending !== undefined && t.pending !== null && Number.isFinite(Number(t.pending));
    const explicitPending = hasPending ? Math.max(0, Math.trunc(Number(t.pending))) : 0;
    if (version >= V3_SNAPSHOT_VERSION_3) {
        // v3 writes `pending` (already confirmed garbage) separately from the unconfirmed packets.
        // Packets whose confirm time has already passed are confirmed garbage by now; fold them in
        // so the decoder never puts a past-due packet into `incoming`.
        const nowMs = Number.isFinite(Number(now)) ? Math.max(0, Math.trunc(Number(now))) : 0;
        let pending = explicitPending;
        let packets = [];
        if (hasPending) {
            // Explicit pending (new simulator payload or decoded native v3 snapshot): the split is
            // already exact, keep every packet with its own confirm time (native PlayerState can
            // legitimately carry a not-yet-event-confirmed packet whose confirm time has passed).
            packets = rawPackets.map(packet).slice(0, 255);
        } else if (rawPackets.length > 0) {
            // Old-style timing without an explicit pending: split the packets at `now` exactly as
            // the v2 decoder did, and treat any excess of the incoming total as pending garbage.
            for (const p of rawPackets) {
                const q = packet(p);
                if (q.confirmMs <= nowMs) pending += q.lines;
                else if (packets.length < 255) packets.push(q);
            }
            const total = v3IncomingLines(player && player.incoming);
            pending = Math.max(pending, total - packets.reduce((sum, q) => sum + q.lines, 0));
        } else {
            // Legacy snapshot with only the incoming total (v1/v2 fixtures): the old decoder treated
            // the whole total as already confirmed garbage.
            pending = v3IncomingLines(player && player.incoming);
        }
        return { readyAt, lastLock, packets, pending: Math.min(0xffffffff, Math.max(0, pending)) >>> 0 };
    }
    // wire v2 is unchanged from the published browser build: pending garbage was a confirmMs=0 packet
    let packets = rawPackets.map(packet);
    if (hasPending && explicitPending > 0) {
        packets.unshift({ lines: Math.min(65535, explicitPending), confirmMs: 0 });
    }
    packets = packets.slice(0, 255);
    return { readyAt, lastLock, packets };
}

/** Extended wire v3 per-player fields (appended after the v2 part of the player record). */
function v3Extended(player, now) {
    const t = player && player.timing;
    const u32List = value => {
        if (!Array.isArray(value)) return [];
        const out = [];
        for (const x of value.slice(0, 255)) {
            const n = Number(x);
            out.push(Number.isFinite(n) && n > 0 ? Math.min(0xffffffff, Math.trunc(n)) : 0);
        }
        return out;
    };
    let seen = [];
    const rawSeen = t && t.seen;
    if (Array.isArray(rawSeen) && rawSeen.length > 0 && rawSeen.length <= 65535) {
        let valid = true;
        const out = [];
        for (const c of rawSeen) {
            const b = v3PieceByte(c);
            if (!b || V3_PIECE_CHARS.indexOf(String.fromCharCode(b)) < 0) { valid = false; break; }
            out.push(b);
        }
        if (valid) seen = out;
    } else if (typeof rawSeen === 'string' && rawSeen.length > 0 && rawSeen.length <= 65535) {
        let valid = true;
        const out = [];
        for (const c of rawSeen) {
            const b = v3PieceByte(c);
            if (!b || V3_PIECE_CHARS.indexOf(String.fromCharCode(b)) < 0) { valid = false; break; }
            out.push(b);
        }
        if (valid) seen = out;
    }
    let clearEnd = V3_UNKNOWN_MS;
    if (t && t.clearEndMs !== undefined && t.clearEndMs !== null && Number.isFinite(Number(t.clearEndMs))) {
        clearEnd = Math.max(0, Math.trunc(Number(t.clearEndMs))) >>> 0;
    }
    // A trusted-and-empty history is an explicit [] (start of a game: the native lists are
    // empty). null/absent means the sender withheld the history: encode the old v2 decoder
    // fallback (one entry = averagePieceMs) so an old snapshot behaves exactly as before.
    const fallback = () => {
        const avg = Number(player && (player.averagePieceMs !== undefined ? player.averagePieceMs : player.avgPieceMs));
        return Number.isFinite(avg) && avg > 0 ? [Math.trunc(avg) >>> 0] : [];
    };
    const sourcePieces = t && t.lastPiecesMs !== undefined ? t.lastPiecesMs : (t && t.last_pieces_ms);
    const sourceBase = t && t.lastBaseMs !== undefined ? t.lastBaseMs : (t && t.last_base_ms);
    return {
        pieces: Array.isArray(sourcePieces) ? u32List(sourcePieces) : fallback(),
        base: Array.isArray(sourceBase) ? u32List(sourceBase) : fallback(),
        seen,
        clearEnd
    };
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

function v3PlayerPlan(player, version, now) {
    const queue = Array.isArray(player && player.nextQueue) ? player.nextQueue : [];
    const tm = v3Timing(player, version, now);
    const ext = version >= V3_SNAPSHOT_VERSION_3 ? v3Extended(player, now) : null;
    let size = 80 + 1 + 1 + Math.min(255, queue.length) + 1 + 1 + 1 + 16 + 4 + 4 + 1 + 6 * tm.packets.length;
    if (ext) {
        size += 4 + 4 + 1 + 4 * ext.pieces.length + 1 + 4 * ext.base.length + 2 + ext.seen.length;
    }
    return { tm, ext, size };
}

function v3WritePlayer(view, bytes, offset, player, plan) {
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
    // The live simulator only carries its own piece count in `timing.pieces` (wire v3); the
    // v2 bytes keep reading the legacy top-level field so old modules see the same snapshot.
    const piecesRaw = player && player.pieces !== undefined
        ? player.pieces
        : (plan.ext && player && player.timing ? player.timing.pieces : undefined);
    view.setUint32(o, Math.max(0, Math.trunc(Number(piecesRaw) || 0)), true);
    o += 4;
    const avg = Number(player && (player.averagePieceMs !== undefined ? player.averagePieceMs : player.avgPieceMs));
    view.setUint32(o, Number.isFinite(avg) && avg > 0 ? Math.trunc(avg) : 0, true);
    o += 4;
    // ready_at, last_lock (game ms, 0xffffffff = unknown), garbage packets (u16 lines, u32 confirm ms)
    const tm = plan.tm;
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
    if (plan.ext) {
        const ext = plan.ext;
        view.setUint32(o, tm.pending, true);
        o += 4;
        view.setUint32(o, ext.clearEnd, true);
        o += 4;
        view.setUint8(o, ext.pieces.length);
        o += 1;
        for (const x of ext.pieces) { view.setUint32(o, x, true); o += 4; }
        view.setUint8(o, ext.base.length);
        o += 1;
        for (const x of ext.base) { view.setUint32(o, x, true); o += 4; }
        view.setUint16(o, ext.seen.length, true);
        o += 2;
        for (const b of ext.seen) { bytes[o++] = b; }
    }
    return o;
}

/** Encode one analyze snapshot. Must match `v3::decode_snapshot` byte for byte. */
function v3EncodeSnapshot(snapshot, version = V3_SNAPSHOT_VERSION) {
    const data = snapshot || {};
    const opponent = data.opponent || data.opp || null;
    const ver = version >= V3_SNAPSHOT_VERSION_3 ? V3_SNAPSHOT_VERSION_3 : V3_SNAPSHOT_VERSION;
    const now = Number(data.now);
    const nowMs = Number.isFinite(now) && now > 0 ? Math.trunc(now) : 0;
    const mePlan = v3PlayerPlan(data, ver, nowMs);
    const oppPlan = opponent ? v3PlayerPlan(opponent, ver, nowMs) : null;
    const size = 4 + 4 + 1 + mePlan.size + (oppPlan ? oppPlan.size : 0) + 4 + 4;
    const buffer = new ArrayBuffer(size);
    const view = new DataView(buffer);
    const bytes = new Uint8Array(buffer);
    bytes.set(V3_SNAPSHOT_MAGIC, 0);
    let o = 4;
    view.setUint32(o, ver, true);
    o += 4;
    view.setUint8(o, opponent ? 1 : 0);
    o += 1;
    o = v3WritePlayer(view, bytes, o, data, mePlan);
    if (opponent) o = v3WritePlayer(view, bytes, o, opponent, oppPlan);
    view.setUint32(o, nowMs, true);
    o += 4;
    view.setUint32(o, v3SeedOf(data), true);
    o += 4;
    if (o !== size) throw new Error(`v3 snapshot size mismatch: wrote ${o}, planned ${size}`);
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

/** Host imports of v3.wasm: only the millisecond clock for the internal timing split. */
const V3_WASM_IMPORTS = {
    env: {
        v3_now_ms: () => (typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now())
    }
};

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
        // true when the last decision returned status 3 ("needs external confirmation")
        this.lastNeedsConfirm = false;
        // 8 bytes: SpecInfo { effective_now, guess_draws }; 4 bytes: out_draws of a forecast sample
        this.specInfoPtr = this.exports.v3_spec_begin ? this.exports.v3_alloc(8) : 0;
        this.drawsPtr = this.exports.v3_opp_forecast_sample ? this.exports.v3_alloc(4) : 0;
        // Wire snapshot version: a module that exports `v3_snapshot_version` decodes the full
        // wire v3 fields; an older module (no such export) only knows v2 and must keep receiving v2.
        this.snapshotVersion = this.exports.v3_snapshot_version && (this.exports.v3_snapshot_version() >>> 0) >= 3 ? 3 : 2;
    }

    /** Encode a snapshot in the wire version this module understands (v2 for old modules, v3 for new). */
    encodeSnapshot(snapshot) {
        return v3EncodeSnapshot(snapshot, this.snapshotVersion);
    }

    static async load(wasmPath = './ren-ai-look.wasm?v=ren-ai-look-11') {
        const url = new URL(wasmPath, self.location.href);
        const response = await fetch(url);
        if (!response.ok) throw new Error(`v3 WASM HTTP ${response.status}`);
        // Streaming: the browser keeps the optimized code in its cache, so the next visit does not start on the slow baseline code.
        let module = null;
        if (WebAssembly.compileStreaming) {
            try { module = await WebAssembly.compileStreaming(response.clone()); } catch (_) { module = null; } // e.g. a wrong MIME type
        }
        if (!module) module = await WebAssembly.compile(await response.arrayBuffer());
        // The module is freestanding except for the clock import used by the timing-split export.
        const bridge = new V3WasmBridge(await WebAssembly.instantiate(module, V3_WASM_IMPORTS));
        bridge.module = module; // for the helper workers: loaded and compiled once
        return bridge;
    }

    /** Build a bridge from wasm bytes (used by the Node benchmark; the browser uses `load`). */
    static async fromBytes(bytes) {
        const result = await WebAssembly.instantiate(bytes, V3_WASM_IMPORTS);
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
        return this.analyzeBytes(handle, this.encodeSnapshot(snapshot));
    }

    /** [`V3WasmBridge.analyze`] on an already-encoded snapshot (benchmark / tools). */
    analyzeBytes(handle, bytes) {
        this.lastNeedsConfirm = false;
        const ptr = this.allocBytes(bytes);
        try {
            const status = this.exports.v3_analyze(handle, ptr, bytes.length, this.movePtr) >>> 0;
            if (status === 3) { this.lastNeedsConfirm = true; return null; }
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
        const bytes = this.encodeSnapshot(snapshot);
        const ptr = this.allocBytes(bytes);
        try {
            this.lastNeedsConfirm = false;
            const held = s.alreadyHeld ? 1 : 0;
            const status = this.exports.v3_rechoose(handle, ptr, bytes.length, x, y, rotation, held, this.movePtr) >>> 0;
            if (status === 3) { this.lastNeedsConfirm = true; return null; }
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
        return this.specBeginBytes(handle, this.encodeSnapshot(snapshot));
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
        this.lastNeedsConfirm = false;
        const status = this.exports.v3_spec_finish(handle, hasOfc ? 1 : 0, Number(ofc) || 0, this.movePtr) >>> 0;
        if (status === 3) { this.lastNeedsConfirm = true; return null; }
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
        return this.specBeginTimedBytes(handle, this.encodeSnapshot(snapshot));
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

    /** The decision being made has to be over `ms` from now (0 = no limit): every part of it searches as deep as fits. */
    setDue(ms) { this.exports.v3_set_due(Math.max(0, Number(ms) || 0)); }

    /** Will the pending Normal decision begin a stack? */
    specStarts(handle) { return this.exports.v3_spec_starts(handle) === 1; }

    /** Will the two-player search look at the pending Normal decision? */
    specTense(handle) { return this.exports.v3_spec_tense(handle) === 1; }

    /** The two-player search of the pending Normal decision as a job for the helper workers (null = nothing to compare). */
    stageBegin(handle) { return this.exports.v3_stage_begin(handle) ? this.pendingConfirmJob() : null; }

    /** Its tasks that are still to be played, most urgent first. */
    stageWant() {
        if (!this.stageWantPtr) this.stageWantPtr = this.exports.v3_alloc(64 * 4);
        const n = this.exports.v3_stage_want(this.stageWantPtr, 64) >>> 0;
        return Array.from(new Uint32Array(this.memory.buffer, this.stageWantPtr, n));
    }

    /** The result of one of them, as `confirmWorkerTask` gave it on the helper. */
    stageGive(k, r) {
        if (!this.stageGivePtr) this.stageGivePtr = this.exports.v3_alloc(24);
        new Uint32Array(this.memory.buffer, this.stageGivePtr, 6).set([1, r.utilityBits, r.pWinBits, r.pLossBits, r.term, r.stillWait]);
        this.exports.v3_stage_give(k >>> 0, this.stageGivePtr);
    }

    stageClear() { this.exports.v3_stage_clear(); }

    /** Finish the pending speculative decision at the nodes already searched (no node top-up). */
    specFinishNow(handle, hasOfc, ofc) {
        if (!handle) return null;
        this.lastNeedsConfirm = false;
        const status = this.exports.v3_spec_finish_now(handle, hasOfc ? 1 : 0, Number(ofc) || 0, this.movePtr) >>> 0;
        if (status === 3) { this.lastNeedsConfirm = true; return null; }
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
        const bytes = this.encodeSnapshot(snapshot);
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
        this.lastNeedsConfirm = false;
        const status = this.exports.v3_stack_step_finish(handle, finishToTarget ? 1 : 0, this.movePtr) >>> 0;
        if (status === 3) { this.lastNeedsConfirm = true; return null; }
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

    /**
     * Last decision's timing / search2p split (10 u64 words):
     * [main_ns, s2p_no_confirm_ns, s2p_confirm_ns, s2p_total_ns, all_ns,
     *  triggered, stage2, confirm_ran, vetoed, rollouts] or null on old modules.
     */
    lastTiming(handle) {
        if (!handle || !this.exports.v3_last_timing) return null;
        if (!this.timingPtr) this.timingPtr = this.exports.v3_alloc(80);
        if (!this.timingPtr) return null;
        if (this.exports.v3_last_timing(handle, this.timingPtr) === 0) return null;
        const view = new DataView(this.memory.buffer, this.timingPtr, 80);
        const out = new Array(10);
        for (let i = 0; i < 10; i++) out[i] = Number(view.getBigUint64(i * 8, true));
        return out;
    }

    // -----------------------------------------------------------------------
    // External deep-confirmation split (main worker <-> helper workers).
    // -----------------------------------------------------------------------

    externalConfirmSupported() {
        return Boolean(this.exports.v3_set_external_confirm && this.exports.v3_confirm_job_size &&
            this.exports.v3_confirm_job_copy && this.exports.v3_confirm_check_job &&
            this.exports.v3_confirm_resume && this.exports.v3_confirm_cancel &&
            this.exports.v3_confirm_worker_load && this.exports.v3_confirm_worker_task &&
            this.exports.v3_confirm_local_task);
    }

    setExternalConfirm(on) {
        if (!this.exports.v3_set_external_confirm) return false;
        this.exports.v3_set_external_confirm(on ? 1 : 0);
        return true;
    }

    /** Copy the captured confirmation job bytes (status 3 decision) out of wasm memory. */
    pendingConfirmJob() {
        if (!this.exports.v3_confirm_job_size || !this.exports.v3_confirm_job_copy) return null;
        const size = this.exports.v3_confirm_job_size() >>> 0;
        if (!size) return null;
        const ptr = this.exports.v3_alloc(size);
        if (!ptr) throw new Error('v3 WASM confirm job allocation failed.');
        try {
            const n = this.exports.v3_confirm_job_copy(ptr, size) >>> 0;
            return new Uint8Array(this.memory.buffer, ptr, n).slice();
        } finally {
            this.exports.v3_dealloc(ptr, size);
        }
    }

    /** Header info of the captured job: { nf, alt, total }. */
    pendingConfirmInfo() {
        const bytes = this.pendingConfirmJob();
        if (!bytes || bytes.length < 16) return null;
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        const magic = String.fromCharCode(bytes[0], bytes[1], bytes[2], bytes[3]);
        if (magic !== 'V3C1') return null;
        const nf = view.getUint32(8, true) >>> 0;
        const alt = view.getUint32(12, true) >>> 0;
        return { nf, alt, total: nf * 2 };
    }

    /**
     * Exact native early-end rule over the completed slot utilities (u32 f32 bit patterns).
     * Returns 0 = undecided, 1 = keep the alternative, 2 = veto, -1 = no captured job.
     */
    confirmCheckJob(utilsBits, doneMask) {
        if (!this.exports.v3_confirm_check_job) return -1;
        if (!this.confirmUtilsPtr) {
            this.confirmUtilsPtr = this.exports.v3_alloc(128 * 4);
            if (!this.confirmUtilsPtr) throw new Error('v3 WASM confirm utils allocation failed.');
        }
        const view = new Uint32Array(this.memory.buffer, this.confirmUtilsPtr, 128);
        view.set(utilsBits.subarray ? utilsBits.subarray(0, 128) : utilsBits.slice(0, 128));
        return this.exports.v3_confirm_check_job(this.confirmUtilsPtr, doneMask >>> 0) | 0;
    }

    /** Pure early-end rule (no captured job state), for parallel-confirmation bench/check tools. */
    confirmCheckPure(utilsBits, doneMask, nf, lambda, horizonMs) {
        if (!this.exports.v3_confirm_check_pure) return -1;
        if (!this.confirmUtilsPtr) {
            this.confirmUtilsPtr = this.exports.v3_alloc(128 * 4);
            if (!this.confirmUtilsPtr) throw new Error('v3 WASM confirm utils allocation failed.');
        }
        const view = new Uint32Array(this.memory.buffer, this.confirmUtilsPtr, 128);
        view.set(utilsBits.subarray ? utilsBits.subarray(0, 128) : utilsBits.slice(0, 128));
        return this.exports.v3_confirm_check_pure(this.confirmUtilsPtr, doneMask >>> 0, nf >>> 0, Number(lambda), horizonMs >>> 0) | 0;
    }

    /** Prepare one confirm-bench job from snapshot bytes into the pending job buffer; returns size. */
    prepareConfirmCase(bytes) {
        if (!this.exports.v3_s2p_confirm_prepare) return 0;
        this.lastNeedsConfirm = false;
        const ptr = this.allocBytes(bytes);
        try {
            return this.exports.v3_s2p_confirm_prepare(ptr, bytes.length) >>> 0;
        } finally {
            this.free(ptr, bytes.length);
        }
    }

    /** Last single-threaded sequential confirmation result (diagnostics / parity checks). */
    lastSequentialConfirm() {
        if (!this.exports.v3_last_sequential_confirm) return null;
        if (!this.seqConfirmPtr) {
            this.seqConfirmPtr = this.exports.v3_alloc((5 + 128) * 4);
            if (!this.seqConfirmPtr) throw new Error('v3 WASM sequential confirm buffer allocation failed.');
        }
        if ((this.exports.v3_last_sequential_confirm(this.seqConfirmPtr) >>> 0) !== 1) return null;
        const view = new Uint32Array(this.memory.buffer, this.seqConfirmPtr, 5 + 128);
        const nf = view[0] >>> 0, total = view[1] >>> 0;
        const utils = new Array(total);
        for (let k = 0; k < total; k++) utils[k] = view[5 + k] >>> 0;
        return {
            nf, total, doneMask: view[2] >>> 0, verdict: (view[3] >>> 0) ? 'keep' : 'veto',
            rolls: view[4] >>> 0, utils
        };
    }

    /** Arm the replay pass with the main worker's verdict and completed rollout count. */
    confirmResume(keep, rolls) {
        this.lastNeedsConfirm = false;
        if (!this.exports.v3_confirm_resume) return false;
        return this.exports.v3_confirm_resume(keep ? 1 : 0, rolls >>> 0) !== 0;
    }

    /** Drop any captured job / resume state. */
    confirmCancel() {
        this.lastNeedsConfirm = false;
        if (this.exports.v3_confirm_cancel) this.exports.v3_confirm_cancel();
    }

    _readConfirmTask(ptr) {
        const view = new DataView(this.memory.buffer, ptr, 24);
        if ((view.getUint32(0, true) >>> 0) === 0) return null;
        return {
            status: 1,
            utilityBits: view.getUint32(4, true) >>> 0,
            pWinBits: view.getUint32(8, true) >>> 0,
            pLossBits: view.getUint32(12, true) >>> 0,
            term: view.getUint32(16, true) >>> 0,
            stillWait: view.getUint32(20, true) >>> 0
        };
    }

    /** Run one confirmation rollout locally on this wasm instance (crash fallback). */
    confirmLocalTask(k) {
        if (!this.exports.v3_confirm_local_task) return null;
        if (!this.confirmTaskPtr) {
            this.confirmTaskPtr = this.exports.v3_alloc(24);
            if (!this.confirmTaskPtr) throw new Error('v3 WASM confirm task allocation failed.');
        }
        const ok = this.exports.v3_confirm_local_task(k >>> 0, this.confirmTaskPtr) >>> 0;
        return ok === 1 ? this._readConfirmTask(this.confirmTaskPtr) : null;
    }

    // --- look-ahead while stacking (bench::firelook) -----------------------------

    /** Turn the look-ahead on for this bot ("" = off). */
    lookSet(handle, spec) {
        const bytes = new TextEncoder().encode(spec);
        const ptr = this.allocBytes(bytes);
        try { return this.exports.v3_look_set(handle, ptr, bytes.length) === 1; } finally { this.free(ptr, bytes.length); }
    }

    /** Futures per choice when this stacking decision needs the look-ahead, else 0. */
    lookBegin(handle, snapshot) {
        const bytes = this.encodeSnapshot(snapshot);
        const ptr = this.allocBytes(bytes);
        try { return this.exports.v3_look_begin(handle, ptr, bytes.length) >>> 0; } finally { this.free(ptr, bytes.length); }
    }

    /** Job for the next stacking decision, from the predicted next position; the number of futures (0 = none). */
    lookNextBegin(handle) { return this.exports.v3_look_next_begin(handle) >>> 0; }

    /** Is this position the predicted one? */
    lookNextOk(handle, snapshot) {
        const bytes = this.encodeSnapshot(snapshot);
        const ptr = this.allocBytes(bytes);
        try { return this.exports.v3_look_next_ok(handle, ptr, bytes.length) === 1; } finally { this.free(ptr, bytes.length); }
    }

    /** The job of the last `lookBegin` / `lookNextBegin`, for the helper workers. */
    lookJob() {
        const n = this.exports.v3_look_job_size() >>> 0;
        const ptr = this.exports.v3_alloc(n);
        try {
            if ((this.exports.v3_look_job_copy(ptr, n) >>> 0) !== n) return null;
            return new Uint8Array(this.exports.memory.buffer, ptr, n).slice();
        } finally {
            this.free(ptr, n);
        }
    }

    lookLoad(bytes) {
        const ptr = this.allocBytes(bytes);
        try { return this.exports.v3_look_load(ptr, bytes.length) === 1; } finally { this.free(ptr, bytes.length); }
    }

    /** Play future `i` of choice `act` (0 stack on, 1 fire, 2 hand over, 3 / 4 = 1 / 2 one move later); the top bit of the result = we died. */
    lookTask(act, i) {
        return this.exports.v3_look_task(act, i) >>> 0;
    }

    /**
     * Decide from the results (5 choices x futures words, 0xffffffff = not played): { act } (0 stack on, 1 fire, 2 hand over), or
     * { need: [choices to play first] } - never with `last`, which also makes the bot follow the answer at its next decision.
     */
    lookStep(handle, res, last) {
        const bytes = new Uint8Array(res.buffer, res.byteOffset, res.byteLength);
        const ptr = this.allocBytes(bytes);
        try {
            const r = this.exports.v3_look_step(handle, ptr, last ? 1 : 0) >>> 0;
            return r & 0x100 ? { need: [0, 1, 2, 3, 4].filter(k => r >>> k & 1) } : { act: r };
        } finally { this.free(ptr, bytes.length); }
    }

    /** Helper worker: decode + install a confirmation job. */
    confirmWorkerLoad(bytes) {
        if (!this.exports.v3_confirm_worker_load) return false;
        const ptr = this.allocBytes(bytes);
        try {
            return (this.exports.v3_confirm_worker_load(ptr, bytes.length) >>> 0) === 1;
        } finally {
            this.free(ptr, bytes.length);
        }
    }

    /** Helper worker: run confirmation rollout task k. */
    confirmWorkerTask(k) {
        if (!this.exports.v3_confirm_worker_task) return null;
        if (!this.confirmTaskPtr) {
            this.confirmTaskPtr = this.exports.v3_alloc(24);
            if (!this.confirmTaskPtr) throw new Error('v3 WASM confirm task allocation failed.');
        }
        const ok = this.exports.v3_confirm_worker_task(k >>> 0, this.confirmTaskPtr) >>> 0;
        return ok === 1 ? this._readConfirmTask(this.confirmTaskPtr) : null;
    }

    /** One `s2pcheck confirm-bench` call on already-encoded snapshot bytes (v2/v3). */
    s2pConfirmBench(bytes) {
        if (!this.exports.v3_s2p_confirm_bench) throw new Error('v3 WASM has no v3_s2p_confirm_bench export.');
        if (!this.confirmBenchPtr) this.confirmBenchPtr = this.exports.v3_alloc(64);
        if (!this.confirmBenchPtr) throw new Error('v3 WASM confirm bench buffer allocation failed.');
        const ptr = this.allocBytes(bytes);
        try {
            const ok = this.exports.v3_s2p_confirm_bench(ptr, bytes.length, this.confirmBenchPtr) >>> 0;
            const view = new DataView(this.memory.buffer, this.confirmBenchPtr, 64);
            const words = [];
            for (let i = 0; i < 8; i++) words.push(Number(view.getBigUint64(i * 8, true)));
            return {
                ok: ok === 1 && words[0] === 1,
                altWins: Boolean(words[1]),
                rolls: words[2],
                cands: words[3],
                alt: words[4],
                confirmNs: words[5],
                prepNs: words[6]
            };
        } finally {
            this.free(ptr, bytes.length);
        }
    }
}

if (typeof self !== 'undefined') {
    self.V3WasmBridge = V3WasmBridge;
    self.v3EncodeSnapshot = v3EncodeSnapshot;
    self.v3PatchSnapshotNow = v3PatchSnapshotNow;
}
// Node (benchmark / tools): allow `require('./ren-ai-look-wasm.js')`.
if (typeof module !== 'undefined' && module.exports) {
    module.exports = { V3WasmBridge, v3EncodeSnapshot, v3PatchSnapshotNow };
}
