"""勝敗予想（盤面つき）: wintrain.py と同じ分け方（動画単位の 5 分割、同じ乱数）で、
両者の盤面を CNN で読んで、37 個の特徴・強さ（Elo）と合わせる。左右を入れ替えた局面も学習し、予測も左右対称にそろえる。"""
import random
from collections import defaultdict
import numpy as np, torch, torch.nn as nn
import common as C
import winfeat as W

torch.manual_seed(0); random.seed(0); np.random.seed(0)
torch.set_num_threads(8)
D = np.load(C.HERE / 'winfeat.npz')
X, y, tl, te, g, mid, n1, n2 = (D[k] for k in ('X', 'y', 'tl', 'te', 'g', 'mid', 'n1', 'n2'))
B = np.load(C.HERE / 'winboard.npz')['B']
NF = W.NF
videos = sorted(set(g.tolist())); random.shuffle(videos)
fold = {v: i % 5 for i, v in enumerate(videos)}
F = np.array([fold[v] for v in g])


def elo_table(train_idx):
    seen = {}
    for i in train_idx:
        seen.setdefault(mid[i], i)
    order = sorted(seen.values(), key=lambda i: (g[i], int(mid[i].split('#')[1])))
    R = defaultdict(lambda: 1500.0)
    for i in order:
        a, b = n1[i], n2[i]
        if '?' in a or '?' in b or not a or not b:
            continue
        ea = 1 / (1 + 10 ** ((R[b] - R[a]) / 400)); sa = float(y[i])
        R[a] += 24 * (sa - ea); R[b] -= 24 * (sa - ea)
    return R


def skill_feat(idx, R):
    out = []
    for i in idx:
        a, b = n1[i], n2[i]
        ra = R[a] if a in R and '?' not in a else 1500.0
        rb = R[b] if b in R and '?' not in b else 1500.0
        out.append([(ra - rb) / 400, float(a in R and '?' not in a), float(b in R and '?' not in b)])
    return np.array(out, np.float32)


def swap_x(Xa):
    s = np.concatenate([Xa[:, NF:2 * NF], Xa[:, :NF], Xa[:, 2 * NF:2 * NF + 1]], 1)
    if Xa.shape[1] > 2 * NF + 1:
        sk = Xa[:, 2 * NF + 1:]
        s = np.concatenate([s, np.stack([-sk[:, 0], sk[:, 2], sk[:, 1]], 1)], 1)
    return s


class Net(nn.Module):
    def __init__(self, d):
        super().__init__()
        self.cnn = nn.Sequential(nn.Conv2d(2, 16, 3, padding=1), nn.ReLU(), nn.Conv2d(16, 32, 3, padding=1), nn.ReLU(),
                                 nn.MaxPool2d(2), nn.Conv2d(32, 32, 3, padding=1), nn.ReLU(), nn.AdaptiveAvgPool2d((5, 1)),
                                 nn.Flatten(), nn.Linear(160, 32), nn.ReLU())
        self.head = nn.Sequential(nn.Linear(64 + d, 96), nn.ReLU(), nn.Linear(96, 96), nn.ReLU(), nn.Linear(96, 1))

    def forward(self, b, x):
        n = b.shape[0]
        e = self.cnn(b.reshape(n * 2, 2, 20, 10).float()).reshape(n, 64)
        return self.head(torch.cat([e, x], 1)).squeeze(1)


def both(Bs, Xs, ys=None):
    Bb = np.concatenate([Bs, Bs[:, ::-1]]); Xb = np.concatenate([Xs, swap_x(Xs)])
    return (Bb, Xb) if ys is None else (Bb, Xb, np.concatenate([ys, 1 - ys]))


def fit(Bs, Xs, ys, epochs=8):
    Bb, Xb, yb = both(Bs, Xs, ys)
    Bt = torch.tensor(np.ascontiguousarray(Bb)); Xt = torch.tensor(Xb); yt = torch.tensor(yb, dtype=torch.float32)
    net = Net(Xs.shape[1]); opt = torch.optim.Adam(net.parameters(), 1e-3, weight_decay=1e-5)
    for ep in range(epochs):
        net.train(); perm = torch.randperm(len(yt))
        for k in range(0, len(yt), 512):
            b = perm[k:k + 512]
            loss = nn.functional.binary_cross_entropy_with_logits(net(Bt[b], Xt[b]), yt[b])
            opt.zero_grad(); loss.backward(); opt.step()
    return net


def predict(net, Bs, Xs):
    net.eval(); out = []
    with torch.no_grad():
        for k in range(0, len(Xs), 4096):
            b = torch.tensor(np.ascontiguousarray(Bs[k:k + 4096])); x = torch.tensor(Xs[k:k + 4096])
            p = torch.sigmoid(net(b, x)).numpy()
            q = torch.sigmoid(net(torch.tensor(np.ascontiguousarray(Bs[k:k + 4096][:, ::-1])),
                                  torch.tensor(swap_x(Xs[k:k + 4096])))).numpy()
            out.append((p + 1 - q) / 2)
    return np.concatenate(out)


res = defaultdict(lambda: np.zeros(len(y), np.float32))
for k in range(5):
    tr = np.where(F != k)[0]; ev = np.where(F == k)[0]
    R = elo_table(tr)
    res['盤面CNN+局面'][ev] = predict(fit(B[tr], X[tr], y[tr]), B[ev], X[ev])
    Xs_tr = np.concatenate([X[tr], skill_feat(tr, R)], 1); Xs_ev = np.concatenate([X[ev], skill_feat(ev, R)], 1)
    res['盤面CNN+局面+強さ'][ev] = predict(fit(B[tr], Xs_tr, y[tr]), B[ev], Xs_ev)
    print('fold', k, 'done', flush=True)

prev = np.load(C.HERE / 'win_pred_cv.npy')
res = {'局面+強さ・MLP（前回）': prev, **res}
buckets = [(0, 5), (5, 10), (10, 20), (20, 40), (40, 9999)]
out = ['## 勝敗予想・盤面つき（動画単位の5分割、前回と同じ分け方）\n',
       '| モデル | 正解率 | log loss | ' + ' | '.join(f'残り{a}-{b}秒' if b < 9999 else f'残り{a}秒以上' for a, b in buckets) + ' |',
       '|---' * (3 + len(buckets)) + '|']
for name, p in res.items():
    p = np.clip(p, 1e-4, 1 - 1e-4)
    acc = ((p > 0.5) == (y == 1)).mean(); ll = -(y * np.log(p) + (1 - y) * np.log(1 - p)).mean()
    cells = [f"{((p[s] > 0.5) == (y[s] == 1)).mean() * 100:.1f}%" for s in [(tl >= a) & (tl < b) for a, b in buckets]]
    out.append(f"| {name} | {acc*100:.1f}% | {ll:.3f} | " + ' | '.join(cells) + ' |')
# 確率の当てはまり（予測 0.1 刻みごとの実際の勝率）
p = res['盤面CNN+局面+強さ']
out.append('\n| 予測した勝率 | 局面数 | 実際の勝率 |'); out.append('|---|---|---|')
for a in np.arange(0, 1, 0.1):
    s = (p >= a) & (p < a + 0.1)
    if s.sum():
        out.append(f"| {a:.1f}-{a+0.1:.1f} | {s.sum()} | {y[s].mean():.2f} |")
np.save(C.HERE / 'win_pred_cv2.npy', p)
(C.HERE / 'results_win2.md').write_text('\n'.join(out), encoding='utf-8')
print('\n'.join(out))
