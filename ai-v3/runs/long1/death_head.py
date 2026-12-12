"""Offline check: predict P(continue dies in stack/REN) from abort features (grouped CV), and the paired gain of
aborting in the rows ranked by that risk."""
import csv, random, numpy as np, torch, torch.nn as nn, sys
torch.set_num_threads(4)
w = lambda o: {1: 1.0, 0: .5, -1: 0.}[o]
X, Y, D, G = [], [], [], []
for r in csv.reader(open(sys.argv[1])):
    fut = [tuple(map(int, f.split('/'))) for f in r[6].split(';')]
    X.append([float(x) for x in r[7:]]); G.append(int(r[0]))
    Y.append(np.mean([b == -1 and bm in (1, 2) for a, b, ta, tb, bm in fut]))
    D.append(np.mean([w(a) - w(b) for a, b, *_ in fut]))
X = np.array(X, np.float32); Y = np.array(Y, np.float32); D = np.array(D); G = np.array(G)
keep = X.std(0) > 1e-6; Z = (X[:, keep] - X[:, keep].mean(0)) / X[:, keep].std(0)
seeds = sorted(set(G)); random.Random(2).shuffle(seeds); fold = {s: i % 5 for i, s in enumerate(seeds)}; fi = np.array([fold[s] for s in G])
P = np.zeros(len(Y))
for f in range(5):
    tr = fi != f
    m = nn.Sequential(nn.Linear(Z.shape[1], 32), nn.ReLU(), nn.Linear(32, 1)); opt = torch.optim.AdamW(m.parameters(), 2e-3, weight_decay=0.02)
    xt, yt = torch.tensor(Z[tr]), torch.tensor(Y[tr])
    for ep in range(8):
        perm = torch.randperm(len(xt))
        for i in range(0, len(xt), 256):
            j = perm[i:i + 256]; loss = nn.functional.binary_cross_entropy_with_logits(m(xt[j]).squeeze(1), yt[j])
            opt.zero_grad(); loss.backward(); opt.step()
    with torch.no_grad(): P[fi == f] = torch.sigmoid(m(torch.tensor(Z[fi == f])).squeeze(1)).numpy()
print(f"rows {len(Y)} base rate continue-dies-in-stack/REN {Y.mean():.3f}")
o = np.argsort(-P); n = len(P)
for q in [(0, .01), (0.01, .02), (.02, .05), (.05, .1), (.1, .2), (.2, .5), (.5, 1)]:
    idx = o[int(q[0] * n):int(q[1] * n)]
    print(f"top {q[0]:.0%}-{q[1]:.0%}: predicted {P[idx].mean():.3f} actual {Y[idx].mean():.3f}  paired gain of abort {D[idx].mean():+.3f} (n {len(idx)})")
