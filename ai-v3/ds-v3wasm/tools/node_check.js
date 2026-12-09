/* Headless check of v3-worker.js + v3-wasm.js + v3.wasm under Node's V8.
 *
 * The browser test.html is the deliverable check; this script lets the same code run without a
 * browser: it emulates the worker global (`self`, `importScripts`, `postMessage`) in a fresh VM
 * context per position, loads the real worker script, sends one analyze and compares the reply
 * with `positions.json` (whose expected moves come from the native bench bot).
 *
 * Usage (from this folder, with the repo served at http://127.0.0.1:8765):
 *   node tools/node_check.js
 */

'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');

const CRATE_DIR = path.resolve(__dirname, '..');
const BASE_URL = process.env.V3_BASE_URL || 'http://127.0.0.1:8765/ai-v3/ds-v3wasm/test.html';

function makeWorker() {
    const messages = [];
    const sandbox = {
        console,
        setTimeout,
        clearTimeout,
        performance,
        fetch,
        URL,
        TextEncoder,
        TextDecoder,
        WebAssembly,
        AbortController,
        structuredClone,
        postMessage: message => {
            messages.push(message);
        }
    };
    sandbox.globalThis = sandbox;
    sandbox.self = sandbox;
    sandbox.location = { href: BASE_URL };
    const context = vm.createContext(sandbox);
    sandbox.importScripts = (...urls) => {
        for (const url of urls) {
            const name = String(url).split('?')[0].replace(/^\.\//, '');
            const file = path.join(CRATE_DIR, name);
            vm.runInContext(fs.readFileSync(file, 'utf8'), context, { filename: file });
        }
    };
    // Load the worker (which loads v3-wasm.js).
    vm.runInContext(fs.readFileSync(path.join(CRATE_DIR, 'v3-worker.js'), 'utf8'), context, {
        filename: 'v3-worker.js'
    });
    return { context, sandbox, messages };
}

async function runMessage(worker, message, timeoutMs = 180000) {
    worker.sandbox.onmessage({ data: message });
    const started = Date.now();
    for (;;) {
        const terminal = worker.messages.find(
            m => m.type === 'move' || m.type === 'noLegalMove' || m.type === 'error'
        );
        if (terminal) return { terminal, elapsedMs: Date.now() - started };
        if (Date.now() - started > timeoutMs) throw new Error('worker timeout');
        await new Promise(resolve => setTimeout(resolve, 25));
    }
}

function moveKey(move) {
    return move
        ? [move.piece, move.hold ? 1 : 0, move.rotation, move.x, move.y].join(',')
        : 'none';
}

function emptyBoard() {
    return Array.from({ length: 40 }, () => Array(10).fill(null));
}

async function main() {
    let failures = 0;
    const empty = {
        type: 'analyze',
        requestId: 1,
        board: emptyBoard(),
        currentPiece: 'T',
        nextQueue: ['I', 'L', 'J', 'S', 'Z'],
        holdPiece: null,
        canHold: true,
        isB2B: false,
        ren: -1,
        incoming: 0,
        pieces: 0,
        averagePieceMs: 250,
        now: 0,
        seed: 0x1111,
        thinkTimeMs: 180,
        nodeLimit: 120000,
        background: false
    };
    {
        const worker = makeWorker();
        const { terminal, elapsedMs } = await runMessage(worker, empty);
        const extras = worker.messages.filter(m => m.type !== 'move' && m.type !== 'error');
        console.log('empty-board analyze:');
        for (const m of extras) console.log('  <-', JSON.stringify(m));
        console.log('  <-', JSON.stringify(terminal), `(${elapsedMs} ms)`);
        if (terminal.type !== 'move' || moveKey(terminal) !== 'T,0,0,8,39') {
            failures++;
            console.log('  FAIL: expected the native empty-board move T,0,0,8,39');
        } else {
            console.log('  OK: matches the native bot');
        }
    }

    const positions = JSON.parse(fs.readFileSync(path.join(CRATE_DIR, 'positions.json'), 'utf8'));
    for (const entry of positions) {
        const worker = makeWorker();
        const message = { ...entry.message, requestId: 100 + positions.indexOf(entry) };
        const { terminal, elapsedMs } = await runMessage(worker, message);
        const want =
            entry.expected.piece + ',' + (entry.expected.hold ? 1 : 0) + ',' +
            entry.expected.rotation + ',' + entry.expected.x + ',' + entry.expected.y;
        const got = terminal.type === 'move' ? moveKey(terminal) : terminal.type;
        console.log(
            `${entry.name}: got ${got} want ${want} (${elapsedMs} ms)` +
                (terminal.type === 'move' ? ` nodes ${terminal.nodes}` : '')
        );
        if (got !== want) failures++;
    }

    // Protocol/state handling on one long-lived worker: commit/addNextPiece are accepted,
    // `reset` keeps the bot (garbage-rise invalidation), `{reset, hard:true}` drops it.
    {
        const worker = makeWorker();
        const clear = () => {
            worker.messages.length = 0;
        };
        const analyze = async (message, label) => {
            clear();
            const { terminal } = await runMessage(worker, message);
            if (terminal.type === 'error') {
                failures++;
                console.log(`sequence ${label}: ERROR ${terminal.message}`);
            } else {
                console.log(`sequence ${label}: ${terminal.type} ${moveKey(terminal)}`);
            }
        };
        const notify = async (message, label) => {
            clear();
            worker.sandbox.onmessage({ data: message });
            await new Promise(resolve => setTimeout(resolve, 40));
            const error = worker.messages.find(m => m.type === 'error');
            if (error) {
                failures++;
                console.log(`sequence ${label}: ERROR ${error.message}`);
            } else {
                console.log(`sequence ${label}: ok`);
            }
        };
        await analyze({ ...empty, requestId: 1 }, 'analyze#1');
        await notify({ type: 'commit' }, 'commit');
        await notify({ type: 'addNextPiece', piece: 'O' }, 'addNextPiece');
        await analyze(
            { ...empty, requestId: 2, board: positions[1].message.board },
            'analyze#2 (same worker)'
        );
        await notify({ type: 'reset' }, 'reset (soft)');
        await analyze({ ...positions[2].message, requestId: 3 }, 'analyze#3 after soft reset');
        await notify({ type: 'reset', hard: true }, 'reset (hard)');
        await analyze({ ...empty, requestId: 4 }, 'analyze#4 after hard reset');
    }

    console.log(failures === 0 ? 'ALL OK' : `${failures} FAILURES`);
    process.exitCode = failures === 0 ? 0 : 1;
}

main().catch(error => {
    console.error('FAIL', error && error.stack || error);
    process.exitCode = 1;
});
