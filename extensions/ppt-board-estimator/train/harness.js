import {createReader} from './ext/reader.js';
import {estimate, boardText, phaseEndSeen} from './ext/estimator.js';

const params = new URLSearchParams(location.search);
const RATE = Number(params.get('rate') || 2);
const LIMIT = Number(params.get('limit') || 1e9);
const BOARD_EVERY = Number(params.get('boardEvery') || 1);
const logEl = document.getElementById('log');
const log = text => { logEl.textContent += '\n' + text; };
const video = document.querySelector('video');

function garbageRows(rows) {
    let n = 0;
    for (let r = 19; r >= 0; r--) { if ([...rows[r]].filter(c => c === 'G').length >= 8) n++; else break; }
    return n;
}
function riseRows(rows, holes) {
    const out = rows.slice(holes.length);
    for (const h of holes) out.push([...'GGGGGGGGGG'].map((c, i) => i === h ? '_' : c).join(''));
    return out;
}
function matches(rows, sample) {
    const same = (a, b) => a.every((r, i) => r === b[i]);
    if (same(rows, sample.truth)) return 'exact';
    const g0 = garbageRows(sample.truth);
    for (const later of sample.later) {
        const g1 = garbageRows(later);
        if (g1 > g0) {
            const holes = later.slice(20 - (g1 - g0)).map(r => r.indexOf('_'));
            if (same(rows, riseRows(sample.truth, holes))) return 'rise';
        }
    }
    return '';
}

function seek(t) {
    return new Promise(resolve => {
        video.addEventListener('seeked', resolve, {once: true});
        video.currentTime = t;
    });
}

async function run() {
    const samples = (await (await fetch('truth.json')).json()).slice(0, LIMIT);
    const reader = await createReader(params.get('backend') || 'auto');
    log(`backend ${reader.backend}, rate ${RATE}, samples ${samples.length}`);
    await new Promise(r => video.readyState >= 1 ? r() : video.addEventListener('loadedmetadata', r, {once: true}));
    const results = [];
    let readMs = 0, readCount = 0;
    for (const sample of samples) {
        const frames = [];
        let chain = Promise.resolve();
        let n = 0;
        if (params.get('mode') === 'seek') {
            // 1フレームずつシークして読む（ペインが隠れていても動く）
            const fps = Number(params.get('fps') || 30);
            // 拡張機能と同じく t の 6.5 秒前から、t の手の終わり（+確定用2フレーム）か t+1.6 秒まで
            const first = Math.ceil((sample.t - 6.5) * fps), last = Math.floor((sample.t + 1.6) * fps);
            let stopAt = Infinity;
            for (let k = first; k <= Math.min(last, stopAt); k++) {
                await seek(k / fps + 0.002);
                const time = k / fps;
                const withBoards = ((k - first) % BOARD_EVERY) === 0;
                const image = PPTAtlas.draw(video, withBoards);
                const s0 = performance.now();
                frames.push(await reader.read(image, withBoards, time));
                readMs += performance.now() - s0; readCount++;
                if (stopAt === Infinity && time > sample.t) {
                    const sd = sample.side - 1;
                    if (phaseEndSeen(frames.map(f => ({time: f.time, queue: f.q[sd], board: null})), sample.t)) stopAt = k + 1;
                }
            }
        } else {
        await seek(Math.max(0, sample.t - 6.5));
        video.playbackRate = RATE;
        await new Promise(resolve => {
            const onFrame = (_now, meta) => {
                const time = meta.mediaTime;
                const withBoards = (n++ % BOARD_EVERY) === 0;
                const image = PPTAtlas.draw(video, withBoards);
                chain = chain.then(async () => {
                    const s = performance.now();
                    frames.push(await reader.read(image, withBoards, time));
                    readMs += performance.now() - s; readCount++;
                });
                if (time >= sample.t + 1.6) { video.pause(); resolve(); } else video.requestVideoFrameCallback(onFrame);
            };
            video.requestVideoFrameCallback(onFrame);
            video.play();
        });
        await chain;
        }
        const side = sample.side - 1;
        const list = frames
            .map(f => ({time: f.time, queue: f.q[side], board: f.b ? f.b[side] : null}));
        const s = performance.now();
        const res = await estimate(list, sample.t, reader.readPhases);
        const estMs = performance.now() - s;
        const rows = res ? boardText(res.board) : null;
        const ok = rows ? matches(rows, sample) : '';
        results.push({kind: sample.kind, t: sample.t, side: sample.side, ok, level: res ? res.level : 'none',
                      frames: list.length, estMs,
                      phaseErr: res ? res.phaseStart - sample.phaseStart : null, rows, truth: sample.truth});
        log(`${sample.kind.padEnd(9)} p${sample.side} t=${sample.t.toFixed(2)} ${ok || 'NG'} level=${res ? res.level : '-'} reach=${res ? res.reach : '-'} margin=${res ? res.margin.toFixed(1) : '-'} ` +
            `frames=${list.length} est=${estMs.toFixed(0)}ms`);
    }
    window.__results = results;
    const summary = {};
    for (const r of results) {
        const s = summary[r.kind] ||= {n: 0, ok: 0, rise: 0};
        s.n++; if (r.ok) s.ok++; if (r.ok === 'rise') s.rise++;
    }
    log('SUMMARY ' + JSON.stringify(summary) + ` readMs/frame=${(readMs / readCount).toFixed(1)}`);
    for (const level of ['sure', 'maybe', 'unsure', 'none']) {
        const sel = results.filter(r => r.level === level);
        log(`${level}: ${sel.length} samples, correct ${sel.filter(r => r.ok).length}`);
    }
    window.__done = true;
}
run().catch(e => { log('ERROR ' + (e && e.stack || e)); window.__done = true; });
