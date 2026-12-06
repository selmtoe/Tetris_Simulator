"""REN 計算機の試作（AI 設計 第 3 版の実験 2）。

人間の局面（置いた直後の盤面 + HOLD + ネクスト 5 個）から、「見えているピースだけで、今から REN を最大何回続けられるか」を
消す手だけの深さ優先探索で求める。ハードドロップの置き場所だけ（回し入れ・T スピンは無し）、おじゃまは来ない前提。
出力: rencalc.npz（valuefeat / stackfeat と同じ行の一部）と results_ren.md。scratch/research/ にコピーして実行する。
"""
import gzip, json, random, sys
from functools import lru_cache
from concurrent.futures import ProcessPoolExecutor
import numpy as np
import common as C
import stackfeat as SF

# ピースの形: 回転ごとのマス (x, y)、y は上向き。左下が (0, 0) になるようにそろえる
BASE = {
    'I': [(0, 0), (1, 0), (2, 0), (3, 0)], 'O': [(0, 0), (1, 0), (0, 1), (1, 1)],
    'T': [(0, 0), (1, 0), (2, 0), (1, 1)], 'L': [(0, 0), (1, 0), (2, 0), (2, 1)],
    'J': [(0, 0), (1, 0), (2, 0), (0, 1)], 'S': [(0, 0), (1, 0), (1, 1), (2, 1)],
    'Z': [(1, 0), (2, 0), (0, 1), (1, 1)],
}


def rotations(cells):
    out, cur = [], cells
    for _ in range(4):
        mx, my = min(x for x, _ in cur), min(y for _, y in cur)
        norm = tuple(sorted((x - mx, y - my) for x, y in cur))
        if norm not in out:
            out.append(norm)
        cur = [(y, -x) for x, y in cur]
    return out


ROT = {p: rotations(c) for p, c in BASE.items()}
FULL = (1 << 10) - 1
REN_BONUS = [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 4, 4, 5]
LINE_ATK = [0, 0, 1, 2, 4]


def placements(board, piece):
    """board: 下から上の行のビット列（タプル）。ハードドロップで置ける結果 (新しい盤面, 消えた行数) を全部。"""
    H = len(board)
    res = {}
    for shape in ROT[piece]:
        w = max(x for x, _ in shape) + 1
        for x0 in range(0, 11 - w):
            # 上から落として、最初にぶつかる手前で止まる
            y = H
            while y > 0 and all(not (board[y - 1 + dy] >> (x0 + dx) & 1) if y - 1 + dy < H else True for dx, dy in shape):
                y -= 1
            rows = list(board) + [0] * 4
            for dx, dy in shape:
                rows[y + dy] |= 1 << (x0 + dx)
            kept = [r for r in rows if r != FULL]
            lines = len(rows) - len(kept)
            while kept and kept[-1] == 0:
                kept.pop()
            res[tuple(kept)] = lines
    return res.items()


def max_ren(board, queue, hold, ren):
    """戻り値 (続けられる REN の回数, その間の火力)。queue: 次から使うピースの文字列。"""
    @lru_cache(maxsize=None)
    def go(b, i, h, r):
        best = (0, 0)
        options = []
        if i < len(queue):
            options.append((queue[i], i + 1, h))          # そのまま置く
            if h:
                options.append((h, i + 1, queue[i]))      # HOLD と入れ替えて置く
            elif i + 1 < len(queue):
                options.append((queue[i + 1], i + 2, queue[i]))  # 空の HOLD に入れて次を置く
        elif h:
            options.append((h, i, ''))                    # 最後に HOLD のピースを置く
        for piece, ni, nh in options:
            for nb, lines in placements(b, piece):
                if lines == 0:
                    continue
                nr = r + 1
                atk = LINE_ATK[lines] + REN_BONUS[min(nr, 13)]
                n, a = go(nb, ni, nh, nr)
                cand = (n + 1, a + atk)
                if cand > best:
                    best = cand
        return best
    return go(board, 0, hold or '', ren)


