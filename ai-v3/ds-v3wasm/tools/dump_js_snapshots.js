/* Debug helper: encode positions.json with the browser encoder (v3-wasm.js) and write the
 * bytes to target/jsnap_<i>.bin so they can be compared with the Rust reference encoding
 * (cargo run --example dump_snapshot -> target/snap_<i>.bin).
 */
'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');

const CRATE_DIR = path.resolve(__dirname, '..');
const sandbox = {
    console,
    URL,
    TextEncoder,
    TextDecoder,
    Uint8Array,
    DataView,
    ArrayBuffer,
    Math,
    Number,
    JSON,
    String,
    Array,
    Object,
    Error
};
sandbox.globalThis = sandbox;
sandbox.self = sandbox;
sandbox.location = { href: 'http://localhost/' };
const context = vm.createContext(sandbox);
vm.runInContext(fs.readFileSync(path.join(CRATE_DIR, 'v3-wasm.js'), 'utf8'), context, {
    filename: 'v3-wasm.js'
});

const positions = JSON.parse(fs.readFileSync(path.join(CRATE_DIR, 'positions.json'), 'utf8'));
fs.mkdirSync(path.join(CRATE_DIR, 'target'), { recursive: true });
positions.forEach((entry, i) => {
    const bytes = sandbox.v3EncodeSnapshot(entry.message);
    fs.writeFileSync(path.join(CRATE_DIR, 'target', `jsnap_${i}.bin`), Buffer.from(bytes));
    console.log(`${entry.name}: ${bytes.length} bytes`);
});
