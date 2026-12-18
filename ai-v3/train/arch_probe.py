"""arch_probe.py: 5-fold CV comparison of state-value architectures (Neon check 2d, C2-probe).

Standalone (does not touch az_model/az_train). All valid records' states are loaded once onto the GPU; each config is
trained per fold (game_id % K == fold is validation) with the V(s) WDL + aux losses of az_train (W=0, D=1, L=2;
died20 BCE masked by CENSORED_20S, attack_diff30/10 SmoothL1 masked by CENSORED_30S, max_ren60/10 SmoothL1).
Reported per fold at the best val-CE epoch, then averaged across folds.

usage: py -3.11 train/arch_probe.py --data <azd...> [--configs A,B] [--folds 5] [--epochs 10] [--out json]
"""
import argparse, json, math, os, sys, time
import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import az_data  # noqa: E402
from az_model import AzNet, load_layout  # noqa: E402

F20, F30 = az_data.FLAG_CENSORED_20S, az_data.FLAG_CENSORED_30S


# ---------------------------------------------------------------------------------------------- models
class V3Wrap(nn.Module):
    """The production AzNet (v3 file format) state head."""
    def __init__(self, L, **kw):
        super().__init__()
        self.net = AzNet(L, **kw)
    def forward(self, st):
        _, v, a = self.net.eval_state(st)
        return v, a


