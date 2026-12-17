"""Train the AZ chooser net on actor .azd files (AZ-PREP-TASKS P3-3).

Loads `data/az/*.azd` through `az_data.py`, runs WDL (cross entropy over win/draw/loss) + auxiliary (MSE on
[died20, attack_diff30 / 10, max_ren60 / 10]) + policy (softmax over the candidates of one position against the
search-value softmax target) losses on CPU, and exports the weights in the `core/src/vnet.rs` format. As in
`vnet.rs`, WDL and auxiliary outputs are produced per candidate (joint state+candidate features), so every candidate
row of a position is trained on that position's outcome/auxiliary labels. The exported file's PyTorch outputs are also
written to an `.io` file so `azcheck check <net.az> <net.io>` verifies Rust == PyTorch.

Usage:
  python train/az_train.py --data data/az/run1 --out models/az/run1.az [--steps 50] [--batch 8] [--lr 1e-3]
                           [--io models/az/run1.io] [--layout models/az/layout.json] [--include-invalid]
"""
import argparse
import os
import struct
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)
import numpy as np
import torch
import torch.nn.functional as F

import az_data
from az_model import AzNet, ROOT, load_layout


def make_batch(ds, cum, idx):
    """Indices of candidate rows for the sampled positions, plus local owner indices."""
    rows, owner = [], []
    for b, p in enumerate(idx):
        a, e = cum[p], cum[p + 1]
        rows.extend(range(a, e))
        owner.extend([b] * (e - a))
    return np.asarray(rows, dtype=np.int64), np.asarray(owner, dtype=np.int64)


