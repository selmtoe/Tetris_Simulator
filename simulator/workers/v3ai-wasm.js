/*
 * v3ai-wasm.js - loader for the clean-room v3core AI engine (dist/v3ai.wasm).
 *
 * Classic script (no ES modules) so a classic Worker can `importScripts` it.
 * The module exports one global: `V3AIWasm`.
 *
 *   const engine = await V3AIWasm.load('./v3ai.wasm');
 *   const ptr = engine.alloc(4096);          // caller frees with engine.free(ptr, len)
 *   engine.write(ptr, bytes);                // Uint8Array / ArrayBuffer
 *   engine.read(ptr, len);                   // copy out as Uint8Array
 *
 * The WASM module has exactly one import: `env.v3_now_ms` (performance.now), used by the
 * engine to stop a search slice on time rather than node count.
 */
(function (global) {
    'use strict';

    const ABI_VERSION = 1;
    const REQUIRED_EXPORTS = [
        'memory', 'cc_alloc', 'cc_free', 'cc_abi_version',
        'cc_bot_create', 'cc_bot_analyze', 'cc_bot_destroy', 'cc_bot_reset',
        'cc_bot_think', 'cc_bot_nodes', 'cc_bot_total_nodes', 'cc_bot_pieces', 'cc_bot_suggest',
        'cc_bot_has_legal_move', 'cc_bot_commit', 'cc_bot_add_next',
        'cc_bot_candidates', 'cc_bot_plan', 'cc_bot_board_copy', 'cc_bot_queue_copy'
    ];

    class Engine {
        constructor(instance) {
            this.instance = instance;
            this.exports = instance.exports;
            this.memory = instance.exports.memory;
        }

        /** Allocate `len` bytes inside the WASM heap. */
        alloc(len) {
            const p = this.exports.cc_alloc(len >>> 0);
            if (!p) throw new Error('v3ai: cc_alloc failed');
            return p;
        }

        free(ptr, len) {
            if (ptr) this.exports.cc_free(ptr, len >>> 0);
        }

        /** Fresh view (the buffer detaches whenever WASM memory grows). */
        bytes() {
            return new Uint8Array(this.memory.buffer);
        }

        write(ptr, data) {
            const src = data instanceof Uint8Array ? data : new Uint8Array(data);
            this.bytes().set(src, ptr);
        }

        read(ptr, len) {
            return this.bytes().slice(ptr, ptr + len);
        }

        u32(ptr) {
            return new DataView(this.memory.buffer).getUint32(ptr, true);
        }

        i32(ptr) {
            return new DataView(this.memory.buffer).getInt32(ptr, true);
        }

        static async load(url) {
            let response;
            try {
                response = await fetch(url, { cache: 'no-cache' });
            } catch (e) {
                throw new Error('v3ai: could not fetch ' + url + ': ' + e.message);
            }
            if (!response.ok) {
                throw new Error('v3ai: HTTP ' + response.status + ' for ' + url);
            }
            const bytes = await response.arrayBuffer();
            let instance;
            try {
                const result = await WebAssembly.instantiate(bytes, {
                    env: {
                        v3_now_ms: function () { return performance.now(); }
                    }
                });
                instance = result.instance || result;
            } catch (e) {
                throw new Error('v3ai: WebAssembly.instantiate failed: ' + e.message);
            }
            const ex = instance.exports;
            for (const name of REQUIRED_EXPORTS) {
                if (!(name in ex)) throw new Error('v3ai: wasm is missing export "' + name + '"');
            }
            const abi = ex.cc_abi_version();
            if (abi !== ABI_VERSION) {
                throw new Error('v3ai: wasm ABI ' + abi + ' but loader expects ' + ABI_VERSION);
            }
            return new Engine(instance);
        }
    }

    global.V3AIWasm = {
        ABI_VERSION: ABI_VERSION,
        Engine: Engine,
        load: function (url) { return Engine.load(url); }
    };
})(self);

