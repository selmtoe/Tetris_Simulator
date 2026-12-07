"""Train the value MLP from self-play CSV files.

Target for a decision row k of one side in one game (state before move k):
  G_k = sum_{j>=k} gamma^(j-k) * r_j + gamma^(n-k) * terminal
  r_j = attack produced by move j - RECV * garbage rows received between decisions j and j+1
  terminal = +WIN if this side won, -WIN if it lost, 0 for a draw (time cap)
Writes a text model readable by v3core::nn::Mlp (input normalisation folded into layer 1).

usage: py -3.11 train.py --data data/g0*.csv data/g1*.csv --out models/g1.mlp [--epochs 6]
"""
import argparse, glob, json, time
import numpy as np
import torch

GAMMA = 0.97
RECV = 0.5
WIN = 20.0


def set_consts(g, r, w):
    global GAMMA, RECV, WIN
    GAMMA, RECV, WIN = g, r, w


def load(paths):
    X, Y, G = [], [], []
    for p in paths:
        a = np.loadtxt(p, delimiter=',', dtype=np.float32, ndmin=2)
        if a.size == 0:
            continue
        game, side = a[:, 0].astype(np.int64), a[:, 1].astype(np.int64)
        key = game * 2 + side
        order = np.lexsort((a[:, 2], key))
        a, key = a[order], key[order]
        starts = np.flatnonzero(np.r_[True, key[1:] != key[:-1]])
        ends = np.r_[starts[1:], len(a)]
        for s, e in zip(starts, ends):
            seg = a[s:e]
            att, rec, res = seg[:, 4], seg[:, 5], seg[0, 7]
            n = len(seg)
            r = np.zeros(n, np.float32)
            r[:-1] = (att[1:] - att[:-1]) - RECV * (rec[1:] - rec[:-1])
            g = np.zeros(n, np.float32)
            acc = WIN * res
            for k in range(n - 1, -1, -1):
                acc = r[k] + GAMMA * acc
                g[k] = acc
            X.append(seg[:, 8:]); Y.append(g); G.append(np.full(n, hash((p, int(seg[0, 0]))) % 1000))
    return np.concatenate(X), np.concatenate(Y), np.concatenate(G)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--data', nargs='+', required=True)
    ap.add_argument('--out', required=True)
    ap.add_argument('--epochs', type=int, default=6)
    ap.add_argument('--hidden', default='128,64')
    ap.add_argument('--init', default=None)
    ap.add_argument('--gamma', type=float, default=0.97)
    ap.add_argument('--recv', type=float, default=0.5)
    ap.add_argument('--win', type=float, default=20.0)
    ap.add_argument('--ren', action='store_true', help='use REN-expectation slots 43,44 (model tag mlpr); otherwise they are zeroed')
    a = ap.parse_args()
    set_consts(a.gamma, a.recv, a.win)
    paths = sorted({q for p in a.data for q in glob.glob(p)})
    t0 = time.time()
    X, Y, G = load(paths)
    if not a.ren:
        X[:, 43:45] = 0.0
    print(f'{len(X)} rows from {len(paths)} files ({time.time() - t0:.0f}s); target mean {Y.mean():.2f} sd {Y.std():.2f}')
    torch.manual_seed(0); np.random.seed(0); torch.set_num_threads(8)
    ev = G < 100  # ~10% of games for checking
    mu, sd = X[~ev].mean(0), X[~ev].std(0) + 1e-3
    Z = torch.tensor((X - mu) / sd); T = torch.tensor(Y)
    hid = [int(h) for h in a.hidden.split(',')]
    dims = [X.shape[1]] + hid + [1]
    layers = []
    for i in range(len(dims) - 1):
        layers.append(torch.nn.Linear(dims[i], dims[i + 1]))
        if i < len(dims) - 2:
            layers.append(torch.nn.ReLU())
    net = torch.nn.Sequential(*layers)
    opt = torch.optim.Adam(net.parameters(), 1e-3, weight_decay=1e-5)
    tr = np.flatnonzero(~ev); te = torch.tensor(np.flatnonzero(ev))
    for ep in range(a.epochs):
        np.random.shuffle(tr)
        for k in range(0, len(tr), 1024):
            i = torch.tensor(tr[k:k + 1024])
            loss = torch.nn.functional.smooth_l1_loss(net(Z[i]).squeeze(1), T[i], beta=4.0)
            opt.zero_grad(); loss.backward(); opt.step()
        with torch.no_grad():
            p = net(Z[te]).squeeze(1)
            r2 = 1 - ((p - T[te]) ** 2).mean() / T[te].var()
        print(f'epoch {ep} check R2 {r2:.3f}')
    # fold normalisation into the first layer and export
    lin = [m for m in net if isinstance(m, torch.nn.Linear)]
    W0 = lin[0].weight.detach().numpy() / sd[None, :]
    b0 = lin[0].bias.detach().numpy() - (lin[0].weight.detach().numpy() * (mu / sd)[None, :]).sum(1)
    mats = [(W0, b0)] + [(l.weight.detach().numpy(), l.bias.detach().numpy()) for l in lin[1:]]
    with open(a.out, 'w') as f:
        f.write(('mlpr' if a.ren else 'mlp') + f' {len(mats)}\n')
        for W, b in mats:
            f.write(f'{W.shape[0]} {W.shape[1]}\n')
            f.write(' '.join(f'{v:.6g}' for v in W.ravel()) + '\n')
            f.write(' '.join(f'{v:.6g}' for v in b.ravel()) + '\n')
    json.dump({'rows': int(len(X)), 'files': paths, 'r2': float(r2), 'target_mean': float(Y.mean())},
              open(a.out + '.json', 'w'), indent=1)
    print('wrote', a.out)


if __name__ == '__main__':
    main()
