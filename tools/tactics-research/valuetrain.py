"""「将来の価値」モデル（CPU）: 盤面 CNN + 状態 → その後 20 手の火力と、20 手以内に負ける確率。
比べるもの: 手作りの特徴（高さ・穴・でこぼこ・ブロック数・おじゃま段数）の線形モデル。動画単位で 2 割を評価用に分ける。"""
import random
import numpy as np, torch
import common as C

torch.set_num_threads(16); torch.manual_seed(0); random.seed(0)
D = np.load(C.HERE / 'valuefeat.npz')
B = np.unpackbits(D['B'], axis=1)[:, :240].reshape(-1, 1, 24, 10).astype(np.float32)
S, Y, L, G, Hf = D['S'], D['Y'], D['L'], D['G'], D['H']
vids = sorted(set(G.tolist())); random.shuffle(vids)
ev_v = set(vids[:len(vids) // 5])
ev = np.array([g in ev_v for g in G]); tr = ~ev


class Net(torch.nn.Module):
    def __init__(self, ns):
        super().__init__()
        self.c = torch.nn.Sequential(torch.nn.Conv2d(1, 32, 3, padding=1), torch.nn.ReLU(),
                                     torch.nn.Conv2d(32, 32, 3, padding=1), torch.nn.ReLU(),
                                     torch.nn.Conv2d(32, 16, 3, padding=1), torch.nn.ReLU())
        self.f = torch.nn.Sequential(torch.nn.Linear(16 * 240 + ns, 128), torch.nn.ReLU(), torch.nn.Linear(128, 2))

    def forward(self, b, s):
        return self.f(torch.cat([self.c(b).flatten(1), s], 1))


def train(Xb, Xs, y, l, epochs=6):
    net = Net(Xs.shape[1]); opt = torch.optim.Adam(net.parameters(), 1e-3)
    Xb, Xs, y, l = map(torch.tensor, (Xb, Xs, y, l))
    for ep in range(epochs):
        perm = torch.randperm(len(y)); tot = 0
        for k in range(0, len(y), 256):
            i = perm[k:k + 256]
            o = net(Xb[i], Xs[i])
            alive = (l[i] == 0).float()
            loss = ((o[:, 0] - y[i] / 10) ** 2 * alive).sum() / alive.sum().clamp(min=1) + \
                torch.nn.functional.binary_cross_entropy_with_logits(o[:, 1], l[i])
            opt.zero_grad(); loss.backward(); opt.step(); tot += float(loss)
        print('epoch', ep, round(tot / (len(y) / 256), 4), flush=True)
    return net


def lin(Xtr, ytr, Xev):
    A = np.c_[Xtr, np.ones(len(Xtr))]; w, *_ = np.linalg.lstsq(A, ytr, rcond=None)
    return np.c_[Xev, np.ones(len(Xev))] @ w


net = train(B[tr], S[tr], Y[tr], L[tr])
with torch.no_grad():
    o = torch.cat([net(torch.tensor(B[ev][k:k + 4096]), torch.tensor(S[ev][k:k + 4096])) for k in range(0, int(ev.sum()), 4096)])
pa = o[:, 0].numpy() * 10; pdie = torch.sigmoid(o[:, 1]).numpy()
alive = L[ev] == 0
hand_tr = np.c_[Hf[tr], S[tr][:, :3]]; hand_ev = np.c_[Hf[ev], S[ev][:, :3]]
pl = lin(hand_tr[L[tr] == 0], Y[tr][L[tr] == 0], hand_ev)
def r2(p, y): return 1 - ((p - y) ** 2).sum() / ((y - y.mean()) ** 2).sum()
out = ['## 「将来の価値」モデル（その後20手の火力、評価用の動画で）\n',
       f"- 局面 {len(Y)}（評価用 {int(ev.sum())}）。その後20手の火力の平均 {Y[L == 0].mean():.1f} 段",
       f"- 決定係数 R²: CNN {r2(pa[alive], Y[ev][alive]):.3f} / 手作り特徴の線形 {r2(pl[alive], Y[ev][alive]):.3f}",
       f"- 20手以内に負ける予測: 実際に負けた局面の平均確率 {pdie[~alive].mean():.2f}、それ以外 {pdie[alive].mean():.2f}", '']
# 積み込み: ブロック数（自分の盤面の資源）ごとに、実際の将来火力・CNN・手作り評価
out += ['| 自分の盤面のブロック数 | 局面数 | 実際のその後20手の火力 | CNNの予測 | 手作りの線形 | 20手以内に負けた割合 | CNNの負け確率 |',
        '|---|---|---|---|---|---|---|']
he = Hf[ev]
for lo, hi in [(0, 20), (20, 40), (40, 60), (60, 80), (80, 100), (100, 120), (120, 150), (150, 999)]:
    s = (he[:, 3] >= lo) & (he[:, 3] < hi)
    if s.sum() < 50: continue
    a = s & alive
    out.append(f"| {lo}-{hi-1} | {int(s.sum())} | {Y[ev][a].mean():.1f} | {pa[a].mean():.1f} | {pl[a].mean():.1f} | "
               f"{100*(~alive[s]).mean():.1f}% | {100*pdie[s].mean():.1f}% |")
# 一般的な評価関数（高さ・穴・でこぼこに罰）が低く見るのに、実際は将来火力が高い局面
std = lambda x: (x - x.mean()) / x.std()
heur = -(0.5 * std(he[:, 0]) + 0.35 * std(he[:, 1]) + 0.2 * std(he[:, 2]))       # 典型的な「高さ・穴・でこぼこ」型
lowh = heur < np.quantile(heur, 0.25)
top = pa > np.quantile(pa, 0.75)
both = lowh & top & alive
out += ['', f"- 典型的な評価（高さ・穴・でこぼこに罰）で下位25%の局面のうち、CNNが将来火力で上位25%とみた局面: {int((lowh & top).sum())}",
        f"  - その局面の実際のその後20手の火力 {Y[ev][both].mean():.1f}（全体 {Y[ev][alive].mean():.1f}）、20手以内に負けた割合 {100*(~alive[lowh & top]).mean():.1f}%（全体 {100*(~alive).mean():.1f}%）"]
torch.save(net.state_dict(), C.HERE / 'value_cnn.pt')
np.save(C.HERE / 'value_examples_idx.npy', np.where(ev)[0][both][:50])
(C.HERE / 'results_value.md').write_text('\n'.join(out), encoding='utf-8')
print('\n'.join(out))
