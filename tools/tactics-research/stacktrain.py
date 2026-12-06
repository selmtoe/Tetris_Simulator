"""積み込み特徴で「その後 20 手の火力」と「20 手以内に負けるか」を予測し、盤面 CNN（valuetrain.py, R² 0.441）と比べる。
分け方は valuetrain.py と同じ（動画単位、seed 0、2 割を評価用）。CPU のみ。"""
import random, sys
import numpy as np, torch
import common as C

torch.set_num_threads(16); torch.manual_seed(0); random.seed(0)
D = np.load(C.HERE / 'valuefeat.npz')
S, Y, L, G, Hf = D['S'], D['Y'], D['L'], D['G'], D['H']
B = np.unpackbits(D['B'], axis=1)[:, :240].astype(np.float32)
F = np.load(C.HERE / 'stackfeat.npz')
X, names = F['X'], list(F['names'])
vids = sorted(set(G.tolist())); random.shuffle(vids)
ev_v = set(vids[:len(vids) // 5])
ev = np.array([g in ev_v for g in G]); tr = ~ev
alive = L == 0


def r2(p, y): return 1 - ((p - y) ** 2).sum() / ((y - y.mean()) ** 2).sum()


def auc(p, lab):
    o = np.argsort(p); r = np.empty(len(p)); r[o] = np.arange(len(p))
    pos = lab == 1; n1, n0 = pos.sum(), (~pos).sum()
    return (r[pos].sum() - n1 * (n1 - 1) / 2) / (n1 * n0)


def mlp(Xa, epochs=8, hidden=(128, 64)):
    mu, sd = Xa[tr].mean(0), Xa[tr].std(0) + 1e-6
    Z = torch.tensor((Xa - mu) / sd, dtype=torch.float32)
    layers, d = [], Z.shape[1]
    for h in hidden:
        layers += [torch.nn.Linear(d, h), torch.nn.ReLU()]; d = h
    net = torch.nn.Sequential(*layers, torch.nn.Linear(d, 2))
    opt = torch.optim.Adam(net.parameters(), 1e-3)
    yt, lt = torch.tensor(Y), torch.tensor(L)
    idx = np.where(tr)[0]
    for ep in range(epochs):
        np.random.shuffle(idx)
        for k in range(0, len(idx), 512):
            i = torch.tensor(idx[k:k + 512])
            o = net(Z[i]); a = (lt[i] == 0).float()
            loss = ((o[:, 0] - yt[i] / 10) ** 2 * a).sum() / a.sum().clamp(min=1) + \
                torch.nn.functional.binary_cross_entropy_with_logits(o[:, 1], lt[i])
            opt.zero_grad(); loss.backward(); opt.step()
    with torch.no_grad():
        o = net(Z[torch.tensor(np.where(ev)[0])])
    return o[:, 0].numpy() * 10, torch.sigmoid(o[:, 1]).numpy()


def lin(Xa):
    m = tr & alive
    A = np.c_[Xa[m], np.ones(m.sum())]; w, *_ = np.linalg.lstsq(A, Y[m], rcond=None)
    return np.c_[Xa[ev], np.ones(ev.sum())] @ w


ya, la = Y[ev][alive[ev]], L[ev]
rows = []
def report(name, pa, pd=None):
    s = f"| {name} | {r2(pa[alive[ev]], ya):.3f} | " + (f"{auc(pd, la):.3f} |" if pd is not None else "- |")
    rows.append(s); print(s, flush=True)

base = np.c_[Hf, S[:, :3]]                        # 以前の手作り特徴（高さ・穴・でこぼこ・ブロック・おじゃま + b2b/ren/来ている火力）
report('以前の手作り特徴（線形）', lin(base))
report('積み込み特徴（線形）', lin(np.c_[base, X]))
report('以前の手作り特徴 + ネクスト（MLP）', *mlp(np.c_[base, S]))
report('積み込み特徴 + ネクスト（MLP）', *mlp(np.c_[base, S, X]))
report('積み込み特徴 + ネクスト + 盤面そのまま（MLP）', *mlp(np.c_[base, S, X, B], hidden=(256, 128)))

# どの特徴が効いているか: 1 つずつ外したときの R² の下がり方
full_p, _ = mlp(np.c_[base, S, X], epochs=4); full = r2(full_p[alive[ev]], ya)
drops = []
for j, nm in enumerate(names):
    keep = [k for k in range(X.shape[1]) if k != j]
    p, _ = mlp(np.c_[base, S, X[:, keep]], epochs=4)
    drops.append((full - r2(p[alive[ev]], ya), nm))
    print(nm, round(drops[-1][0], 4), flush=True)
drops.sort(reverse=True)

out = ['## 積み込み特徴の予測力（その後 20 手の火力 R²、20 手以内に負けるかの AUC。評価用の動画で）', '',
       '比較: 盤面 CNN（valuetrain.py）は R² 0.441', '',
       '| モデル | 火力 R² | 負け AUC |', '|---|---|---|'] + rows + ['',
       f'1 つ外したときの R² の下がり方（全部入りの MLP 4 エポック版との差、全部入り {full:.3f}）:', ''] + \
      [f'- {nm}: {d:+.4f}' for d, nm in drops] + ['']
(C.HERE / 'results_stack.md').write_text('\n'.join(out), encoding='utf-8')
