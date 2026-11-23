// パネル（拡張機能のページ）: CNN でフレームを読み、直近の確率を溜めて、一時停止で盤面を推定する。
import {createReader} from './reader.js';
import {estimate, phaseEndSeen, boardText, COLS} from './estimator.js';
import {editorLink} from './fumen.js';

const HISTORY_SECONDS = 15;
const WINDOW_SECONDS = 6;
const statusEl = document.getElementById('status');
const parentOrigin = 'https://www.youtube.com';
let backend = '';
let frames = [];
const work = [];
let busy = false;

const COLORS = {_: '#000', G: '#888', S: '#5c5', Z: '#e44', L: '#f92', J: '#36e', O: '#ee3', I: '#3ce', T: '#c4c'};

function setStatus(text) { statusEl.textContent = text; }

let reader = null;

async function readFrame(msg) {
    const entry = await reader.read({data: new Uint8ClampedArray(msg.data), width: msg.width, height: msg.height},
                                    msg.boards, msg.time);
    frames.push(entry);
    const cutoff = msg.time - HISTORY_SECONDS;
    while (frames.length && frames[0].time < cutoff) frames.shift();
    // 先読み中: 両者とも t の後で NEXT が変わったら（t を含む手の終わりが分かったら）早めに戻ってもらう
    if (lookaheadT !== null && msg.time > lookaheadT + 0.1) {
        const recent = frames.filter(f => f.time >= lookaheadT - WINDOW_SECONDS);
        if ([0, 1].every(side => phaseEndSeen(sideFrames(recent, side), lookaheadT))) {
            lookaheadT = null;
            parent.postMessage({type: 'lookahead-done'}, parentOrigin);
        }
    }
}

function sideFrames(list, side) {
    return list.map(f => ({time: f.time, queue: f.q[side], board: f.b ? f.b[side] : null}));
}

async function pump() {
    if (busy) return;
    busy = true;
    try {
        while (work.length) {
            const item = work.shift();
            if (item.type === 'frame') {
                await readFrame(item);
                parent.postMessage({type: 'done', count: 1}, parentOrigin);
            } else if (item.type === 'estimate') {
                await runEstimate(item.t);
            }
        }
    } catch (error) {
        setStatus('エラー: ' + (error && error.message || error));
    } finally {
        busy = false;
    }
}

function drawBoard(canvas, rows) {
    const g = canvas.getContext('2d');
    const size = canvas.width / COLS;
    g.fillStyle = '#000';
    g.fillRect(0, 0, canvas.width, canvas.height);
    if (!rows) return;
    rows.forEach((row, r) => [...row].forEach((ch, c) => {
        if (ch === '_') return;
        g.fillStyle = COLORS[ch] || '#fff';
        g.fillRect(c * size + 0.5, r * size + 0.5, size - 1, size - 1);
    }));
}

function confidenceBadge(result) {
    if (result.level === 'sure') return '<span class="badge sure">確実</span>';
    if (result.level === 'maybe') return '<span class="badge maybe">やや不確実</span>';
    return '<span class="badge unsure">不確実</span>';
}

async function runEstimate(t) {
    lookaheadT = null;
    // t の数秒前から、先読みで見た t の少し先までを使う
    const usable = frames.filter(f => f.time >= t - WINDOW_SECONDS);
    // 推定のあとは t より先の分を捨てる（そのまま再生を続けたとき、同じ時刻を二重に持たないように）
    frames = frames.filter(f => f.time <= t + 0.001);
    const covered = usable.length ? t - usable[0].time : 0;
    if (covered < 3) {
        setStatus(`直前の再生が足りません（${covered.toFixed(1)} 秒分）。「数秒戻して読み直す」を押してください。`);
        lastT = t;
        return;
    }
    const started = performance.now();
    for (const side of [0, 1]) {
        const result = await estimate(sideFrames(usable, side), t, reader.readPhases);
        const canvas = document.getElementById(side ? 'b2' : 'b1');
        const meta = document.getElementById(side ? 'm2' : 'm1');
        if (!result) {
            drawBoard(canvas, null);
            meta.textContent = 'NEXT の変化を見つけられませんでした。';
            continue;
        }
        const rows = boardText(result.board);
        drawBoard(canvas, rows);
        meta.innerHTML = `${confidenceBadge(result)} ` +
            `${result.reach ? '1手前の読み取りとかみ合う' : '1手前の読み取りとかみ合わない'}・迷い ${result.margin.toFixed(1)}<br>` +
            `操作中 ${result.active} / HOLD ${result.hold === '_' ? 'なし' : result.hold} / NEXT ${result.next}<br>` +
            `<a href="${editorLink(rows)}" target="_blank" rel="noopener">エディタで開く</a>`;
    }
    lastT = t;
    setStatus(`${formatTime(t)} の盤面（${backend}・推定 ${(performance.now() - started).toFixed(0)} ms）`);
}

function formatTime(t) {
    const m = Math.floor(t / 60), s = (t % 60).toFixed(2).padStart(5, '0');
    return `${m}:${s}`;
}

let lastT = null;
let lookaheadT = null;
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
        work.splice(0, work.length, ...work.filter(w => w.type !== 'frame'));
    } else if (msg.type === 'error') {
        setStatus('取り込みエラー: ' + msg.message);
    }
});

document.getElementById('rewind').addEventListener('click', () => {
    parent.postMessage({type: 'rewind', t: lastT, seconds: WINDOW_SECONDS + 0.5}, parentOrigin);
});
document.getElementById('now').addEventListener('click', () => {
    parent.postMessage({type: 'estimate-now'}, parentOrigin);
});

(async () => {
    try {
        reader = await createReader();
        backend = reader.backend;
        setStatus(`準備できました（${backend}）。動画を再生して、見たい場面で一時停止してください。`);
        parent.postMessage({type: 'ready'}, parentOrigin);
    } catch (error) {
        setStatus('モデルを読み込めませんでした: ' + (error && error.message || error));
    }
})();
