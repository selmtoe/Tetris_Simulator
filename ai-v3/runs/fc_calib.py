"""Forecast calibration from drill V3_FCLOG output (<out>.csv.fc).
For each logged stacking move and window H: new = garbage that actually reached us in (now, now+H] beyond what was
already visible (pending + incoming) at that move; pred = forecaster's lines in the window. Rows whose window runs
past the episode end are skipped."""
import sys, collections
R = collections.defaultdict(list); E = collections.defaultdict(list); T = {}
for l in open(sys.argv[1]):
    f = l.strip().split(",")
    if f[0] == "R": R[int(f[1])].append(list(map(int, f[2:])))
    elif f[0] == "E": E[int(f[1])].append((int(f[2]), int(f[3])))
    elif f[0] == "T": T[int(f[1])] = int(f[2])
HS = [1000, 1500, 2000, 2500]
st = collections.defaultdict(lambda: [0, 0.0, 0.0, 0, 0.0, 0, 0.0])  # n, abs err, bias, spikes, zero-pred abs err, over, actual sum
for seed, rows in R.items():
    te = T.get(seed, 0)
    for r in rows:
        now, n = r[0], r[1]; known = r[2:6]; pred = r[6:10]
        for i, h in enumerate(HS):
            if now + h > te: continue
            tot = sum(l for c, l in E[seed] if now < c <= now + h)
            # known[i] includes pending (already confirmed) + incoming confirming within the window
            pend_now = known[0] - sum(l for c, l in E[seed] if now < c <= now + 1000)
            new = max(0, pend_now + tot - known[i])
            s = st[(n, h)]
            s[0] += 1; s[1] += abs(pred[i] - new); s[2] += pred[i] - new; s[3] += (new - pred[i] >= 4); s[4] += new; s[5] += (pred[i] - new >= 4); s[6] += new
for (n, h), s in sorted(st.items()):
    c = s[0]
    print(f"nodes {n:3d}k  H {h}ms  rows {c:5d}  actual_new {s[6] / c:5.2f}  MAE {s[1] / c:5.2f}  bias {s[2] / c:+5.2f}  miss>=4 {s[3] / c:5.1%}  false>=4 {s[5] / c:5.1%}  | predict-0 MAE {s[4] / c:5.2f}")
