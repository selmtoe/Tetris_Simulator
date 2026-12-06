"""H4 の追加: 穴の列が変わる確率を「同じせり上がりの中の隣の段」と「別のせり上がりの境目」で比べる。"""
import json, gzip
from concurrent.futures import ProcessPoolExecutor
import common as C

def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    within = [0, 0]; between = [0, 0]; between_clear = [0, 0]
    for s in ('p1', 'p2'):
        last = None; cleared_since = False
        for m in d['sides'][s]:
            if m['lines']:
                cleared_since = True
            if m['recv'] and len(m['recvHoles']) == m['recv'] and all(len(h) == 1 for h in m['recvHoles']):
                cols = [h[0] for h in m['recvHoles']]
                for a, b in zip(cols, cols[1:]):
                    within[0] += a != b; within[1] += 1
                if last is not None:
                    tgt = between_clear if cleared_since else between
                    tgt[0] += cols[0] != last; tgt[1] += 1
                last = cols[-1]; cleared_since = False
    return within, between, between_clear

if __name__ == '__main__':
    files = sorted(C.MOVES.glob('*.json.gz'))
    W = [0, 0]; B = [0, 0]; BC = [0, 0]
    with ProcessPoolExecutor(16) as pool:
        for w, b, bc in pool.map(one, files, chunksize=32):
            for t, x in ((W, w), (B, b), (BC, bc)):
                t[0] += x[0]; t[1] += x[1]
    print('within one rise: change', W[0], '/', W[1], f'{W[0]/W[1]:.3f}')
    print('between rises (no clear between): change', B[0], '/', B[1], f'{B[0]/B[1]:.3f}')
    print('between rises (cleared between): change', BC[0], '/', BC[1], f'{BC[0]/BC[1]:.3f}')
