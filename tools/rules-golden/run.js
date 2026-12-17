/* JS-vs-Rust rules golden check (AZ-PREP-TASKS P0-4).
 *
 * Generates ~100 deterministic boards/placements, runs each through the simulator's own JS
 * Player logic (simulator/app/player-engine.js in a Node vm with minimal DOM stubs) and through
 * v3core::game / Board / rules (tools/rules-golden/rust), then compares:
 *   - board after line clears, lines, attack, PC, B2B, REN, spin classification, lock out
 *   - simultaneous placement cancel (sent/cancelled/pending/incoming)
 *   - garbage rise timing and row count
 *
 * Mismatches are printed, not hidden and not fixed here.
 *
 * Usage: node tools/rules-golden/run.js [--strict] [--json]
 */
'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { spawnSync } = require('child_process');
const os = require('os');

const ROOT = path.resolve(__dirname, '..', '..');
const SIM = path.join(ROOT, 'simulator', 'app');
const RUST_DIR = path.join(__dirname, 'rust');
const RUST_BIN = path.join(RUST_DIR, 'target', 'release', process.platform === 'win32' ? 'rules-golden-rust.exe' : 'rules-golden-rust');
const STRICT = process.argv.includes('--strict');
const JSON_OUT = process.argv.includes('--json');

