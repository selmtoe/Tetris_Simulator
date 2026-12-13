"""Paired start-veto model from abortfork V3_AF_MODE=start V3_AF_PAIR=1 rows (s2-rows.csv).
Each future = "oA/tA/modeA/abortsA/oB/tB": A = start the stack at this candidate, B = skip this candidate
(same redraw). Target d = (win-loss of A) - (win-loss of B), averaged over the row's futures (in [-2, 2]).
The model predicts d; a veto (skip) at threshold t applies where predicted d < t. Grouped K-fold by seed;
reports held-out R^2, deciles, and the paired gain of vetoing (mean of -d over vetoed rows, per all rows).
usage: py -3.11 train/start_pair.py rows.csv [--save models/spair_XXX] [--hidden 32] [--wd 0.02] [--epochs 8]
"""
import argparse, csv, json, random
import numpy as np, torch, torch.nn as nn

ap = argparse.ArgumentParser()
ap.add_argument("rows", nargs="+"); ap.add_argument("--save"); ap.add_argument("--hidden", type=int, default=32)
ap.add_argument("--wd", type=float, default=0.02); ap.add_argument("--epochs", type=int, default=8); ap.add_argument("--folds", type=int, default=5)
ap.add_argument("--rthr", type=float, default=2.0)
args = ap.parse_args()
torch.set_num_threads(4)
X, D, W, G, E = [], [], [], [], []
for p in args.rows:
    for r in csv.reader(open(p)):
        if not r or not r[0].isdigit(): continue
        ds = []
        for f in r[6].split(";"):
            v = [int(y) for y in f.split("/")]
            if len(v) < 6: continue
            ds.append(v[0] - v[4])
        if not ds: continue
        X.append([float(x) for x in r[7:]]); D.append(np.mean(ds)); W.append(len(ds)); G.append(int(r[0])); E.append(float(r[4]))
X = np.asarray(X, np.float32); D = np.asarray(D, np.float32); W = np.asarray(W, np.float32); G = np.asarray(G); E = np.asarray(E)
n = len(X); started = E >= args.rthr
print(f"rows {n} games {len(set(G))} features {X.shape[1]}; mean d (start - skip) all {D.mean():+.3f} "
      f"(se {D.std() / np.sqrt(n):.3f}), r1-started rows ({started.mean():.0%}) {D[started].mean():+.3f}; "
      f"d<0 share {np.mean(D < 0):.3f}, d>0 share {np.mean(D > 0):.3f}")
keep = X.std(0) > 1e-6; mu, sd = X[:, keep].mean(0), X[:, keep].std(0); Z = (X[:, keep] - mu) / sd

def fit(Xt, Dt, Wt):
    torch.manual_seed(0)
    m = nn.Sequential(nn.Linear(Xt.shape[1], args.hidden), nn.ReLU(), nn.Linear(args.hidden, args.hidden), nn.ReLU(), nn.Linear(args.hidden, 1))
    opt = torch.optim.AdamW(m.parameters(), 2e-3, weight_decay=args.wd); xt, dt, wt = map(torch.tensor, (Xt, Dt, Wt))
    for _ in range(args.epochs):
        perm = torch.randperm(len(xt))
        for i in range(0, len(xt), 256):
            j = perm[i:i + 256]; loss = (wt[j] * (m(xt[j]).squeeze(1) - dt[j]) ** 2).sum() / wt[j].sum()
            opt.zero_grad(); loss.backward(); opt.step()
    return m

seeds = sorted(set(G)); random.Random(3).shuffle(seeds); fold = {s: i % args.folds for i, s in enumerate(seeds)}
fi = np.array([fold[s] for s in G]); P = np.zeros(n); sse, sse0 = 0.0, 0.0
for f in range(args.folds):
    tr, va = fi != f, fi == f
    m = fit(Z[tr], D[tr], W[tr])
    with torch.no_grad(): P[va] = m(torch.tensor(Z[va])).squeeze(1).numpy()
    c = np.average(D[tr], weights=W[tr])
    sse += (W[va] * (P[va] - D[va]) ** 2).sum(); sse0 += (W[va] * (c - D[va]) ** 2).sum()
print(f"held-out weighted R^2 {1 - sse / sse0:+.4f}")
for name, sel in (("r1-started rows", started), ("all rows", np.ones(n, bool))):
    idx0 = np.nonzero(sel)[0]; o = idx0[np.argsort(P[idx0])]; m_ = len(o)
    print(f"{name}: deciles of predicted d: predicted | actual d (se) | rows")
    for q in range(10):
        idx = o[q * m_ // 10:(q + 1) * m_ // 10]
        print(f"  {q}: {P[idx].mean():+.3f} | {D[idx].mean():+.3f} ({D[idx].std() / np.sqrt(len(idx)):.3f}) | {len(idx)}")
print("veto gain (per started row, in win-loss units; >0 = vetoing helps):")
for t in (-0.3, -0.2, -0.1, 0.0, 0.1):
    v = started & (P < t)
    g = -D[v].sum() / max(started.sum(), 1)
    print(f"  thr {t:+.2f}: veto {v.sum()} of {started.sum()} started rows ({v.sum() / max(started.sum(), 1):.0%}), gain {g:+.4f}, mean d of vetoed {D[v].mean() if v.any() else 0:+.3f}")
if args.save:
    m = fit(Z, D, W)
    Ws = [l.weight.detach().numpy().tolist() for l in m if isinstance(l, nn.Linear)]
    Bs = [l.bias.detach().numpy().tolist() for l in m if isinstance(l, nn.Linear)]
    json.dump({"keep": keep.tolist(), "mu": mu.tolist(), "sd": sd.tolist(), "W": Ws, "b": Bs, "hidden": args.hidden,
               "rows": args.rows, "target": "d = (win-loss start) - (win-loss skip)"}, open(args.save + ".json", "w"))
    print("saved", args.save + ".json")
