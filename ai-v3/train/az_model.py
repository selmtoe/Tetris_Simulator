"""Chooser net for the AlphaZero-style switch (AZ-PREP-TASKS P3-3). Same maths as core/src/vnet.rs.

Two trunk variants (selected by the weight file header; both share the same heads and input layout):
  conv1d  board columns as a length-10 sequence, per-column cell channels + column summary (version 1 files; also
          written as version 2 variant 0)
  conv2d  24x10 board plane + column summary broadcast over all rows (4 channels), 3x3 convs (stride 2 first),
          average pool (version 2 variant 1)

Layout sizes come from the Rust encoder: `run/azcheck layout > models/az/layout.json` (single source of truth).
  python train/az_model.py selftest   -> models/az/selftest.az + selftest.io (1-D) and selftest2d.az + selftest2d.io
                                         (2-D), random weights, inputs and PyTorch outputs; `azcheck check` compares
                                         the Rust net against them.
"""
import json, os, struct, sys
import torch
import torch.nn as nn
import torch.nn.functional as F

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)


def load_layout(path=os.path.join(ROOT, "models", "az", "layout.json")):
    with open(path) as f:
        return json.load(f)


class AzNet(nn.Module):
    def __init__(self, L, c1=32, c2=32, hs=256, hc=128, hj=128, naux=4,
                 variant="conv1d", channels=(16, 16, 16), strides=None, pool=(6, 5)):
        super().__init__()
        if variant not in ("conv1d", "conv2d"):
            raise ValueError(f"unknown variant {variant!r}")
        self.L = L
        self.variant = variant
        self.sizes = dict(c1=c1, c2=c2, hs=hs, hc=hc, hj=hj, naux=naux)
        cols, col_in = L["COLS"], L["ROWS"] + L["COL_FEATS"]
        if variant == "conv1d":
            self.channels = None
            self.pool = None
            self.conv1 = nn.Conv1d(col_in, c1, 3, padding=1)
            self.conv2 = nn.Conv1d(c1, c2, 3, padding=1)
            tr = c2 * cols
        else:
            self.channels = tuple(int(c) for c in channels)
            if strides is None:
                strides = (2,) + (1,) * (len(self.channels) - 1)  # stride 2 first keeps the 2-D trunk cheap
            self.strides = tuple(int(s) for s in strides)
            self.pool = tuple(int(p) for p in pool)
            if not self.channels:
                raise ValueError("conv2d needs at least one layer")
            if len(self.strides) != len(self.channels) or any(s not in (1, 2) for s in self.strides):
                raise ValueError(f"bad strides {self.strides} for {len(self.channels)} layers")
            h, w = L["ROWS"], L["COLS"]
            for s in self.strides:
                h, w = (h - 1) // s + 1, (w - 1) // s + 1
            ph, pw = self.pool
            if ph <= 0 or pw <= 0 or ph > h or pw > w or h % ph or w % pw:
                raise ValueError(f"bad pool {self.pool} for {h}x{w}")
            self.out_h, self.out_w = h, w
            self.convs = nn.ModuleList()
            ic = 1 + L["COL_FEATS"]  # board plane + 3 column-summary channels broadcast over rows
            for c, s in zip(self.channels, self.strides):
                self.convs.append(nn.Conv2d(ic, c, 3, padding=1, stride=s))
                ic = c
            tr = self.channels[-1] * ph * pw
        side_scalars = L["SIDE"] - L["PLANE"] - L["COLSUM"]
        state_rest = L["STATE"] - 2 * L["SIDE"]
        self.cand_pre = L["CAND_MODES"] + 1 + 1 + 5 + 1
        self.cand_post = L["CAND"] - self.cand_pre - L["PLANE"] - L["COLSUM"]
        self.state = nn.Linear(2 * tr + 2 * side_scalars + state_rest, hs)
        self.cand = nn.Linear(tr + self.cand_pre + self.cand_post, hc)
        self.joint = nn.Linear(hs + hc, hj)
        self.wdl = nn.Linear(hj, 3)
        self.aux = nn.Linear(hj, naux)
        self.pol = nn.Linear(hj, 1)

    def trunk(self, plane, colsum):
        # plane [N, ROWS*COLS] row-major (y*10+x); colsum [N, COLS*3] (x*3+k)
        L = self.L
        n = plane.shape[0]
        if self.variant == "conv1d":
            # channels = rows; colsum -> 3 channels
            x = torch.cat([plane.view(n, L["ROWS"], L["COLS"]),
                           colsum.view(n, L["COLS"], L["COL_FEATS"]).transpose(1, 2)], 1)
            x = F.relu(self.conv1(x))
            x = F.relu(self.conv2(x))
            return x.flatten(1)
        rows, cols = L["ROWS"], L["COLS"]
        x = plane.view(n, 1, rows, cols)
        cs = colsum.view(n, cols, L["COL_FEATS"]).transpose(1, 2).unsqueeze(2).expand(n, L["COL_FEATS"], rows, cols)
        x = torch.cat([x, cs], 1)
        for conv in self.convs:
            x = F.relu(conv(x))
        ph, pw = self.pool
        x = F.avg_pool2d(x, kernel_size=(self.out_h // ph, self.out_w // pw))
        return x.flatten(1)

    def state_features(self, st):
        L = self.L
        P, C, S = L["PLANE"], L["COLSUM"], L["SIDE"]
        parts = [self.trunk(st[:, k * S:k * S + P], st[:, k * S + P:k * S + P + C]) for k in range(2)]
        parts += [st[:, k * S + P + C:(k + 1) * S] for k in range(2)]
        parts.append(st[:, 2 * S:])
        return F.relu(self.state(torch.cat(parts, 1)))

    def cand_out(self, hs, ca):
        """hs [N, hs] (state features repeated per candidate), ca [N, CAND] -> wdl logits, aux, policy logit"""
        L = self.L
        P, C = L["PLANE"], L["COLSUM"]
        a = self.cand_pre
        t = self.trunk(ca[:, a:a + P], ca[:, a + P:a + P + C])
        h = F.relu(self.cand(torch.cat([t, ca[:, :a], ca[:, L["CAND"] - self.cand_post:]], 1)))
        j = F.relu(self.joint(torch.cat([hs, h], 1)))
        return self.wdl(j), self.aux(j), self.pol(j).squeeze(1)

    def forward(self, st, ca, owner):
        """st [B, STATE]; ca [N, CAND]; owner [N] = index of the position each candidate belongs to"""
        hs = self.state_features(st)
        return self.cand_out(hs[owner], ca)

    def export(self, path, version=None):
        L, s = self.L, self.sizes
        if version is None:
            version = 1 if self.variant == "conv1d" else 2
        if version not in (1, 2) or (version == 1 and self.variant != "conv1d"):
            raise ValueError(f"cannot export {self.variant} as weight file version {version}")
        with open(path, "wb") as f:
            f.write(b"V3AZ")
            if version == 1:
                for x in [1, L["ENCODE_VERSION"], L["STATE"], L["CAND"], s["c1"], s["c2"], s["hs"], s["hc"], s["hj"], s["naux"]]:
                    f.write(struct.pack("<I", x))
                mods = [self.conv1, self.conv2, self.state, self.cand, self.joint, self.wdl, self.aux, self.pol]
            else:
                for x in [2, L["ENCODE_VERSION"], L["STATE"], L["CAND"], s["hs"], s["hc"], s["hj"], s["naux"]]:
                    f.write(struct.pack("<I", x))
                if self.variant == "conv1d":
                    f.write(struct.pack("<III", 0, s["c1"], s["c2"]))
                    mods = [self.conv1, self.conv2, self.state, self.cand, self.joint, self.wdl, self.aux, self.pol]
                else:
                    f.write(struct.pack("<II", 1, len(self.channels)))
                    f.write(struct.pack("<" + "I" * len(self.channels), *self.channels))
                    f.write(struct.pack("<" + "I" * len(self.strides), *self.strides))
                    f.write(struct.pack("<II", *self.pool))
                    mods = list(self.convs) + [self.state, self.cand, self.joint, self.wdl, self.aux, self.pol]
            for m in mods:
                for t in [m.weight, m.bias]:
                    f.write(t.detach().cpu().float().contiguous().numpy().astype("<f4").tobytes())


def _selftest_case(L, net, out_dir, name, seed):
    B, N = 3, 7
    g = torch.Generator().manual_seed(seed)
    # random board-like inputs: 0/1 planes, small scalars
    st = torch.rand(B, L["STATE"], generator=g)
    ca = torch.rand(N, L["CAND"], generator=g)
    owner = torch.tensor([0, 0, 1, 1, 1, 2, 2])
    with torch.no_grad():
        wdl, aux, pol = net(st, ca, owner)
    net.export(os.path.join(out_dir, f"{name}.az"))
    with open(os.path.join(out_dir, f"{name}.io"), "wb") as f:
        f.write(struct.pack("<III", B, N, net.sizes["naux"]))
        f.write(st.numpy().astype("<f4").tobytes())
        f.write(ca.numpy().astype("<f4").tobytes())
        f.write(owner.numpy().astype("<u4").tobytes())
        f.write(torch.cat([wdl, aux, pol.unsqueeze(1)], 1).numpy().astype("<f4").tobytes())


def selftest():
    L = load_layout()
    out_dir = os.path.join(ROOT, "models", "az")
    os.makedirs(out_dir, exist_ok=True)
    torch.manual_seed(7)
    net1 = AzNet(L)
    _selftest_case(L, net1, out_dir, "selftest", 11)
    torch.manual_seed(8)
    net2 = AzNet(L, variant="conv2d")
    _selftest_case(L, net2, out_dir, "selftest2d", 12)
    print("selftest written", 3, 7, "(1-D and 2-D)")


if __name__ == "__main__":
    if sys.argv[1:] == ["selftest"]:
        selftest()
    else:
        print(__doc__)
