// 切り出した画像（atlas.js）を CNN で読み、HOLD/NEXT と盤面の確率にする。パネルと検証ページで共用。
import * as ort from './vendor/ort.webgpu.bundle.min.mjs';

function softmaxRows(logits, rows, classes) {
    const out = new Float32Array(rows * classes);
    for (let r = 0; r < rows; r++) {
        let max = -Infinity;
        for (let c = 0; c < classes; c++) max = Math.max(max, logits[r * classes + c]);
        let sum = 0;
        for (let c = 0; c < classes; c++) {
            const e = Math.exp(logits[r * classes + c] - max);
            out[r * classes + c] = e;
            sum += e;
        }
        for (let c = 0; c < classes; c++) out[r * classes + c] /= sum;
    }
    return out;
}

// 盤面は対数確率のまま持つ（小さい確率がつぶれないように。区間読み取りモデルの入力になる）
function logSoftmaxRows(logits, rows, classes) {
    const out = new Float32Array(rows * classes);
    for (let r = 0; r < rows; r++) {
        let max = -Infinity;
        for (let c = 0; c < classes; c++) max = Math.max(max, logits[r * classes + c]);
        let sum = 0;
        for (let c = 0; c < classes; c++) sum += Math.exp(logits[r * classes + c] - max);
        const lse = max + Math.log(sum);
        for (let c = 0; c < classes; c++) out[r * classes + c] = logits[r * classes + c] - lse;
    }
    return out;
}

export async function createReader(prefer = 'auto') {
    ort.env.wasm.wasmPaths = new URL('./vendor/', import.meta.url).href;
    ort.env.wasm.numThreads = 1;
    let queueSession, boardSession, phaseSession, backend;
    const open = async provider => {
        const opts = {executionProviders: [provider], graphOptimizationLevel: 'all'};
        queueSession = await ort.InferenceSession.create(new URL('./models/next_hold.onnx', import.meta.url).href, opts);
        boardSession = await ort.InferenceSession.create(new URL('./models/tetris.onnx', import.meta.url).href, opts);
        // 区間読み取りモデルは小さく、手の数だけ入力の形が変わるので CPU（wasm）で動かす
        phaseSession = await ort.InferenceSession.create(new URL('./models/phase_reader_v2.onnx', import.meta.url).href,
                                                         {executionProviders: ['wasm'], graphOptimizationLevel: 'all'});
        backend = provider;
    };
    try {
        if (prefer === 'wasm' || !navigator.gpu || !(await navigator.gpu.requestAdapter())) throw new Error('no webgpu');
        await open('webgpu');
    } catch {
        await open('wasm');
    }

    // image: {data, width, height}。boards=true なら 640x688 の全体、false なら 576x48 の帯
    async function read(image, boards, time) {
        const data = image.data;
        const width = image.width;
        const queueY = boards ? 640 : 0;
        const q = new Float32Array(12 * 3 * 2304);
        for (let i = 0; i < 12; i++) {
            for (let y = 0; y < 48; y++) {
                for (let x = 0; x < 48; x++) {
                    const src = ((queueY + y) * width + i * 48 + x) * 4;
                    const dst = i * 3 * 2304 + y * 48 + x;
                    q[dst] = data[src] / 127.5 - 1;
                    q[dst + 2304] = data[src + 1] / 127.5 - 1;
                    q[dst + 4608] = data[src + 2] / 127.5 - 1;
                }
            }
        }
        const qOut = await queueSession.run({image: new ort.Tensor('float32', q, [12, 3, 48, 48])});
        const qProbs = softmaxRows(qOut[queueSession.outputNames[0]].data, 12, 8);
        const entry = {time, q: [qProbs.subarray(0, 48), qProbs.subarray(48, 96)], b: null};
        if (boards) {
            const cells = new Float32Array(400 * 3 * 1024);
            for (let side = 0; side < 2; side++) {
                for (let r = 0; r < 20; r++) {
                    for (let c = 0; c < 10; c++) {
                        const base = (side * 200 + r * 10 + c) * 3072;
                        for (let y = 0; y < 32; y++) {
                            let src = ((r * 32 + y) * width + side * 320 + c * 32) * 4;
                            let p = y * 32;
                            for (let x = 0; x < 32; x++, src += 4, p++) {
                                cells[base + p] = data[src] / 255;
                                cells[base + 1024 + p] = data[src + 1] / 255;
                                cells[base + 2048 + p] = data[src + 2] / 255;
                            }
                        }
                    }
                }
            }
            const bOut = await boardSession.run({cells: new ort.Tensor('float32', cells, [400, 3, 32, 32])});
            const bLog = logSoftmaxRows(bOut[boardSession.outputNames[0]].data, 400, 9);
            entry.b = [bLog.subarray(0, 1800), bLog.subarray(1800, 3600)];
        }
        return entry;
    }

    // estimator.js の readPhases: 各手の K フレームの盤面確率 → その手の確定盤面のロジット (P,9,20,10)
    async function readPhases({logits, active, hold, short, count}) {
        const out = await phaseSession.run({
            logits: new ort.Tensor('float32', logits, [count, 6, 200, 9]),
            active: new ort.Tensor('float32', active, [count, 7]),
            hold: new ort.Tensor('float32', hold, [count, 7]),
            short: new ort.Tensor('float32', short, [count, 1]),
        });
        return out[phaseSession.outputNames[0]].data;
    }

    return {backend, read, readPhases};
}
