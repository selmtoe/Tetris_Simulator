import numpy as np, onnxruntime as ort
d = np.load('scratch/phase-val/Z9Hj6ud7rzk.npz')
X = np.load('scratch/phase-val/Z9Hj6ud7rzk.X.npy', mmap_mode='r')
n = 3000
rng = np.random.default_rng(0); idx = np.sort(rng.choice(len(X), n, replace=False))
x = np.asarray(X[idx], np.float32)
lp = x - np.log(np.exp(x - x.max(-1, keepdims=True)).sum(-1, keepdims=True)) - x.max(-1, keepdims=True)
truth = d['truth'][idx]
oh = lambda a: np.eye(8, dtype=np.float32)[np.where(a < 0, 7, a)][:, :7]
act, hold, short = oh(d['active'][idx]), oh(d['hold'][idx]), d['short'][idx].astype(np.float32)[:, None]
s = ort.InferenceSession('extensions/ppt-board-estimator/models/phase_reader_v2.onnx', providers=['CPUExecutionProvider'])
def acc(order):
    xx = lp[:, order]
    out = np.concatenate([s.run(None, {'logits': xx[i:i+256], 'active': act[i:i+256], 'hold': hold[i:i+256], 'short': short[i:i+256]})[0] for i in range(0, n, 256)])
    pred = out.argmax(1).reshape(n, 200)
    return (pred == truth).all(1).mean()
for name, order in (('そのまま 0..5', [0,1,2,3,4,5]), ('逆順', [5,4,3,2,1,0]), ('バラバラ', [3,0,5,1,4,2]), ('本番のような重複 0,0,2,2,5,5', [0,0,2,2,5,5]), ('重複 0,0,0,5,5,5', [0,0,0,5,5,5]), ('最初の1コマだけ', [0]*6), ('最後の1コマだけ', [5]*6)):
    print(f'{name:28} 盤面まるごと正解 {acc(order):.4f}', flush=True)
