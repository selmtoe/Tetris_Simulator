"""Start-veto model ("do not start stacks that are likely to lose") from abortfork V3_AF_MODE=start rows.
Each row = one start candidate (predictor score e >= V3_CANDX) with K futures of "start the stack now" (abort model on),
each played to the game's end or 90 s. Counts (win, loss, draw-or-alive at the cap) -> 3-class model; the Rust side
returns 12 * (p_win - p_loss) of starting now; the switch vetoes a start (that the r1 predictor wants) when it is below
V3_SVETO_THR. Grouped K-fold by seed. Reports the loss rate by predicted decile, for the rows the r1 predictor starts
(e >= 2) and all rows.
usage: py -3.11 train/start_veto.py rows.csv [...] [--save models/sveto_XXX] [--hidden 32] [--wd 0.02] [--epochs 6]
"""
import argparse, csv, json, random
import numpy as np, torch, torch.nn as nn

ap = argparse.ArgumentParser()
ap.add_argument("rows", nargs="+"); ap.add_argument("--save"); ap.add_argument("--hidden", type=int, default=32)
ap.add_argument("--wd", type=float, default=0.02); ap.add_argument("--epochs", type=int, default=6); ap.add_argument("--folds", type=int, default=5)
ap.add_argument("--rthr", type=float, default=2.0, help="r1 start threshold used in production")
args = ap.parse_args()
torch.set_num_threads(4)
X, C, G, E = [], [], [], []
for p in args.rows:
    for r in csv.reader(open(p)):
        if not r or not r[0].isdigit(): continue
        fut = [tuple(int(y) for y in f.split("/")) for f in r[6].split(";")]
        c = np.zeros(3)
        for o, *_ in fut: c[{1: 0, -1: 1, 0: 2}[o]] += 1
        X.append([float(x) for x in r[7:]]); C.append(c); G.append(int(r[0])); E.append(float(r[4]))
X = np.asarray(X, np.float32); C = np.asarray(C, np.float32); G = np.asarray(G); E = np.asarray(E)
n = len(X); started = E >= args.rthr
lr = C[:, 1] / C.sum(1)
print(f"rows {n} games {len(set(G))} features {X.shape[1]}; loss rate of starting: all {lr.mean():.3f}, r1-started rows "
      f"({started.mean():.0%}) {lr[started].mean():.3f}")
keep = X.std(0) > 1e-6; mu, sd = X[:, keep].mean(0), X[:, keep].std(0); Z = (X[:, keep] - mu) / sd

def fit(Xt, Ct):
    m = nn.Sequential(nn.Linear(Xt.shape[1], args.hidden), nn.ReLU(), nn.Linear(args.hidden, args.hidden), nn.ReLU(), nn.Linear(args.hidden, 3))
    opt = torch.optim.AdamW(m.parameters(), 2e-3, weight_decay=args.wd); xt, ct = torch.tensor(Xt), torch.tensor(Ct)
    for _ in range(args.epochs):
        perm = torch.randperm(len(xt))
        for i in range(0, len(xt), 256):
            j = perm[i:i + 256]; loss = -(ct[j] * torch.log_softmax(m(xt[j]), 1)).sum() / ct[j].sum()
            opt.zero_grad(); loss.backward(); opt.step()
    return m

seeds = sorted(set(G)); random.Random(3).shuffle(seeds); fold = {s: i % args.folds for i, s in enumerate(seeds)}
fi = np.array([fold[s] for s in G]); P = np.zeros((n, 3)); tl, t0 = 0.0, 0.0
for f in range(args.folds):
    tr, va = fi != f, fi == f
    m = fit(Z[tr], C[tr])
    with torch.no_grad(): lp = torch.log_softmax(m(torch.tensor(Z[va])), 1).numpy()
    P[va] = np.exp(lp); prior = C[tr].sum(0) / C[tr].sum()
    tl += -(C[va] * lp).sum(); t0 += -(C[va] * np.log(prior)).sum()
print(f"held-out nll {tl / C.sum():.4f} vs constant {t0 / C.sum():.4f} (gain {(t0 - tl) / C.sum():+.4f})")
score = 12 * (P[:, 0] - P[:, 1])
for name, sel in (("r1-started rows", started), ("all rows", np.ones(n, bool))):
    idx0 = np.nonzero(sel)[0]; o = idx0[np.argsort(score[idx0])]; m_ = len(o)
    print(f"{name}: deciles of predicted score (low = likely loss): predicted loss | actual loss | actual win | rows")
    for q in range(10):
        idx = o[q * m_ // 10:(q + 1) * m_ // 10]
        print(f"  {q}: {P[idx, 1].mean():.3f} | {lr[idx].mean():.3f} | {(C[idx, 0] / C[idx].sum(1)).mean():.3f} | {len(idx)}")
qs = np.quantile(score[started], [0.05, 0.1, 0.2, 0.3]); print("r1-start score quantiles 5/10/20/30%:", " ".join(f"{q:.2f}" for q in qs))
for t in (-2, 0, 2, *[round(float(q), 2) for q in qs]):
    v = started & (score < t)
    print(f"veto if score < {t}: vetoes {v.sum()} of {started.sum()} r1 starts; their loss {lr[v].mean() if v.any() else 0:.3f} "
          f"win {(C[v, 0] / C[v].sum(1)).mean() if v.any() else 0:.3f}; kept starts loss {lr[started & ~v].mean():.3f}")
if args.save:
    m = fit(Z, C)
    with open(args.save + ".txt", "x") as f:
        f.write(f"{X.shape[1]}\n" + " ".join(str(i) for i in np.nonzero(keep)[0]) + "\n")
        f.write(" ".join(f"{x:.9g}" for x in mu) + "\n" + " ".join(f"{x:.9g}" for x in sd) + "\n")
        for l in [x for x in m if isinstance(x, nn.Linear)]:
            W, b = l.weight.detach().numpy(), l.bias.detach().numpy()
            f.write(f"{W.shape[0]} {W.shape[1]}\n" + " ".join(f"{x:.9g}" for x in W.reshape(-1)) + "\n" + " ".join(f"{x:.9g}" for x in b) + "\n")
    json.dump(dict(rows=n, games=len(set(G)), heldout_nll=float(tl / C.sum()), constant=float(t0 / C.sum()), files=args.rows,
                   config=vars(args)), open(args.save + ".json", "x"), indent=1, default=str)
    print("saved", args.save + ".txt")