def to_bits(rows):
    bits = [sum(1 << c for c in range(10) if r[c] != '_') for r in rows]
    while bits and bits[-1] == 0:
        bits.pop()
    return tuple(bits)


def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    out = []
    rnd = random.Random(path.name)
    for s in ('p1', 'p2'):
        mv = d['sides'][s]
        lost_side = d['winner'] and d['winner'] != s
        last = C.last_index(mv)
        for n in range(2, len(mv) - 1, 3):
            rows = C.board_rows(mv[n]['board'])
            if rows is None:
                continue
            if not (n + 20 < last or (lost_side and n + 20 >= len(mv))):
                continue
            row_id = len(out)
            if rnd.random() > SAMPLE:
                out.append(None)
                continue
            q = (mv[n]['next'] or '')[:5]
            # 実際にその後続いた REN（次の手から数えて連続で消した回数）
            real = 0
            for m in mv[n + 1:n + 1 + 14]:
                if m['lines'] > 0:
                    real += 1
                else:
                    break
            n_ren, a_ren = max_ren(to_bits(rows), q, mv[n]['hold'], max(mv[n]['ren'], -1))
            pf = SF.plan_features(rows)
            out.append((n_ren, a_ren, real, pf[0], pf[1], pf[3]))
    return out


SAMPLE = 0.07

if __name__ == '__main__':
    R = []
    with ProcessPoolExecutor(16) as pool:
        for o in pool.map(one, sorted(C.MOVES.glob('*.json.gz')), chunksize=8):
            R += o
    idx = np.array([i for i, r in enumerate(R) if r is not None])
    A = np.array([R[i] for i in idx], np.float32)
    np.savez_compressed(C.HERE / 'rencalc.npz', idx=idx, A=A)
    nren, aren, real, hf, w, reach = A.T
    lines = ['## REN 計算機の試作（ハードドロップのみ・見えている 5 個 + HOLD、人間の局面の 7% 抽出）', '',
             f'- 局面 {len(A)}。計算機の最大 REN の平均 {nren.mean():.2f}、実際に続いた REN の平均 {real.mean():.2f}',
             f'- 実際の REN が計算機の最大を超えた割合 {np.mean(real > nren) * 100:.1f}%（回し入れ・6 個目以降のピースのため）',
             f'- 相関: 計算機の最大 REN と実際の REN {np.corrcoef(nren, real)[0, 1]:.3f}、H_full と実際の REN {np.corrcoef(hf, real)[0, 1]:.3f}',
             '', '### 空き幅・全部埋まった高さ別（H_full ≥ 3 の局面）', '',
             '| 幅 | H_full | 局面数 | 計算機の最大 REN の平均 | 実際の REN の平均 | 計算機の火力の平均 |', '|---|---|---|---|---|---|']
    for ww in range(1, 5):
        for lo, hi in ((3, 5), (5, 8), (8, 40)):
            m = (w == ww) & (hf >= lo) & (hf < hi)
            if m.sum() >= 30:
                lines.append(f'| {ww} | {lo}〜{hi - 1} | {m.sum()} | {nren[m].mean():.2f} | {real[m].mean():.2f} | {aren[m].mean():.2f} |')
    lines += ['', '### Reach 別（H_full ≥ 5 の局面、実際の REN）', '']
    for r in range(0, 5):
        m = (hf >= 5) & (np.minimum(reach, 4) == r)
        if m.sum() >= 30:
            lines.append(f'- Reach {r}{"+" if r == 4 else ""}: {m.sum()} 局面、実際の REN {real[m].mean():.2f}、計算機 {nren[m].mean():.2f}')
    (C.HERE / 'results_ren.md').write_text('\n'.join(lines) + '\n', encoding='utf-8')
    print('\n'.join(lines))
