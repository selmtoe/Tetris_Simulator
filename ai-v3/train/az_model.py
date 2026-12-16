"""Chooser net for the AlphaZero-style switch (AZ-PREP-TASKS P3-3). Same maths as core/src/vnet.rs.

Layout sizes come from the Rust encoder: `run/azcheck layout > models/az/layout.json` (single source of truth).
  python train/az_model.py selftest   -> models/az/selftest.az (random weights) + models/az/selftest.io (inputs and
                                         PyTorch outputs); `azcheck check` compares the Rust net against them.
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
    def __init__(self, L, c1=32, c2=32, hs=256, hc=128, hj=128, naux=4):
        super().__init__()
        self.L = L
        self.sizes = dict(c1=c1, c2=c2, hs=hs, hc=hc, hj=hj, naux=naux)
        cols, col_in = L["COLS"], L["ROWS"] + L["COL_FEATS"]
        self.conv1 = nn.Conv1d(col_in, c1, 3, padding=1)
        self.conv2 = nn.Conv1d(c1, c2, 3, padding=1)
        tr = c2 * cols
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
        # plane [N, ROWS*COLS] row-major (y*10+x) -> channels = rows; colsum [N, COLS*3] (x*3+k) -> 3 channels
        L = self.L
        n = plane.shape[0]
        x = torch.cat([plane.view(n, L["ROWS"], L["COLS"]),
                       colsum.view(n, L["COLS"], L["COL_FEATS"]).transpose(1, 2)], 1)
        x = F.relu(self.conv1(x))
        x = F.relu(self.conv2(x))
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

    def export(self, path):
        L, s = self.L, self.sizes
        with open(path, "wb") as f:
            f.write(b"V3AZ")
            for x in [1, L["ENCODE_VERSION"], L["STATE"], L["CAND"], s["c1"], s["c2"], s["hs"], s["hc"], s["hj"], s["naux"]]:
                f.write(struct.pack("<I", x))
            for m in [self.conv1, self.conv2, self.state, self.cand, self.joint, self.wdl, self.aux, self.pol]:
                for t in [m.weight, m.bias]:
                    f.write(t.detach().cpu().float().contiguous().numpy().astype("<f4").tobytes())


def selftest():
    torch.manual_seed(7)
    L = load_layout()
    net = AzNet(L)
    out_dir = os.path.join(ROOT, "models", "az")
    net.export(os.path.join(out_dir, "selftest.az"))
    B, N = 3, 7
    # board-like inputs: 0/1 planes, small scalars
    st = torch.rand(B, L["STATE"])
    ca = torch.rand(N, L["CAND"])
    owner = torch.tensor([0, 0, 1, 1, 1, 2, 2])
    with torch.no_grad():
        wdl, aux, pol = net(st, ca, owner)
    with open(os.path.join(out_dir, "selftest.io"), "wb") as f:
        f.write(struct.pack("<III", B, N, net.sizes["naux"]))
        f.write(st.numpy().astype("<f4").tobytes())
        f.write(ca.numpy().astype("<f4").tobytes())
        f.write(owner.numpy().astype("<u4").tobytes())
        f.write(torch.cat([wdl, aux, pol.unsqueeze(1)], 1).numpy().astype("<f4").tobytes())
    print("selftest written", B, N)


if __name__ == "__main__":
    if sys.argv[1:] == ["selftest"]:
        selftest()
    else:
        print(__doc__)
