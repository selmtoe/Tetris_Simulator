"""Dueling V/Q chooser net for the AlphaZero-style switch (AZ weight file version 3).

This file implements the Python side of the P1/P2 binary specification exactly:
  * weight files: magic b"V3AZ", FILE_VERSION = 3, little-endian u32 header and f32 tensors in the
    order trunk, state, v_wdl, v_aux, cand, joint, dq_wdl, pol.
  * two trunk variants: conv1d (variant 0) and conv2d (variant 1, the default).
  * Dueling heads: V(s) = (v_wdl, v_aux) is computed once per position from state features; the
    candidate branch produces advantages dq_wdl(j) and logits pol(j), with Q(s,a) = V(s) + dq(s,a).
  * .io files for `azcheck check`: header `<IIII` = (3, B, N, naux), then st, ca, owner,
    want_state = cat([v_wdl, v_aux], 1), want_cand = cat([q_wdl, pol.unsqueeze(1)], 1).

`python train/az_model.py selftest [out_dir]` writes selftest.az/.io (conv1d v3) and
selftest2d.az/.io (conv2d v3), with B=4 positions including one position with zero candidates.
"""
import json
import os
import struct
import sys

import torch
import torch.nn as nn
import torch.nn.functional as F

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)

MAGIC = b"V3AZ"
FILE_VERSION = 3
VARIANT_CONV1D = 0
VARIANT_CONV2D = 1


def load_layout(path=os.path.join(ROOT, "models", "az", "layout.json")):
    with open(path) as f:
        return json.load(f)


def _apply_bn(bn, x):
    """Apply a BatchNorm module safely.

    PyTorch's BatchNorm1d training path crashes when the batch dimension is <= 1 (small/tail
    batches or a single-candidate batch).  In that case use the running statistics instead
    (training=False, momentum=0.0), which is exact for inference and leaves the running
    stats untouched.
    """
    if isinstance(bn, nn.BatchNorm1d) and bn.training and x.shape[0] <= 1:
        return F.batch_norm(x, bn.running_mean, bn.running_var, bn.weight, bn.bias,
                            training=False, momentum=0.0, eps=bn.eps)
    return bn(x)


def fold_bn(weight, bias, bn):
    """Exact algebraic BatchNorm folding into Conv/Linear affine parameters.

    Returns (folded_weight, folded_bias) as little-endian float32 numpy arrays, computed
    with float64 intermediates for accuracy.
    """
    w = weight.detach().cpu().double()
    b = bias.detach().cpu().double()
    mean = bn.running_mean.detach().cpu().double()
    var = bn.running_var.detach().cpu().double()
    gamma = bn.weight.detach().cpu().double()
    beta = bn.bias.detach().cpu().double()
    scale = gamma / torch.sqrt(var + float(bn.eps))
    scale_view = scale.reshape((-1,) + (1,) * (w.ndim - 1))
    w_fold = w * scale_view
    b_fold = (b - mean) * scale + beta
    return (w_fold.float().contiguous().numpy().astype("<f4"),
            b_fold.float().contiguous().numpy().astype("<f4"))


