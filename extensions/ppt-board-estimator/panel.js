// 読み取り役（YouTube のページに見えない iframe として置く拡張機能のページ）:
// content.js から送られたフレームを CNN で読んで溜め、「推定して」で両者の盤面を推定して返す。
import {createReader} from './reader.js';
import {estimate, phaseEndSeen, boardText} from './estimator.js';

const WINDOW_SECONDS = 6;
const parentOrigin = 'https://www.youtube.com';
let reader = null;
let frames = [];
const work = [];
let busy = false;
let lookaheadT = null;

function post(message) { parent.postMessage(message, parentOrigin); }

function sideFrames(list, side) {
    return list.map(f => ({time: f.time, queue: f.q[side], board: f.b ? f.b[side] : null}));
}

async function readFrame(msg) {
    const entry = await reader.read({data: new Uint8ClampedArray(msg.data), width: msg.width, height: msg.height},
                                    msg.boards, msg.time);
    // 時刻の順に並べる（シークの直後に古い時刻のフレームが紛れても崩れないように）。同じ時刻は1つだけ
    let i = frames.length;
    while (i > 0 && frames[i - 1].time > entry.time) i--;
    if (i > 0 && Math.abs(frames[i - 1].time - entry.time) < 0.002) {
        if (entry.b && !frames[i - 1].b) frames[i - 1] = entry;
    } else {
        frames.splice(i, 0, entry);
    }
    // 先読み: 両者とも t の後で NEXT が変わったら（t を含む手の終わりが分かったら）早めに戻ってもらう
    if (lookaheadT !== null && msg.time > lookaheadT + 0.1) {
        const recent = frames.filter(f => f.time >= lookaheadT - WINDOW_SECONDS);
        if ([0, 1].every(side => phaseEndSeen(sideFrames(recent, side), lookaheadT))) {
            lookaheadT = null;
            post({type: 'lookahead-done'});
        }
    }
}

async function runEstimate(t) {
    lookaheadT = null;
    const usable = frames.filter(f => f.time >= t - WINDOW_SECONDS);
    const covered = usable.length ? t - usable[0].time : 0;
    if (covered < 3) {
        post({type: 'result', t, error: `直前の再生を読めませんでした（${Math.max(0, covered).toFixed(1)} 秒分）`});
        return;
    }
    const started = performance.now();
    const sides = [];
    for (const side of [0, 1]) {
        const result = await estimate(sideFrames(usable, side), t, reader.readPhases);
        sides.push(result ? {
            rows: boardText(result.board), level: result.level, reach: result.reach, margin: result.margin,
            active: result.active, hold: result.hold, next: result.next,
        } : null);
    }
    post({type: 'result', t, sides, ms: Math.round(performance.now() - started), backend: reader.backend});
}

async function pump() {
    if (busy) return;
    busy = true;
    try {
        while (work.length) {
            const item = work.shift();
            if (item.type === 'frame') {
                await readFrame(item);
                post({type: 'done', count: 1});
            } else if (item.type === 'estimate') {
                await runEstimate(item.t);
            }
        }
    } catch (error) {
        post({type: 'result', error: String(error && error.message || error)});
    } finally {
        busy = false;
    }
}

window.addEventListener('message', event => {
    if (event.origin !== parentOrigin) return;
    const msg = event.data || {};
    if (msg.type === 'frame' || msg.type === 'estimate') {
        work.push(msg);
        pump();
    } else if (msg.type === 'lookahead') {
        lookaheadT = msg.t;
    } else if (msg.type === 'reset') {
        frames = [];
        // 読まずに捨てたフレームの分も「済んだ」と返す（返さないと送る側が詰まったと思い、盤面を送らなくなる）
        const dropped = work.filter(w => w.type === 'frame').length;
        work.splice(0, work.length, ...work.filter(w => w.type !== 'frame'));
        if (dropped) post({type: 'done', count: dropped});
    }
});

// 調べもの用（開発者ツールから、溜めたフレームを見る）
globalThis.__pptDebug = {get frames() { return frames; }, sideFrames};

(async () => {
    try {
        reader = await createReader();
        post({type: 'ready', backend: reader.backend});
    } catch (error) {
        post({type: 'failed', message: String(error && error.message || error)});
    }
})();