class Trunk2d(nn.Module):
    """conv2d trunk with optional BN, optional CoordConv-y channel, avg (+max) pooling."""
    def __init__(self, L, channels, strides, pool, bn=False, coord=False, maxpool=False):
        super().__init__()
        self.L, self.coord, self.maxpool = L, coord, maxpool
        rows, cols = L["ROWS"], L["COLS"]
        ic = 1 + L["COL_FEATS"] + (1 if coord else 0)
        self.convs, self.bns = nn.ModuleList(), nn.ModuleList()
        h, w = rows, cols
        for c, s in zip(channels, strides):
            self.convs.append(nn.Conv2d(ic, c, 3, padding=1, stride=s))
            self.bns.append(nn.BatchNorm2d(c) if bn else nn.Identity())
            ic = c
            h, w = (h - 1) // s + 1, (w - 1) // s + 1
        self.k = (h // pool[0], w // pool[1])
        self.out = ic * pool[0] * pool[1] * (2 if maxpool else 1)
        if coord:
            self.register_buffer("ycoord", (torch.arange(rows, dtype=torch.float32) / (rows - 1)).view(1, 1, rows, 1)
                                 .expand(1, 1, rows, cols).contiguous())
    def forward(self, plane, colsum):
        L = self.L; n = plane.shape[0]; rows, cols = L["ROWS"], L["COLS"]
        x = plane.view(n, 1, rows, cols)
        cs = colsum.view(n, cols, L["COL_FEATS"]).transpose(1, 2).unsqueeze(2).expand(n, L["COL_FEATS"], rows, cols)
        parts = [x, cs]
        if self.coord:
            parts.append(self.ycoord.expand(n, 1, rows, cols))
        x = torch.cat(parts, 1)
        for conv, bn in zip(self.convs, self.bns):
            x = F.relu(bn(conv(x)))
        a = F.avg_pool2d(x, self.k).flatten(1)
        if self.maxpool:
            return torch.cat([a, F.max_pool2d(x, self.k).flatten(1)], 1)
        return a


def split_state(L, st):
    P, C, S = L["PLANE"], L["COLSUM"], L["SIDE"]
    sides = [(st[:, k * S:k * S + P], st[:, k * S + P:k * S + P + C], st[:, k * S + P + C:(k + 1) * S]) for k in range(2)]
    return sides, st[:, 2 * S:]


class Plain(nn.Module):
    """trunk(me), trunk(opp), side scalars, tools/global -> 1- or 2-layer (residual) state MLP."""
    def __init__(self, L, channels, strides, pool, hs=128, bn=False, mlp2=False, dropout=0.2):
        super().__init__()
        self.L, self.mlp2, self.dropout = L, mlp2, dropout
        self.trunk = Trunk2d(L, channels, strides, pool, bn=bn)
        side_sc = L["SIDE"] - L["PLANE"] - L["COLSUM"]
        rest = L["STATE"] - 2 * L["SIDE"]
        self.l1 = nn.Linear(2 * self.trunk.out + 2 * side_sc + rest, hs)
        self.b1 = nn.BatchNorm1d(hs) if bn else nn.Identity()
        if mlp2:
            self.l2 = nn.Linear(hs, hs)
            self.b2 = nn.BatchNorm1d(hs) if bn else nn.Identity()
        self.v = nn.Linear(hs, 3); self.a = nn.Linear(hs, 3)
    def forward(self, st):
        sides, rest = split_state(self.L, st)
        x = torch.cat([self.trunk(p, c) for p, c, _ in sides] + [s for _, _, s in sides] + [rest], 1)
        h = F.relu(self.b1(self.l1(x)))
        h = F.dropout(h, self.dropout, self.training)
        if self.mlp2:
            h = h + F.relu(self.b2(self.l2(h)))
            h = F.dropout(h, self.dropout, self.training)
        return self.v(h), self.a(h)


class ScalarMLP(nn.Module):
    """Diagnostic: no 24x10 plane; colsum + side scalars + tools/global -> 2-layer MLP."""
    def __init__(self, L, hs=128, dropout=0.2):
        super().__init__()
        self.L, self.dropout = L, dropout
        side_sc = L["SIDE"] - L["PLANE"] - L["COLSUM"]
        rest = L["STATE"] - 2 * L["SIDE"]
        self.l1 = nn.Linear(2 * L["COLSUM"] + 2 * side_sc + rest, hs); self.l2 = nn.Linear(hs, hs)
        self.v = nn.Linear(hs, 3); self.a = nn.Linear(hs, 3)
    def forward(self, st):
        sides, rest = split_state(self.L, st)
        x = torch.cat([c for _, c, _ in sides] + [s for _, _, s in sides] + [rest], 1)
        h = F.dropout(F.relu(self.l1(x)), self.dropout, self.training)
        h = F.dropout(F.relu(self.l2(h)), self.dropout, self.training)
        return self.v(h), self.a(h)


class Siamese(nn.Module):
    """Shared side encoder e(side) for me/opp; state layer on [e_me, e_opp, e_me - e_opp, tools, global]."""
    def __init__(self, L, channels=(16, 24, 24, 16), strides=(1, 2, 1, 1), pool=(2, 5), he=96, hs=128, dropout=0.2):
        super().__init__()
        self.L, self.dropout = L, dropout
        self.trunk = Trunk2d(L, channels, strides, pool, bn=True, coord=True, maxpool=True)
        side_sc = L["SIDE"] - L["PLANE"] - L["COLSUM"]
        rest = L["STATE"] - 2 * L["SIDE"]
        self.enc = nn.Linear(self.trunk.out + side_sc, he); self.encb = nn.BatchNorm1d(he)
        self.l1 = nn.Linear(3 * he + rest, hs); self.b1 = nn.BatchNorm1d(hs)
        self.v = nn.Linear(hs, 3); self.a = nn.Linear(hs, 3)
    def forward(self, st):
        sides, rest = split_state(self.L, st)
        e = [F.relu(self.encb(self.enc(torch.cat([self.trunk(p, c), s], 1)))) for p, c, s in sides]
        h = F.relu(self.b1(self.l1(torch.cat([e[0], e[1], e[0] - e[1], rest], 1))))
        h = F.dropout(h, self.dropout, self.training)
        return self.v(h), self.a(h)


def make(name, L, dropout):
    A3 = dict(channels=(16, 24, 16), strides=(1, 2, 1), pool=(2, 5))
    if name == "V3_A2":
        m = V3Wrap(L, variant="conv2d", channels=(16, 24, 16), strides=(1, 2, 1), pool=(4, 5), hs=128, dropout=dropout)
    elif name == "V3_A3":
        m = V3Wrap(L, variant="conv2d", hs=128, dropout=dropout, **A3)
    elif name == "V3_A7_deep4":
        m = V3Wrap(L, variant="conv2d", channels=(16, 24, 24, 16), strides=(1, 2, 1, 1), pool=(2, 5), hs=128,
                   dropout=dropout)
    elif name == "V3_A6_conv1d":
        m = V3Wrap(L, variant="conv1d", c1=24, c2=24, hs=128, dropout=dropout)
    elif name == "V3_A3_BN_EMA":
        m = Plain(L, hs=128, bn=True, mlp2=False, dropout=dropout, **A3)
    elif name == "DIAG_scalar_mlp2":
        m = ScalarMLP(L, dropout=dropout)
    elif name == "V4_mlp2_plain":
        m = Plain(L, hs=128, bn=True, mlp2=True, dropout=dropout, **A3)
    elif name == "V4_siamese":
        m = Siamese(L, dropout=dropout)
    else:
        raise ValueError(name)
    ema = name in ("V3_A3_BN_EMA", "V4_mlp2_plain", "V4_siamese")
    return m, ema


# ---------------------------------------------------------------------------------------------- metrics
def auc(y, s):
    y = np.asarray(y, bool); s = np.asarray(s, np.float64)
    npos, nneg = int(y.sum()), int((~y).sum())
    if npos == 0 or nneg == 0:
        return float("nan")
    order = np.argsort(s, kind="mergesort"); ranks = np.empty(len(s)); ranks[order] = np.arange(1, len(s) + 1)
    # average ties
    ss = s[order]; i = 0
    while i < len(ss):
        j = i
        while j + 1 < len(ss) and ss[j + 1] == ss[i]:
            j += 1
        if j > i:
            ranks[order[i:j + 1]] = (i + j + 2) / 2.0
        i = j + 1
    return float((ranks[y].sum() - npos * (npos + 1) / 2) / (npos * nneg))


def wdl_metrics(p, cls):
    if len(cls) == 0:
        return float("nan"), float("nan")
    ce = float(-np.log(np.clip(p[np.arange(len(cls)), cls], 1e-12, 1)).mean())
    oh = np.eye(3)[cls]
    return ce, float(((p - oh) ** 2).sum(1).mean())


def corr(a, b):
    if len(a) < 3 or np.std(a) == 0 or np.std(b) == 0:
        return float("nan")
    return float(np.corrcoef(a, b)[0, 1])


def fold_metrics(p, aux_pred, cls, aux, flags, tte, prior):
    m = {}
    m["wdl_ce"], m["wdl_brier"] = wdl_metrics(p, cls)
    pc = np.tile(prior, (len(cls), 1))
    m["const_ce"], m["const_brier"] = wdl_metrics(pc, cls)
    m["loss_auc"] = auc(cls == 2, p[:, 2])
    u20 = (flags & F20) == 0
    d20 = aux[:, 0] > 0.5
    s20 = aux_pred[:, 0]
    m["died20_auc"] = auc(d20[u20], s20[u20])
    wl = u20 & (cls == 2)
    m["within_loss_died20_auc"] = auc(d20[wl], s20[wl])
    dec = cls != 1
    for lo, hi, tag in ((0, 20, "0_20s"), (20, 40, "20_40s")):
        b = dec & (tte >= lo) & (tte < hi)
        m[f"tte_{tag}_n"] = int(b.sum())
        m[f"tte_{tag}_ce"], _ = wdl_metrics(p[b], cls[b])
        m[f"tte_{tag}_const_ce"], _ = wdl_metrics(pc[b], cls[b])
        m[f"tte_{tag}_auc_l"] = auc(cls[b] == 2, p[b, 2])
    u30 = (flags & F30) == 0
    m["a30_r"] = corr(aux_pred[u30, 1], aux[u30, 1] / 10.0)
    m["r60_r"] = corr(aux_pred[:, 2], aux[:, 2] / 10.0)
    return m


# ---------------------------------------------------------------------------------------------- training
def train_fold(name, L, st, cls, aux, flags, tr, va, args, dev):
    torch.manual_seed(args.seed)
    model, use_ema = make(name, L, args.dropout)
    model.to(dev)
    params = sum(p.numel() for p in model.parameters())
    opt = torch.optim.AdamW(model.parameters(), lr=args.lr, weight_decay=args.weight_decay)
    ema = None
    if use_ema:
        ema = {k: v.detach().clone() for k, v in model.state_dict().items()}
    cls_t = torch.from_numpy(cls).to(dev); aux_t = torch.from_numpy(aux).to(dev)
    f_t = torch.from_numpy(flags.astype(np.int64)).to(dev)
    tr_t = torch.from_numpy(tr).to(dev)
    g = torch.Generator(device="cpu"); g.manual_seed(args.seed)
    best = None; step = 0
    for ep in range(1, args.epochs + 1):
        model.train()
        perm = tr_t[torch.randperm(len(tr), generator=g).to(dev)]
        for i in range(0, len(perm), args.batch):
            b = perm[i:i + args.batch]
            if len(b) < 2:
                continue
            v, a = model(st[b])
            l = F.cross_entropy(v, cls_t[b])
            fb = f_t[b]; ab = aux_t[b]
            m20 = (fb & F20) == 0; m30 = (fb & F30) == 0
            la = 0.0
            if m20.any():
                la = la + F.binary_cross_entropy_with_logits(a[m20, 0], ab[m20, 0])
            if m30.any():
                la = la + F.smooth_l1_loss(a[m30, 1], ab[m30, 1] / 10.0)
            la = la + F.smooth_l1_loss(a[:, 2], ab[:, 2] / 10.0)
            loss = l + args.aux_weight * la
            opt.zero_grad(set_to_none=True); loss.backward(); opt.step(); step += 1
            if ema is not None:
                d = min(args.ema_decay, (1 + step) / (10 + step))
                with torch.no_grad():
                    for k, val in model.state_dict().items():
                        if val.dtype.is_floating_point:
                            ema[k].mul_(d).add_(val.detach(), alpha=1 - d)
                        else:
                            ema[k].copy_(val)
        # evaluate (EMA weights if any)
        if ema is not None:
            saved = {k: v.detach().clone() for k, v in model.state_dict().items()}
            model.load_state_dict(ema)
        model.eval()
        ps, as_ = [], []
        with torch.no_grad():
            for i in range(0, len(va), 4096):
                v, a = model(st[torch.from_numpy(va[i:i + 4096]).to(dev)])
                ps.append(F.softmax(v, 1).cpu().numpy()); as_.append(a.cpu().numpy())
        if ema is not None:
            model.load_state_dict(saved)
        p = np.concatenate(ps); ap = np.concatenate(as_)
        ap[:, 0] = 1 / (1 + np.exp(-ap[:, 0]))
        ce, _ = wdl_metrics(p, cls[va])
        if best is None or ce < best[0]:
            best = (ce, ep, p, ap)
    return best, params


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", nargs="+", required=True)
    ap.add_argument("--configs", default="V3_A2,V3_A3,V3_A7_deep4,V3_A3_BN_EMA,V3_A6_conv1d,DIAG_scalar_mlp2,V4_mlp2_plain,V4_siamese")
    ap.add_argument("--folds", type=int, default=5)
    ap.add_argument("--epochs", type=int, default=10)
    ap.add_argument("--batch", type=int, default=512)
    ap.add_argument("--lr", type=float, default=5e-4)
    ap.add_argument("--weight-decay", type=float, default=1e-2)
    ap.add_argument("--dropout", type=float, default=0.2)
    ap.add_argument("--aux-weight", type=float, default=0.5)
    ap.add_argument("--ema-decay", type=float, default=0.995)
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--out", default=None)
    args = ap.parse_args()
    dev = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    L = load_layout()
    t0 = time.time()
    ds = az_data.open_dataset(args.data, valid_only=True)
    N = len(ds)
    st_np = ds.fetch_batch(np.arange(N), state_only=True)["state"]
    st = torch.from_numpy(np.ascontiguousarray(st_np, dtype=np.float32)).to(dev)
    res = ds.result.astype(np.int64)
    cls = np.where(res > 0, 0, np.where(res < 0, 2, 1)).astype(np.int64)
    aux = ds.aux.astype(np.float32); flags = ds.flags.astype(np.uint32)
    # game key: (file directory, game_id); time-to-end estimated from the game's last record time
    gid = ds.game_id.astype(np.int64)
    side = ((flags & az_data.FLAG_OPP_SIDE) != 0).astype(np.int64)
    key = gid * 2 + 0  # both sides of a game share its end time
    t = ds.t_ms.astype(np.int64)
    end = {}
    for k, tt in zip(key, t):
        if tt > end.get(k, -1):
            end[k] = tt
    tte = np.array([(end[k] - tt) / 1000.0 for k, tt in zip(key, t)])
    print(f"loaded {N} records ({len(end)} games) in {time.time() - t0:.1f}s on {dev}", flush=True)
    del side

    report = {"args": vars(args), "n_records": N, "configs": {}}
    for name in args.configs.split(","):
        per = []
        t1 = time.time()
        for f in range(args.folds):
            va = np.nonzero(gid % args.folds == f)[0]; tr = np.nonzero(gid % args.folds != f)[0]
            prior = np.array([(cls[tr] == k).mean() for k in range(3)])
            (ce, ep, p, apd), params = train_fold(name, L, st, cls, aux, flags, tr, va, args, dev)
            m = fold_metrics(p, apd, cls[va], aux[va], flags[va], tte[va], prior)
            m["best_epoch"] = ep
            per.append(m)
        keys = per[0].keys()
        mean = {k: float(np.nanmean([m[k] for m in per])) for k in keys}
        se = {k: float(np.nanstd([m[k] for m in per]) / math.sqrt(len(per))) for k in keys}
        report["configs"][name] = {"params": params, "folds": per, "mean": mean, "se": se,
                                   "seconds": time.time() - t1}
        print(f"{name:18s} params {params:7d} ce {mean['wdl_ce']:.4f}±{se['wdl_ce']:.4f} "
              f"(const {mean['const_ce']:.4f}) brier {mean['wdl_brier']:.4f} lossAUC {mean['loss_auc']:.4f} "
              f"d20AUC {mean['died20_auc']:.4f} wl_d20AUC {mean['within_loss_died20_auc']:.4f} "
              f"0-20s ce {mean['tte_0_20s_ce']:.4f} auc {mean['tte_0_20s_auc_l']:.4f} "
              f"20-40s ce {mean['tte_20_40s_ce']:.4f} auc {mean['tte_20_40s_auc_l']:.4f} "
              f"a30r {mean['a30_r']:.3f} r60r {mean['r60_r']:.3f} ep {mean['best_epoch']:.1f} "
              f"[{time.time() - t1:.0f}s]", flush=True)
    # fold wins vs V3_A3
    base = report["configs"].get("V3_A3")
    if base:
        for name, r in report["configs"].items():
            w_ce = sum(a["wdl_ce"] < b["wdl_ce"] for a, b in zip(r["folds"], base["folds"]))
            w_020 = sum(a["tte_0_20s_ce"] < b["tte_0_20s_ce"] for a, b in zip(r["folds"], base["folds"]))
            w_wl = sum(a["within_loss_died20_auc"] > b["within_loss_died20_auc"] for a, b in zip(r["folds"], base["folds"]))
            r["wins_vs_V3_A3"] = {"wdl_ce": w_ce, "tte_0_20s_ce": w_020, "within_loss_died20_auc": w_wl}
            print(f"  vs V3_A3 {name:18s} folds won: ce {w_ce}/{args.folds}  0-20s ce {w_020}/{args.folds}  "
                  f"wl_d20AUC {w_wl}/{args.folds}")
    if args.out:
        with open(args.out, "w") as fh:
            json.dump(report, fh, indent=1)
        print("wrote", args.out)


if __name__ == "__main__":
    main()
