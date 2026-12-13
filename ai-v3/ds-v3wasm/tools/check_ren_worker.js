/* Headless check of `simulator/workers/ren-ai-worker.js` in a single-threaded VM.
 *
 * This is the node_check.js situation: a host where `Worker` is undefined, so the worker cannot
 * spawn the two forecast helpers. The speculative decision must fall back to computing both
 * `opp_forecast` samples locally (`forecast: 'local'`) and produce exactly the move of the
 * single-worker `v3_analyze` path. Every reply is compared against a reference bot driven through
 * the real bridge in the host.
 *
 * Usage: node tools/check_ren_worker.js [wasm]
 */

'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { pathToFileURL } = require('url');
const { MessageChannel } = require('worker_threads');

const CRATE_DIR = path.resolve(__dirname, '..');
const ROOT = path.resolve(CRATE_DIR, '..', '..');
const WORKERS = path.join(ROOT, 'simulator', 'workers');
const WASM = process.argv[2] ? path.resolve(process.argv[2]) : path.join(CRATE_DIR, 'v3.wasm');
const { V3WasmBridge } = require(path.join(WORKERS, 'ren-ai-wasm.js'));
const { decodeSnapshot } = require(path.join(__dirname, 'decode_snapshot.js'));

const BASE_URL = pathToFileURL(path.join(WORKERS, 'ren-ai-worker.js')).href;

function fileFor(name) {
    return path.join(WORKERS, name.split('?')[0].replace(/^\.\//, ''));
}

function makeWorker() {
    const messages = [];
    const sandbox = {
        console,
        setTimeout,
        clearTimeout,
        performance,
        MessageChannel,
        URL,
        TextEncoder,
        TextDecoder,
        WebAssembly,
        AbortController,
        structuredClone,
        postMessage: message => { messages.push(message); },
        fetch: async url => {
            const href = typeof url === 'string' ? url : String(url);
            const name = path.basename(new URL(href, 'file:///').pathname);
            if (name === 'ren-ai.wasm') {
                const bytes = fs.readFileSync(WASM);
                const copy = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
                return { ok: true, status: 200, arrayBuffer: async () => copy };
            }
            const file = fileFor(name);
            return { ok: true, status: 200, text: async () => fs.readFileSync(file, 'utf8') };
        }
    };
    sandbox.globalThis = sandbox;
    sandbox.self = sandbox;
    sandbox.location = { href: BASE_URL };
    // no Worker on purpose: this is the single-threaded / nested-worker-less host
    const context = vm.createContext(sandbox);
    sandbox.importScripts = (...urls) => {
        for (const url of urls) {
            const file = fileFor(String(url));
            vm.runInContext(fs.readFileSync(file, 'utf8'), context, { filename: file });
        }
    };
    vm.runInContext(fs.readFileSync(path.join(WORKERS, 'ren-ai-worker.js'), 'utf8'), context, {
        filename: 'ren-ai-worker.js'
    });
    return { sandbox, messages };
}

async function runMessage(worker, message, timeoutMs = 180000) {
    worker.messages.length = 0;
    worker.sandbox.onmessage({ data: message });
    const started = Date.now();
    for (;;) {
        const terminal = worker.messages.find(
            m => m.type === 'move' || m.type === 'noLegalMove' || m.type === 'error'
        );
        if (terminal) return terminal;
        if (Date.now() - started > timeoutMs) throw new Error('worker timeout');
        await new Promise(resolve => setTimeout(resolve, 5));
    }
}

function moveKey(move) {
    return move
        ? [move.piece, move.hold ? 1 : 0, move.rotation, move.x, move.y, move.inputCount].join(',')
        : 'none';
}

function terminalKey(terminal) {
    if (terminal.type === 'error') return `ERROR ${terminal.message}`;
    if (terminal.type === 'noLegalMove') return 'none';
    return moveKey(terminal);
}

async function main() {
    const positions = JSON.parse(fs.readFileSync(path.join(CRATE_DIR, 'positions.json'), 'utf8'));
    const bridge = await V3WasmBridge.fromBytes(fs.readFileSync(WASM));
    let failures = 0;

    // Reference bot: exactly the single-worker path (bridge.analyze) with the same lifecycle.
    let refBot = 0;
    let refNodes = 0;
    let refSeed = 0;
    const reference = message => {
        const nodes = message.nodeLimit >>> 0;
        const seed = message.seed >>> 0;
        if (!refBot || nodes !== refNodes || seed !== refSeed) {
            if (refBot) bridge.destroy(refBot);
            refBot = bridge.create(nodes, seed);
            refNodes = nodes;
            refSeed = seed;
        }
        const move = bridge.analyze(refBot, message);
        return move ? moveKey(move) : 'none';
    };

    const worker = makeWorker();
    const check = async (label, message, options = {}) => {
        if (options.reset) {
            worker.sandbox.onmessage({ data: { type: 'reset', hard: Boolean(options.hard) } });
            if (options.referenceReset) {
                if (refBot) bridge.destroy(refBot);
                refBot = 0;
            }
        }
        const want = reference(message);
        const terminal = await runMessage(worker, { ...message, requestId: label });
        const got = terminalKey(terminal);
        const mode = terminal.mode;
        const modeOk = mode === undefined || mode === bridge.mode(refBot);
        const ok = got === want && modeOk;
        if (!ok) failures++;
        console.log(`${label}: got ${got} want ${want} mode ${mode}${modeOk ? '' : ' MODE-DIFF'} (${terminal.type === 'move' ? `forecast ${terminal.forecast}` : terminal.type}) ${ok ? 'OK' : 'FAIL'}`);
        return terminal;
    };

    // The three fixed positions, each with a fresh bot (different snapshot seed -> new bot).
    await check('empty', { ...positions[0].message, nodeLimit: 120000 });
    await check('stack-midgame', { ...positions[1].message, nodeLimit: 120000 });
    await check('ren-midgame', { ...positions[2].message, nodeLimit: 120000 });

    // Protocol: commit/addNextPiece are accepted; a soft reset keeps the bot, a hard reset drops it.
    worker.sandbox.onmessage({ data: { type: 'commit' } });
    worker.sandbox.onmessage({ data: { type: 'addNextPiece', piece: 'O' } });
    await check('after-soft-reset', { ...positions[2].message, nodeLimit: 120000 }, { reset: true, hard: false });
    await check('after-hard-reset', { ...positions[0].message, nodeLimit: 120000 }, { reset: true, hard: true, referenceReset: true });

    // Corpus decisions (one long-lived bot; this is the stateful path the simulator uses).
    const corpus = fs.readFileSync(path.join(CRATE_DIR, 'tests', 'corpus_120k.txt'), 'utf8').trim().split(/\r?\n/);
    for (let i = 0; i < Math.min(10, corpus.length); i++) {
        const [, idx, , , hex] = corpus[i].split(/\s+/);
        const message = decodeSnapshot(Buffer.from(hex, 'hex'));
        message.nodeLimit = 120000;
        if (i === 0) {
            await check(`corpus-${idx}`, message, { reset: true, hard: true, referenceReset: true });
        } else {
            await check(`corpus-${idx}`, message);
        }
    }

    if (refBot) bridge.destroy(refBot);
    console.log(failures === 0 ? 'ALL OK' : `${failures} FAILURES`);
    process.exit(failures === 0 ? 0 : 1);
}

main().catch(error => {
    console.error(error && error.stack || error);
    process.exit(1);
});
