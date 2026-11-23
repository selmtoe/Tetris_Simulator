"""JS 版の推定を Python 版と同じ入力で試すため、e2e の試料を float32 の塊にする（拡張機能と同じ見る範囲に切る）。
各試料: <n>.bin = nf x (1 + 48 + 1800) float32（時刻, HOLD/NEXT 確率, 盤面確率）。index.json に t など。"""
import glob, json, os, sys
import numpy as np
import estimator4 as E

SRC, OUT, N = sys.argv[1], sys.argv[2], int(sys.argv[3])
os.makedirs(OUT, exist_ok=True)
index = []
for path in sorted(glob.glob(os.path.join(SRC, '*.npz')))[:N]:
    d = np.load(path)
    times, queue, board, t = d['times'], d['queue'].astype(np.float32), d['board'].astype(np.float32), float(d['t'])
    changes, _ = E.segment(queue)
    after = [f for f in changes if times[f] > t + 1e-6]
    if after:
        end = after[0] + 2
        times, queue, board = times[:end], queue[:end], board[:end]
    nf = len(times)
    m = board.max(-1, keepdims=True); bp = board - m - np.log(np.exp(board - m).sum(-1, keepdims=True))   # 対数確率
    arr = np.concatenate([(times - t)[:, None].astype(np.float32), queue.reshape(nf, 48), bp.reshape(nf, 1800)], 1).astype(np.float32)
    name = os.path.basename(path).replace('.npz', '.bin')
    arr.tofile(os.path.join(OUT, name))
    index.append(dict(file=os.path.basename(path), bin=name, nf=nf, t=0.0, t_abs=t, kind=str(d['kind'])))
json.dump(index, open(os.path.join(OUT, 'index.json'), 'w'))
print(len(index))
