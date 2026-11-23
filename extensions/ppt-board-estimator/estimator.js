// 途中の時刻からの盤面推定: 区間読み取りモデル（学習済み）＋ 機械的な規則 ＋ 直前の手からの到達チェック。
//
// 入力（1プレイヤーぶん、時刻 t の数秒前から先読みの終わりまでの全フレーム）:
//   frames[i] = {time, queue: Float32Array(6*8), board: Float32Array(200*9) | null}
//     queue: HOLD + NEXT1..5 の確率（クラス順 '_IOTLJSZ'）
//     board: 盤面の各マスの対数確率（上の段から、クラス順 '_GSZLJOIT'）。読んでいないフレームは null
//
// 手順:
//   1. NEXT が「1つずれた」瞬間で手ごとの区間に分ける（新しい並びが2フレーム続いたら確定）。
//   2. 各手の区間はエンジンと同じ規則（0.85 秒より長ければ後ろ 0.85 秒、0.90 秒以下なら 0.80 秒を除く）。
//      終わりが見えていない手は、見えた最後の時刻の 0.85 秒前まで（終わりはそれより後なので安全）。
//      区間から K フレームを等間隔に取り、区間読み取りモデルで「その手の確定盤面」を読む。
//   3. 規則で直す: 空の段より上にブロックは無い・満杯の段は残らない。
//   4. 確実かどうか: t を含む手の盤面が、1つ前の手の読み取りから「1つ置く→消す→せり上がり」で届くか
//      （別々の区間の読み取りが論理的にかみ合うか）と、一番迷ったマスの差、手の区切りからの距離で決める。

export const QUEUE_LAB = '_IOTLJSZ';
export const BOARD_LAB = '_GSZLJOIT';
const B_INDEX = Object.fromEntries([...BOARD_LAB].map((c, i) => [c, i]));
const PIECES = 'IJLOSTZ';
export const VISIBLE = 20, COLS = 10, CLASSES = 9;
export const ROWS = VISIBLE;
const HIDDEN = 8;
const ALL_ROWS = VISIBLE + HIDDEN;
const UNKNOWN = 9;
export const K = 6;
const TOP_PLACE = HIDDEN - 2;
const G = B_INDEX.G;

const SHAPES = {
    I: ['....', 'IIII', '....', '....'],
    O: ['OO', 'OO'],
    T: ['.T.', 'TTT', '...'],
    S: ['.SS', 'SS.', '...'],
    Z: ['ZZ.', '.ZZ', '...'],
    J: ['J..', 'JJJ', '...'],
    L: ['..L', 'LLL', '...'],
};

function rotations(piece) {
    let grid = SHAPES[piece].map(row => [...row]);
    const seen = new Set(), out = [];
    for (let turn = 0; turn < 4; turn++) {
        const cells = [];
        grid.forEach((row, r) => row.forEach((v, c) => { if (v !== '.') cells.push([r, c]); }));
        const r0 = Math.min(...cells.map(c => c[0])), c0 = Math.min(...cells.map(c => c[1]));
        const norm = cells.map(([r, c]) => [r - r0, c - c0]).sort((a, b) => a[0] - b[0] || a[1] - b[1]);
        const key = JSON.stringify(norm);
        if (!seen.has(key)) { seen.add(key); out.push(norm); }
        grid = grid[0].map((_, c) => grid.map(row => row[c]).reverse());
    }
    return out;
}
const ROTS = Object.fromEntries(Object.keys(SHAPES).map(p => [p, rotations(p)]));

// ---------------- 盤面操作（盤面は Uint8Array(28*10)、0 = 空、9 = 画面外で中身不明）

function placements(board, piece) {
    const code = B_INDEX[piece];
    const out = [];
    for (const cells of ROTS[piece]) {
        const h = Math.max(...cells.map(c => c[0])) + 1;
        const w = Math.max(...cells.map(c => c[1])) + 1;
        for (let x = 0; x + w <= COLS; x++) {
            for (let y = TOP_PLACE; y + h <= ALL_ROWS; y++) {
                let ok = true, rest = false;
                for (const [r, c] of cells) {
                    const rr = y + r, cc = x + c;
                    if (board[rr * COLS + cc] !== 0) { ok = false; break; }
                    if (rr === ALL_ROWS - 1) rest = true;
                    else {
                        const below = board[(rr + 1) * COLS + cc];
                        if (below !== 0 && below !== UNKNOWN) rest = true;      // 中身不明のマスは支えにならない
                    }
                }
                if (ok && rest) {
                    const nb = board.slice();
                    for (const [r, c] of cells) nb[(y + r) * COLS + x + c] = code;
                    out.push(nb);
                }
            }
        }
    }
    return out;
}