function mulberry32(seed) {
    let a = seed >>> 0;
    return function () {
        a = (a + 0x6D2B79F5) >>> 0;
        let t = a;
        t = Math.imul(t ^ (t >>> 15), t | 1);
        t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
}

function ensureRustBinary() {
    const needBuild = !fs.existsSync(RUST_BIN) ||
        fs.statSync(path.join(RUST_DIR, 'src', 'main.rs')).mtimeMs > fs.statSync(RUST_BIN).mtimeMs;
    if (!needBuild) return;
    const cargo = process.env.CARGO || path.join(process.env.USERPROFILE || process.env.HOME || '', '.cargo', 'bin', 'cargo.exe');
    const cargoCmd = fs.existsSync(cargo) ? cargo : 'cargo';
    const r = spawnSync(cargoCmd, ['build', '--release', '--manifest-path', path.join(RUST_DIR, 'Cargo.toml')], {
        cwd: ROOT,
        stdio: ['ignore', 'inherit', 'inherit']
    });
    if (r.status !== 0 || !fs.existsSync(RUST_BIN)) throw new Error('failed to build rules-golden-rust');
}

function loadJsEngine() {
    const ctx = {
        console,
        setTimeout,
        clearTimeout,
        __fakeNow: 0,
        __randomFn: () => 0.5,
        window: {},
        document: { getElementById: () => null },
        localStorage: { getItem: () => null, setItem: () => {} },
        Image: class { constructor() { this.src = ''; } },
        performance: { now: () => ctx.__fakeNow }
    };
    // give the context its own Math (so Math.random can be routed through __randomFn)
    vm.createContext(ctx);
    vm.runInContext('Math.random = function () { return __randomFn(); };', ctx);
    for (const file of ['runtime-config.js', 'player-engine.js']) {
        vm.runInContext(fs.readFileSync(path.join(SIM, file), 'utf8'), ctx, { filename: file });
    }
    vm.runInContext(fs.readFileSync(path.join(__dirname, 'js_engine_adapter.js'), 'utf8'), ctx, { filename: 'js_engine_adapter.js' });
    return ctx.__rulesGolden;
}

function popcount(x) {
    let n = 0;
    while (x) { x &= x - 1; n++; }
    return n;
}

function generateCases(adapter) {
    const rng = mulberry32(0xC0FFEE);
    const randInt = (lo, hi) => lo + Math.floor(rng() * (hi - lo + 1));
    const pick = arr => arr[Math.floor(rng() * arr.length)];
    const cases = [];
    let seq = 0;
    const add = (kind, id, tags, desc, p0, p1, extra) => {
        const c = {
            id: `${id}_${String(++seq).padStart(3, '0')}`,
            kind, tags, desc, p0, p1
        };
        if (extra) Object.assign(c, extra);
        cases.push(c);
        return c;
    };

    const shapeCache = new Map();
    const offsets = (piece, rot) => {
        const k = piece + ':' + rot;
        if (!shapeCache.has(k)) shapeCache.set(k, adapter.shapeCells(piece, rot, 0, 0));
        return shapeCache.get(k);
    };
    const cellsAt = (piece, rot, x, y) => offsets(piece, rot).map(([dx, dy]) => [x + dx, y + dy]);
    const emptyGrid = () => Array.from({ length: 40 }, () => Array(10).fill(0));
    const masksFromGrid = grid => {
        const out = new Array(40).fill(0);
        for (let yTop = 0; yTop < 40; yTop++) {
            let bits = 0;
            for (let x = 0; x < 10; x++) if (grid[yTop][x]) bits |= 1 << x;
            out[39 - yTop] = bits;
        }
        return out;
    };
    const makePin = (piece, rot, x, y, board, opts = {}) => {
        const cells = cellsAt(piece, rot, x, y);
        for (const [cx, cy] of cells) {
            if (cx < 0 || cx >= 10 || cy < 0 || cy >= 40) throw new Error(`placement out of board ${piece} r${rot} x${x} y${y}`);
        }
        return {
            piece, rot, x, y,
            cells,
            board,
            lastRot: opts.lastRot !== false,
            kick5: !!opts.kick5,
            b2b: !!opts.b2b,
            ren: opts.ren === undefined ? -1 : opts.ren,
            pending: opts.pending || 0,
            incoming: opts.incoming || [],
            lockTime: opts.lockTime === undefined ? 0 : opts.lockTime
        };
    };
    const randomPlacement = (piece, rot) => {
        const offs = offsets(piece, rot);
        const minDx = Math.min(...offs.map(c => c[0]));
        const maxDx = Math.max(...offs.map(c => c[0]));
        const minDy = Math.min(...offs.map(c => c[1]));
        const maxDy = Math.max(...offs.map(c => c[1]));
        const x = randInt(-minDx, 9 - maxDx);
        const targetBottom = randInt(35, 39);
        let y = targetBottom - maxDy;
        y = Math.max(-minDy, Math.min(39 - maxDy, y));
        return { x, y, cells: cellsAt(piece, rot, x, y) };
    };
    const touchedRows = cells => [...new Set(cells.map(c => c[1]))].sort((a, b) => a - b);
    const buildGrid = ({ piece, rot, x, y, clearRows = [], cornerFills = [], extra = [] }) => {
        const grid = emptyGrid();
        const cells = cellsAt(piece, rot, x, y);
        const cellSet = new Set(cells.map(c => `${c[0]},${c[1]}`));
        for (const [cx, cy] of cornerFills) {
            if (cx >= 0 && cx < 10 && cy >= 0 && cy < 40 && !cellSet.has(`${cx},${cy}`)) grid[cy][cx] = 1;
        }
        for (const row of clearRows) {
            for (let xx = 0; xx < 10; xx++) if (!cellSet.has(`${xx},${row}`)) grid[row][xx] = 1;
        }
        for (const [ex, ey] of extra) {
            if (ex >= 0 && ex < 10 && ey >= 0 && ey < 40 && !cellSet.has(`${ex},${ey}`)) grid[ey][ex] = 1;
        }
        // validate: piece cells empty, no pre-existing full row
        for (const [cx, cy] of cells) if (grid[cy][cx]) throw new Error('piece overlaps board');
        for (let yy = 0; yy < 40; yy++) if (grid[yy].every(v => v)) throw new Error('pre-existing full row in generated board');
        return grid;
    };
    const leftoverBlock = (cells, clearRows, prefer) => {
        const touched = new Set(cells.map(c => c[1]));
        const cleared = new Set(clearRows);
        const candidates = [prefer, 39, 38, 37, 36, 35, 34, 33, 32, 31, 30, 25, 20, 10, 5].filter(r => r !== undefined);
        for (const row of candidates) {
            if (!cleared.has(row)) return [0, row];
        }
        for (let row = 0; row < 40; row++) if (!cleared.has(row)) return [0, row];
        throw new Error('no leftover row');
    };

    // ---- T-spin corner helpers (same definitions as Player.checkForTSpin) ----
    const corners = [[-1, -1], [1, -1], [-1, 1], [1, 1]];
    const frontDefs = {
        0: [[-1, -1], [1, -1]],
        1: [[1, -1], [1, 1]],
        2: [[-1, 1], [1, 1]],
        3: [[-1, -1], [-1, 1]]
    };
    const isFront = (rot, c) => frontDefs[rot].some(f => f[0] === c[0] && f[1] === c[1]);
    const cornerWorld = (x, y, list) => list.map(([dx, dy]) => [x + dx, y + dy]);
    const fullCorners = (x, y) => cornerWorld(x, y, corners);
    const miniCorners = (rot, x, y) => {
        const front = corners.filter(c => isFront(rot, c));
        const back = corners.filter(c => !isFront(rot, c));
        return cornerWorld(x, y, [back[0], back[1], front[0]]);
    };

    // ---- 1. plain line clears on generated low boards ----
    const plainPieces = ['I', 'O', 'T', 'L', 'J', 'S', 'Z'];
    for (let i = 0; i < 20; i++) {
        const piece = plainPieces[i % plainPieces.length];
        const rot = piece === 'O' ? 0 : randInt(0, 3);
        const pl = randomPlacement(piece, rot);
        const rows = touchedRows(pl.cells);
        const k = randInt(1, Math.min(rows.length, 4));
        const clearRows = rows.slice().sort(() => rng() - 0.5).slice(0, k);
        const extra = [leftoverBlock(pl.cells, clearRows, 39)];
        if (rng() < 0.4) {
            const rr = randInt(0, 39);
            if (!clearRows.includes(rr)) extra.push([randInt(0, 9), rr]);
        }
        const grid = buildGrid({ piece, rot, ...pl, clearRows, extra });
        const b2b = rng() < 0.5;
        const ren = pick([-1, 0, 1, 2, 3, 5, 8, 11, 13, 15]);
        add('single', 'plain', ['plain', `lines${clearRows.length}`, b2b ? 'b2b' : 'nob2b', 'ren'],
            `${piece} r${rot} at (${pl.x},${pl.y}) clears ${clearRows.length}`,
            makePin(piece, rot, pl.x, pl.y, masksFromGrid(grid), { lastRot: false, b2b, ren }));
    }

    // ---- 2. targeted REN table + B2B ----
    const renValues = [-1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15];
    for (let i = 0; i < renValues.length; i++) {
        const ren = renValues[i];
        const tetris = i % 3 === 0;
        let piece, rot, x, y, clearRows;
        if (tetris) {
            piece = 'I'; rot = 1; x = 4; y = 34; // vertical I, 4 rows
            clearRows = touchedRows(cellsAt(piece, rot, x, y));
        } else {
            piece = 'I'; rot = 0; x = 3; y = 36; // horizontal I, 1 row
            clearRows = [36];
        }
        const cells = cellsAt(piece, rot, x, y);
        const extra = [leftoverBlock(cells, clearRows, 30)];
        const grid = buildGrid({ piece, rot, x, y, clearRows, extra });
        const b2b = i % 2 === 0;
        add('single', 'ren', ['ren_table', tetris ? 'tetris' : 'single', b2b ? 'b2b' : 'nob2b', 'ren'],
            `REN table input ren=${ren}, ${tetris ? 'tetris' : 'single'}, b2b=${b2b}`,
            makePin(piece, rot, x, y, masksFromGrid(grid), { lastRot: false, b2b, ren }));
    }

    // ---- 3. T-spin Mini / Full / kick5 / not-spin ----
    let tCount = 0;
    const tKinds = [
        { name: 'full', corners: 'full', lastRot: true, kick5: false },
        { name: 'mini', corners: 'mini', lastRot: true, kick5: false },
        { name: 'mini_kick5', corners: 'mini', lastRot: true, kick5: true },
        { name: 'no_rotation', corners: 'full', lastRot: false, kick5: false },
        { name: 'no_corners', corners: 'two', lastRot: true, kick5: false }
    ];
    for (let rot = 0; rot < 4; rot++) {
        const x = 5;
        const y = 35;
        const cells0 = cellsAt('T', rot, x, y);
        const maxLines = Math.min(3, touchedRows(cells0).length);
        for (let variant = 0; variant < 5; variant++) {
            const kindInfo = tKinds[variant];
            const rows = touchedRows(cells0);
            let lines = Math.min(maxLines, 1 + (variant % 2 === 0 ? 1 : 2));
            lines = Math.max(1, Math.min(lines, maxLines));
            const clearRows = rows.slice(0, lines);
            let fills;
            if (kindInfo.corners === 'full') fills = fullCorners(x, y);
            else if (kindInfo.corners === 'mini') fills = miniCorners(rot, x, y);
            else fills = cornerWorld(x, y, [corners[0], corners[1]]);
            const extra = [leftoverBlock(cells0, clearRows, 39)];
            const grid = buildGrid({ piece: 'T', rot, x, y, clearRows, cornerFills: fills, extra });
            const b2b = variant % 2 === 0;
            const ren = variant === 0 ? -1 : variant + rot;
            const c = add('single', 'tspin', ['tspin', kindInfo.name, `lines${clearRows.length}`, b2b ? 'b2b' : 'nob2b', 'ren'],
                `T r${rot} ${kindInfo.name} lines=${clearRows.length} b2b=${b2b} ren=${ren}`,
                makePin('T', rot, x, y, masksFromGrid(grid), {
                    lastRot: kindInfo.lastRot, kick5: kindInfo.kick5, b2b, ren
                }));
            tCount++;
        }
    }
    // A few more T-spin lines (TST / TSD / TSS, B2B chains) with different placements.
    const tExtra = [
        { rot: 1, x: 4, y: 34, lines: 3, b2b: false, ren: -1, kick5: false, kind: 'full' },
        { rot: 3, x: 5, y: 34, lines: 3, b2b: true, ren: 4, kick5: false, kind: 'full' },
        { rot: 0, x: 4, y: 35, lines: 2, b2b: true, ren: 7, kick5: false, kind: 'full' },
        { rot: 2, x: 5, y: 35, lines: 2, b2b: false, ren: 0, kick5: false, kind: 'mini' }
    ];
    for (const t of tExtra) {
        const cells = cellsAt('T', t.rot, t.x, t.y);
        const rows = touchedRows(cells);
        const clearRows = rows.slice(0, Math.min(t.lines, rows.length));
        const fills = t.kind === 'full' ? fullCorners(t.x, t.y) : miniCorners(t.rot, t.x, t.y);
        const extra = [leftoverBlock(cells, clearRows, 30)];
        const grid = buildGrid({ piece: 'T', rot: t.rot, x: t.x, y: t.y, clearRows, cornerFills: fills, extra });
        add('single', 'tspin', ['tspin', t.kind, `lines${clearRows.length}`, t.b2b ? 'b2b' : 'nob2b', 'ren'],
            `T r${t.rot} ${t.kind} lines=${clearRows.length} b2b=${t.b2b} ren=${t.ren}`,
            makePin('T', t.rot, t.x, t.y, masksFromGrid(grid), {
                lastRot: true, kick5: t.kick5, b2b: t.b2b, ren: t.ren
            }));
        tCount++;
    }
    // Top-edge T-spin corner boundary (JS treats out-of-board row -1 as occupied; Rust Board::occupied
    // returns false for y >= 40).
    {
        const rot = 2, x = 5, y = 0;
        const cells = cellsAt('T', rot, x, y);
        const rows = touchedRows(cells).filter(r => r >= 0);
        const clearRows = rows;
        const grid = buildGrid({
            piece: 'T', rot, x, y, clearRows,
            cornerFills: cornerWorld(x, y, [[-1, 1], [1, 1]]),
            extra: [leftoverBlock(cells.filter(c => c[1] >= 0), clearRows, 20)]
        });
        add('single', 'tspin', ['tspin', 'edge_boundary'],
            'T r2 at top edge (corner row -1)',
            makePin('T', rot, x, y, masksFromGrid(grid), { lastRot: true, b2b: false, ren: -1 }));
        tCount++;
    }

    // ---- 4. perfect clears ----
    const pcVariants = [];
    pcVariants.push({ piece: 'I', rot: 1, x: 4, y: 34, b2b: false, ren: -1, note: 'I vertical 4-line PC' });
    pcVariants.push({ piece: 'I', rot: 1, x: 5, y: 35, b2b: true, ren: 3, note: 'I vertical 4-line PC b2b' });
    pcVariants.push({ piece: 'O', rot: 0, x: 4, y: 36, b2b: false, ren: 0, note: 'O 2-line PC' });
    pcVariants.push({ piece: 'O', rot: 0, x: 5, y: 37, b2b: true, ren: 6, note: 'O 2-line PC b2b' });
    pcVariants.push({ piece: 'T', rot: 1, x: 4, y: 34, b2b: false, ren: -1, note: 'T vertical 3-line PC' });
    pcVariants.push({ piece: 'T', rot: 3, x: 5, y: 34, b2b: true, ren: 2, note: 'T vertical 3-line PC b2b' });
    pcVariants.push({ piece: 'T', rot: 0, x: 4, y: 36, b2b: false, ren: 0, note: 'T horizontal 2-line PC' });
    pcVariants.push({ piece: 'T', rot: 2, x: 5, y: 36, b2b: true, ren: 8, note: 'T horizontal 2-line PC b2b' });
    for (const p of ['I', 'L', 'J', 'S', 'Z']) {
        const rot = p === 'I' ? 0 : 1;
        const offs = offsets(p, rot);
        const minDy = Math.min(...offs.map(c => c[1]));
        const maxDy = Math.max(...offs.map(c => c[1]));
        const y = 38 - maxDy;
        const x = 4;
        pcVariants.push({ piece: p, rot, x, y, b2b: pcVariants.length % 2 === 0, ren: pcVariants.length - 3, note: `${p} PC` });
    }
    for (let i = 0; i < pcVariants.length && i < 15; i++) {
        const v = pcVariants[i];
        const cells = cellsAt(v.piece, v.rot, v.x, v.y);
        const clearRows = touchedRows(cells);
        let cornerFills = [];
        if (v.piece === 'T') cornerFills = fullCorners(v.x, v.y);
        const grid = buildGrid({ piece: v.piece, rot: v.rot, x: v.x, y: v.y, clearRows, cornerFills, extra: [] });
        add('single', 'pc', ['pc', v.piece === 'T' ? 'tspin_pc' : 'plain_pc', v.b2b ? 'b2b' : 'nob2b', 'ren'],
            v.note,
            makePin(v.piece, v.rot, v.x, v.y, masksFromGrid(grid), {
                lastRot: v.piece === 'T', b2b: v.b2b, ren: v.ren
            }));
    }

    // ---- 5. lock out (PPT: every locked cell at row 21 or above / Rust y >= 20) ----
    const lockoutSpecs = [
        ['T', 0, 5, 8], ['T', 2, 4, 6], ['I', 0, 3, 10], ['I', 1, 4, 5],
        ['O', 0, 4, 7], ['L', 1, 5, 9], ['J', 3, 4, 12], ['S', 0, 4, 8],
        ['Z', 1, 5, 11], ['T', 1, 5, 4]
    ];
    for (const [piece, rot, x, y] of lockoutSpecs) {
        // sparse board: one block far away from the top placement and from spawn rows 19/20
        const grid = emptyGrid();
        grid[38][0] = 1;
        add('lockout', 'lockout', ['lockout', piece],
            `${piece} r${rot} locked with all cells above row 21`,
            makePin(piece, rot, x, y, masksFromGrid(grid), { lastRot: false, b2b: false, ren: -1 }));
    }

    // ---- helper: make a line-clearing placement and learn its JS attack for cancel/rise setups ----
    const makeClearingPin = (piece, rot, x, y, clearCount, opts, ensureNotPc) => {
        const cells = cellsAt(piece, rot, x, y);
        const rows = touchedRows(cells);
        const clearRows = rows.slice(0, Math.min(clearCount, rows.length));
        const extra = ensureNotPc ? [leftoverBlock(cells, clearRows, 39)] : [];
        const grid = buildGrid({ piece, rot, x, y, clearRows, extra });
        return makePin(piece, rot, x, y, masksFromGrid(grid), opts);
    };
    const probeAttack = pin => {
        const r = adapter.runCase({ kind: 'single', p0: pin });
        return { attack: r.attack, lines: r.lines, pc: r.pc, spin: r.spin };
    };

    // ---- 6. simultaneous placement cancel ----
    const cancelT = 2000;
    const cancelCases = 16;
    for (let i = 0; i < cancelCases; i++) {
        // pick line-clearing placements (both lock on the same frame)
        const pickA = i % 4 === 0 ? { piece: 'I', rot: 1, x: 4, y: 34, lines: 4 }
            : i % 4 === 1 ? { piece: 'T', rot: 0, x: 4, y: 36, lines: 2 }
            : i % 4 === 2 ? { piece: 'O', rot: 0, x: 4, y: 36, lines: 2 }
            : { piece: 'L', rot: 0, x: 4, y: 36, lines: 1 };
        const pickB = i % 3 === 0 ? { piece: 'I', rot: 0, x: 3, y: 36, lines: 1 }
            : i % 3 === 1 ? { piece: 'I', rot: 1, x: 5, y: 34, lines: 4 }
            : { piece: 'J', rot: 2, x: 5, y: 36, lines: 1 };
        const optsA = { lastRot: pickA.piece === 'T', kick5: false, b2b: i % 2 === 0, ren: (i % 6) - 1 };
        const optsB = { lastRot: false, b2b: i % 3 === 0, ren: (i * 2) % 14 };
        const pinA = makeClearingPin(pickA.piece, pickA.rot, pickA.x, pickA.y, pickA.lines, optsA, true);
        const pinB = makeClearingPin(pickB.piece, pickB.rot, pickB.x, pickB.y, pickB.lines, optsB, true);
        const atkA = probeAttack(pinA).attack;
        const atkB = probeAttack(pinB).attack;
        let pendingA = 0, pendingB = 0;
        const incomingA = [], incomingB = [];
        switch (i % 8) {
            case 0: // both cancel some of their own pending, remaining cross
                pendingA = Math.max(0, atkA - 1);
                pendingB = Math.max(0, atkB - 1);
                break;
            case 1: // no pending: both attacks cross fully
                break;
            case 2: // both attacks fully eaten, nothing sent
                pendingA = atkA + 2;
                pendingB = atkB + 2;
                break;
            case 3: // exactly cancelled
                pendingA = atkA;
                pendingB = atkB;
                break;
            case 4: // unconfirmed incoming stays incoming and is not cancelled by new attack? (it is cancelled
                    // after pending in both engines, so let attack exceed pending and eat incoming)
                pendingA = Math.max(0, atkA - 2);
                incomingA.push({ lines: 4, confirmAt: cancelT + 500 });
                pendingB = 1;
                incomingB.push({ lines: 3, confirmAt: cancelT - 10 });
                break;
            case 5: // confirmed incoming (before lock) joins pending before cancellation
                incomingA.push({ lines: 3, confirmAt: cancelT - 1 });
                incomingB.push({ lines: 2, confirmAt: cancelT - 1 });
                pendingB = 1;
                break;
            case 6: // mixed pending + incoming, attacks partially eat pending then incoming
                pendingA = 0;
                incomingA.push({ lines: Math.max(1, atkA), confirmAt: cancelT - 5 });
                pendingB = Math.max(0, atkB - 1);
                incomingB.push({ lines: 2, confirmAt: cancelT + 300 });
                break;
            case 7: // exact grace boundary (confirmAt == lock time): JS uses strict '>', Rust '<='
                pendingA = 0;
                incomingA.push({ lines: 2, confirmAt: cancelT });
                pendingB = 0;
                incomingB.push({ lines: 1, confirmAt: cancelT + 100 });
                break;
        }
        pinA.pending = pendingA; pinA.incoming = incomingA; pinA.lockTime = cancelT;
        pinB.pending = pendingB; pinB.incoming = incomingB; pinB.lockTime = cancelT;
        const tags = ['cancel', i % 8 === 7 ? 'grace_boundary' : (i % 8 >= 4 ? 'incoming' : 'pending')];
        add('cancel', 'cancel', tags,
            `simultaneous lock: A atk=${atkA} pending=${pendingA}, B atk=${atkB} pending=${pendingB}`,
            pinA, pinB);
    }

    // ---- 7. garbage rise timing ----
    const riseT = 1000;
    const makeRiseCase = (id, tags, desc, piece, rot, x, y, lines, opts = {}) => {
        const cells = cellsAt(piece, rot, x, y);
        const rows = touchedRows(cells);
        const clearRows = lines > 0 ? rows.slice(0, Math.min(lines, rows.length)) : [];
        const extra = lines > 0 && !opts.pc ? [leftoverBlock(cells, clearRows, 30)] : [];
        if (opts.topBlock) extra.push([9, 0]); // occupy JS row 0 = Rust row 39 (top)
        const grid = buildGrid({ piece, rot, x, y, clearRows, extra });
        const p0 = makePin(piece, rot, x, y, masksFromGrid(grid), {
            lastRot: false,
            b2b: false,
            ren: -1,
            pending: opts.pending || 0,
            incoming: opts.incoming || [],
            lockTime: riseT
        });
        add('rise', id, tags, desc, p0);
    };
    const inc = (lines, confirmAt) => [{ lines, confirmAt }];
    makeRiseCase('rise', ['rise', 'line_clear'], 'pending 3, O double attack 1 leaves 2: rise at lock+750',
        'O', 0, 4, 36, 2, { pending: 3 });
    makeRiseCase('rise', ['rise', 'no_line'], 'pending 3 after lock without lines: immediate rise',
        'T', 0, 4, 36, 0, { pending: 3 });
    makeRiseCase('rise', ['rise', 'line_clear', 'tetris'], 'PC tetris attack 10 leaves 2 of pending 12: rise at lock+750',
        'I', 1, 4, 34, 4, { pending: 12, pc: true });
    makeRiseCase('rise', ['rise', 'line_clear', 'incoming'], 'incoming 3 confirms before clear end, attack cancels 1: 2 rows at lock+750',
        'O', 0, 4, 36, 2, { incoming: inc(3, riseT + 500) });
    makeRiseCase('rise', ['rise', 'line_clear', 'incoming'], 'incoming 3 confirmed before lock, attack cancels 1: 2 rows at lock+750',
        'O', 0, 4, 36, 2, { incoming: inc(3, riseT - 10) });
    makeRiseCase('rise', ['rise', 'line_clear', 'incoming', 'grace_boundary'], 'incoming 3 at exact clear-end boundary (attack cancels 1)',
        'O', 0, 4, 36, 2, { incoming: inc(3, riseT + 750) });
    makeRiseCase('rise', ['rise', 'line_clear', 'incoming'], 'incoming 2 confirms after clear end: no rise before next lock',
        'O', 0, 4, 36, 2, { incoming: inc(2, riseT + 760) });
    makeRiseCase('rise', ['rise', 'line_clear', 'incoming'], 'pending 1 + incoming 2 confirms before clear end: 3 rows',
        'L', 0, 4, 36, 1, { pending: 1, incoming: inc(2, riseT + 400) });
    makeRiseCase('rise', ['rise', 'no_line', 'incoming'], 'incoming 3 confirmed at lock: immediate rise',
        'T', 0, 4, 36, 0, { incoming: inc(3, riseT - 100) });
    makeRiseCase('rise', ['rise', 'top_out'], 'pending 2 while top row occupied: JS stops early, Rust rises and dies',
        'T', 0, 4, 36, 0, { pending: 2, topBlock: true });
    makeRiseCase('rise', ['rise', 'line_clear', 'top_out'], 'pending 5, 2-line clear, top row occupied: JS stops after 2 rows, Rust rises 4 and dies',
        'O', 0, 4, 36, 2, { pending: 5, topBlock: true });
    makeRiseCase('rise', ['rise', 'no_line'], 'pending 5 immediate rise',
        'Z', 0, 4, 36, 0, { pending: 5 });

    return cases;
}

function serializeCase(c) {
    const lines = [`CASE ${c.id} ${c.kind}`];
    [c.p0, c.p1].forEach((p, i) => {
        if (!p) return;
        lines.push(`P${i}`);
        lines.push(`BOARD ${p.board.join(' ')}`);
        lines.push(`PLACE ${p.piece} ${p.rot} ${p.x} ${p.y} ${p.lastRot ? 1 : 0} ${p.kick5 ? 1 : 0}`);
        const cellsRust = p.cells.map(([x, yTop]) => [x, 39 - yTop]);
        lines.push(`CELLS ${cellsRust.flat().join(' ')}`);
        lines.push(`STATE ${p.b2b ? 1 : 0} ${p.ren} ${p.pending} ${p.lockTime}`);
        const inc = p.incoming || [];
        lines.push(`INCOMING ${inc.length}${inc.map(g => ` ${g.lines} ${g.confirmAt}`).join('')}`);
    });
    lines.push('END');
    return lines.join('\n') + '\n';
}

function parseRustOutput(text) {
    const results = {};
    let cur = null;
    for (const raw of text.split(/\r?\n/)) {
        const line = raw.trim();
        if (!line) continue;
        if (line.startsWith('RES ')) {
            const id = line.slice(4).trim();
            cur = { id, _keys: {} };
            results[id] = cur;
            continue;
        }
        if (line === 'END') { cur = null; continue; }
        if (!cur) continue;
        const sp = line.indexOf(' ');
        const key = sp < 0 ? line : line.slice(0, sp);
        const rest = sp < 0 ? '' : line.slice(sp + 1);
        cur._keys[key] = true;
        if (key.endsWith('_BOARD') || key === 'BOARD') {
            cur[key] = rest.split(/\s+/).map(Number);
        } else if (key.endsWith('_INCOMING')) {
            const tok = rest.split(/\s+/).map(Number);
            const n = tok[0];
            const arr = [];
            for (let i = 0; i < n; i++) arr.push({ lines: tok[1 + 2 * i], confirmAt: tok[2 + 2 * i] });
            cur[key] = arr;
        } else {
            cur[key] = Number(rest);
        }
    }
    return results;
}

function arrEq(a, b) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
    return true;
}
function incEq(a, b) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    const norm = l => l.map(x => `${x.lines}@${x.confirmAt}`).sort().join(',');
    return norm(a) === norm(b);
}
function boardPopcount(b) { return b.reduce((s, m) => s + popcount(m), 0); }
function boardStr(masks) {
    const rows = [];
    for (let y = 39; y >= 0; y--) {
        let s = '';
        for (let x = 0; x < 10; x++) s += (masks[y] >> x) & 1 ? '#' : '.';
        rows.push(s);
    }
    return rows.join('/');
}

