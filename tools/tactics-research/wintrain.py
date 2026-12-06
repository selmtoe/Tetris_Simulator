"""勝敗予想モデル: 動画単位の 5 分割で検証（同じ動画の試合は学習と評価に混ぜない）。
モデル: (1) 盤面が低い方が勝つ（目安） (2) プレイヤーの強さだけ（Elo） (3) 局面だけ（ロジスティック / MLP）
(4) 局面 + 強さ（MLP）。指標: 正解率、log loss、試合終了までの残り時間別の正解率。"""
import json, math, random
from collections import defaultdict
import numpy as np, torch
import common as C
import winfeat as W

torch.manual_seed(0); random.seed(0); np.random.seed(0)
D = np.load(C.HERE / 'winfeat.npz')
X, y, tl, te, g, mid, n1, n2 = (D[k] for k in ('X', 'y', 'tl', 'te', 'g', 'mid', 'n1', 'n2'))
NF = W.NF
videos = sorted(set(g.tolist())); random.shuffle(videos)
fold = {v: i % 5 for i, v in enumerate(videos)}
F = np.array([fold[v] for v in g])


def swap(Xa):
    return np.concatenate([Xa[:, NF:2 * NF], Xa[:, :NF], Xa[:, 2 * NF:]], 1)


def elo_table(train_idx):
    """学習用の試合だけで Elo を作る（試合ごとに 1 回）。名前が ??? のものは使わない。"""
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


def fit(Xtr, ytr, hidden, epochs=12):
    Xt = torch.tensor(np.concatenate([Xtr, swap_any(Xtr)]), dtype=torch.float32)
    yt = torch.tensor(np.concatenate([ytr, 1 - ytr]), dtype=torch.float32)
    d = Xt.shape[1]
    net = torch.nn.Sequential(torch.nn.Linear(d, hidden), torch.nn.ReLU(), torch.nn.Linear(hidden, hidden), torch.nn.ReLU(),
                              torch.nn.Linear(hidden, 1)) if hidden else torch.nn.Linear(d, 1)
    opt = torch.optim.Adam(net.parameters(), 1e-3, weight_decay=1e-5)
    for ep in range(epochs):
        perm = torch.randperm(len(yt))
        for k in range(0, len(yt), 512):
            b = perm[k:k + 512]
            loss = torch.nn.functional.binary_cross_entropy_with_logits(net(Xt[b]).squeeze(1), yt[b])
            opt.zero_grad(); loss.backward(); opt.step()
    return net


SKILL = False
def swap_any(Xa):
    s = swap(Xa[:, :2 * NF + 1])
    if Xa.shape[1] > 2 * NF + 1:   # 強さの特徴: 差の符号と、有無の入れ替え
        sk = Xa[:, 2 * NF + 1:]
        s = np.concatenate([s, np.stack([-sk[:, 0], sk[:, 2], sk[:, 1]], 1)], 1)
    return s


def predict(net, Xa):
    with torch.no_grad():
        p = torch.sigmoid(net(torch.tensor(Xa)).squeeze(1)).numpy()
        q = torch.sigmoid(net(torch.tensor(swap_any(Xa))).squeeze(1)).numpy()
    return (p + 1 - q) / 2      # 左右対称にそろえる


res = defaultdict(lambda: np.zeros(len(y), np.float32))
for k in range(5):
    tr = np.where(F != k)[0]; ev = np.where(F == k)[0]
    R = elo_table(tr)
    # (1) 盤面が低い方
    res['低い方が勝つ'][ev] = np.where(X[ev, 1] < X[ev, NF + 1], 0.75, np.where(X[ev, 1] > X[ev, NF + 1], 0.25, 0.5))
    # (2) 強さだけ
    sk_ev = skill_feat(ev, R)
    res['強さだけ(Elo)'][ev] = 1 / (1 + 10 ** (-sk_ev[:, 0]))
    # (3) 局面だけ
    res['局面・ロジスティック'][ev] = predict(fit(X[tr], y[tr], 0), X[ev])
    res['局面・MLP'][ev] = predict(fit(X[tr], y[tr], 64), X[ev])
    # (4) 局面 + 強さ
    sk_tr = skill_feat(tr, R)
    res['局面+強さ・MLP'][ev] = predict(fit(np.concatenate([X[tr], sk_tr], 1), y[tr], 64),
                                     np.concatenate([X[ev], sk_ev], 1))
    print('fold', k, 'done', flush=True)

out = ['## 勝敗予想（動画単位の5分割検証、2秒ごとの局面 %d 個 / %d 試合）\n' % (len(y), len(set(mid.tolist())))]
buckets = [(0, 5), (5, 10), (10, 20), (20, 40), (40, 9999)]
out.append('| モデル | 正解率 | log loss | ' + ' | '.join(f'残り{a}-{b}秒' if b < 9999 else f'残り{a}秒以上' for a, b in buckets) + ' |')
out.append('|---' * (3 + len(buckets)) + '|')
for name, p in res.items():
    p = np.clip(p, 1e-4, 1 - 1e-4)
    acc = ((p > 0.5) == (y == 1)).mean()
    ll = -(y * np.log(p) + (1 - y) * np.log(1 - p)).mean()
    cells = []
    for a, b in buckets:
        s = (tl >= a) & (tl < b)
        cells.append(f"{((p[s] > 0.5) == (y[s] == 1)).mean() * 100:.1f}%")
    out.append(f"| {name} | {acc*100:.1f}% | {ll:.3f} | " + ' | '.join(cells) + ' |')
# 試合開始からの時間別
out.append('\n| モデル | ' + ' | '.join(f'開始{a}-{b}秒' for a, b in [(0, 10), (10, 20), (20, 40), (40, 80)]) + ' |')
out.append('|---' * 5 + '|')
for name, p in res.items():
    cells = []
    for a, b in [(0, 10), (10, 20), (20, 40), (40, 80)]:
        s = (te >= a) & (te < b)
        cells.append(f"{((p[s] > 0.5) == (y[s] == 1)).mean() * 100:.1f}%")
    out.append(f"| {name} | " + ' | '.join(cells) + ' |')
# 学習したモデル（全データ）を保存
net = fit(X, y, 64)
torch.save(net.state_dict(), C.HERE / 'win_mlp.pt')
np.save(C.HERE / 'win_pred_cv.npy', res['局面+強さ・MLP'])
(C.HERE / 'results_win.md').write_text('\n'.join(out), encoding='utf-8')
print('\n'.join(out))