function clearLines(board) {
    const keep = [];
    for (let r = 0; r < ALL_ROWS; r++) {
        let full = true;
        for (let c = 0; c < COLS; c++) {
            const v = board[r * COLS + c];
            if (v === 0 || v === UNKNOWN) { full = false; break; }
        }
        if (!full) keep.push(r);
    }
    if (keep.length === ALL_ROWS) return board;
    const out = new Uint8Array(ALL_ROWS * COLS).fill(UNKNOWN);
    const offset = ALL_ROWS - keep.length;
    keep.forEach((r, i) => out.set(board.subarray(r * COLS, r * COLS + COLS), (offset + i) * COLS));
    return out;
}

function garbageRows(board, rows, firstRow) {
    let n = 0;
    for (let r = firstRow + rows - 1; r >= firstRow; r--) {
        let g = 0;
        for (let c = 0; c < COLS; c++) if (board[r * COLS + c] === G) g++;
        if (g >= 8) n++;
        else break;
    }
    return n;
}

function rise(board, holes) {
    const r = holes.length;
    if (!r) return board;
    const out = new Uint8Array(ALL_ROWS * COLS);
    out.set(board.subarray(r * COLS));
    for (let i = 0; i < r; i++) {
        const base = (ALL_ROWS - r + i) * COLS;
        out.fill(G, base, base + COLS);
        out[base + holes[i]] = 0;
    }
    return out;
}

// ---------------- 区切り

function queueString(queue) {
    let s = '';
    for (let slot = 0; slot < 6; slot++) {
        let best = 0;
        for (let c = 1; c < 8; c++) if (queue[slot * 8 + c] > queue[slot * 8 + best]) best = c;
        s += QUEUE_LAB[best];
    }
    return s;
}

// NEXT が変わったフレームの番号（新しい並びが2フレーム続いたら確定）
export function segment(frames) {
    const qs = frames.map(f => queueString(f.queue));
    const nexts = qs.map(q => q.slice(1));
    const changes = [];
    let current = nexts[0];
    for (let f = 1; f < nexts.length - 1; f++) {
        const n = nexts[f];
        if (n === current || n.includes('_') || nexts[f + 1] !== n) continue;
        let diff = 0;
        for (let i = 0; i < 4; i++) if (n[i] !== current[i + 1]) diff++;
        if (n.slice(0, 4) === current.slice(1) || diff >= 3) {
            changes.push(f);
            current = n;
        }
    }
    return {changes, qs};
}

// 各手の区間（エンジンと同じ規則）。終わりの見えない最後の手は、見えた最後の時刻の 0.85 秒前まで。
// 盤面を読んでいないフレームは使わない。
function windows(frames, changes) {
    const out = [];
    const hasBoard = f => frames[f].board !== null;
    for (let k = 0; k < changes.length - 1; k++) {
        const f0 = changes[k], f1 = changes[k + 1];
        const t0 = frames[f0].time;
        const dur = Math.round((frames[f1].time - t0) * 1000) / 1000;   // ミリ秒に丸める（0.90 ちょうどの判定を安定させる）
        const usable = dur > 0.85 ? dur - (dur <= 0.90 ? 0.80 : 0.85) : dur;
        const list = [];
        for (let f = f0; f < f1; f++) if (frames[f].time <= t0 + usable + 1e-6 && hasBoard(f)) list.push(f);
        out.push({f0, f1, frames: list, open: false});
    }
    if (changes.length) {
        const f0 = changes[changes.length - 1];
        const limit = frames[frames.length - 1].time - 0.85;
        const list = [];
        for (let f = f0; f < frames.length; f++) if (frames[f].time <= limit + 1e-6 && hasBoard(f)) list.push(f);
        out.push({f0, f1: frames.length, frames: list, open: true});
    }
    return out;
}