function compareCase(c, js, rs) {
    const mism = [];
    const add = (field, j, r, detail) => mism.push({ id: c.id, kind: c.kind, tags: c.tags, field, js: j, rust: r, detail: detail || '' });
    if (c.kind === 'single' || c.kind === 'lockout') {
        // JS alive after lockPiece includes spawn collision; for low boards both are alive. For lockout
        // cases this is the engine rule difference being reported.
        if (!arrEq(js.board, rs.BOARD)) add('board', boardStr(js.board), boardStr(rs.BOARD));
        if (js.spin !== rs.SPIN) add('spin', js.spin, rs.SPIN);
        if (js.lines !== rs.LINES) add('lines', js.lines, rs.LINES);
        if (js.attack !== rs.ATTACK) add('attack', js.attack, rs.ATTACK);
        if (js.pc !== rs.PC) add('pc', js.pc, rs.PC);
        if (js.b2b !== rs.B2B) add('b2b', js.b2b, rs.B2B);
        if (js.ren !== rs.REN) add('ren', js.ren, rs.REN);
        if (js.alive !== rs.ALIVE) add('alive', js.alive, rs.ALIVE, `lockout=${rs.LOCKOUT}`);
    } else if (c.kind === 'cancel') {
        for (const idx of [0, 1]) {
            const j = js[`p${idx}`];
            const prefix = `P${idx}_`;
            if (!arrEq(j.board, rs[prefix + 'BOARD'])) add(`p${idx}.board`, boardStr(j.board), boardStr(rs[prefix + 'BOARD']));
            if (j.b2b !== rs[prefix + 'B2B']) add(`p${idx}.b2b`, j.b2b, rs[prefix + 'B2B']);
            if (j.ren !== rs[prefix + 'REN']) add(`p${idx}.ren`, j.ren, rs[prefix + 'REN']);
            if (j.attack !== rs[prefix + 'ATTACK']) add(`p${idx}.attack`, j.attack, rs[prefix + 'ATTACK']);
            if (j.sent !== rs[prefix + 'SENT']) add(`p${idx}.sent`, j.sent, rs[prefix + 'SENT']);
            if (j.pending !== rs[prefix + 'PENDING']) add(`p${idx}.pending`, j.pending, rs[prefix + 'PENDING']);
            if (j.cx !== rs[prefix + 'CX']) add(`p${idx}.cancel`, j.cx, rs[prefix + 'CX']);
            if (j.alive !== rs[prefix + 'ALIVE']) add(`p${idx}.alive`, j.alive, rs[prefix + 'ALIVE']);
            if (!incEq(j.incoming, rs[prefix + 'INCOMING'])) {
                const fmt = l => l.map(x => `${x.lines}@${x.confirmAt}`).join(',');
                add(`p${idx}.incoming`, fmt(j.incoming), fmt(rs[prefix + 'INCOMING']));
            }
        }
    } else if (c.kind === 'rise') {
        if (js.riseTime !== rs.RISE) add('rise_time', js.riseTime, rs.RISE);
        if (js.rowsRisen !== rs.ROWS) add('rise_rows', js.rowsRisen, rs.ROWS);
        if (js.alive !== rs.ALIVE) add('alive', js.alive, rs.ALIVE);
        if (js.pending !== rs.PENDING) add('pending', js.pending, rs.PENDING, `js incoming=${js.incomingTotal}; rust incoming=${rs.INCOMING_TOTAL}`);
        if (js.incomingTotal !== rs.INCOMING_TOTAL) add('incoming', js.incomingTotal, rs.INCOMING_TOTAL, `js pending=${js.pending}; rust pending=${rs.PENDING}`);
        const jp = boardPopcount(js.board), rp = boardPopcount(rs.BOARD);
        if (jp !== rp) add('board_cells', jp, rp, 'garbage hole columns are RNG-dependent and not compared');
    }
    return mism;
}

