"""実験 2b: 見えている 5 個の先まで読むと、REN 計算機の答えは人間が実際に続けた REN に近づくか。
本当の未来のピース（データにある）を 12 個まで使う「答えを知っている版」と、7 種 1 巡の残りから無作為に作った版を比べる。"""
import gzip, json, random, sys, time
import numpy as np
from concurrent.futures import ProcessPoolExecutor
import common as C, rencalc as R, stackfeat as SF

def drawn_sequence(mv, n):
    """手 n の時点のネクスト 5 個の後に来たピースを、後の手のネクストの 5 個目から拾う。"""
    q = list((mv[n]['next'] or '')[:5])
    for m in mv[n + 1:n + 20]:
        nx = m['next'] or ''
        if len(nx) >= 5:
            q.append(nx[4])
    return ''.join(q)

def bag_fill(history, known, extra, rnd):
    """7 種 1 巡の規則で、known の後に extra 個を作る。history+known の並びから袋の区切りを推定する。"""
    seq = history + known
    best = 0
    for off in range(7):
        ok = True
        for k in range(off, len(seq) - 6, 7):
            if len(set(seq[k:k + 7])) != 7: ok = False; break
        if ok: best = off; break
    start = best + ((len(seq) - best) // 7) * 7
    cur = seq[start:]
    out = ''
    left = [p for p in 'IOTLJSZ' if p not in cur]
    rnd.shuffle(left); out += ''.join(left)
    while len(out) < extra:
        b = list('IOTLJSZ'); rnd.shuffle(b); out += ''.join(b)
    return out[:extra]

def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    rnd = random.Random(path.name)
    out = []
    for s in ('p1', 'p2'):
        mv = d['sides'][s]
        last = C.last_index(mv)
        hist = ''.join(m['piece'] for m in mv)
        for n in range(2, last - 20):
            rows = C.board_rows(mv[n]['board'])
            if rows is None or mv[n + 1]['lines'] == 0 or mv[n]['lines'] > 0:
                continue          # 「次の手から REN を始めた」局面だけ
            pf = SF.plan_features(rows)
            if pf[0] < 3:
                continue
            real = 0
            for m in mv[n + 1:n + 1 + 20]:
                if m['lines'] > 0: real += 1
                else: break
            b = R.to_bits(rows); h = mv[n]['hold']
            seq = drawn_sequence(mv, n)
            if len(seq) < 12: continue
            t = time.time()
            vis = R.max_ren(b, seq[:5], h, -1)[0]
            ora = R.max_ren(b, seq[:12], h, -1)[0]
            # 無作為版: 4 回作って平均（未来を知っている前提の DFS なので少し楽観的）
            hist_n = ''.join(mv[k]['piece'] for k in range(max(0, n - 13), n + 1))
            smp = np.mean([R.max_ren(b, seq[:5] + bag_fill(hist_n, seq[:5], 7, rnd), h, -1)[0] for _ in range(4)])
            out.append((real, vis, ora, smp, pf[0], pf[1], pf[3], time.time() - t))
    return out

if __name__ == '__main__':
    files = sorted(C.MOVES.glob('*.json.gz'))
    random.Random(1).shuffle(files)
    files = files[:int(sys.argv[1]) if len(sys.argv) > 1 else 600]
    O = []
    with ProcessPoolExecutor(16) as pool:
        for o in pool.map(one, files, chunksize=4):
            O += o
    A = np.array(O, np.float32)
    np.save('ren_ext.npy', A)
    real, vis, ora, smp, hf, w, reach, sec = A.T
    L = [f'## 実験 2b: 先まで読む REN 計算機（人間が REN を始めた局面、H_full ≥ 3、{len(A)} 局面、試合 {len(files)}）', '',
         f'- 1 局面の計算時間（Python）: 平均 {sec.mean()*1000:.0f} ms、最大 {sec.max():.1f} s', '',
         '| 幅 | H_full | 局面 | 実際の REN | 見えている 5 個 | 本当の未来 12 個 | 袋から無作為 12 個 |', '|---|---|---|---|---|---|---|']
    for ww in range(1, 5):
        for lo, hi in ((3, 5), (5, 8), (8, 40)):
            m = (w == ww) & (hf >= lo) & (hf < hi)
            if m.sum() >= 15:
                L.append(f'| {ww} | {lo}〜{hi-1} | {m.sum()} | {real[m].mean():.2f} | {vis[m].mean():.2f} | {ora[m].mean():.2f} | {smp[m].mean():.2f} |')
    L += ['', f'- 相関（実際の REN と）: 見えている 5 個 {np.corrcoef(real, vis)[0,1]:.3f}、本当の未来 12 個 {np.corrcoef(real, ora)[0,1]:.3f}、'
          f'袋から無作為 {np.corrcoef(real, smp)[0,1]:.3f}、H_full {np.corrcoef(real, hf)[0,1]:.3f}', '']
    open('results_ren_ext.md', 'w', encoding='utf-8').write('\n'.join(L))
