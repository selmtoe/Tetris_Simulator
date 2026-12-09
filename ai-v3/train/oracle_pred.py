"""REN-start predictor from oracle rows.

Each row = one candidate moment, `futures` simulated futures of "start the REN stack now";
counts of wins / losses / draws. The model predicts per-future (p_win, p_loss, p_draw) from
the decision features (t, n, xf, side features) with a multinomial count loss, so noisy
12-future rows are averaged instead of hard-labelled (no winner's curse).

Evaluation: grouped K-fold by seed (whole games held out). On held-out rows the model picks
rows to take; the actual counts of those rows are an unbiased estimate of what the pick wins.

usage: py -3.11 train/oracle_pred.py [--save models/oracle_pred_XXX.pt]
"""
import argparse, csv, json, math, os, random, sys
import numpy as np, torch, torch.nn as nn

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# dataset -> (has dt column, counts to use: 'short' = w2/l2 (30 s for oracle6), 'full' = sw/sl)
SETS = [("oracle3", False, "full"), ("oracle4", False, "full"), ("oracle5", False, "full"),
        ("oracle6", True, "short"), ("oracle7", True, "full"), ("oracle8", True, "full")]


def load():
    X, Y, G, src = [], [], [], []
    for si, (name, has_dt, which) in enumerate(SETS):
        p = os.path.join(ROOT, "data", name, "rows.csv")
        if not os.path.exists(p):
            continue
        for r in csv.reader(open(p)):
            if len(r) < 20:
                continue
            seed, side, n, t, fut = int(r[0]), int(r[1]), int(r[2]), int(r[3]), int(r[4])
            sw, sl, w2, l2 = int(r[5]), int(r[6]), int(r[8]), int(r[9])
            off = 11 if has_dt else 10
            feats = [float(x) for x in r[off + 4:]]  # skip maxren,fuel,sent_diff,decided (outcomes)
            w, l = (w2, l2) if which == "short" else (sw, sl)
            X.append([t / 1000.0, n] + feats)
            Y.append([w, l, fut - w - l])
            G.append(seed * 2 + side)
            src.append(si)
    return np.array(X, np.float32), np.array(Y, np.float32), np.array(G), np.array(src)


class Net(nn.Module):
    def __init__(self, d, h=64, drop=0.2):
        super().__init__()
        self.f = nn.Sequential(nn.Linear(d, h), nn.ReLU(), nn.Dropout(drop), nn.Linear(h, h), nn.ReLU(), nn.Dropout(drop), nn.Linear(h, 3))

    def forward(self, x):
        return self.f(x)


def nll(logits, y):  # multinomial count loss per future
    return -(torch.log_softmax(logits, -1) * y).sum() / y.sum()


