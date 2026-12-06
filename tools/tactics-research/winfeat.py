"""勝敗予想用の特徴: 勝者が分かる試合の、2 秒ごとの局面。
1 局面 = 両者の状態（自分 / 相手）。出力 winfeat.npz（X, y, group=動画, tleft, names）。"""
import json, gzip, bisect
import numpy as np
from concurrent.futures import ProcessPoolExecutor
import common as C

PIECES = 'IOTLJSZ'
STEP = 2000


def side_state(mv, feats, i, t):
    """手 i（時刻 t 以前の最後の手）までの状態。"""
    m = mv[i]; f = feats[i] or {}
    w10 = [x for x in mv[:i + 1] if x['t'] > t - 10000]
    nx = m['next'] or ''
    d_i = next((k for k, p in enumerate(nx) if p == 'I'), 5)
    d_t = next((k for k, p in enumerate(nx) if p == 'T'), 5)
    hs = f.get('heights') or [0] * 10
    deep = max(min(hs[c - 1] if c > 0 else 40, hs[c + 1] if c < 9 else 40) - hs[c] for c in range(10)) if hs else 0
    return [f.get('blocks', 0) / 100, f.get('maxh', 0) / 20, f.get('holes', 0) / 10, f.get('bump', 0) / 20,
            f.get('garbage', 0) / 10, f.get('gchanges', 0) / 5, min(deep, 8) / 8,
            float(m['b2b']), max(m['ren'], 0) / 5, m['inBefore'] / 10,
            sum(x['sent'] for x in w10) / 20, sum(x['passed'] for x in w10) / 20, len(w10) / 30,
            sum(x['lines'] for x in w10) / 20,
            d_i / 5, d_t / 5, float((m['hold'] or '') == 'I'), float((m['hold'] or '') == 'T')]


NF = 18


def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    if d['winner'] not in ('p1', 'p2'):
        return None
    sides = d['sides']
    if min(len(sides['p1']), len(sides['p2'])) < 20:
        return None
    feats = {s: [C.features(m['board']) for m in sides[s]] for s in sides}
    ts = {s: [m['t'] for m in sides[s]] for s in sides}
    # 最後の 6 手の時刻より前だけ（読み取りの弱い終盤を使わない）
    tend = max(ts['p1'][-1], ts['p2'][-1])
    tlim = min(ts['p1'][max(0, len(ts['p1']) - C.END_IGNORE)], ts['p2'][max(0, len(ts['p2']) - C.END_IGNORE)])
    X, y, tl, te = [], [], [], []
    t = 4000
    while t < tlim:
        i1 = bisect.bisect_right(ts['p1'], t) - 1; i2 = bisect.bisect_right(ts['p2'], t) - 1
        if i1 >= 0 and i2 >= 0:
            a = side_state(sides['p1'], feats['p1'], i1, t); b = side_state(sides['p2'], feats['p2'], i2, t)
            X.append(a + b + [t / 60000]); y.append(1 if d['winner'] == 'p1' else 0)
            tl.append((tend - t) / 1000); te.append(t / 1000)
        t += STEP
    return dict(X=X, y=y, tl=tl, te=te, video=d['video'], index=d['index'], p1=d['p1'], p2=d['p2'])


if __name__ == '__main__':
    files = sorted(C.MOVES.glob('*.json.gz'))
    X, y, tl, te, g, mid, n1, n2 = [], [], [], [], [], [], [], []
    with ProcessPoolExecutor(16) as pool:
        for k, r in enumerate(pool.map(one, files, chunksize=32)):
            if not r or not r['X']:
                continue
            X += r['X']; y += r['y']; tl += r['tl']; te += r['te']
            g += [r['video']] * len(r['y']); mid += [f"{r['video']}#{r['index']}"] * len(r['y'])
            n1 += [r['p1']] * len(r['y']); n2 += [r['p2']] * len(r['y'])
    np.savez_compressed(C.HERE / 'winfeat.npz', X=np.array(X, np.float32), y=np.array(y, np.int8),
                        tl=np.array(tl, np.float32), te=np.array(te, np.float32), g=np.array(g), mid=np.array(mid),
                        n1=np.array(n1), n2=np.array(n2))
    print('samples', len(y), 'matches', len(set(mid)), 'videos', len(set(g)))