function pick(list) {
    const out = [];
    for (let i = 0; i < K; i++) out.push(list[Math.round(i * (list.length - 1) / (K - 1))]);
    return out;
}

// t を含む手の終わり（t の後の NEXT 変化）が見えたか
export function phaseEndSeen(frames, t) {
    const {changes} = segment(frames);
    return changes.some(f => frames[f].time > t + 1e-6);
}

// ---------------- 推定

// 盤面の機械的な規則: 空の段より上にブロックは無い（置いたミノは必ず何かに乗る。消去は段ごと詰め、
// せり上がりは下から押し上げるので、途中に空の段はできない）。満杯の段は消えるので残らない。
// o: (200*9) の対数確率 → 規則を満たす中で一番確率の高い盤面
function constrain(o) {
    const out = new Uint8Array(200);
    const rows = [], filled = new Float64Array(20), empty = new Float64Array(20);
    for (let r = 0; r < VISIBLE; r++) {
        const row = new Uint8Array(COLS), best = new Float64Array(COLS);
        let s = 0, nEmpty = 0;
        for (let c = 0; c < COLS; c++) {
            const base = (r * COLS + c) * 9;
            let k = 0;
            for (let j = 1; j < 9; j++) if (o[base + j] > o[base + k]) k = j;
            row[c] = k; best[c] = o[base + k]; s += best[c];
            empty[r] += o[base];
            if (k === 0) nEmpty++;
        }
        if (nEmpty === COLS) {                     // 空でない段にする: 一番損の少ないマスを埋める
            let bc = 0, bk = 1, bl = Infinity;
            for (let c = 0; c < COLS; c++) {
                const base = (r * COLS + c) * 9;
                for (let j = 1; j < 9; j++) if (best[c] - o[base + j] < bl) { bl = best[c] - o[base + j]; bc = c; bk = j; }
            }
            row[bc] = bk; s -= bl;
        } else if (nEmpty === 0) {                 // 満杯にしない: 一番損の少ないマスを空ける
            let bc = 0, bl = Infinity;
            for (let c = 0; c < COLS; c++) {
                const l = best[c] - o[(r * COLS + c) * 9];
                if (l < bl) { bl = l; bc = c; }
            }
            row[bc] = 0; s -= bl;
        }
        rows.push(row); filled[r] = s;
    }
    let cut = 0, bestTotal = -Infinity;
    for (let c = 0; c <= VISIBLE; c++) {
        let total = 0;
        for (let r = 0; r < VISIBLE; r++) total += r < c ? empty[r] : filled[r];
        if (total > bestTotal) { bestTotal = total; cut = c; }
    }
    for (let r = cut; r < VISIBLE; r++) out.set(rows[r], r * COLS);
    return out;
}

function isGarbageRow(board, r) {
    let g = 0, e = 0;
    for (let c = 0; c < COLS; c++) {
        const v = board[r * COLS + c];
        if (v === G) g++; else if (v === 0) e++;
    }
    return g === 9 && e === 1;
}

// 直前の手の盤面 prev に候補のミノを1つ置き、そろった段を消し、下からせり上がりを入れると cur になるか
function reachable(prev, cur, pieces) {
    const pb = new Uint8Array(ALL_ROWS * COLS);
    pb.set(prev, HIDDEN * COLS);
    for (const piece of pieces) {
        for (const nb of placements(pb, piece)) {
            const cb = clearLines(nb).map(v => (v === UNKNOWN ? 0 : v));
            let above = false;
            for (let i = 0; i < HIDDEN * COLS; i++) if (cb[i]) { above = true; break; }
            if (above) continue;
            const vis = cb.subarray(HIDDEN * COLS);
            for (let r = 0; r <= 12; r++) {
                let topClear = true;
                for (let i = 0; i < r * COLS; i++) if (vis[i]) { topClear = false; break; }
                if (!topClear) break;
                let same = true;
                for (let i = 0; i < (VISIBLE - r) * COLS && same; i++) if (vis[i + r * COLS] !== cur[i]) same = false;
                if (!same) continue;
                let garbage = true;
                for (let k = VISIBLE - r; k < VISIBLE && garbage; k++) garbage = isGarbageRow(cur, k);
                if (garbage) return true;
            }
        }
    }
    return false;
}

