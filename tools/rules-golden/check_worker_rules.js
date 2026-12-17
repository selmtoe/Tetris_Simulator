/* Check that simulator/workers/ren-ai-worker.js and ren-ai-subworker.js receive V3_RULES and set it
 * on their wasm bridge before any bot/forecast (AZ-PREP-TASKS P0-3). Uses the real ren-ai.wasm in
 * a Node vm sandbox with a fake nested Worker for the two forecast helpers.
 *
 * Usage: node tools/rules-golden/check_worker_rules.js
 */
'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { pathToFileURL } = require('url');

const ROOT = path.resolve(__dirname, '..', '..');
const WORKERS = path.join(ROOT, 'simulator', 'workers');
const WASM = path.join(WORKERS, 'ren-ai.wasm');
const CUSTOM = '{"line_clear_ms":600,"garbage_grace_ms":900,"input_ms":40,"soft_row_ms":30,"hole_change":0.25,"ren_bonus":[0,1],"attack_plain":[0,0,1,2,4],"attack_tspin":[0,2,4,6,6],"b2b_bonus":1,"pc_attack":10}';

function makeSandbox(scriptName, withFakeWorker) {
    const messages = [];
    const setCalls = [];
    const subWorkers = [];
    const sandbox = {
        console, setTimeout, clearTimeout, performance, URL, TextEncoder, TextDecoder,
        WebAssembly, AbortController, structuredClone,
        postMessage: message => messages.push(message),
        __setCalls: setCalls,
        fetch: async url => {
            const name = path.basename(new URL(String(url), 'file:///').pathname);
            const file = name === 'ren-ai.wasm' ? WASM : path.join(WORKERS, name);
            const bytes = fs.readFileSync(file);
            const copy = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
            return { ok: true, status: 200, arrayBuffer: async () => copy, text: async () => fs.readFileSync(file, 'utf8') };
        }
    };
    sandbox.globalThis = sandbox;
    sandbox.self = sandbox;
    sandbox.location = { href: pathToFileURL(path.join(WORKERS, scriptName)).href };
    if (withFakeWorker) {
        sandbox.Worker = class {
            constructor(url) {
                this.url = String(url);
                this.onmessage = null;
                this.onerror = null;
                this.messages = [];
                subWorkers.push(this);
            }
            postMessage(message) { this.messages.push(message); }
            terminate() {}
        };
    }
    const context = vm.createContext(sandbox);
    sandbox.importScripts = (...urls) => {
        for (const url of urls) {
            const file = path.join(WORKERS, String(url).split('?')[0].replace(/^\.\//, ''));
            vm.runInContext(fs.readFileSync(file, 'utf8'), context, { filename: file });
            if (String(url).includes('ren-ai-wasm.js')) {
                vm.runInContext(`
                    const __origSet = V3WasmBridge.prototype.setSetting;
                    V3WasmBridge.prototype.setSetting = function (k, v) {
                        __setCalls.push([k, String(v)]);
                        return __origSet.call(this, k, v);
                    };
                `, context);
            }
        }
    };
    vm.runInContext(fs.readFileSync(path.join(WORKERS, scriptName), 'utf8'), context, { filename: scriptName });
    return { sandbox, messages, setCalls, subWorkers };
}

(async () => {
    const main = makeSandbox('ren-ai-worker.js', true);
    main.sandbox.onmessage({ data: { type: 'setRules', rules: CUSTOM } });
    await new Promise(resolve => setTimeout(resolve, 1500));
    const mainOk = main.setCalls.some(c => c[0] === 'V3_RULES' && c[1] === CUSTOM);
    const subInitOk = main.subWorkers.length === 2 && main.subWorkers.every(s =>
        s.messages.some(m => m.type === 'init' && m.rules === CUSTOM) ||
        s.messages.some(m => m.type === 'rules' && m.rules === CUSTOM));

    const sub = makeSandbox('ren-ai-subworker.js', false);
    sub.sandbox.onmessage({ data: { type: 'init', wasmUrl: './ren-ai.wasm', rules: CUSTOM } });
    await new Promise(resolve => setTimeout(resolve, 1500));
    const subReady = sub.messages.some(m => m.type === 'ready');
    const subOk = sub.setCalls.some(c => c[0] === 'V3_RULES' && c[1] === CUSTOM);

    console.log('main worker V3_RULES set:', mainOk);
    console.log('two helper workers received rules:', subInitOk, '(created:', main.subWorkers.length + ')');
    console.log('helper worker ready and V3_RULES set:', subReady && subOk);
    const ok = mainOk && subInitOk && subReady && subOk;
    console.log(ok ? 'PASS' : 'FAIL');
    if (!ok) process.exitCode = 1;
})().catch(error => {
    console.error(error && error.stack || error);
    process.exitCode = 1;
});