def write_io(net, ds, cum, path, max_pos=4):
    """Write PyTorch outputs for a deterministic sample of positions in azcheck's .io format."""
    n = len(ds["state"])
    pos = np.arange(min(max_pos, n), dtype=np.int64)
    rows, owner = make_batch(ds, cum, pos)
    st = torch.from_numpy(np.ascontiguousarray(ds["state"][pos], dtype=np.float32))
    ca = torch.from_numpy(np.ascontiguousarray(ds["cands"][rows], dtype=np.float32))
    ow = torch.from_numpy(owner.astype(np.int64))
    net.eval()
    with torch.no_grad():
        wdl, aux, pol = net(st, ca, ow)
        want = torch.cat([wdl, aux, pol.unsqueeze(1)], 1).cpu().float().contiguous().numpy().astype("<f4")
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as f:
        f.write(struct.pack("<III", len(pos), len(rows), net.sizes["naux"]))
        f.write(st.cpu().float().contiguous().numpy().astype("<f4").tobytes())
        f.write(ca.cpu().float().contiguous().numpy().astype("<f4").tobytes())
        f.write(owner.astype("<u4").tobytes())
        f.write(want.tobytes())
    return len(pos), len(rows)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", nargs="+", required=True, help="azd files, directories or globs")
    ap.add_argument("--out", required=True, help="exported weights (.az)")
    ap.add_argument("--steps", type=int, default=50)
    ap.add_argument("--batch", type=int, default=8)
    ap.add_argument("--lr", type=float, default=1e-3)
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--layout", default=os.path.join(ROOT, "models", "az", "layout.json"))
    ap.add_argument("--io", default=None, help="PyTorch-vs-Rust check file (default: <out>.io)")
    ap.add_argument("--include-invalid", action="store_true", help="also train on positions without outcome labels")
    ap.add_argument("--c1", type=int, default=32)
    ap.add_argument("--c2", type=int, default=32)
    ap.add_argument("--hs", type=int, default=256)
    ap.add_argument("--hc", type=int, default=128)
    ap.add_argument("--hj", type=int, default=128)
    ap.add_argument("--wdl-weight", type=float, default=1.0)
    ap.add_argument("--aux-weight", type=float, default=1.0)
    ap.add_argument("--pol-weight", type=float, default=1.0)
    a = ap.parse_args()
    if not os.path.exists(a.layout):
        raise SystemExit(f"layout file missing: {a.layout}; run `azcheck layout > {a.layout}`")
    L = load_layout(a.layout)
    ds = az_data.load(a.data, valid_only=not a.include_invalid)
    hdr = ds["header"]
    if hdr["encode_version"] != L["ENCODE_VERSION"]:
        raise SystemExit(f"data ENCODE_VERSION {hdr['encode_version']} != layout {L['ENCODE_VERSION']}")
    if (hdr["state_size"], hdr["cand_size"]) != (L["STATE"], L["CAND"]):
        raise SystemExit(f"data sizes {hdr['state_size']}/{hdr['cand_size']} != layout {L['STATE']}/{L['CAND']}")
    N = len(ds["state"])
    if N == 0:
        raise SystemExit("no usable records (check flags/label valid, or pass --include-invalid)")
    if hdr["n_aux"] != 3:
        raise SystemExit(f"this trainer expects 3 auxiliary labels, data has {hdr['n_aux']}")
    naux = hdr["n_aux"]
    cum = np.concatenate([[0], np.cumsum(ds["n_cands"])]).astype(np.int64)
    assert cum[-1] == len(ds["cands"])
    print(f"positions {N} candidate rows {len(ds['cands'])} files {len(ds['paths'])} "
          f"valid share {np.mean((ds['flags'] & az_data.FLAG_LABEL_VALID) != 0):.2f} "
          f"results W/D/L {np.mean(ds['result'] > 0):.2f}/{np.mean(ds['result'] == 0):.2f}/{np.mean(ds['result'] < 0):.2f}")

    torch.manual_seed(a.seed); np.random.seed(a.seed)
    torch.set_num_threads(min(4, os.cpu_count() or 1))
    net = AzNet(L, c1=a.c1, c2=a.c2, hs=a.hs, hc=a.hc, hj=a.hj, naux=naux)
    opt = torch.optim.Adam(net.parameters(), lr=a.lr)

    # targets
    res = ds["result"]
    cls = torch.tensor(np.where(res > 0, 0, np.where(res < 0, 2, 1)), dtype=torch.long)
    aux_t = np.stack([ds["aux"][:, 0], ds["aux"][:, 1] / 10.0, ds["aux"][:, 2] / 10.0], 1).astype(np.float32)
    aux_t = torch.tensor(aux_t)
    policy_np = ds["policy"].astype(np.float32)

    rng = np.random.default_rng(a.seed)
    t0 = time.time()
    net.train()
    last = None
    for step in range(a.steps):
        idx = rng.integers(0, N, size=min(a.batch, N))
        rows, owner = make_batch(ds, cum, idx)
        st = torch.from_numpy(np.ascontiguousarray(ds["state"][idx], dtype=np.float32))
        ca = torch.from_numpy(np.ascontiguousarray(ds["cands"][rows], dtype=np.float32))
        ow = torch.from_numpy(owner)
        wdl, aux, pol = net(st, ca, ow)
        # vnet gives one WDL/aux prediction per candidate (joint state+candidate features): train every candidate
        # of the position on that position's outcome/aux labels.
        l_wdl = F.cross_entropy(wdl, cls[idx][ow])
        l_aux = F.mse_loss(aux, aux_t[idx][ow])
        pt = torch.from_numpy(policy_np[rows])
        l_pol = 0.0
        for b in range(len(idx)):
            m = ow == b
            logp = F.log_softmax(pol[m], dim=0)
            l_pol = l_pol - (pt[m] * logp).sum()
        l_pol = l_pol / len(idx)
        loss = a.wdl_weight * l_wdl + a.aux_weight * l_aux + a.pol_weight * l_pol
        opt.zero_grad()
        loss.backward()
        opt.step()
        last = (float(l_wdl.detach()), float(l_aux.detach()), float(l_pol.detach()), float(loss.detach()))
        if step == 0 or (step + 1) % 10 == 0 or step + 1 == a.steps:
            print(f"step {step + 1}/{a.steps} wdl {last[0]:.4f} aux {last[1]:.4f} pol {last[2]:.4f} total {last[3]:.4f} "
                  f"({time.time() - t0:.2f}s)")
    os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
    net.eval()
    net.export(a.out)
    io_path = a.io or (a.out[:-3] + ".io" if a.out.endswith(".az") else a.out + ".io")
    bp, bn = write_io(net, ds, cum, io_path)
    print(f"exported {a.out} (c1={a.c1} c2={a.c2} hs={a.hs} hc={a.hc} hj={a.hj} naux={naux}); "
          f"check io {io_path} ({bp} positions, {bn} candidates) in {time.time() - t0:.1f}s")
    print(f"run: azcheck check {a.out} {io_path}")


if __name__ == "__main__":
    main()
