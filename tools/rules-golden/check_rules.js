/* Check that the V3_RULES JSON built from the simulator's default settings equals v3core's
 * Rules::default(), and that changed simulator settings change the mapped fields
 * (AZ-PREP-TASKS P0-3).
 *
 * Usage: node tools/rules-golden/check_rules.js
 */
'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const vm = require('vm');
const { spawnSync } = require('child_process');

const ROOT = path.resolve(__dirname, '..', '..');
const SIM = path.join(ROOT, 'simulator', 'app');
const RUST_DIR = path.join(__dirname, 'rust');
const RUST_BIN = path.join(RUST_DIR, 'target', 'release', process.platform === 'win32' ? 'rules-golden-rust.exe' : 'rules-golden-rust');

function ensureRustBinary() {
    const needBuild = !fs.existsSync(RUST_BIN) ||
        fs.statSync(path.join(RUST_DIR, 'src', 'main.rs')).mtimeMs > fs.statSync(RUST_BIN).mtimeMs;
    if (!needBuild) return;
    const cargo = process.env.CARGO || path.join(process.env.USERPROFILE || process.env.HOME || '', '.cargo', 'bin', 'cargo.exe');
    const cargoCmd = fs.existsSync(cargo) ? cargo : 'cargo';
    const r = spawnSync(cargoCmd, ['build', '--release', '--manifest-path', path.join(RUST_DIR, 'Cargo.toml')], {
        cwd: ROOT, stdio: 'inherit'
    });
    if (r.status !== 0 || !fs.existsSync(RUST_BIN)) throw new Error('failed to build rules-golden-rust');
}

function loadSimulatorContext() {
    const ctx = {
        console, setTimeout, clearTimeout,
        window: {}, document: { getElementById: () => null },
        localStorage: { getItem: () => null, setItem: () => {} },
        Image: class { constructor() { this.src = ''; } },
        performance: { now: () => 0 }
    };
    vm.createContext(ctx);
    for (const file of ['runtime-config.js', 'player-engine.js']) {
        vm.runInContext(fs.readFileSync(path.join(SIM, file), 'utf8'), ctx, { filename: file });
    }
    return ctx;
}

function runRust(args) {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'rules-check-'));
    const out = path.join(tmp, 'out.txt');
    const r = spawnSync(RUST_BIN, [...args, '--out', out], { stdio: 'inherit' });
    const text = fs.existsSync(out) ? fs.readFileSync(out, 'utf8') : '';
    fs.rmSync(tmp, { recursive: true, force: true });
    return { status: r.status, text };
}

function canonical(obj) {
    if (Array.isArray(obj)) return '[' + obj.map(canonical).join(',') + ']';
    if (obj && typeof obj === 'object') {
        return '{' + Object.keys(obj).sort().map(k => JSON.stringify(k) + ':' + canonical(obj[k])).join(',') + '}';
    }
    return JSON.stringify(obj);
}

function main() {
    ensureRustBinary();
    const ctx = loadSimulatorContext();
    const jsJson = vm.runInContext('buildV3RulesJson(gameSettings)', ctx);
    const rustDefault = runRust(['--default-rules']);
    if (rustDefault.status !== 0) throw new Error('--default-rules failed');
    const jsObj = JSON.parse(jsJson);
    const rsObj = JSON.parse(rustDefault.text);
    const jsCanon = canonical(jsObj);
    const rsCanon = canonical(rsObj);
    console.log('simulator default JSON:', jsJson);
    console.log('v3core Rules::default:', rustDefault.text.trim());
    console.log('parsed equal:', jsCanon === rsCanon);

    // Also verify directly in Rust: Rules::from_json(simulator JSON) == Rules::default().
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'rules-json-'));
    const jsonFile = path.join(tmp, 'rules.json');
    fs.writeFileSync(jsonFile, jsJson, 'utf8');
    const parsed = runRust(['--check-rules-default', jsonFile]);
    fs.rmSync(tmp, { recursive: true, force: true });
    console.log('Rust Rules::from_json(jsJson) == Rules::default():', parsed.status === 0, parsed.text.trim());

    // Changed simulator settings must change the mapped fields and keep only Rules keys.
    const custom = vm.runInContext(`buildV3RulesJson(Object.assign({}, gameSettings, {
        lineClearDelay: 600, garbageGrace: 900, aiMoveDelay: 40, aiSdfDelay: 30, garbageRandomness: 0.25
    }))`, ctx);
    const customObj = JSON.parse(custom);
    const expected = {
        ...jsObj,
        line_clear_ms: 600,
        garbage_grace_ms: 900,
        input_ms: 40,
        soft_row_ms: 30,
        hole_change: 0.25
    };
    const keysMatch = canonical(Object.keys(customObj).sort()) === canonical(Object.keys(rsObj).sort());
    const changedOk = canonical(customObj) === canonical(expected) && keysMatch;
    console.log('changed settings map:', custom);
    console.log('changed settings ok:', changedOk);

    const ok = jsCanon === rsCanon && parsed.status === 0 && changedOk;
    console.log(ok ? 'PASS' : 'FAIL');
    if (!ok) process.exitCode = 1;
}

main();