def fit(Xtr, Ytr, Xva, Yva, dev, epochs=400, wd=1e-3, h=64, linear=False):
    d = Xtr.shape[1]
    m = (nn.Linear(d, 3) if linear else Net(d, h)).to(dev)
    opt = torch.optim.AdamW(m.parameters(), lr=3e-3, weight_decay=wd)
    xt, yt = torch.tensor(Xtr, device=dev), torch.tensor(Ytr, device=dev)
    xv, yv = torch.tensor(Xva, device=dev), torch.tensor(Yva, device=dev)
    best, best_state, bad = 1e9, None, 0
    for ep in range(epochs):
        m.train()
        perm = torch.randperm(len(xt), device=dev)
        for i in range(0, len(xt), 256):
            b = perm[i:i + 256]
            opt.zero_grad(); loss = nll(m(xt[b]), yt[b]); loss.backward(); opt.step()
        m.eval()
        with torch.no_grad():
            v = nll(m(xv), yv).item()
        if v < best - 1e-5:
            best, best_state, bad = v, {k: x.clone() for k, x in m.state_dict().items()}, 0
        else:
            bad += 1
            if bad > 40:
                break
    m.load_state_dict(best_state)
    return m


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--folds", type=int, default=5)
    ap.add_argument("--save", default="")
    ap.add_argument("--hidden", type=int, default=64)
    a = ap.parse_args()
    dev = "cuda" if torch.cuda.is_available() else "cpu"
    torch.set_num_threads(2)  # keep the CPU for oracle data generation
    X, Y, G, S = load()
    keep = X.std(0) > 0
    X = X[:, keep]
    print(f"rows {len(X)} games {len(set(G))} features {X.shape[1]} futures {int(Y.sum())} | per set:",
          {SETS[i][0]: int((S == i).sum()) for i in sorted(set(S))})
    base = Y.sum(0) / Y.sum()
    print("base rates win/loss/draw per future: %.3f %.3f %.3f" % tuple(base))

    games = sorted(set(G)); random.Random(1).shuffle(games)
    fold_of = {g: i % a.folds for i, g in enumerate(games)}
    F = np.array([fold_of[g] for g in G])
    preds = {"mlp": np.zeros_like(Y), "lin": np.zeros_like(Y)}
    for k in range(a.folds):
        tr, te = F != k, F == k
        # inner validation for early stopping: one more slice of training games
        inner = np.array([(fold_of[g] + 1) % a.folds == k for g in G]) & tr
        tr2 = tr & ~inner
        mu, sd = X[tr2].mean(0), X[tr2].std(0) + 1e-6
        z = lambda A: (A - mu) / sd
        for name, lin in (("mlp", False), ("lin", True)):
            m = fit(z(X[tr2]), Y[tr2], z(X[inner]), Y[inner], dev, h=a.hidden, linear=lin)
            with torch.no_grad():
                preds[name][te] = torch.softmax(m(torch.tensor(z(X[te]), device=dev)), -1).cpu().numpy()

    tot = Y.sum()
    print("\nheld-out NLL per future (lower = better):")
    print("  constant base  %.4f" % (-(Y * np.log(base)).sum() / tot))
    for name, P in preds.items():
        print("  %-13s  %.4f" % (name, -(Y * np.log(P + 1e-9)).sum() / tot))

    fut = Y.sum(1)
    lab = (Y[:, 0] - Y[:, 1] >= 4) & (Y[:, 1] <= 1) & (Y[:, 0] > 0)
    print("\ntake decisions on held-out rows (actual W/L of the futures of the rows taken):")
    print("  %-34s %5s %7s %7s %8s" % ("rule", "rows", "win/f", "loss/f", "(W-L)/12"))

    def show(name, mask):
        if mask.sum() == 0:
            print("  %-34s %5d" % (name, 0)); return
        w, l, f = Y[mask, 0].sum(), Y[mask, 1].sum(), fut[mask].sum()
        print("  %-34s %5d %7.3f %7.3f %8.2f" % (name, mask.sum(), w / f, l / f, 12 * (w - l) / f))

    show("take every row", np.ones(len(Y), bool))
    show("row's own label (biased, oracle)", lab)
    for name, P in preds.items():
        e = 12 * (P[:, 0] - P[:, 1])
        for thr in (0, 1, 2, 3, 4):
            show(f"{name}: 12(pw-pl) >= {thr}", e >= thr)
        show(f"{name}: 12pw-12pl>=2 & 12pl<=2", (e >= 2) & (12 * P[:, 1] <= 2))
    # calibration of the MLP on the expected W-L
    P = preds["mlp"]; e = 12 * (P[:, 0] - P[:, 1]); act = 12 * (Y[:, 0] - Y[:, 1]) / fut
    print("\nMLP calibration: predicted vs actual (W-L)/12 by predicted decile")
    qs = np.quantile(e, np.linspace(0, 1, 11))
    for i in range(10):
        mk = (e >= qs[i]) & (e <= qs[i + 1])
        print("  pred %+6.2f  actual %+6.2f  rows %d" % (e[mk].mean(), act[mk].mean(), mk.sum()))

    if a.save:
        mu, sd = X.mean(0), X.std(0) + 1e-6
        m = fit((X - mu) / sd, Y, (X - mu) / sd, Y, dev, epochs=60, h=a.hidden)
        out = os.path.join(ROOT, a.save)
        if os.path.exists(out):
            sys.exit(f"refusing to overwrite {out}")
        torch.save({"state": m.state_dict(), "mu": mu, "sd": sd, "keep": keep, "hidden": a.hidden}, out)
        print("saved", out)


if __name__ == "__main__":
    main()