function logSoftmaxPhase(out, p) {
    // (P,9,20,10) のロジット → 手 p の (200*9) 対数確率
    const o = new Float32Array(200 * 9);
    for (let cell = 0; cell < 200; cell++) {
        let max = -Infinity;
        for (let c = 0; c < 9; c++) max = Math.max(max, out[(p * 9 + c) * 200 + cell]);
        let sum = 0;
        for (let c = 0; c < 9; c++) sum += Math.exp(out[(p * 9 + c) * 200 + cell] - max);
        const lse = max + Math.log(sum);
        for (let c = 0; c < 9; c++) o[cell * 9 + c] = out[(p * 9 + c) * 200 + cell] - lse;
    }
    return o;
}

// 検証動画（学習に未使用、400か所）で決めた基準:
//   確実 = 直前の手の読み取りから1手で届く ＆ 一番迷ったマスでも差 >= 1 ＆ 手の区切りから 0.04 秒以上離れている
const SURE_MARGIN = 1.0, SURE_EDGE = 0.04;

// readPhases(inputs) → Float32Array(P*9*20*10) のロジット（区間読み取りモデル）
export async function estimate(frames, t, readPhases) {
    if (frames.length < 3) return null;
    const {changes, qs} = segment(frames);
    let wins = windows(frames, changes);
    let last = -1;
    wins.forEach((w, i) => { if (frames[w.f0].time <= t + 1e-6) last = i; });
    if (last < 0 || !wins[last].frames.length) return null;
    // t を含む手と、その1つ前の手（盤面を読めたフレームがあれば）
    wins = wins.slice(Math.max(0, last - 1), last + 1);
    if (!wins[0].frames.length) wins = wins.slice(1);
    const P = wins.length;
    const logits = new Float32Array(P * K * 200 * 9);
    const active = new Float32Array(P * 7), hold = new Float32Array(P * 7);
    wins.forEach((w, p) => {
        pick(w.frames).forEach((f, k) => {
            const b = frames[f].board;
            const base = (p * K + k) * 1800;
            logits.set(b, base);
        });
        const prev = qs[Math.max(w.f0 - 1, 0)], here = qs[w.f0];
        const a = PIECES.indexOf(prev[1]), h = PIECES.indexOf(here[0]);
        if (a >= 0) active[p * 7 + a] = 1;
        if (h >= 0) hold[p * 7 + h] = 1;
    });
    const out = await readPhases({logits, active, hold, short: new Float32Array(P), count: P});
    const o = logSoftmaxPhase(out, P - 1);
    const board = constrain(o);

    // 一番迷ったマスの差（1位と2位の対数確率の差）
    let margin = Infinity;
    for (let cell = 0; cell < 200; cell++) {
        let b1 = -Infinity, b2 = -Infinity;
        for (let c = 0; c < 9; c++) {
            const v = o[cell * 9 + c];
            if (v > b1) { b2 = b1; b1 = v; } else if (v > b2) b2 = v;
        }
        margin = Math.min(margin, b1 - b2);
    }
    let reach = false;
    if (P === 2) {
        const prevBoard = constrain(logSoftmaxPhase(out, 0));
        const w = wins[0];
        const prev = qs[Math.max(w.f0 - 1, 0)], here = qs[w.f0];
        const cand = new Set([prev[1], here[0] !== '_' ? here[0] : here[1], qs[w.f1 - 1][0]]);
        reach = reachable(prevBoard, board, [...cand].filter(p => SHAPES[p]));
    }
    const w = wins[P - 1];
    const start = frames[w.f0].time;
    const edge = Math.min(t - start, w.open ? Infinity : frames[w.f1].time - t);
    const level = reach && margin >= SURE_MARGIN && edge >= SURE_EDGE ? 'sure' : (reach || margin >= SURE_MARGIN) ? 'maybe' : 'unsure';
    const here = qs[w.f0], prev = qs[Math.max(w.f0 - 1, 0)];
    return {
        board, level, reach, margin, edge, phaseStart: start, open: w.open,
        active: prev[1], hold: here[0], next: here.slice(1),
    };
}

export function boardText(board) {
    const rows = [];
    for (let r = 0; r < VISIBLE; r++) {
        let s = '';
        for (let c = 0; c < COLS; c++) s += BOARD_LAB[board[r * COLS + c]];
        rows.push(s);
    }
    return rows;
}
