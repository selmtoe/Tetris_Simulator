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
const V3_SNAPSHOT_VERSION = 1;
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
    return 80 + 1 + 1 + Math.min(255, queue.length) + 1 + 1 + 1 + 16;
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
    }

    static async load(wasmPath = './ren-ai.wasm?v=ren-ai-6') {
        const url = new URL(wasmPath, self.location.href);
        const response = await fetch(url);
        if (!response.ok) throw new Error(`v3 WASM HTTP ${response.status}`);
        const bytes = await response.arrayBuffer();
        // The module is freestanding (no wasi/env imports).
        const result = await WebAssembly.instantiate(bytes, {});
        return new V3WasmBridge(result.instance);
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
        const bytes = v3EncodeSnapshot(snapshot);
        const ptr = this.allocBytes(bytes);
        try {
            const status = this.exports.v3_analyze(handle, ptr, bytes.length, this.movePtr) >>> 0;
            if (status === 0) return null;
            if (status !== 1) throw new Error(`v3 WASM rejected the snapshot (status ${status}).`);
            // Memory can grow during analyze(): take fresh views of the move buffer.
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
        } finally {
            this.free(ptr, bytes.length);
        }
    }
}

self.V3WasmBridge = V3WasmBridge;
self.v3EncodeSnapshot = v3EncodeSnapshot;
