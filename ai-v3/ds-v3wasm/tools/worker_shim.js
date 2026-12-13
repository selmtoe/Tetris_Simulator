/* Run a browser "classic worker" script inside a Node worker_thread.
 *
 * This is benchmark/test plumbing only: it gives the real `simulator/workers/ren-ai-worker.js`
 * (and `ren-ai-subworker.js`) the globals a Web Worker has (`self`, `postMessage`, `onmessage`,
 * `importScripts`, `fetch`, `location`, `MessageChannel`, `Worker`), with nested `new Worker(...)`
 * mapped to real nested worker_threads. Production code is not modified for Node.
 *
 * workerData: { baseDir, scriptPath, wasmPath, allowSubs }
 */

'use strict';

const { parentPort, workerData, Worker: NodeWorker, MessageChannel } = require('node:worker_threads');
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { pathToFileURL } = require('url');

const baseDir = workerData.baseDir;
const wasmPath = workerData.wasmPath;
const scriptPath = workerData.scriptPath;

function fileFor(name) {
    return path.join(baseDir, name.split('?')[0].replace(/^\.\//, ''));
}

const sandbox = {
    console,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    performance,
    MessageChannel,
    URL,
    TextEncoder,
    TextDecoder,
    WebAssembly,
    AbortController,
    structuredClone,
    postMessage: message => parentPort.postMessage(message),
    fetch: async url => {
        const href = typeof url === 'string' ? url : String(url);
        const name = path.basename(new URL(href, 'file:///').pathname);
        if (name === 'ren-ai.wasm') {
            const bytes = fs.readFileSync(wasmPath);
            const copy = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
            return { ok: true, status: 200, arrayBuffer: async () => copy };
        }
        const file = fileFor(name);
        if (fs.existsSync(file)) {
            const text = fs.readFileSync(file, 'utf8');
            return { ok: true, status: 200, text: async () => text };
        }
        return { ok: false, status: 404, arrayBuffer: async () => new ArrayBuffer(0) };
    }
};
sandbox.globalThis = sandbox;
sandbox.self = sandbox;
sandbox.location = { href: pathToFileURL(path.join(baseDir, path.basename(scriptPath))).href };
sandbox.close = () => {};

const context = vm.createContext(sandbox);
sandbox.importScripts = (...urls) => {
    for (const url of urls) {
        const file = fileFor(String(url));
        vm.runInContext(fs.readFileSync(file, 'utf8'), context, { filename: file });
    }
};

if (workerData.allowSubs === false) {
    sandbox.Worker = undefined;
} else {
    // Minimal Web Worker facade over a real worker_thread.
    sandbox.Worker = class ShimWorker {
        constructor(url) {
            const name = String(url).split('?')[0].replace(/^\.\//, '');
            this.onmessage = null;
            this.onerror = null;
            this._worker = new NodeWorker(__filename, {
                workerData: {
                    baseDir,
                    scriptPath: path.join(baseDir, name),
                    wasmPath,
                    allowSubs: false
                }
            });
            this._worker.on('message', message => {
                if (this.onmessage) this.onmessage({ data: message });
            });
            this._worker.on('error', error => {
                if (this.onerror) this.onerror(error);
            });
        }
        postMessage(message) {
            this._worker.postMessage(message);
        }
        terminate() {
            return this._worker.terminate();
        }
    };
}

parentPort.on('message', message => {
    const handler = sandbox.onmessage;
    if (typeof handler === 'function') handler({ data: message });
});

process.on('unhandledRejection', error => {
    parentPort.postMessage({ type: 'error', message: `unhandledRejection: ${String((error && error.stack) || error)}` });
});
process.on('uncaughtException', error => {
    // surface it to the host instead of silently killing the worker thread
    parentPort.postMessage({ type: 'error', message: `uncaughtException: ${String((error && error.stack) || error)}` });
});

vm.runInContext(fs.readFileSync(scriptPath, 'utf8'), context, { filename: scriptPath });

if (sandbox.__shimReady !== false) {
    // The worker script installs self.onmessage synchronously; tell the host it can start.
    parentPort.postMessage({ type: 'shimReady' });
}