class AzNet(nn.Module):
    """Dueling state-value / candidate-advantage network (weight format version 3)."""

    def __init__(self, L, c1=24, c2=24, hs=128, hc=64, hj=64, naux=3,
                 variant="conv2d", channels=(16, 24, 16), strides=(2, 1, 1), pool=(4, 5), dropout=0.0,
                 bn=False):
        super().__init__()
        # training-only dropout after the state / candidate / joint hidden layers (Neon check 2b); inference and the
        # exported .az are unaffected
        self.dropout = float(dropout)
        # optional BatchNorm before the hidden ReLUs; folded into the exported v3 weights
        self.bn = bool(bn)
        if variant not in ("conv1d", "conv2d"):
            raise ValueError(f"unknown variant {variant!r}")
        self.L = L
        self.variant = variant
        self.c1 = int(c1)
        self.c2 = int(c2)
        self.sizes = dict(c1=self.c1, c2=self.c2, hs=int(hs), hc=int(hc), hj=int(hj), naux=int(naux))
        hs, hc, hj, naux = self.sizes["hs"], self.sizes["hc"], self.sizes["hj"], self.sizes["naux"]

        rows, cols = L["ROWS"], L["COLS"]
        col_in = rows + L["COL_FEATS"]
        if variant == "conv1d":
            self.channels = None
            self.strides = None
            self.pool = None
            self.conv1 = nn.Conv1d(col_in, self.c1, 3, padding=1)
            self.conv2 = nn.Conv1d(self.c1, self.c2, 3, padding=1)
            if self.bn:
                self.bn_conv1 = nn.BatchNorm1d(self.c1)
                self.bn_conv2 = nn.BatchNorm1d(self.c2)
            tr = self.c2 * cols
        else:
            self.channels = tuple(int(c) for c in channels)
            if strides is None:
                strides = (2,) + (1,) * (len(self.channels) - 1)
            self.strides = tuple(int(s) for s in strides)
            self.pool = tuple(int(p) for p in pool)
            if not self.channels:
                raise ValueError("conv2d needs at least one layer")
            if len(self.strides) != len(self.channels) or any(s not in (1, 2) for s in self.strides):
                raise ValueError(f"bad strides {self.strides} for {len(self.channels)} layers")
            if any(c <= 0 for c in self.channels):
                raise ValueError(f"bad conv2d channels {self.channels}")
            h, w = rows, cols
            for s in self.strides:
                h, w = (h - 1) // s + 1, (w - 1) // s + 1
            ph, pw = self.pool
            if ph <= 0 or pw <= 0 or ph > h or pw > w or h % ph or w % pw:
                raise ValueError(f"bad pool {self.pool} for {h}x{w}")
            self.out_h, self.out_w = h, w
            self.convs = nn.ModuleList()
            ic = 1 + L["COL_FEATS"]  # board plane + column summary channels broadcast over rows
            for c, s in zip(self.channels, self.strides):
                self.convs.append(nn.Conv2d(ic, c, 3, padding=1, stride=s))
                ic = c
            if self.bn:
                self.conv_bns = nn.ModuleList([nn.BatchNorm2d(c) for c in self.channels])
            tr = self.channels[-1] * ph * pw

        self.tr = int(tr)
        side_scalars = L["SIDE"] - L["PLANE"] - L["COLSUM"]
        state_rest = L["STATE"] - 2 * L["SIDE"]
        self.cand_pre = L["CAND_MODES"] + 1 + 1 + 5 + 1
        self.cand_post = L["CAND"] - self.cand_pre - L["PLANE"] - L["COLSUM"]
        if self.cand_post < 0:
            raise ValueError("layout CAND too small for candidate pre features")

        self.state = nn.Linear(2 * tr + 2 * side_scalars + state_rest, hs)
        self.v_wdl = nn.Linear(hs, 3)
        self.v_aux = nn.Linear(hs, naux)
        self.cand = nn.Linear(tr + self.cand_pre + self.cand_post, hc)
        self.joint = nn.Linear(hs + hc, hj)
        self.dq_wdl = nn.Linear(hj, 3)
        self.pol = nn.Linear(hj, 1)
        if self.bn:
            # Only hidden layers (strictly before ReLU); output heads never get BatchNorm.
            self.bn_state = nn.BatchNorm1d(hs)
            self.bn_cand = nn.BatchNorm1d(hc)
            self.bn_joint = nn.BatchNorm1d(hj)

        # Small advantage head: initial Q(s, a) ~= V(s) for every candidate.
        nn.init.normal_(self.dq_wdl.weight, std=0.01)
        nn.init.zeros_(self.dq_wdl.bias)

    # ------------------------------------------------------------------ trunk / heads
    def trunk(self, plane, colsum):
        """plane [N, ROWS*COLS], colsum [N, COLS*COL_FEATS] -> [N, tr] features."""
        L = self.L
        n = plane.shape[0]
        if self.variant == "conv1d":
            x = torch.cat([plane.view(n, L["ROWS"], L["COLS"]),
                           colsum.view(n, L["COLS"], L["COL_FEATS"]).transpose(1, 2)], 1)
            if self.bn:
                x = F.relu(_apply_bn(self.bn_conv1, self.conv1(x)))
                x = F.relu(_apply_bn(self.bn_conv2, self.conv2(x)))
            else:
                x = F.relu(self.conv1(x))
                x = F.relu(self.conv2(x))
            return x.flatten(1)
        rows, cols = L["ROWS"], L["COLS"]
        x = plane.view(n, 1, rows, cols)
        cs = colsum.view(n, cols, L["COL_FEATS"]).transpose(1, 2).unsqueeze(2).expand(
            n, L["COL_FEATS"], rows, cols)
        x = torch.cat([x, cs], 1)
        if self.bn:
            for conv, conv_bn in zip(self.convs, self.conv_bns):
                x = F.relu(_apply_bn(conv_bn, conv(x)))
        else:
            for conv in self.convs:
                x = F.relu(conv(x))
        ph, pw = self.pool
        x = F.avg_pool2d(x, kernel_size=(self.out_h // ph, self.out_w // pw))
        return x.flatten(1)

    def _state_input(self, st):
        L = self.L
        P, C, S = L["PLANE"], L["COLSUM"], L["SIDE"]
        parts = [self.trunk(st[:, k * S:k * S + P],
                            st[:, k * S + P:k * S + P + C]) for k in range(2)]
        parts += [st[:, k * S + P + C:(k + 1) * S] for k in range(2)]
        parts.append(st[:, 2 * S:])
        return torch.cat(parts, 1)

    def eval_state(self, st):
        """st [B, STATE] -> (hs [B, hs], v_wdl [B, 3], v_aux [B, naux])."""
        if st.shape[0] == 0:
            dev, dt = st.device, self.state.weight.dtype
            hs = torch.zeros((0, self.sizes["hs"]), dtype=dt, device=dev)
            v_wdl = torch.zeros((0, 3), dtype=dt, device=dev)
            v_aux = torch.zeros((0, self.sizes["naux"]), dtype=dt, device=dev)
            return hs, v_wdl, v_aux
        inp = self._state_input(st)
        if self.bn:
            hs = F.relu(_apply_bn(self.bn_state, self.state(inp)))
        else:
            hs = F.relu(self.state(inp))
        if self.dropout > 0.0:
            hs = F.dropout(hs, p=self.dropout, training=self.training)
        v_wdl = self.v_wdl(hs)
        v_aux = self.v_aux(hs)
        return hs, v_wdl, v_aux

    def cand_out(self, hs_rep, v_wdl_rep, ca, detach_v=False):
        """Candidate branch: (hs_rep, v_wdl_rep repeated per row, ca [N, CAND]) -> (q_wdl, pol)."""
        n = ca.shape[0]
        if n == 0:
            dev, dt = hs_rep.device, hs_rep.dtype
            q_wdl = torch.zeros((0, 3), dtype=dt, device=dev)
            pol = torch.zeros((0,), dtype=dt, device=dev)
            return q_wdl, pol
        L = self.L
        P, C = L["PLANE"], L["COLSUM"]
        a = self.cand_pre
        t = self.trunk(ca[:, a:a + P], ca[:, a + P:a + P + C])
        if self.bn:
            h = F.relu(_apply_bn(self.bn_cand,
                                 self.cand(torch.cat([t, ca[:, :a], ca[:, L["CAND"] - self.cand_post:]], 1))))
        else:
            h = F.relu(self.cand(torch.cat([t, ca[:, :a], ca[:, L["CAND"] - self.cand_post:]], 1)))
        if self.dropout > 0.0:
            h = F.dropout(h, p=self.dropout, training=self.training)
        if self.bn:
            j = F.relu(_apply_bn(self.bn_joint, self.joint(torch.cat([hs_rep, h], 1))))
        else:
            j = F.relu(self.joint(torch.cat([hs_rep, h], 1)))
        if self.dropout > 0.0:
            j = F.dropout(j, p=self.dropout, training=self.training)
        v = v_wdl_rep.detach() if detach_v else v_wdl_rep
        q_wdl = v + self.dq_wdl(j)
        pol = self.pol(j).squeeze(-1)
        return q_wdl, pol

    def forward(self, st, ca, owner, detach_v=False):
        """st [B, STATE], ca [N, CAND], owner [N] local position -> (v_wdl, v_aux, q_wdl, pol)."""
        hs, v_wdl, v_aux = self.eval_state(st)
        if ca.shape[0] == 0:
            q_wdl = v_wdl.new_zeros((0, 3))
            pol = v_wdl.new_zeros((0,))
            return v_wdl, v_aux, q_wdl, pol
        owner = torch.as_tensor(owner, dtype=torch.long, device=st.device)
        q_wdl, pol = self.cand_out(hs[owner], v_wdl[owner], ca, detach_v=detach_v)
        return v_wdl, v_aux, q_wdl, pol

    # ------------------------------------------------------------------ v3 export
    def export(self, path, version=None):
        L, s = self.L, self.sizes
        if version is None:
            version = FILE_VERSION
        if version != FILE_VERSION:
            raise ValueError(f"cannot export as weight file version {version}; only {FILE_VERSION} is supported")
        variant_id = VARIANT_CONV1D if self.variant == "conv1d" else VARIANT_CONV2D
        parent = os.path.dirname(os.path.abspath(path))
        if parent:
            os.makedirs(parent, exist_ok=True)
        with open(path, "wb") as f:
            f.write(MAGIC)
            f.write(struct.pack("<9I", FILE_VERSION, L["ENCODE_VERSION"], L["STATE"], L["CAND"],
                                s["hs"], s["hc"], s["hj"], s["naux"], variant_id))
            if self.variant == "conv1d":
                f.write(struct.pack("<2I", self.c1, self.c2))
                if self.bn:
                    mods = [(self.conv1, self.bn_conv1), (self.conv2, self.bn_conv2),
                            (self.state, self.bn_state), (self.v_wdl, None), (self.v_aux, None),
                            (self.cand, self.bn_cand), (self.joint, self.bn_joint),
                            (self.dq_wdl, None), (self.pol, None)]
                else:
                    mods = [(self.conv1, None), (self.conv2, None), (self.state, None),
                            (self.v_wdl, None), (self.v_aux, None), (self.cand, None),
                            (self.joint, None), (self.dq_wdl, None), (self.pol, None)]
            else:
                nconv = len(self.channels)
                f.write(struct.pack("<I", nconv))
                f.write(struct.pack("<" + "I" * nconv, *self.channels))
                f.write(struct.pack("<" + "I" * nconv, *self.strides))
                f.write(struct.pack("<2I", *self.pool))
                if self.bn:
                    conv_mods = list(zip(list(self.convs), list(self.conv_bns)))
                    mods = conv_mods + [(self.state, self.bn_state), (self.v_wdl, None),
                                        (self.v_aux, None), (self.cand, self.bn_cand),
                                        (self.joint, self.bn_joint), (self.dq_wdl, None),
                                        (self.pol, None)]
                else:
                    mods = [(m, None) for m in list(self.convs) + [
                        self.state, self.v_wdl, self.v_aux, self.cand, self.joint,
                        self.dq_wdl, self.pol]]
            for m, bn in mods:
                if bn is None:
                    w_np = m.weight.detach().cpu().float().contiguous().numpy().astype("<f4")
                    b_np = m.bias.detach().cpu().float().contiguous().numpy().astype("<f4")
                else:
                    # Fold BatchNorm into the affine parameters so the exported file is plain v3.
                    w_np, b_np = fold_bn(m.weight, m.bias, bn)
                f.write(w_np.tobytes())
                f.write(b_np.tobytes())


# ---------------------------------------------------------------------- .io files
def _tensor_to_np(t, dtype):
    return t.detach().cpu().to(dtype=torch.float32).contiguous().numpy().astype("<f4")


def write_io(net, st, ca, owner, path):
    """Run `net` on (st, ca, owner) and write the azcheck .io format (version 3).

    Header `<IIII`: (3, B, N, naux), then st (B*STATE f4), ca (N*CAND f4), owner (N u4),
    want_state (B*(3+naux) f4 = cat([v_wdl, v_aux], 1)),
    want_cand (N*4 f4 = cat([q_wdl, pol.unsqueeze(1)], 1)).
    Returns (B, N).
    """
    dev = next(net.parameters()).device
    st_t = torch.as_tensor(st, dtype=torch.float32, device=dev)
    ca_t = torch.as_tensor(ca, dtype=torch.float32, device=dev)
    owner_t = torch.as_tensor(owner, dtype=torch.int64, device=dev)
    net.eval()
    with torch.no_grad():
        v_wdl, v_aux, q_wdl, pol = net(st_t, ca_t, owner_t, detach_v=False)
        want_state = torch.cat([v_wdl, v_aux], 1)
        want_cand = torch.cat([q_wdl, pol.unsqueeze(1)], 1)
    B, N = int(st_t.shape[0]), int(ca_t.shape[0])
    naux = net.sizes["naux"]
    st_np = st_t.detach().cpu().float().contiguous().numpy().astype("<f4")
    ca_np = ca_t.detach().cpu().float().contiguous().numpy().astype("<f4")
    owner_np = owner_t.detach().cpu().numpy().astype("<u4")
    ws_np = want_state.detach().cpu().float().contiguous().numpy().astype("<f4")
    wc_np = want_cand.detach().cpu().float().contiguous().numpy().astype("<f4")
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as f:
        f.write(struct.pack("<IIII", 3, B, N, naux))
        f.write(st_np.tobytes())
        f.write(ca_np.tobytes())
        f.write(owner_np.tobytes())
        f.write(ws_np.tobytes())
        f.write(wc_np.tobytes())
    return B, N


# ---------------------------------------------------------------------- selftest
def _selftest_case(L, net, out_dir, name, seed):
    B, N = 4, 7
    g = torch.Generator().manual_seed(seed)
    st = torch.rand(B, L["STATE"], generator=g)
    ca = torch.rand(N, L["CAND"], generator=g)
    # position 2 has zero candidates
    owner = torch.tensor([0, 0, 1, 1, 1, 3, 3], dtype=torch.long)
    net.eval()
    with torch.no_grad():
        v_wdl, v_aux, q_wdl, pol = net(st, ca, owner, detach_v=False)
    az_path = os.path.join(out_dir, f"{name}.az")
    io_path = os.path.join(out_dir, f"{name}.io")
    net.export(az_path)
    write_io(net, st, ca, owner, io_path)
    return az_path, io_path, (int(v_wdl.shape[0]), int(q_wdl.shape[0]))


def selftest(out_dir=None):
    L = load_layout()
    if out_dir is None:
        out_dir = os.path.join(ROOT, "models", "az")
    os.makedirs(out_dir, exist_ok=True)
    torch.manual_seed(7)
    net1 = AzNet(L, variant="conv1d")
    _selftest_case(L, net1, out_dir, "selftest", 11)
    torch.manual_seed(8)
    net2 = AzNet(L, variant="conv2d")
    _selftest_case(L, net2, out_dir, "selftest2d", 12)
    print("selftest written", out_dir, "(conv1d selftest.az/.io and conv2d selftest2d.az/.io, B=4 N=7)")


if __name__ == "__main__":
    if len(sys.argv) >= 2 and sys.argv[1] == "selftest":
        selftest(sys.argv[2] if len(sys.argv) >= 3 else None)
    else:
        print(__doc__)