function main() {
    ensureRustBinary();
    const adapter = loadJsEngine();
    const cases = generateCases(adapter);
    const jsResults = {};
    for (const c of cases) jsResults[c.id] = adapter.runCase(c);
    const input = cases.map(serializeCase).join('');
    // Files instead of stdio pipes: under the Windows sandbox a child started by Node with piped
    // stdio gets EPERM, and file I/O also keeps the protocol inspectable.
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'rules-golden-'));
    const inFile = path.join(tmpDir, 'cases.txt');
    const outFile = path.join(tmpDir, 'results.txt');
    fs.writeFileSync(inFile, input, 'utf8');
    const run = spawnSync(RUST_BIN, ['--in', inFile, '--out', outFile], { stdio: 'inherit' });
    if (run.status !== 0) {
        fs.rmSync(tmpDir, { recursive: true, force: true });
        throw new Error('rules-golden-rust failed with status ' + run.status);
    }
    const rsResults = parseRustOutput(fs.readFileSync(outFile, 'utf8'));
    fs.rmSync(tmpDir, { recursive: true, force: true });
    if (process.argv.includes('--dump-results')) {
        for (const c of cases) console.log('DUMP ' + c.id + ' ' + JSON.stringify({ desc: c.desc, js: jsResults[c.id], rust: rsResults[c.id] }));
    }
    const mismatches = [];
    for (const c of cases) {
        const js = jsResults[c.id];
        const rs = rsResults[c.id];
        if (!rs) throw new Error('missing Rust result for ' + c.id);
        mismatches.push(...compareCase(c, js, rs));
    }
    const out = {
        cases: cases.length,
        byKind: {},
        byTag: {},
        mismatches,
        mismatchCount: mismatches.length
    };
    for (const c of cases) {
        out.byKind[c.kind] = (out.byKind[c.kind] || 0) + 1;
        for (const t of c.tags) out.byTag[t] = (out.byTag[t] || 0) + 1;
    }
    if (JSON_OUT) {
        console.log(JSON.stringify(out, null, 2));
    } else {
        console.log(`rules-golden: ${cases.length} cases (${Object.entries(out.byKind).map(([k, v]) => `${k}=${v}`).join(', ')})`);
        console.log(`tags: ${Object.entries(out.byTag).map(([k, v]) => `${k}=${v}`).join(', ')}`);
        if (mismatches.length === 0) {
            console.log('mismatches: 0');
        } else {
            console.log(`mismatches: ${mismatches.length}`);
            for (const m of mismatches) {
                console.log(`MISMATCH ${m.id} [${m.kind}] ${m.field}: js=${m.js} rust=${m.rust}${m.detail ? ' (' + m.detail + ')' : ''}`);
            }
        }
    }
    if (STRICT && mismatches.length > 0) process.exitCode = 1;
}

main();
