"""実験 2c: 見えているピースが少ないとき（探索の最後の盤面）の REN 計算機の精度。既知 k 個 + 袋で補う、補い方 m 通り。"""
import gzip, json, random, sys, time
import numpy as np
from concurrent.futures import ProcessPoolExecutor
import common as C, rencalc as R, stackfeat as SF
from ren_ext import drawn_sequence, bag_fill

def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8')); rnd = random.Random(path.name); out = []
    for s in ('p1', 'p2'):
        mv = d['sides'][s]; last = C.last_index(mv)
        for n in range(2, last - 20):
            rows = C.board_rows(mv[n]['board'])
            if rows is None or mv[n + 1]['lines'] == 0 or mv[n]['lines'] > 0: continue
            pf = SF.plan_features(rows)
            if pf[0] < 3: continue
            real = 0
            for m in mv[n + 1:n + 21]:
                if m['lines'] > 0: real += 1
                else: break
            b = R.to_bits(rows); h = mv[n]['hold']; seq = drawn_sequence(mv, n)
            if len(seq) < 12: continue
            hist = ''.join(mv[k]['piece'] for k in range(max(0, n - 13), n + 1))
            row = [real, pf[0], pf[1]]
            for k in (0, 1, 5):
                t = time.time()
                vals = [R.max_ren(b, seq[:k] + bag_fill(hist, seq[:k], 12 - k, rnd), h if k else '', -1)[0] for _ in range(8)]
                row += [np.mean(vals[:2]), np.mean(vals[:4]), np.mean(vals), (time.time() - t) / 8]
            out.append(row)
    return out

if __name__ == '__main__':
    files = sorted(C.MOVES.glob('*.json.gz')); random.Random(1).shuffle(files); files = files[:120]
    O = []
    with ProcessPoolExecutor(16) as pool:
        for o in pool.map(one, files, chunksize=4): O += o
    A = np.array(O, np.float32); real = A[:, 0]; hf = A[:, 1]; w = A[:, 2]
    L = [f'## 実験 2c: 見えているピースが少ないときの REN 計算機（{len(A)} 局面）', '',
         '| 既知のピース | 補い方 2 通り | 4 通り | 8 通り | 1 回あたりの時間（Python） |', '|---|---|---|---|---|']
    for i, k in enumerate((0, 1, 5)):
        c = A[:, 3 + 4 * i: 7 + 4 * i]
        L.append(f'| {k} 個（HOLD {"なし" if k == 0 else "あり"}） | {np.corrcoef(real, c[:, 0])[0,1]:.3f} | {np.corrcoef(real, c[:, 1])[0,1]:.3f} | {np.corrcoef(real, c[:, 2])[0,1]:.3f} | {c[:, 3].mean()*1000:.0f} ms |')
    L += ['', f'- （参考）H_full との相関 {np.corrcoef(real, hf)[0,1]:.3f}', '']
    open('results_ren_known.md', 'w', encoding='utf-8').write('\n'.join(L)); print('\n'.join(L))
