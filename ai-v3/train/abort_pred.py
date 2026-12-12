"""Abort-decision model ("compromise": stop the REN stack, hand the game to the normal bot) from abortfork rows.
Each row = one stacking moment with K paired futures (same redraw): A = abort now, B = continue. Per future the paired
difference d = w(A) - w(B) (w: win 1, draw 0.5, loss 0) becomes 3 soft counts (A better, B better, same) with
c0 - c1 = d. The model predicts (pA, pB, pSame); the Rust side (PredModel::predict) returns 12 * (pA - pB), i.e.
12 x the predicted win-rate gain of aborting. Grouped K-fold by seed (whole games held out).
Also reports the death view: P(B dies in stack/REN) and how often A saves those.
usage: py -3.11 train/abort_pred.py rows.csv [rows2.csv ...] [--save models/abort_XXX] [--hidden 64] [--weight file:w ...]
"""
import argparse, csv, json, math, os, random, sys
import numpy as np, torch, torch.nn as nn

ap = argparse.ArgumentParser()
ap.add_argument("rows", nargs="+")
ap.add_argument("--save", default=None)
ap.add_argument("--hidden", type=int, default=64)
ap.add_argument("--epochs", type=int, default=60)
ap.add_argument("--folds", type=int, default=5)
ap.add_argument("--wd", type=float, default=1e-3)
args = ap.parse_args()
torch.set_num_threads(4)

def w(o): return {1: 1.0, 0: 0.5, -1: 0.0}[o]

X, C, G, D, META = [], [], [], [], []
for spec in args.rows:
    path, _, wt = spec.partition(":")
    wt = float(wt) if wt else 1.0
    for r in csv.reader(open(path)):
        if not r or not r[0].isdigit(): continue
        seed, side, d, t, sp, k = (int(x) for x in r[:6])
        fut = [tuple(int(y) for y in f.split("/")) for f in r[6].split(";")]
        c = np.zeros(3)
        bdie = 0
        for a, b, ta, tb, bm in fut:
            dd = w(a) - w(b)
            c += (dd, 0, 1 - dd) if dd >= 0 else (0, -dd, 1 + dd)
            bdie += (b == -1 and bm in (1, 2))
        X.append([float(x) for x in r[7:]]); C.append(c * wt); G.append(seed); D.append((len(fut), bdie))
        META.append((seed, d, sp, fut))
X = np.asarray(X, np.float32); C = np.asarray(C, np.float32); G = np.asarray(G)
n, nf = X.shape
print(f"rows {n} features {nf} games {len(set(G))}")
diff = (C[:, 0] - C[:, 1]).sum() / C.sum()
print(f"mean paired win gain of aborting: {diff:+.4f} per future; abort better in {(C[:,0]>C[:,1]).mean():.1%} of rows, worse in {(C[:,1]>C[:,0]).mean():.1%}")
sd = X.std(0); keep = sd > 1e-6
mu, sdk = X[:, keep].mean(0), X[:, keep].std(0)

def net(nin): return nn.Sequential(nn.Linear(nin, args.hidden), nn.ReLU(), nn.Linear(args.hidden, args.hidden), nn.ReLU(), nn.Linear(args.hidden, 3))

def fit(Xtr, Ctr, Xva=None, Cva=None):
    m = net(Xtr.shape[1]); opt = torch.optim.AdamW(m.parameters(), 2e-3, weight_decay=args.wd)
    xt, ct = torch.tensor(Xtr), torch.tensor(Ctr)
    for ep in range(args.epochs):
        perm = torch.randperm(len(xt))
        for i in range(0, len(xt), 256):
            j = perm[i:i + 256]
            lp = torch.log_softmax(m(xt[j]), 1)
            loss = -(ct[j] * lp).sum() / ct[j].sum()
            opt.zero_grad(); loss.backward(); opt.step()
    return m

def nll(m, Xv, Cv):
    with torch.no_grad():
        lp = torch.log_softmax(m(torch.tensor(Xv)), 1).numpy()
    return -(Cv * lp).sum() / Cv.sum(), np.exp(lp)

Z = (X[:, keep] - mu) / sdk
seeds = sorted(set(G)); random.Random(1).shuffle(seeds)
fold = {s: i % args.folds for i, s in enumerate(seeds)}
fi = np.array([fold[s] for s in G])
P = np.zeros((n, 3)); tot, tot0 = 0.0, 0.0
for f in range(args.folds):
    tr, va = fi != f, fi == f
    m = fit(Z[tr], C[tr])
    l, p = nll(m, Z[va], C[va]); P[va] = p
    prior = C[tr].sum(0) / C[tr].sum()
    l0 = -(C[va] * np.log(prior)).sum() / C[va].sum()
    tot += l * C[va].sum(); tot0 += l0 * C[va].sum()
    print(f"fold {f}: nll {l:.4f} constant {l0:.4f}")
print(f"held-out nll {tot / C.sum():.4f} vs constant {tot0 / C.sum():.4f} (gain {(tot0 - tot) / C.sum():+.4f})")
score = 12 * (P[:, 0] - P[:, 1])
act = (C[:, 0] - C[:, 1]) / C.sum(1)
order = np.argsort(-score)
print("held-out deciles of the predicted gain (12 x dP): predicted | actual paired gain per future | rows")
for q in range(10):
    idx = order[q * n // 10:(q + 1) * n // 10]
    print(f"  {q}: {score[idx].mean():+.2f} | {12 * act[idx].mean():+.2f} | {len(idx)}")
for thr in (0, 0.5, 1, 2, 3):
    sel = score >= thr
    print(f"abort if score >= {thr}: {sel.mean():.1%} of rows, actual gain there {12 * act[sel].mean() if sel.any() else 0:+.2f}, outside {12 * act[~sel].mean() if (~sel).any() else 0:+.2f}")
if args.save:
    m = fit(Z, C)
    with open(args.save + ".txt", "x") as f:
        f.write(f"{nf}\n" + " ".join(str(i) for i in np.nonzero(keep)[0]) + "\n")
        f.write(" ".join(f"{x:.9g}" for x in mu) + "\n" + " ".join(f"{x:.9g}" for x in sdk) + "\n")
        for l in [x for x in m if isinstance(x, nn.Linear)]:
            W, b = l.weight.detach().numpy(), l.bias.detach().numpy()
            f.write(f"{W.shape[0]} {W.shape[1]}\n" + " ".join(f"{x:.9g}" for x in W.reshape(-1)) + "\n" + " ".join(f"{x:.9g}" for x in b) + "\n")
    json.dump(dict(rows=n, games=len(set(G)), heldout_nll=float(tot / C.sum()), constant=float(tot0 / C.sum()), files=args.rows), open(args.save + ".json", "x"), indent=1)
    print("saved", args.save + ".txt")
