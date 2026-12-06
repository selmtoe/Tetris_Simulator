"""勝敗予想（盤面つき）: winfeat と同じ局面に、両者の盤面（下 20 段、ブロックの有無・おじゃまかどうか）を足す。
出力 winboard.npz（B: N×2×2×20×10, uint8。並びは winfeat.npz と同じ）。"""
import json, gzip, bisect
import numpy as np
from concurrent.futures import ProcessPoolExecutor
import common as C
import winfeat as W


def grid(text):
    rows = C.board_rows(text)
    g = np.zeros((2, 20, 10), np.uint8)
    if rows is None:
        return g
    for y in range(20):
        r = rows[y]
        for c in range(10):
            if r[c] != '_':
                g[0, y, c] = 1
                if r[c] == 'G':
                    g[1, y, c] = 1
    return g


def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    if d['winner'] not in ('p1', 'p2'):
        return None
    sides = d['sides']
    if min(len(sides['p1']), len(sides['p2'])) < 20:
        return None
    ts = {s: [m['t'] for m in sides[s]] for s in sides}
    tlim = min(ts['p1'][max(0, len(ts['p1']) - C.END_IGNORE)], ts['p2'][max(0, len(ts['p2']) - C.END_IGNORE)])
    B = []
    t = 4000
    while t < tlim:
        i1 = bisect.bisect_right(ts['p1'], t) - 1; i2 = bisect.bisect_right(ts['p2'], t) - 1
        if i1 >= 0 and i2 >= 0:
            B.append(np.stack([grid(sides['p1'][i1]['board']), grid(sides['p2'][i2]['board'])]))
        t += W.STEP
    return f"{d['video']}#{d['index']}", B


if __name__ == '__main__':
    files = sorted(C.MOVES.glob('*.json.gz'))
    out, mids = [], []
    with ProcessPoolExecutor(8) as pool:
        for r in pool.map(one, files, chunksize=32):
            if not r or not r[1]:
                continue
            out += r[1]; mids += [r[0]] * len(r[1])
    B = np.stack(out)
    ref = np.load(C.HERE / 'winfeat.npz')['mid']
    assert len(ref) == len(mids) and (ref == np.array(mids)).all(), (len(ref), len(mids))
    np.savez_compressed(C.HERE / 'winboard.npz', B=B)
    print('boards', B.shape)
