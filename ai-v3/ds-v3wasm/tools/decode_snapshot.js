/* Decode the binary snapshot of `src/lib.rs` back into the analyze message shape that
 * `simulator/workers/ren-ai-wasm.js` encodes from.
 *
 * Used by the offline corpus benchmark (which ships snapshots, not messages) and by the worker
 * check. The round trip is exact: `v3EncodeSnapshot(decodeSnapshot(bytes))` equals `bytes` for
 * every snapshot in `corpus_120k.txt` (garbage rows become 'G' cells so bit 15 is preserved).
 */

'use strict';

const MAGIC = [0x56, 0x33, 0x53, 0x31];

function readPlayer(view, bytes, offset) {
    const rows = [];
    const garbage = [];
    let o = offset;
    for (let y = 0; y < 40; y++) {
        const raw = view.getUint16(o, true);
        o += 2;
        rows.push(raw & 0x03ff);
        garbage.push((raw & 0x8000) !== 0);
    }
    const current = bytes[o++];
    const n = bytes[o++];
    const queue = [];
    for (let i = 0; i < n; i++) {
        const c = bytes[o++];
        if (c) queue.push(String.fromCharCode(c));
    }
    const hold = bytes[o++];
    const canHold = bytes[o++] !== 0;
    const b2b = bytes[o++] !== 0;
    const ren = view.getInt32(o, true);
    o += 4;
    const incoming = view.getUint32(o, true);
    o += 4;
    const pieces = view.getUint32(o, true);
    o += 4;
    const averagePieceMs = view.getUint32(o, true);
    o += 4;
    return {
        offset: o,
        board: boardRows(rows, garbage),
        currentPiece: current ? String.fromCharCode(current) : null,
        nextQueue: queue,
        holdPiece: hold ? String.fromCharCode(hold) : null,
        canHold,
        isB2B: b2b,
        ren,
        incoming,
        pieces,
        averagePieceMs
    };
}

/** v3core rows are bottom-up; the encoder's message board is top-down with 10 cells per row. */
function boardRows(rows, garbage) {
    const out = [];
    for (let y = 39; y >= 0; y--) {
        const row = [];
        for (let x = 0; x < 10; x++) {
            const filled = (rows[y] >> x) & 1;
            row.push(filled ? (garbage[y] ? 'G' : 1) : null);
        }
        out.push(row);
    }
    return out;
}

function decodeSnapshot(input) {
    const bytes = input instanceof Uint8Array ? input : new Uint8Array(input);
    if (bytes.length < 9) throw new Error('snapshot too short');
    for (let i = 0; i < 4; i++) if (bytes[i] !== MAGIC[i]) throw new Error('bad snapshot magic');
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    if (view.getUint32(4, true) !== 1) throw new Error('bad snapshot version');
    const flags = bytes[8];
    const me = readPlayer(view, bytes, 9);
    let o = me.offset;
    let opponent = null;
    if (flags & 1) {
        opponent = readPlayer(view, bytes, o);
        o = opponent.offset;
    }
    const now = view.getUint32(o, true);
    o += 4;
    const seed = view.getUint32(o, true);
    o += 4;
    if (o !== bytes.length) throw new Error('snapshot has trailing bytes');
    const message = { type: 'analyze', ...me, now, seed };
    if (opponent) message.opponent = opponent;
    return message;
}

module.exports = { decodeSnapshot };
