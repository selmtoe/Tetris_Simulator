"""Offline evaluation & baseline comparison for AlphaZero chooser nets (v3 `.az` / v2 `.azd`).

Usage:
  python train/az_eval.py --model <net.az> --data <val_or_all_azd...>
       [--layout models/az/layout.json] [--val-mod 10] [--all-records] [--batch 256]
       [--device auto|cuda|cpu] [--out <report.json>] [--state-only] [--fail-on-g5]
       [--ablate-plane none|all|me|opp|cand]

What it reports:
  1. State Value V(s): WDL cross-entropy, multi-class Brier, predicted vs empirical WDL means, ROC-AUC for
     actual loss / actual win, 10-bin reliability table (ECE) for P_V(loss), overall and broken down by mode
     (Normal=0, Stack=1, Ren=2; decoded from Tools.mode one-hot at state[745:748] in the v5 encoder).
  2. Auxiliary heads from the state head: died20 (BCE/Brier/AUC, unmasked FLAG_CENSORED_20S == 0),
     attack_diff30 (MAE in lines, Pearson r, unmasked FLAG_CENSORED_30S == 0), max_ren60 (MAE in REN, r).
  3. Baselines on the same validation split: constant prior (train/val WDL frequencies) and a small L2
     multinomial-logistic + binary-logistic heuristic baseline on 10 state features (no sklearn dependency).
  4. Candidate Q(s,a) / policy metrics on positions with n_cands >= 2: mean within-position std of
     Q_score = P_Q(W) - 3 P_Q(L); trajectory records (`chosen < n_cands`) mean rank / top-1 / Q CE vs V CE;
     fork records (`FLAG_HAS_CAND_WDL`) Q soft-CE, Pearson r(Q_score, target score), top-1 agreement.
     With `--state-only` candidate forward passes are skipped and candidates["skipped_state_only"] is True.
  5. Baseline deltas (net - constant / heuristic) and the exact Gate G5 pass/fail checklist (`deltas`, `g5`).
     `--fail-on-g5` returns exit code 1 when report["g5"]["pass"] is False.
  6. Temporal breakdowns (`temporal`): WDL/died20 by estimated time-to-end tte_est (from max(t_ms) per game,
     decided games only), died20 within losing games, and WDL/died20 by match clock t_ms.

The code targets the P1/P2 v3 weight file (`FILE_VERSION=3`) and v2 `.azd` (FORMAT_VERSION=2) APIs.  Since the
baseline copy of this workspace may still contain the older az_model.py/az_data.py, this file also carries a
small self-contained v3 model parser/implementation and v2 mmap-free reader fallback; when the P2 versions are
present (AzNet with v_wdl/v_aux/dq_wdl and az_data.open_dataset), those are used instead.
"""
import argparse
import json
import math
import os
import sys
import time

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)
ROOT = os.path.dirname(HERE)

import az_data
import az_model
try:
    from az_train import compute_horizon_targets
except Exception:  # pragma: no cover - az_train lives next to az_eval in this workspace
    compute_horizon_targets = None

# ----------------------------------------------------------------------------------------------------------------
# Layout / format constants (P1 v5 encoder / v3 weights / v2 data)
# ----------------------------------------------------------------------------------------------------------------
MAGIC_AZ = b"V3AZ"
MAGIC_AZD = b"V3AD"
FILE_VERSION_V3 = 3
FORMAT_VERSION_V2 = 2

FLAG_LABEL_VALID = 1
FLAG_CENSORED_20S = 32
FLAG_CENSORED_30S = 64
FLAG_HAS_CAND_WDL = 128
FLAG_OPP_SIDE = 256
# Opponent identity tag stored in Record.flags bits 12..14 (0 = unknown/legacy).
FLAG_OPP_SHIFT = 12
FLAG_OPP_MASK = 0b111 << FLAG_OPP_SHIFT
OPP_TAG_SWITCH, OPP_TAG_PROD, OPP_TAG_ATK, OPP_TAG_OPENREN, OPP_TAG_STRONG = 1, 2, 3, 4, 5

MODE_NAMES = {0: "Normal", 1: "Stack", 2: "Ren"}
MODE_ORDER = [0, 1, 2]


class EvalError(ValueError):
    pass


def load_layout_file(path):
    with open(path) as f:
        L = json.load(f)
    required = ["ENCODE_VERSION", "ROWS", "COLS", "PLANE", "COL_FEATS", "COLSUM", "SIDE", "STATE", "CAND",
                "CAND_MODES", "TOOLS", "GLOBAL"]
    missing = [k for k in required if k not in L]
    if missing:
        raise EvalError(f"layout {path} missing keys: {missing}")
    return L


def feature_offsets(L):
    """Exact v5 `state` indices used by the heuristic baseline and mode breakdown.

    Layout v5: SIDE=358 (PLANE=240, COLSUM=30, SIDE_SCALARS=88), TOOLS=62, GLOBAL=2, STATE=780.
    Tools start at 2*SIDE = 716:
      fc_lines 716, fc_early 717, fc10_mean 718..727, fc10_top 728..737, opp_burst 738,
      ren_vis 739..740, ren_exp 741..742 (me, opp), pc_ok 743, pc_pieces 744,
      mode one-hot 745..747, stacked 748, well1 749..759, wake 760..777;
      global now=778 (ms / 180000), speed ratio=779.
    Per-side scalar offsets (side block begins at 0 for me, SIDE for opponent), starting after PLANE+COLSUM=270:
      current 270..276, hold 277..284, queue 285..319, bag 320..326, b2b 327, ren 328,
      garbage buckets 329..333 (confirmed, <250ms, <500ms, <1000ms, later; each /10),
      packets 334..339, avg_piece_ms/500 340, height_max/20 341, hollows/10 342,
      top garbage hole one-hot 343..353, garbage rows 354, min lock delay 355, in clear delay 356,
      ms since last lock 357.
    """
    S, P, C = L["SIDE"], L["PLANE"], L["COLSUM"]
    if S < 358 or L["STATE"] < 780:
        raise EvalError(f"layout is not v5 (SIDE={S}, STATE={L['STATE']}); expected SIDE>=358, STATE>=780")
    base = P + C
    off = {
        "side_start_scalars": base,
        "garbage_buckets": base + 7 + 8 + 5 * 7 + 7 + 2,        # 329
        "height_max": base + 7 + 8 + 35 + 7 + 1 + 1 + 5 + 6 + 1,  # 341
        "hollows": base + 7 + 8 + 35 + 7 + 1 + 1 + 5 + 6 + 1 + 1,  # 342
        "me_height_max": base + 71,
        "opp_height_max": S + base + 71,
        "me_garbage_buckets": base + 59,
        "opp_garbage_buckets": S + base + 59,
        "me_holes_sum": base + 72,
        "opp_holes_sum": S + base + 72,
        "fc_lines": 2 * S,                                      # 716
        "ren_vis_me": 2 * S + 23,                               # 739
        "ren_exp_me": 2 * S + 25,                               # 741
        "ren_exp_opp": 2 * S + 26,                              # 742
        "mode": 2 * S + 29,                                     # 745..747
        "now": L["STATE"] - 2,                                  # 778
        "speed_ratio": L["STATE"] - 1,                          # 779
    }
    # sanity of the exact v5 offsets
    if S == 358:
        assert off["garbage_buckets"] == 329
        assert off["me_height_max"] == 341 and off["me_holes_sum"] == 342
        assert off["opp_height_max"] == 699 and off["opp_holes_sum"] == 700
        assert off["fc_lines"] == 716
        assert off["ren_vis_me"] == 739 and off["ren_exp_me"] == 741 and off["ren_exp_opp"] == 742
        assert off["mode"] == 745 and off["now"] == 778 and off["speed_ratio"] == 779
        if L["STATE"] == 780:
            assert off["mode"] + 3 == 748
    return off


# ----------------------------------------------------------------------------------------------------------------
# Fallback v3 model (exact P1/P2 Dueling architecture) used only when az_model.AzNet is still the old v1/v2 class
# ----------------------------------------------------------------------------------------------------------------
class _FallbackAzNetV3(nn.Module):
    def __init__(self, L, c1=24, c2=24, hs=128, hc=64, hj=64, naux=3, variant="conv2d",
                 channels=(16, 24, 16), strides=None, pool=(4, 5)):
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
                strides = (2,) + (1,) * (len(self.channels) - 1)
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
            ic = 1 + L["COL_FEATS"]
            for c, s in zip(self.channels, self.strides):
                self.convs.append(nn.Conv2d(ic, c, 3, padding=1, stride=s))
                ic = c
            tr = self.channels[-1] * ph * pw
        side_scalars = L["SIDE"] - L["PLANE"] - L["COLSUM"]
        state_rest = L["STATE"] - 2 * L["SIDE"]
        self.cand_pre = L["CAND_MODES"] + 1 + 1 + 5 + 1
        self.cand_post = L["CAND"] - self.cand_pre - L["PLANE"] - L["COLSUM"]
        self.state = nn.Linear(2 * tr + 2 * side_scalars + state_rest, hs)
        self.v_wdl = nn.Linear(hs, 3)
        self.v_aux = nn.Linear(hs, naux)
        self.cand = nn.Linear(tr + self.cand_pre + self.cand_post, hc)
        self.joint = nn.Linear(hs + hc, hj)
        self.dq_wdl = nn.Linear(hj, 3)
        self.pol = nn.Linear(hj, 1)
        nn.init.normal_(self.dq_wdl.weight, std=0.01)
        nn.init.zeros_(self.dq_wdl.bias)

    def _trunk(self, plane, colsum):
        L = self.L
        n = plane.shape[0]
        if self.variant == "conv1d":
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
        parts = [self._trunk(st[:, k * S:k * S + P], st[:, k * S + P:k * S + P + C]) for k in range(2)]
        parts += [st[:, k * S + P + C:(k + 1) * S] for k in range(2)]
        parts.append(st[:, 2 * S:])
        return F.relu(self.state(torch.cat(parts, 1)))

    def eval_state(self, st):
        hs = self.state_features(st)
        return hs, self.v_wdl(hs), self.v_aux(hs)

    def cand_out(self, hs_rep, v_wdl_rep, ca, detach_v=False):
        L = self.L
        P, C = L["PLANE"], L["COLSUM"]
        a = self.cand_pre
        t = self._trunk(ca[:, a:a + P], ca[:, a + P:a + P + C])
        h = F.relu(self.cand(torch.cat([t, ca[:, :a], ca[:, L["CAND"] - self.cand_post:]], 1)))
        j = F.relu(self.joint(torch.cat([hs_rep, h], 1)))
        q_wdl = (v_wdl_rep.detach() if detach_v else v_wdl_rep) + self.dq_wdl(j)
        pol = self.pol(j).squeeze(1)
        return q_wdl, pol

    def forward(self, st, ca, owner, detach_v=False):
        hs = self.state_features(st)
        v_wdl = self.v_wdl(hs)
        v_aux = self.v_aux(hs)
        if ca.shape[0] == 0:
            return v_wdl, v_aux, ca.new_zeros((0, 3)), ca.new_zeros((0,))
        q, pol = self.cand_out(hs[owner.long()], v_wdl[owner.long()], ca, detach_v=detach_v)
        return v_wdl, v_aux, q, pol


# ----------------------------------------------------------------------------------------------------------------
# v3 .az loader
# ----------------------------------------------------------------------------------------------------------------
def _read_f32(np_buffer, offset, count):
    nbytes = count * 4
    if offset + nbytes > len(np_buffer):
        raise EvalError(f"v3 weight file truncated: need {nbytes} bytes at offset {offset}, have {len(np_buffer) - offset}")
    arr = np.frombuffer(np_buffer, dtype="<f4", count=count, offset=offset).astype(np.float32, copy=True)
    return arr, offset + nbytes


def _module_for(net, name, idx=0):
    if name == "conv":
        return net.convs[idx]
    aliases = {
        "dq_wdl": ("dq_wdl", "dq"),
        "v_wdl": ("v_wdl",),
        "v_aux": ("v_aux",),
        "state": ("state",),
        "cand": ("cand",),
        "joint": ("joint",),
        "pol": ("pol",),
        "conv1": ("conv1",),
        "conv2": ("conv2",),
    }
    for a in aliases.get(name, (name,)):
        if hasattr(net, a):
            return getattr(net, a)
    raise AttributeError(f"net has no module {name!r}")


def parse_v3_file(path, L):
    with open(path, "rb") as f:
        buf = f.read()
    if len(buf) < 4 + 9 * 4 or buf[:4] != MAGIC_AZ:
        raise EvalError(f"{path}: bad magic (expected V3AZ v3 weights)")
    vals = list(struct_unpack_9u(buf, 4))
    fv, ev, st, ca, hs, hc, hj, naux, variant = vals
    if fv != FILE_VERSION_V3:
        raise EvalError(f"{path}: weight file version {fv}, az_eval requires FILE_VERSION={FILE_VERSION_V3}")
    if ev != L["ENCODE_VERSION"]:
        raise EvalError(f"{path}: encode version {ev} != layout {L['ENCODE_VERSION']}")
    if st != L["STATE"] or ca != L["CAND"]:
        raise EvalError(f"{path}: input sizes {st}/{ca} != layout {L['STATE']}/{L['CAND']}")
    if variant not in (0, 1):
        raise EvalError(f"{path}: unknown trunk variant {variant}")
    p = 4 + 9 * 4
    arch = dict(c1=24, c2=24, hs=hs, hc=hc, hj=hj, naux=naux,
                variant="conv1d" if variant == 0 else "conv2d",
                channels=(16, 24, 16), strides=(2, 1, 1), pool=(4, 5))
    specs = []  # (module_name, idx, output_shape, count)
    if variant == 0:
        c1, c2 = struct_unpack_counts(buf, p, 2); p += 8
        arch["c1"], arch["c2"] = c1, c2
        COL_IN = L["ROWS"] + L["COL_FEATS"]
        specs.append(("conv1", 0, (c1, COL_IN, 3), c1 * COL_IN * 3)); specs.append(("conv1", 0, (c1,), c1))
        specs.append(("conv2", 0, (c2, c1, 3), c2 * c1 * 3)); specs.append(("conv2", 0, (c2,), c2))
        tr = c2 * L["COLS"]
    else:
        nconv = struct_unpack_counts(buf, p, 1)[0]; p += 4
        if nconv < 1 or nconv > 8:
            raise EvalError(f"{path}: bad conv2d layer count {nconv}")
        channels = tuple(struct_unpack_counts(buf, p, nconv)); p += 4 * nconv
        strides = tuple(struct_unpack_counts(buf, p, nconv)); p += 4 * nconv
        if any(c == 0 for c in channels): raise EvalError(f"{path}: zero conv2d channel")
        if any(s not in (1, 2) for s in strides): raise EvalError(f"{path}: bad conv2d stride")
        ph, pw = struct_unpack_counts(buf, p, 2); p += 8
        h, w = L["ROWS"], L["COLS"]
        for s in strides:
            h, w = (h - 1) // s + 1, (w - 1) // s + 1
        if ph <= 0 or pw <= 0 or ph > h or pw > w or h % ph or w % pw:
            raise EvalError(f"{path}: bad 2-D pool {ph}x{pw} for {h}x{w}")
        arch["channels"], arch["strides"], arch["pool"] = channels, strides, (ph, pw)
        ic = 1 + L["COL_FEATS"]
        for i, (oc, s) in enumerate(zip(channels, strides)):
            specs.append(("conv", i, (oc, ic, 3, 3), oc * ic * 9))
            specs.append(("conv", i, (oc,), oc))
            ic = oc
        tr = channels[-1] * ph * pw
    side_scalars = L["SIDE"] - L["PLANE"] - L["COLSUM"]
    state_rest = L["STATE"] - 2 * L["SIDE"]
    in_s = 2 * tr + 2 * side_scalars + state_rest
    cand_pre = L["CAND_MODES"] + 1 + 1 + 5 + 1
    cand_post = L["CAND"] - cand_pre - L["PLANE"] - L["COLSUM"]
    in_c = tr + cand_pre + cand_post
    lin_specs = [
        ("state", 0, (hs, in_s), hs * in_s), ("state", 0, (hs,), hs),
        ("v_wdl", 0, (3, hs), 3 * hs), ("v_wdl", 0, (3,), 3),
        ("v_aux", 0, (naux, hs), naux * hs), ("v_aux", 0, (naux,), naux),
        ("cand", 0, (hc, in_c), hc * in_c), ("cand", 0, (hc,), hc),
        ("joint", 0, (hj, hs + hc), hj * (hs + hc)), ("joint", 0, (hj,), hj),
        ("dq_wdl", 0, (3, hj), 3 * hj), ("dq_wdl", 0, (3,), 3),
        ("pol", 0, (1, hj), hj), ("pol", 0, (1,), 1),
    ]
    specs.extend(lin_specs)
    tensors = []
    for name, idx, shape, count in specs:
        arr, p = _read_f32(buf, p, count)
        tensors.append((name, idx, shape, arr))
    if p != len(buf):
        raise EvalError(f"{path}: {len(buf) - p} trailing bytes after v3 tensors")
    arch["n_params"] = sum(count for _, _, _, count in specs)
    return arch, tensors


def struct_unpack_9u(buf, off):
    if off + 36 > len(buf):
        raise EvalError("v3 weight file header truncated")
    return tuple(int.from_bytes(buf[off + 4 * i:off + 4 * i + 4], "little") for i in range(9))


def struct_unpack_counts(buf, off, n):
    if off + 4 * n > len(buf):
        raise EvalError("v3 weight file header truncated")
    return tuple(int.from_bytes(buf[off + 4 * i:off + 4 * i + 4], "little") for i in range(n))


def _build_aznet(L, arch):
    """Construct P2's az_model.AzNet when it is the v3 Dueling class; otherwise the local v3 fallback."""
    cls = getattr(az_model, "AzNet", None)
    if cls is not None:
        try:
            import inspect
            sig = inspect.signature(cls.__init__)
            params = set(sig.parameters)
            has_var_kw = any(p.kind == inspect.Parameter.VAR_KEYWORD for p in sig.parameters.values())
            all_kwargs = dict(c1=arch["c1"], c2=arch["c2"], hs=arch["hs"], hc=arch["hc"], hj=arch["hj"],
                              naux=arch["naux"], variant=arch["variant"], channels=arch["channels"],
                              strides=arch["strides"], pool=arch["pool"])
            kwargs = {k: v for k, v in all_kwargs.items() if has_var_kw or k in params}
            net = cls(L, **kwargs)
            if all(hasattr(net, a) for a in ("v_wdl", "v_aux", "dq_wdl", "cand", "joint", "pol")):
                return net, "az_model.AzNet(v3)"
        except Exception:
            pass
    fk = {k: v for k, v in arch.items() if k != "n_params"}
    return _FallbackAzNetV3(L, **fk), "az_eval._FallbackAzNetV3(v3)"


def load_vnet_az(path, layout):
    """Load a v3 `.az` weight file directly into the Dueling AzNet (pure PyTorch, no .pt checkpoint needed)."""
    if isinstance(layout, str):
        L = load_layout_file(layout)
    else:
        L = layout
    arch, tensors = parse_v3_file(path, L)
    net, kind = _build_aznet(L, arch)
    # Assign tensors in exact file order.  If a foreign P2 class differs structurally, fall back cleanly.
    try:
        with torch.no_grad():
            for name, idx, shape, arr in tensors:
                mod = _module_for(net, name, idx)
                target = mod.weight if (shape == tuple(mod.weight.shape)) else mod.bias
                # Distinguish weight vs bias explicitly: linear/conv weight has len(shape) >= 2 or matches weight
                # shape; bias always 1-D with size == out features.
                if len(shape) == 1 and tuple(mod.bias.shape) == shape:
                    target = mod.bias
                elif tuple(mod.weight.shape) == shape:
                    target = mod.weight
                else:
                    raise ValueError(f"shape {shape} matches neither weight {tuple(mod.weight.shape)} "
                                     f"nor bias {tuple(mod.bias.shape)} of {name}")
                target.copy_(torch.from_numpy(arr.reshape(shape)))
    except Exception as e:
        # If the real P2 class has an unexpected internal layout, use the exact local implementation instead.
        if kind != "az_eval._FallbackAzNetV3(v3)":
            fk = {k: v for k, v in arch.items() if k != "n_params"}
            net = _FallbackAzNetV3(L, **fk)
            kind = "az_eval._FallbackAzNetV3(v3)"
            with torch.no_grad():
                for name, idx, shape, arr in tensors:
                    mod = _module_for(net, name, idx)
                    target = mod.bias if (len(shape) == 1 and tuple(mod.bias.shape) == shape) else mod.weight
                    target.copy_(torch.from_numpy(arr.reshape(shape)))
        else:
            raise EvalError(f"cannot load v3 tensors into net: {e}") from e
    net.eval()
    net._az_eval_source = kind
    net._az_eval_layout = L
    return net


# ----------------------------------------------------------------------------------------------------------------
# v2 .azd fallback dataset (when az_data.open_dataset is not present)
# ----------------------------------------------------------------------------------------------------------------
def _expand_paths(patterns):
    if hasattr(az_data, "expand_paths"):
        return az_data.expand_paths(patterns)
    import glob
    out = []
    for p in patterns:
        if os.path.isdir(p):
            out.extend(sorted(glob.glob(os.path.join(p, "*.azd"))))
        elif any(c in p for c in "*?["):
            out.extend(sorted(glob.glob(p)))
        else:
            out.append(p)
    return out


class _FallbackDataset:
    """Small self-contained v2 `.azd` reader with the same metadata / fetch_batch surface as P2's AzDataset."""

    def __init__(self, paths, valid_only=True):
        self.paths = _expand_paths(paths)
        if not self.paths:
            raise EvalError(f"no .azd data files: {paths}")
        header = None
        states, cands, policies, cand_wdl_rows = [], [], [], []
        n_cands_l, chosen_l, flags_l, t_l, dec_l, gid_l, res_l, aux_l = [], [], [], [], [], [], [], []
        total_rows = 0
        for path in self.paths:
            with open(path, "rb") as f:
                buf = f.read()
            if len(buf) < 28 or buf[:4] != MAGIC_AZD:
                raise EvalError(f"{path}: bad or truncated V3AD header")
            magic, fmt, enc, st, ca, na, reserved = (
                buf[:4], *[int.from_bytes(buf[4 + 4 * i:8 + 4 * i], "little") for i in range(6)])
            if fmt not in (1, 2):
                raise EvalError(f"{path}: format_version {fmt}, this reader supports 1 (legacy) and 2")
            hdr = dict(format_version=fmt, encode_version=enc, state_size=st, cand_size=ca, n_aux=na, reserved=reserved)
            if header is None:
                header = hdr
            elif (hdr["encode_version"], hdr["state_size"], hdr["cand_size"], hdr["n_aux"]) != \
                    (header["encode_version"], header["state_size"], header["cand_size"], header["n_aux"]):
                raise EvalError(f"{path}: layout differs from {self.paths[0]}")
            off = 28
            nbuf = len(buf)
            while off < nbuf:
                if fmt == 2:
                    if off + 28 > nbuf: raise EvalError(f"{path}: truncated record header at {off}")
                    n_cands = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    chosen = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    flags = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    t_ms = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    decision = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    game_id = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    result = int.from_bytes(buf[off:off + 4], "little", signed=True); off += 4
                else:
                    if off + 24 > nbuf: raise EvalError(f"{path}: truncated record header at {off}")
                    n_cands = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    chosen = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    flags = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    t_ms = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    decision = int.from_bytes(buf[off:off + 4], "little"); off += 4
                    game_id = 0
                    result = int.from_bytes(buf[off:off + 4], "little", signed=True); off += 4
                need = 4 * na + 4 * st + 4 * n_cands * ca + 4 * n_cands
                has_fork = fmt == 2 and (flags & FLAG_HAS_CAND_WDL) != 0
                if has_fork: need += 4 * n_cands * 3
                if off + need > nbuf:
                    raise EvalError(f"{path}: truncated record at {off} (need {need} bytes)")
                aux = np.frombuffer(buf, dtype="<f4", count=na, offset=off).astype(np.float32, copy=True); off += 4 * na
                state = np.frombuffer(buf, dtype="<f4", count=st, offset=off).astype(np.float32, copy=True); off += 4 * st
                cand = np.frombuffer(buf, dtype="<f4", count=n_cands * ca, offset=off).astype(np.float32, copy=True).reshape(n_cands, ca); off += 4 * n_cands * ca
                policy = np.frombuffer(buf, dtype="<f4", count=n_cands, offset=off).astype(np.float32, copy=True); off += 4 * n_cands
                if has_fork:
                    cw = np.frombuffer(buf, dtype="<f4", count=n_cands * 3, offset=off).astype(np.float32, copy=True).reshape(n_cands, 3); off += 4 * n_cands * 3
                else:
                    cw = np.full((n_cands, 3), -1.0, dtype=np.float32)
                if valid_only and not (flags & FLAG_LABEL_VALID):
                    continue
                states.append(state); cands.append(cand); policies.append(policy)
                cand_wdl_rows.append(cw)
                total_rows += n_cands
                n_cands_l.append(n_cands); chosen_l.append(chosen); flags_l.append(flags); t_l.append(t_ms)
                dec_l.append(decision); gid_l.append(game_id); res_l.append(result); aux_l.append(aux)
        self.header = header
        self.n = len(states)
        self.state = np.stack(states) if states else np.zeros((0, header["state_size"]), np.float32)
        self.cands = np.concatenate(cands) if cands else np.zeros((0, header["cand_size"]), np.float32)
        self.policy = np.concatenate(policies) if policies else np.zeros((0,), np.float32)
        self.cand_wdl = np.concatenate(cand_wdl_rows) if cand_wdl_rows else np.zeros((0, 3), np.float32)
        self.n_cands = np.asarray(n_cands_l, dtype=np.int64)
        self.chosen = np.asarray(chosen_l, dtype=np.int64)
        self.flags = np.asarray(flags_l, dtype=np.uint32)
        self.t_ms = np.asarray(t_l, dtype=np.int64)
        self.decision = np.asarray(dec_l, dtype=np.int64)
        self.game_id = np.asarray(gid_l, dtype=np.int64)
        self.result = np.asarray(res_l, dtype=np.int64)
        self.aux = np.stack(aux_l) if aux_l else np.zeros((0, header["n_aux"]), np.float32)
        self._cum = np.concatenate([[0], np.cumsum(self.n_cands)]).astype(np.int64)

    def __len__(self):
        return self.n

    def fetch_batch(self, indices):
        idx = np.asarray(indices, dtype=np.int64)
        starts = self._cum[idx]
        ends = self._cum[idx + 1]
        row_ids = np.concatenate([np.arange(a, b, dtype=np.int64) for a, b in zip(starts, ends)]) if len(idx) else np.zeros((0,), np.int64)
        owner = np.concatenate([np.full(b - a, i, dtype=np.int64) for i, (a, b) in enumerate(zip(starts, ends))]) if len(idx) else np.zeros((0,), np.int64)
        chosen_row = np.full(len(idx), -1, dtype=np.int64)
        for i, (a, b, ch) in enumerate(zip(starts, ends, self.chosen[idx])):
            if 0 <= ch < (b - a):
                chosen_row[i] = a + int(ch)
        return dict(state=self.state[idx], cands=self.cands[row_ids], owner=owner,
                    policy=self.policy[row_ids], cand_wdl=self.cand_wdl[row_ids],
                    chosen_row=chosen_row, flags=self.flags[idx], result=self.result[idx],
                    aux=self.aux[idx], game_id=self.game_id[idx])

    def close(self):
        pass


class _P2DatasetAdapter:
    """Normalize P2's AzDataset metadata / fetch_batch to the small surface az_eval uses."""

    def __init__(self, ds):
        self.ds = ds

    def __len__(self):
        if hasattr(self.ds, "__len__"):
            return len(self.ds)
        return len(self._meta("flags"))

    def _meta(self, name):
        if hasattr(self.ds, name):
            return np.asarray(getattr(self.ds, name))
        meta = getattr(self.ds, "meta", None)
        if isinstance(meta, dict) and name in meta:
            return np.asarray(meta[name])
        raise EvalError(f"P2 AzDataset has no metadata field {name!r}")

    def __getattr__(self, name):
        if name in ("flags", "result", "game_id", "n_cands", "chosen", "aux", "t_ms", "decision"):
            return self._meta(name)
        return getattr(self.ds, name)

    def fetch_batch(self, indices, **kwargs):
        if kwargs:
            out = self.ds.fetch_batch(indices, **kwargs)
        else:
            out = self.ds.fetch_batch(indices)
        if not isinstance(out, dict):
            raise EvalError("P2 AzDataset.fetch_batch did not return a dict")
        return out

    def close(self):
        if hasattr(self.ds, "close"):
            self.ds.close()


def open_dataset(paths, valid_only=True):
    if hasattr(az_data, "open_dataset"):
        ds = az_data.open_dataset(paths, valid_only=valid_only)
        return _P2DatasetAdapter(ds)
    return _FallbackDataset(paths, valid_only=valid_only)


# ----------------------------------------------------------------------------------------------------------------
# Metrics helpers (pure numpy)
# ----------------------------------------------------------------------------------------------------------------
def log_softmax_np(x):
    x = np.asarray(x, dtype=np.float64)
    m = np.max(x, axis=-1, keepdims=True)
    shifted = x - m
    return shifted - np.log(np.sum(np.exp(shifted), axis=-1, keepdims=True))


def softmax_np(x):
    return np.exp(log_softmax_np(x))


def class_index(result):
    """WDL class: win=0, draw=1, loss=2."""
    r = np.asarray(result)
    return np.where(r > 0, 0, np.where(r < 0, 2, 1)).astype(np.int64)


def roc_auc(y_true, score):
    """Mann-Whitney U ROC-AUC with average ranks for ties; returns None when only one class is present."""
    y = np.asarray(y_true).astype(bool).ravel()
    s = np.asarray(score, dtype=np.float64).ravel()
    n1 = int(y.sum())
    n = len(y)
    n0 = n - n1
    if n1 == 0 or n0 == 0:
        return None
    order = np.argsort(s, kind="mergesort")
    sorted_s = s[order]
    ranks = np.empty(n, dtype=np.float64)
    i = 0
    while i < n:
        j = i
        while j + 1 < n and sorted_s[j + 1] == sorted_s[i]:
            j += 1
        avg = 0.5 * (i + j) + 1.0
        ranks[order[i:j + 1]] = avg
        i = j + 1
    rank_sum = float(ranks[y].sum())
    return (rank_sum - n1 * (n1 + 1) / 2.0) / float(n1 * n0)


def pearson_r(x, y):
    x = np.asarray(x, dtype=np.float64).ravel()
    y = np.asarray(y, dtype=np.float64).ravel()
    n = len(x)
    if n < 2:
        return None
    xm = x - x.mean()
    ym = y - y.mean()
    den = math.sqrt(float(np.dot(xm, xm) * np.dot(ym, ym)))
    if den <= 1e-15:
        return None
    return float(np.dot(xm, ym) / den)


def _action_wdl_stats(q_a, cw_a):
    """Per-action kill/die stats from [n, 3] predicted probs and [n, 3] empirical WDL rows."""
    q_a = np.asarray(q_a, dtype=np.float64)
    cw_a = np.asarray(cw_a, dtype=np.float64)
    if q_a.ndim != 2:
        q_a = q_a.reshape(-1, 3)
    if cw_a.ndim != 2:
        cw_a = cw_a.reshape(-1, 3)
    n = int(q_a.shape[0])
    if n == 0:
        return dict(n=0, pred_kill_mean=None, emp_kill_mean=None,
                    pred_die_mean=None, emp_die_mean=None,
                    roc_auc_kill=None, roc_auc_die=None)
    return dict(
        n=n,
        pred_kill_mean=float(q_a[:, 0].mean()),
        emp_kill_mean=float(cw_a[:, 0].mean()),
        pred_die_mean=float(q_a[:, 2].mean()),
        emp_die_mean=float(cw_a[:, 2].mean()),
        roc_auc_kill=roc_auc(cw_a[:, 0] >= 0.5, q_a[:, 0]),
        roc_auc_die=roc_auc(cw_a[:, 2] >= 0.5, q_a[:, 2]),
    )


def binary_bce_from_logits(logits, y):
    z = np.asarray(logits, dtype=np.float64)
    y = np.asarray(y, dtype=np.float64)
    return float(np.mean(np.logaddexp(0.0, z) - y * z))


def sigmoid_np(z):
    z = np.asarray(z, dtype=np.float64)
    out = np.empty_like(z)
    pos = z >= 0
    out[pos] = 1.0 / (1.0 + np.exp(-z[pos]))
    ez = np.exp(z[~pos])
    out[~pos] = ez / (1.0 + ez)
    return out


def calibration_table(p_loss, y_loss, n_bins=10):
    p = np.asarray(p_loss, dtype=np.float64).ravel()
    y = np.asarray(y_loss, dtype=np.float64).ravel()
    n = len(p)
    bins = []
    ece = 0.0
    if n == 0:
        for b in range(n_bins):
            bins.append(dict(bin=b, lo=b / n_bins, hi=(b + 1) / n_bins, count=0,
                             mean_pred=None, empirical_loss_rate=None, abs_gap=None))
        return dict(bins=bins, ece=None)
    idx = np.minimum((p * n_bins).astype(np.int64), n_bins - 1)
    idx = np.maximum(idx, 0)
    for b in range(n_bins):
        m = idx == b
        cnt = int(m.sum())
        if cnt == 0:
            bins.append(dict(bin=b, lo=b / n_bins, hi=(b + 1) / n_bins, count=0,
                             mean_pred=None, empirical_loss_rate=None, abs_gap=None))
        else:
            mp = float(p[m].mean())
            emp = float(y[m].mean())
            gap = abs(mp - emp)
            ece += (cnt / float(n)) * gap
            bins.append(dict(bin=b, lo=b / n_bins, hi=(b + 1) / n_bins, count=cnt,
                             mean_pred=mp, empirical_loss_rate=emp, abs_gap=gap))
    return dict(bins=bins, ece=float(ece))


def state_value_metrics(v_logits, results):
    """Full state V(s) WDL metrics for a subset of positions."""
    v_logits = np.asarray(v_logits, dtype=np.float64)
    results = np.asarray(results)
    n = len(results)
    if n == 0:
        return dict(n=0, wdl_ce=None, wdl_brier=None, pred_mean=None, empirical_mean=None,
                    roc_auc_loss=None, roc_auc_win=None, calibration=None, ece=None)
    cls = class_index(results)
    logp = log_softmax_np(v_logits)
    probs = np.exp(logp)
    ce = float(-logp[np.arange(n), cls].mean())
    onehot = np.zeros_like(probs)
    onehot[np.arange(n), cls] = 1.0
    brier = float(((probs - onehot) ** 2).sum(axis=-1).mean())
    pred_mean = dict(win=float(probs[:, 0].mean()), draw=float(probs[:, 1].mean()), loss=float(probs[:, 2].mean()))
    emp = onehot.mean(axis=0)
    empirical_mean = dict(win=float(emp[0]), draw=float(emp[1]), loss=float(emp[2]))
    loss_auc = roc_auc(results < 0, probs[:, 2])
    win_auc = roc_auc(results > 0, probs[:, 0])
    cal = calibration_table(probs[:, 2], results < 0)
    return dict(n=int(n), wdl_ce=ce, wdl_brier=brier, pred_mean=pred_mean,
                empirical_mean=empirical_mean, roc_auc_loss=loss_auc, roc_auc_win=win_auc,
                calibration=cal["bins"], ece=cal["ece"])


def fit_temperature(v_logits, results):
    """Post-hoc scalar temperature T for WDL logits (pure numpy, deterministic golden-section on log T).

    Minimises WDL cross-entropy CE(v_logits / T, cls) over T in [0.25, 4.0] (60 iterations on log T).
    `ce_gain` is scaled_wdl_ce - raw_wdl_ce (negative when over/under-confidence is corrected).
    """
    v = np.asarray(v_logits, dtype=np.float64)
    r = np.asarray(results)
    n = int(r.shape[0])
    if v.ndim == 1:
        v = v.reshape(-1, 3)
    if n == 0:
        return dict(n=0, optimal_T=1.0, raw_wdl_ce=None, scaled_wdl_ce=None,
                    ce_gain=None, raw_ece=None, scaled_ece=None)
    cls = class_index(r)
    row_idx = np.arange(n)

    def ce_at_log(log_t):
        logp = log_softmax_np(v / math.exp(log_t))
        return float(-logp[row_idx, cls].mean())

    lo, hi = math.log(0.25), math.log(4.0)
    gr = (math.sqrt(5.0) - 1.0) / 2.0
    c = hi - gr * (hi - lo)
    d = lo + gr * (hi - lo)
    fc, fd = ce_at_log(c), ce_at_log(d)
    for _ in range(60):
        if fc <= fd:
            hi, d, fd = d, c, fc
            c = hi - gr * (hi - lo)
            fc = ce_at_log(c)
        else:
            lo, c, fc = c, d, fd
            d = lo + gr * (hi - lo)
            fd = ce_at_log(d)
    optimal_T = float(math.exp(0.5 * (lo + hi)))
    raw = state_value_metrics(v, r)
    scaled = state_value_metrics(v / optimal_T, r)
    return dict(n=n, optimal_T=optimal_T,
                raw_wdl_ce=raw["wdl_ce"], scaled_wdl_ce=scaled["wdl_ce"],
                ce_gain=float(scaled["wdl_ce"] - raw["wdl_ce"]),
                raw_ece=raw["ece"], scaled_ece=scaled["ece"])


def auxiliary_metrics(v_aux_pred, aux_true, flags):
    v_aux_pred = np.asarray(v_aux_pred, dtype=np.float64)
    aux_true = np.asarray(aux_true, dtype=np.float64)
    flags = np.asarray(flags, dtype=np.uint32)
    n_total = len(flags)
    if n_total == 0:
        return dict(n=0)
    # died20 ---------------------------------------------------------------------------------------------------
    m20 = (flags & FLAG_CENSORED_20S) == 0
    n20 = int(m20.sum())
    if n20 > 0:
        logit = v_aux_pred[m20, 0]
        y = (aux_true[m20, 0] >= 0.5).astype(np.float64)
        p = sigmoid_np(logit)
        m20d = dict(n=n20, bce=binary_bce_from_logits(logit, y), brier=float(np.mean((p - y) ** 2)),
                    roc_auc=roc_auc(y, p), positive_rate=float(y.mean()))
    else:
        m20d = dict(n=0, bce=None, brier=None, roc_auc=None, positive_rate=None)
    # attack_diff30 --------------------------------------------------------------------------------------------
    m30 = (flags & FLAG_CENSORED_30S) == 0
    n30 = int(m30.sum())
    if n30 > 0:
        pred = v_aux_pred[m30, 1] * 10.0  # head predicts attack_diff30/10 (lines)
        tgt = aux_true[m30, 1]
        m30d = dict(n=n30, mae_lines=float(np.mean(np.abs(pred - tgt))), pearson_r=pearson_r(pred, tgt))
    else:
        m30d = dict(n=0, mae_lines=None, pearson_r=None)
    # max_ren60 (no censor mask in P2 training) ----------------------------------------------------------------
    pred60 = v_aux_pred[:, 2] * 10.0  # head predicts max_ren60/10 (REN)
    tgt60 = aux_true[:, 2]
    m60d = dict(n=int(n_total), mae_ren=float(np.mean(np.abs(pred60 - tgt60))),
                pearson_r=pearson_r(pred60, tgt60))
    return dict(n=int(n_total), died20=m20d, attack_diff30=m30d, max_ren60=m60d)


# ----------------------------------------------------------------------------------------------------------------
# Heuristic features from `state`
# ----------------------------------------------------------------------------------------------------------------
HEURISTIC_FEATURE_NAMES = ["me_height_max", "opp_height_max", "me_pending+inc", "opp_pending+inc",
                           "me_holes_sum", "opp_holes_sum", "me_ren_exp", "opp_ren_exp", "fc_lines", "now"]


def extract_heuristic_features(state, L):
    st = np.asarray(state, dtype=np.float64)
    n = st.shape[0]
    if n and st.shape[1] < L["STATE"]:
        raise EvalError(f"state has {st.shape[1]} floats, layout STATE={L['STATE']}")
    off = feature_offsets(L)
    X = np.empty((n, 10), dtype=np.float64)
    X[:, 0] = st[:, off["me_height_max"]] * 20.0
    X[:, 1] = st[:, off["opp_height_max"]] * 20.0
    g0m = off["me_garbage_buckets"]
    g0o = off["opp_garbage_buckets"]
    X[:, 2] = st[:, g0m:g0m + 5].sum(axis=1) * 10.0
    X[:, 3] = st[:, g0o:g0o + 5].sum(axis=1) * 10.0
    X[:, 4] = st[:, off["me_holes_sum"]] * 10.0
    X[:, 5] = st[:, off["opp_holes_sum"]] * 10.0
    X[:, 6] = st[:, off["ren_exp_me"]] * 10.0
    X[:, 7] = st[:, off["ren_exp_opp"]] * 10.0
    X[:, 8] = st[:, off["fc_lines"]] * 10.0
    X[:, 9] = st[:, off["now"]] * 180000.0 / 1000.0  # seconds
    return X


def decode_modes(state, L):
    st = np.asarray(state)
    if len(st) == 0:
        return np.zeros((0,), dtype=np.int64)
    off = feature_offsets(L)["mode"]
    if st.shape[1] < off + 3:
        raise EvalError(f"state has {st.shape[1]} floats, cannot read Tools.mode at {off}..{off + 3}")
    m = np.asarray(st[:, off:off + 3], dtype=np.float64)
    idx = np.argmax(m, axis=1)
    has = m.sum(axis=1) > 0.0
    return np.where(has, idx, 0).astype(np.int64)


# ----------------------------------------------------------------------------------------------------------------
# Baseline models (constant prior + L2 logistic heuristic), no sklearn
# ----------------------------------------------------------------------------------------------------------------
def _standardize_fit(X_fit):
    mean = X_fit.mean(axis=0)
    std = X_fit.std(axis=0)
    std = np.where(std < 1e-8, 1.0, std)
    return mean, std


def _standardize_apply(X, mean, std):
    return (X - mean) / std


def fit_multinomial_logistic(X, y, n_classes=3, l2=1.0, max_iter=150):
    """L2 multinomial logistic regression fitted with full-batch LBFGS in float64 on CPU (deterministic)."""
    X = np.asarray(X, dtype=np.float64)
    y = np.asarray(y, dtype=np.int64)
    n, d = X.shape
    if n == 0:
        return None
    # standardize internally to keep the optimiser well conditioned
    mean = X.mean(axis=0)
    std = X.std(axis=0)
    std = np.where(std < 1e-8, 1.0, std)
    Xs = (X - mean) / std
    Xt = torch.tensor(Xs, dtype=torch.float64)
    yt = torch.tensor(y, dtype=torch.long)
    W = torch.zeros((d, n_classes), dtype=torch.float64, requires_grad=True)
    b = torch.zeros(n_classes, dtype=torch.float64, requires_grad=True)
    opt = torch.optim.LBFGS([W, b], max_iter=max_iter, tolerance_grad=1e-9, tolerance_change=1e-12,
                            line_search_fn="strong_wolfe")

    def closure():
        opt.zero_grad()
        logits = Xt @ W + b
        loss = F.cross_entropy(logits, yt) + (l2 / max(1, n)) * (W * W).sum()
        loss.backward()
        return loss
    try:
        opt.step(closure)
    except Exception:
        pass
    return dict(mean=mean, std=std, W=W.detach().numpy().copy(), b=b.detach().numpy().copy())


def predict_multinomial_logistic(model, X):
    X = np.asarray(X, dtype=np.float64)
    if model is None:
        return np.zeros((len(X), 3), dtype=np.float64)
    Xs = (X - model["mean"]) / model["std"]
    logits = Xs @ model["W"] + model["b"]
    return log_softmax_np(logits)


def fit_binary_logistic(X, y, l2=1.0, max_iter=150):
    X = np.asarray(X, dtype=np.float64)
    y = np.asarray(y, dtype=np.float64)
    n, d = X.shape
    if n == 0:
        return dict(const=predict_const(y))
    if len(np.unique(y)) < 2:
        return dict(const=float(y.mean()) if n else 0.0, degenerate=True)
    mean = X.mean(axis=0)
    std = X.std(axis=0)
    std = np.where(std < 1e-8, 1.0, std)
    Xs = (X - mean) / std
    Xt = torch.tensor(Xs, dtype=torch.float64)
    yt = torch.tensor(y, dtype=torch.float64)
    W = torch.zeros((d, 1), dtype=torch.float64, requires_grad=True)
    b = torch.zeros(1, dtype=torch.float64, requires_grad=True)
    opt = torch.optim.LBFGS([W, b], max_iter=max_iter, tolerance_grad=1e-9, tolerance_change=1e-12,
                            line_search_fn="strong_wolfe")

    def closure():
        opt.zero_grad()
        logit = (Xt @ W + b).squeeze(1)
        loss = F.binary_cross_entropy_with_logits(logit, yt) + (l2 / max(1, n)) * (W * W).sum()
        loss.backward()
        return loss
    try:
        opt.step(closure)
    except Exception:
        pass
    return dict(mean=mean, std=std, W=W.detach().numpy().copy(), b=b.detach().numpy().copy())


def predict_const(y):
    y = np.asarray(y, dtype=np.float64)
    return float(y.mean()) if len(y) else 0.0


def predict_binary_logistic(model, X):
    X = np.asarray(X, dtype=np.float64)
    if "const" in model:
        return np.full(len(X), float(model["const"]), dtype=np.float64)
    Xs = (X - model["mean"]) / model["std"]
    logit = (Xs @ model["W"]).ravel() + float(model["b"][0])
    return sigmoid_np(logit)


# ----------------------------------------------------------------------------------------------------------------
# Evaluation pipeline
# ----------------------------------------------------------------------------------------------------------------
def _meta(ds, name):
    arr = getattr(ds, name)
    return np.asarray(arr)


def _fetch_batch_state_only(ds, indices):
    """Fetch a batch while asking the dataset to skip candidate arrays when supported.

    Works before and after W1 (`AzDataset.fetch_batch(..., state_only=True)`): older readers
    raise TypeError on the unknown keyword and fall back to the plain fetch_batch call.
    """
    idx = np.asarray(indices, dtype=np.int64)
    try:
        return ds.fetch_batch(idx, state_only=True)
    except TypeError:
        return ds.fetch_batch(idx)


def _fetch_normalized(ds, indices):
    b = ds.fetch_batch(np.asarray(indices, dtype=np.int64))
    st = np.asarray(b["state"], dtype=np.float32)
    ca = np.asarray(b.get("cands", np.zeros((0, 0), dtype=np.float32)), dtype=np.float32)
    if ca.ndim == 1:
        ca = ca.reshape(0, 0) if ca.size == 0 else ca.reshape(-1, ca.shape[0])
    owner = np.asarray(b.get("owner", np.zeros((0,), dtype=np.int64)), dtype=np.int64).ravel()
    return b, st, ca, owner


FORK_LIFT_EPS_GRID = [-0.20, -0.10, -0.05, 0.0, 0.05, 0.10, 0.20]
RULE_OVERRIDE_EPS_GRID = [0.0, 0.02, 0.05, 0.10, 0.15, 0.20, 0.30]


def _simulate_rule_override(q, cw, dies, rule_idx, lam, max_dloss, eps_grid, opt_names=None):
    """Simulate VNetChooser::pick over K options using the observed production rule candidate.

    q: [N, K, 3] Q probabilities, cw: [N, K, 3] empirical cand_wdl, dies: [N, K] bool,
    rule_idx: [N] option index of Record.chosen (-1 = not one of the K options).
    Positions without a valid rule index are dropped; None is returned when none remain.
    When `opt_names` is given (e.g. ("N", "SS") or ("St", "Fi", "Ab")), each sweep row also
    carries `transitions`: per (r != b) count of taken overrides from option r to option b.
    """
    q = np.asarray(q, dtype=np.float64)
    cw = np.asarray(cw, dtype=np.float64)
    dies = np.asarray(dies, dtype=bool)
    rule_idx = np.asarray(rule_idx, dtype=np.int64).reshape(-1)
    if q.ndim != 3 or q.shape[0] == 0:
        return None
    k = int(q.shape[1])
    if k <= 0:
        return None
    if dies.ndim != 2 or dies.shape[0] != q.shape[0] or dies.shape[1] != k:
        return None
    if rule_idx.size != q.shape[0]:
        return None
    keep = (rule_idx >= 0) & (rule_idx < k)
    if not bool(keep.any()):
        return None
    q = q[keep]
    cw = cw[keep]
    dies = dies[keep]
    rule = rule_idx[keep]
    n = int(q.shape[0])
    rows = np.arange(n)

    # ---- baseline: the production rule candidate on every position --------------------------------
    s_emp = cw[:, :, 0] - lam * cw[:, :, 2]
    rule_s_emp = s_emp[rows, rule]
    rule_kill = cw[rows, rule, 0]
    rule_die = cw[rows, rule, 2]
    rule_counts = [int(x) for x in np.bincount(rule, minlength=k).tolist()]
    rule_policy = dict(
        n=n,
        mean_S_emp=float(rule_s_emp.mean()),
        emp_kill_rate=float(rule_kill.mean()),
        emp_die_rate=float(rule_die.mean()),
        rule_counts=rule_counts,
    )

    # ---- simulated VNetChooser override sweep -----------------------------------------------------
    s_pred = q[:, :, 0] - lam * q[:, :, 2]
    rule_s_pred = s_pred[rows, rule]
    rule_dies = dies[rows, rule]
    rule_loss = q[rows, rule, 2]
    any_survives = ~np.all(dies, axis=1)
    opt_ids = np.arange(k)[None, :]
    # safety gate 1: a dying option is impossible while any option survives
    gate_survive = ~(any_survives[:, None] & dies)
    # safety gate 2: never take an option whose Q loss exceeds the rule's by more than max_dloss
    # (unless the rule itself dies, or the option is the rule itself)
    gate_loss = (rule_dies[:, None] | (opt_ids == rule[:, None])
                 | (q[:, :, 2] <= rule_loss[:, None] + float(max_dloss)))
    eligible = gate_survive & gate_loss
    masked = np.where(eligible, s_pred, -np.inf)
    # np.argmax returns the first (smallest) index on ties, matching chooser.rs' strict >.
    best = np.argmax(masked, axis=1)
    best_s = np.take_along_axis(s_pred, best[:, None], axis=1).ravel()
    best_kill = np.take_along_axis(cw[:, :, 0], best[:, None], axis=1).ravel()
    best_die = np.take_along_axis(cw[:, :, 2], best[:, None], axis=1).ravel()
    rule_mean_s = rule_policy["mean_S_emp"]
    rule_mean_die = rule_policy["emp_die_rate"]
    sweep = []
    for eps in eps_grid:
        take_best = (best != rule) & (best_s > rule_s_pred + float(eps))
        chosen_s = np.where(take_best, s_emp[rows, best], rule_s_emp)
        chosen_kill = np.where(take_best, best_kill, rule_kill)
        chosen_die = np.where(take_best, best_die, rule_die)
        n_over = int(np.sum(take_best))
        mean_s = float(chosen_s.mean())
        mean_die = float(chosen_die.mean())
        transitions = {}
        if opt_names is not None:
            names = list(opt_names)
            r_taken = rule[take_best]
            b_taken = best[take_best]
            for r in range(len(names)):
                for b in range(len(names)):
                    if r == b:
                        continue
                    cnt = int(np.sum((r_taken == r) & (b_taken == b)))
                    transitions[f"{names[r]}->{names[b]}"] = cnt
        sweep.append(dict(
            eps=float(eps),
            override_rate=float(n_over / n),
            n_overrides=n_over,
            mean_S_emp=mean_s,
            delta_vs_rule=float(mean_s - rule_mean_s),
            emp_kill_rate=float(chosen_kill.mean()),
            emp_die_rate=mean_die,
            delta_die_rate=float(mean_die - rule_mean_die),
            transitions=transitions,
        ))
    return dict(rule_policy=rule_policy, override_sweep=sweep)


def _quantile_calibration(d_pred, d_emp, n_bins):
    """Quantile calibration table of predicted vs empirical paired advantage, sorted by d_pred."""
    d_pred = np.asarray(d_pred, dtype=np.float64).reshape(-1)
    d_emp = np.asarray(d_emp, dtype=np.float64).reshape(-1)
    n = int(d_pred.size)
    if n == 0:
        return []
    k = int(min(max(1, n_bins), n))
    order = np.argsort(d_pred, kind="stable")
    rows = []
    for b, idx in enumerate(np.array_split(order, k)):
        if idx.size == 0:
            continue
        rows.append(dict(
            bin=int(b),
            count=int(idx.size),
            mean_pred=float(d_pred[idx].mean()),
            mean_actual=float(d_emp[idx].mean()),
        ))
    return rows


def _empty_fork_subgroup(action_names):
    return dict(
        n=0,
        per_action={name: _action_wdl_stats([], []) for name in action_names},
    )


def _fork_subgroup_entry(q, cw, sel, dies_arr, rule_arr, lam, max_dloss,
                         action_names, opt_names):
    """One stratified fork_lift slice: n, per_action, and rule_override when n > 0."""
    sel = np.asarray(sel, dtype=bool).reshape(-1)
    n = int(np.sum(sel))
    entry = dict(
        n=n,
        per_action={
            name: _action_wdl_stats(q[sel, j], cw[sel, j])
            for j, name in enumerate(action_names)
        },
    )
    if n > 0 and dies_arr is not None and rule_arr is not None:
        if len(dies_arr) == len(q) and len(rule_arr) == len(q):
            ro = _simulate_rule_override(
                q[sel], cw[sel], np.asarray(dies_arr)[sel],
                np.asarray(rule_arr, dtype=np.int64)[sel],
                lam, max_dloss, RULE_OVERRIDE_EPS_GRID, opt_names=opt_names)
            if ro is not None:
                entry["rule_override"] = ro
    return entry


def _fork_stratified_fields(q, cw, t_ms, opp_tag, dies_arr, rule_arr, lam, max_dloss,
                            action_names, opt_names):
    """by_clock (0-30s / 30s+) and, when any opp_tag != 0, by_opp_group (ren / nonren)."""
    n = int(len(q))
    t = np.asarray(t_ms, dtype=np.int64).reshape(-1)
    if t.size != n:
        t = np.zeros(n, dtype=np.int64)
    by_clock = {}
    for key, mask in (("0-30s", t < 30000), ("30s+", t >= 30000)):
        by_clock[key] = _fork_subgroup_entry(
            q, cw, mask, dies_arr, rule_arr, lam, max_dloss, action_names, opt_names)
    out = {"by_clock": by_clock}
    opp = np.asarray(opp_tag, dtype=np.int64).reshape(-1)
    if opp.size != n:
        opp = np.zeros(n, dtype=np.int64)
    if bool(np.any(opp != 0)):
        by_group = {}
        for key, mask in (
            ("ren", (opp == OPP_TAG_SWITCH) | (opp == OPP_TAG_OPENREN)),
            ("nonren", (opp == OPP_TAG_PROD) | (opp == OPP_TAG_ATK) | (opp == OPP_TAG_STRONG)),
        ):
            by_group[key] = _fork_subgroup_entry(
                q, cw, mask, dies_arr, rule_arr, lam, max_dloss, action_names, opt_names)
        out["by_opp_group"] = by_group
    return out


def _fork_optional_dies_rule(acc, n, dies_key, rule_key):
    dies = acc.get(dies_key)
    rule = acc.get(rule_key)
    dies_arr = None
    rule_arr = None
    if dies is not None and len(dies) == n and n > 0:
        dies_arr = np.stack(dies, axis=0)
    if rule is not None and len(rule) == n:
        rule_arr = np.asarray(rule, dtype=np.int64).reshape(-1)
    return dies_arr, rule_arr


def build_fork_lift(acc, lambda_val, max_dloss=0.02):
    """Assemble section 7 (held-out fork Q calibration & unbiased policy lift) from run_evaluation accumulators."""
    n_rows = int(acc["n_rows"])
    if n_rows <= 0 or int(acc.get("n_pos_ge2", 0)) <= 0:
        return None
    lam = float(lambda_val)
    max_dloss = float(max_dloss)
    mass = np.asarray(acc["mass"], dtype=np.float64)
    prior = mass / float(n_rows)
    nz = prior > 0.0
    const_ce = float(-(prior[nz] * np.log(prior[nz])).sum())
    q_ce = float(acc["q_ce_sum"] / n_rows)
    v_ce = float(acc["v_ce_sum"] / n_rows)
    out = dict(
        lambda_val=lam,
        max_dloss=max_dloss,
        n_rows=n_rows,
        q_ce=q_ce,
        v_only_ce=v_ce,
        const_ce=const_ce,
        delta_q_vs_v=float(q_ce - v_ce),
        delta_q_vs_const=float(q_ce - const_ce),
        prior=[float(x) for x in prior],
    )

    # ---- normal_start --------------------------------------------------------
    normal = dict(n=int(len(acc["normal_q"])))
    if acc["normal_q"]:
        q = np.stack(acc["normal_q"], axis=0)      # [n, 2, 3]: Normal, StartStack
        cw = np.stack(acc["normal_cw"], axis=0)    # [n, 2, 3]
        s_pred = q[:, :, 0] - lam * q[:, :, 2]     # [n, 2]
        s_emp = cw[:, :, 0] - lam * cw[:, :, 2]
        d_pred = s_pred[:, 1] - s_pred[:, 0]
        d_emp = s_emp[:, 1] - s_emp[:, 0]
        take_net = s_pred[:, 1] > s_pred[:, 0]
        mean_s_net = float(np.where(take_net, s_emp[:, 1], s_emp[:, 0]).mean())
        sweep = []
        for eps in FORK_LIFT_EPS_GRID:
            take = d_pred >= float(eps)
            n_take = int(take.sum())
            mean_s = float(np.where(take, s_emp[:, 1], s_emp[:, 0]).mean())
            sweep.append(dict(
                eps=float(eps),
                start_rate=float(take.mean()),
                mean_S_emp=mean_s,
                mean_d_emp_taken=(float(d_emp[take].mean()) if n_take > 0 else None),
                n_taken=n_take,
            ))
        normal.update(
            always_Normal=float(s_emp[:, 0].mean()),
            always_StartStack=float(s_emp[:, 1].mean()),
            net_argmax=dict(mean_S_emp=mean_s_net, start_rate=float(take_net.mean())),
            threshold_sweep=sweep,
            calibration=_quantile_calibration(d_pred, d_emp, 10 if len(d_pred) >= 100 else 5),
            per_action={
                "Normal": _action_wdl_stats(q[:, 0], cw[:, 0]),
                "StartStack": _action_wdl_stats(q[:, 1], cw[:, 1]),
            },
        )
        normal_dies = acc.get("normal_dies")
        normal_rule = acc.get("normal_rule")
        if (normal_rule is not None
                and len(normal_rule) == len(acc["normal_q"]) == len(acc["normal_cw"])):
            rule_arr = np.asarray(normal_rule, dtype=np.int64).reshape(-1)
            if rule_arr.size == len(acc["normal_q"]):
                by_rule = {}
                for rule_val, rule_key in ((0, "rule_Normal"), (1, "rule_StartStack")):
                    split = rule_arr == rule_val
                    n_split = int(split.sum())
                    if n_split == 0:
                        by_rule[rule_key] = dict(
                            n=0, pred_d_mean=None, emp_d_mean=None, d_pearson_r=None,
                            Normal=_action_wdl_stats(q[split, 0], cw[split, 0]),
                            StartStack=_action_wdl_stats(q[split, 1], cw[split, 1]),
                        )
                    else:
                        dp = d_pred[split]
                        de = d_emp[split]
                        by_rule[rule_key] = dict(
                            n=n_split,
                            pred_d_mean=float(dp.mean()),
                            emp_d_mean=float(de.mean()),
                            d_pearson_r=pearson_r(dp, de),
                            Normal=_action_wdl_stats(q[split, 0], cw[split, 0]),
                            StartStack=_action_wdl_stats(q[split, 1], cw[split, 1]),
                        )
                normal["by_rule"] = by_rule
        if (normal_dies is not None and normal_rule is not None
                and len(normal_dies) > 0
                and len(normal_dies) == len(acc["normal_q"]) == len(normal_rule)):
            ro = _simulate_rule_override(
                q, cw, np.stack(normal_dies, axis=0),
                np.asarray(normal_rule, dtype=np.int64),
                lam, max_dloss, RULE_OVERRIDE_EPS_GRID, opt_names=("N", "SS"))
            if ro is not None:
                normal["rule_override"] = ro
        n_dies_arr, n_rule_arr = _fork_optional_dies_rule(
            acc, len(q), "normal_dies", "normal_rule")
        normal.update(_fork_stratified_fields(
            q, cw, acc.get("normal_t_ms", []), acc.get("normal_opp", []),
            n_dies_arr, n_rule_arr, lam, max_dloss,
            ("Normal", "StartStack"), ("N", "SS")))
    else:
        normal["per_action"] = {
            "Normal": _action_wdl_stats([], []),
            "StartStack": _action_wdl_stats([], []),
        }
        normal_rule = acc.get("normal_rule")
        if normal_rule is not None and len(normal_rule) == 0:
            normal["by_rule"] = {
                key: dict(n=0, pred_d_mean=None, emp_d_mean=None, d_pearson_r=None,
                          Normal=_action_wdl_stats([], []),
                          StartStack=_action_wdl_stats([], []))
                for key in ("rule_Normal", "rule_StartStack")
            }
        normal["by_clock"] = {
            key: _empty_fork_subgroup(("Normal", "StartStack"))
            for key in ("0-30s", "30s+")
        }
    out["normal_start"] = normal

    # ---- stack_step ----------------------------------------------------------
    stack = dict(n=int(len(acc["stack_q"])))
    if acc["stack_q"]:
        q = np.stack(acc["stack_q"], axis=0)       # [n, 3, 3]: Stack, Fire, Abort
        cw = np.stack(acc["stack_cw"], axis=0)     # [n, 3, 3]
        s_pred = q[:, :, 0] - lam * q[:, :, 2]     # [n, 3]
        s_emp = cw[:, :, 0] - lam * cw[:, :, 2]
        always_stack = float(s_emp[:, 0].mean())
        always_fire = float(s_emp[:, 1].mean())
        always_abort = float(s_emp[:, 2].mean())
        choice = np.argmax(s_pred, axis=1)
        chosen_s = np.take_along_axis(s_emp, choice[:, None], axis=1).ravel()
        stack.update(
            always_Stack=always_stack,
            always_Fire=always_fire,
            always_Abort=always_abort,
            net_argmax=dict(
                mean_S_emp=float(chosen_s.mean()),
                stack_pct=float(100.0 * np.mean(choice == 0)),
                fire_pct=float(100.0 * np.mean(choice == 1)),
                abort_pct=float(100.0 * np.mean(choice == 2)),
            ),
        )
        stack_dies = acc.get("stack_dies")
        stack_rule = acc.get("stack_rule")
        if (stack_dies is not None and stack_rule is not None
                and len(stack_dies) > 0
                and len(stack_dies) == len(acc["stack_q"]) == len(stack_rule)):
            ro = _simulate_rule_override(
                q, cw, np.stack(stack_dies, axis=0),
                np.asarray(stack_rule, dtype=np.int64),
                lam, max_dloss, RULE_OVERRIDE_EPS_GRID, opt_names=("St", "Fi", "Ab"))
            if ro is not None:
                stack["rule_override"] = ro
        s_dies_arr, s_rule_arr = _fork_optional_dies_rule(
            acc, len(q), "stack_dies", "stack_rule")
        stack.update(_fork_stratified_fields(
            q, cw, acc.get("stack_t_ms", []), acc.get("stack_opp", []),
            s_dies_arr, s_rule_arr, lam, max_dloss,
            ("Stack", "Fire", "Abort"), ("St", "Fi", "Ab")))
        # Pairwise Fire-Stack and Abort-Stack.
        for key, a_idx, b_idx, a_name, b_name, rate_name in [
            ("fire_stack", 0, 1, "Stack", "Fire", "fire_rate"),
            ("abort_stack", 0, 2, "Stack", "Abort", "abort_rate"),
        ]:
            d_pred = s_pred[:, b_idx] - s_pred[:, a_idx]
            d_emp = s_emp[:, b_idx] - s_emp[:, a_idx]
            take = s_pred[:, b_idx] > s_pred[:, a_idx]
            mean_s = float(np.where(take, s_emp[:, b_idx], s_emp[:, a_idx]).mean())
            stack[key] = dict(
                n=int(len(d_pred)),
                net_argmax_mean_S_emp=mean_s,
                always_Stack=always_stack,
                **{rate_name: float(take.mean())},
                **{f"always_{b_name}": (always_fire if b_idx == 1 else always_abort)},
                calibration=_quantile_calibration(d_pred, d_emp, 5),
            )
        stack["per_action"] = {
            "Stack": _action_wdl_stats(q[:, 0], cw[:, 0]),
            "Fire": _action_wdl_stats(q[:, 1], cw[:, 1]),
            "Abort": _action_wdl_stats(q[:, 2], cw[:, 2]),
        }
    else:
        stack["per_action"] = {name: _action_wdl_stats([], [])
                               for name in ("Stack", "Fire", "Abort")}
        stack["by_clock"] = {
            key: _empty_fork_subgroup(("Stack", "Fire", "Abort"))
            for key in ("0-30s", "30s+")
        }
    out["stack_step"] = stack
    return out


def run_evaluation(net, ds, eval_indices, L, batch_size, device, state_only=False,
                   lambda_val=3.0, results_override=None, max_dloss=0.02, ablate_plane="none"):
    """Run net over the selected evaluation positions in batches of positions; returns raw metrics artifacts.

    With state_only=True only the state head is evaluated (`net.eval_state`, or `net(st, empty_ca, empty_owner)`
    when `eval_state` is absent); candidate forward passes and candidate metrics are skipped.
    `results_override` optionally supplies near-horizon signed pseudo-results (+1/-1/0) per dataset record.
    `ablate_plane` zeroes 24x10 board-plane slices (me/opp candidate) in the net input copy only.
    """
    eval_indices = np.asarray(eval_indices, dtype=np.int64)
    n_eval = len(eval_indices)
    flags_all = _meta(ds, "flags")
    t_ms_all = _meta(ds, "t_ms")
    result_all = (np.asarray(results_override, dtype=np.int64)
                  if results_override is not None else _meta(ds, "result"))
    aux_all = _meta(ds, "aux")
    game_id_all = _meta(ds, "game_id")
    n_cands_all = _meta(ds, "n_cands")
    chosen_all = _meta(ds, "chosen")
    dies_off = int(L["CAND_MODES"]) + 8 + int(L["PLANE"]) + int(L["COLSUM"]) + 2

    v_logits_parts, v_aux_parts, results_parts, flags_parts, modes_parts = [], [], [], [], []
    game_ids_parts = []
    # candidate metric accumulators
    std_sum = 0.0; std_count = 0
    traj_count = 0; rank_q_sum = 0.0; top1_q = 0; rank_p_sum = 0.0; top1_p = 0
    q_ce_sum = 0.0; v_ce_traj_sum = 0.0
    fork_ce_sum = 0.0; fork_ce_count = 0; fork_top_agree = 0; fork_top_count = 0
    fork_pred_scores, fork_targ_scores = [], []
    fork_by_kind_acc = {}
    # Held-out fork Q calibration & unbiased policy lift accumulators (all unmasked fork rows).
    fl_acc = dict(q_ce_sum=0.0, v_ce_sum=0.0, n_rows=0, n_pos_ge2=0,
                  mass=np.zeros(3, dtype=np.float64),
                  normal_q=[], normal_cw=[], stack_q=[], stack_cw=[],
                  normal_dies=[], normal_rule=[], stack_dies=[], stack_rule=[],
                  normal_opp=[], normal_t_ms=[], stack_opp=[], stack_t_ms=[])
    cand_positions = 0
    n_state_only = 0

    net.eval()
    for start in range(0, n_eval, batch_size):
        idx = eval_indices[start:start + batch_size]
        B = len(idx)
        if state_only:
            b = _fetch_batch_state_only(ds, idx)
            st_np = np.array(b["state"], dtype=np.float32, copy=True)
            ca_np = np.zeros((0, int(L.get("CAND", 0))), dtype=np.float32)
            owner_np = np.zeros((0,), dtype=np.int64)
        else:
            b, st_np, ca_np, owner_np = _fetch_normalized(ds, idx)
            st_np = np.array(st_np, dtype=np.float32, copy=True)
            ca_np = np.array(ca_np, dtype=np.float32, copy=True)
        # --ablate-plane diagnostic: zero exact 24x10 board-plane slices in the net input copy only.
        plane_len = int(L["PLANE"])
        side_len = int(L["SIDE"])
        cand_plane_off = int(L["CAND_MODES"]) + 8
        if ablate_plane in ("me", "all") and st_np.shape[0] > 0:
            st_np[:, 0:plane_len] = 0.0
        if ablate_plane in ("opp", "all") and st_np.shape[0] > 0:
            st_np[:, side_len:side_len + plane_len] = 0.0
        if (not state_only) and ablate_plane in ("cand", "all") and ca_np.shape[0] > 0:
            ca_np[:, cand_plane_off:cand_plane_off + plane_len] = 0.0
        st = torch.from_numpy(np.ascontiguousarray(st_np, dtype=np.float32)).to(device)
        if state_only:
            with torch.no_grad():
                if hasattr(net, "eval_state"):
                    _hs, v_wdl, v_aux = net.eval_state(st)
                else:
                    empty_ca = st.new_zeros((0, int(L.get("CAND", 0))))
                    empty_owner = torch.zeros((0,), dtype=torch.long, device=device)
                    out0 = net(st, empty_ca, empty_owner)
                    v_wdl, v_aux = out0[0], out0[1]
            q_np = np.zeros((0, 3), dtype=np.float64)
            pol_np = np.zeros((0,), dtype=np.float64)
            M = 0
        else:
            ca = torch.from_numpy(np.ascontiguousarray(ca_np, dtype=np.float32)).to(device)
            owner = torch.from_numpy(np.ascontiguousarray(owner_np, dtype=np.int64)).to(device)
            with torch.no_grad():
                out = net(st, ca, owner)
            if len(out) != 4:
                raise EvalError(f"net.forward returned {len(out)} values, expected (v_wdl, v_aux, q_wdl, pol)")
            v_wdl, v_aux, q_wdl, pol = out
            q_np = q_wdl.detach().cpu().numpy().astype(np.float64)
            pol_np = pol.detach().cpu().numpy().astype(np.float64).reshape(-1)
            M = q_np.shape[0]
        v_wdl_np = v_wdl.detach().cpu().numpy().astype(np.float64)
        v_aux_np = v_aux.detach().cpu().numpy().astype(np.float64)

        flags = np.asarray(flags_all[idx], dtype=np.uint32)
        results = np.asarray(result_all[idx], dtype=np.int64)
        aux_true = np.asarray(aux_all[idx], dtype=np.float64)
        modes = decode_modes(st_np, L)
        v_logits_parts.append(v_wdl_np); v_aux_parts.append(v_aux_np)
        results_parts.append(results); flags_parts.append(flags); modes_parts.append(modes)
        game_ids_parts.append(np.asarray(game_id_all[idx]))
        if state_only:
            continue
        n_local = np.asarray(n_cands_all[idx], dtype=np.int64)
        chosen_local = np.asarray(chosen_all[idx], dtype=np.int64)
        # Validate candidate row counts / owner mapping.
        counts = np.bincount(owner_np, minlength=B).astype(np.int64) if M > 0 else np.zeros(B, dtype=np.int64)
        if M > 0 and (len(owner_np) != int(n_local.sum()) or not np.array_equal(counts, n_local)):
            # Be tolerant if P2 fetch_batch returns all candidate rows in order; use prefix sums from n_local.
            if int(n_local.sum()) != M:
                raise EvalError(f"candidate rows M={M} != sum(n_cands)={int(n_local.sum())} for batch")
        if M != int(n_local.sum()):
            raise EvalError(f"candidate rows M={M} != sum(n_cands)={int(n_local.sum())} for batch")
        policy_np = np.asarray(b.get("policy", np.full(M, -1.0, dtype=np.float32)), dtype=np.float64).reshape(-1)
        cw_np = np.asarray(b.get("cand_wdl", np.full((M, 3), -1.0, dtype=np.float32)), dtype=np.float64)
        if cw_np.size == 0 and M > 0:
            cw_np = np.full((M, 3), -1.0, dtype=np.float64)
        cw_np = cw_np.reshape(M, 3)

        # Candidate outputs are computed for all candidate rows. Precompute per-row transforms in numpy.
        if M > 0:
            q_logp = log_softmax_np(q_np)
            q_prob = np.exp(q_logp)
            q_score = q_prob[:, 0] - float(lambda_val) * q_prob[:, 2]
        else:
            q_logp = q_prob = q_score = np.zeros((0, 3 if M == 0 else 0))
        # V CE per position for trajectory comparison.
        v_logp_local = log_softmax_np(v_wdl_np)
        cls_local = class_index(results)
        v_ce_local = -v_logp_local[np.arange(B), cls_local]
        offsets = np.concatenate([[0], np.cumsum(n_local)]).astype(np.int64)
        for i in range(B):
            n = int(n_local[i])
            a, b_end = int(offsets[i]), int(offsets[i + 1])
            if n == 0:
                n_state_only += 1
            if n < 2:
                continue
            cand_positions += 1
            sl = slice(a, b_end)
            qsc = q_score[sl]
            std_sum += float(np.std(qsc, ddof=0))
            std_count += 1
            fork = bool(int(flags[i]) & FLAG_HAS_CAND_WDL)
            ch = int(chosen_local[i])
            res_i = int(results[i])
            cls_i = int(cls_local[i])
            if (not fork) and (0 <= ch < n):
                q_c = qsc[ch]
                rank_q_sum += 1.0 + float(np.sum(qsc > q_c))
                top1_q += int(int(np.argmax(qsc)) == ch)
                polsl = pol_np[sl]
                p_c = polsl[ch]
                rank_p_sum += 1.0 + float(np.sum(polsl > p_c))
                top1_p += int(int(np.argmax(polsl)) == ch)
                q_ce_sum += float(-q_logp[a + ch, cls_i])
                v_ce_traj_sum += float(v_ce_local[i])
                traj_count += 1
            if fork:
                tgt = cw_np[sl]
                valid = tgt[:, 0] >= 0.0
                nv = int(valid.sum())
                if nv > 0:
                    ce_rows = -(tgt[valid] * q_logp[sl][valid]).sum(axis=1)
                    fork_ce_sum += float(ce_rows.sum())
                    fork_ce_count += nv
                    # Section 7 accumulators: q_ce vs v_only_ce vs constant prior, grouped by decoded mode.
                    fl_acc["q_ce_sum"] += float(ce_rows.sum())
                    fl_acc["v_ce_sum"] += float(
                        -(tgt[valid] * v_logp_local[i]).sum(axis=1).sum())
                    fl_acc["n_rows"] += nv
                    if nv >= 2:
                        fl_acc["n_pos_ge2"] += 1
                    fl_acc["mass"] += tgt[valid].sum(axis=0)
                    modes_fl = np.argmax(ca_np[sl][valid][:, :7], axis=1)
                    by_mode = {}
                    for k_m, m_v in enumerate(modes_fl):
                        by_mode.setdefault(int(m_v), k_m)
                    qpv = q_prob[sl][valid]
                    cwv = tgt[valid]
                    dies_v = (ca_np[sl][valid][:, dies_off] > 0.5)
                    valid_indices = np.nonzero(valid)[0]
                    rule_matches = np.nonzero(valid_indices == ch)[0]
                    pos_in_valid = int(rule_matches[0]) if rule_matches.size > 0 else -1
                    opp_tag_i = (int(flags[i]) >> FLAG_OPP_SHIFT) & 7
                    t_ms_i = int(t_ms_all[int(idx[i])])
                    if 0 in by_mode and 1 in by_mode:
                        rows2 = [by_mode[0], by_mode[1]]
                        fl_acc["normal_q"].append(qpv[rows2].copy())
                        fl_acc["normal_cw"].append(cwv[rows2].copy())
                        fl_acc["normal_dies"].append(dies_v[rows2].copy())
                        fl_acc["normal_opp"].append(opp_tag_i)
                        fl_acc["normal_t_ms"].append(t_ms_i)
                        if pos_in_valid == by_mode[0]:
                            fl_acc["normal_rule"].append(0)
                        elif pos_in_valid == by_mode[1]:
                            fl_acc["normal_rule"].append(1)
                        else:
                            fl_acc["normal_rule"].append(-1)
                    if all(m_v in by_mode for m_v in (2, 3, 5)):
                        rows3 = [by_mode[2], by_mode[3], by_mode[5]]
                        fl_acc["stack_q"].append(qpv[rows3].copy())
                        fl_acc["stack_cw"].append(cwv[rows3].copy())
                        fl_acc["stack_dies"].append(dies_v[rows3].copy())
                        fl_acc["stack_opp"].append(opp_tag_i)
                        fl_acc["stack_t_ms"].append(t_ms_i)
                        if pos_in_valid == by_mode[2]:
                            fl_acc["stack_rule"].append(0)
                        elif pos_in_valid == by_mode[3]:
                            fl_acc["stack_rule"].append(1)
                        elif pos_in_valid == by_mode[5]:
                            fl_acc["stack_rule"].append(2)
                        else:
                            fl_acc["stack_rule"].append(-1)
                    pred_sc = qsc[valid]
                    targ_sc = tgt[valid, 0] - float(lambda_val) * tgt[valid, 2]
                    fork_pred_scores.append(pred_sc)
                    fork_targ_scores.append(targ_sc)
                    if nv >= 1:
                        fork_top_agree += int(int(np.argmax(pred_sc)) == int(np.argmax(targ_sc)))
                        fork_top_count += 1
                    # Phase-2 fork breakdown by decoded candidate mode / wait kind.
                    ca_valid = ca_np[sl][valid]
                    cand_modes_v = np.argmax(ca_valid[:, :7], axis=1)
                    wait_off = int(L["CAND"]) - 8
                    wait_kinds_v = np.argmax(ca_valid[:, wait_off:wait_off + 5], axis=1)
                    modes_present = set(int(m) for m in cand_modes_v)
                    if bool(np.any(wait_kinds_v > 0)):
                        kind = "wait_fork"
                    elif 6 in modes_present:
                        kind = "pc"
                    elif (0 in modes_present) and (1 in modes_present):
                        kind = "normal_start"
                    elif any(m in modes_present for m in (2, 3, 5)):
                        kind = "stack_step"
                    else:
                        kind = "other"
                    acc = fork_by_kind_acc.setdefault(kind, dict(
                        n_positions=0, ce_sum=0.0, ce_rows=0, pred=[], targ=[],
                        top1_hits=0, top1_pos=0, pol_sum=0.0, pol_active=0))
                    acc["n_positions"] += 1
                    acc["ce_sum"] += float(ce_rows.sum())
                    acc["ce_rows"] += nv
                    acc["pred"].append(pred_sc)
                    acc["targ"].append(targ_sc)
                    acc["top1_hits"] += int(int(np.argmax(pred_sc)) == int(np.argmax(targ_sc)))
                    acc["top1_pos"] += 1
                    pol_rows = policy_np[sl]
                    pm = pol_rows >= 0.0
                    if int(pm.sum()) >= 2 and float(pol_rows[pm].sum()) > 0.5:
                        p_logp = log_softmax_np(pol_np[sl][pm])
                        acc["pol_sum"] += float(-(pol_rows[pm] * p_logp).sum())
                        acc["pol_active"] += 1

    fork_by_kind = {}
    for kind in sorted(fork_by_kind_acc):
        acc = fork_by_kind_acc[kind]
        fork_by_kind[kind] = dict(
            n_positions=int(acc["n_positions"]),
            soft_ce_rows=int(acc["ce_rows"]),
            q_soft_ce=(acc["ce_sum"] / acc["ce_rows"]) if acc["ce_rows"] else None,
            pearson_r=(pearson_r(np.concatenate(acc["pred"]), np.concatenate(acc["targ"]))
                       if acc["pred"] else None),
            top1_agreement=(acc["top1_hits"] / acc["top1_pos"]) if acc["top1_pos"] else None,
            pol_ce=(acc["pol_sum"] / acc["pol_active"]) if acc["pol_active"] else None,
        )

    out = dict(
        v_logits=np.concatenate(v_logits_parts) if v_logits_parts else np.zeros((0, 3)),
        v_aux=np.concatenate(v_aux_parts) if v_aux_parts else np.zeros((0, 0)),
        results=np.concatenate(results_parts) if results_parts else np.zeros((0,), np.int64),
        flags=np.concatenate(flags_parts) if flags_parts else np.zeros((0,), np.uint32),
        modes=np.concatenate(modes_parts) if modes_parts else np.zeros((0,), np.int64),
        game_ids=np.concatenate(game_ids_parts) if game_ids_parts else np.zeros((0,), np.int64),
        aux_true=None,  # filled by caller from dataset metadata (eval indices)
        fork_lift=(None if state_only else build_fork_lift(fl_acc, lambda_val, float(max_dloss))),
        candidates=dict(
            skipped_state_only=bool(state_only),
            positions_with_cands_ge2=int(cand_positions),
            positions_state_only=(int(np.sum(np.asarray(n_cands_all[eval_indices], dtype=np.int64) == 0))
                                  if (state_only and n_eval) else int(n_state_only)),
            mean_within_pos_q_score_std=(std_sum / std_count) if std_count else None,
            mean_within_pos_std_n=int(std_count),
            trajectory_n=int(traj_count),
            trajectory_mean_rank_q=(rank_q_sum / traj_count) if traj_count else None,
            trajectory_top1_match_q=(top1_q / traj_count) if traj_count else None,
            trajectory_mean_rank_policy=(rank_p_sum / traj_count) if traj_count else None,
            trajectory_top1_match_policy=(top1_p / traj_count) if traj_count else None,
            trajectory_q_ce=(q_ce_sum / traj_count) if traj_count else None,
            trajectory_v_ce=(v_ce_traj_sum / traj_count) if traj_count else None,
            fork_soft_ce=(fork_ce_sum / fork_ce_count) if fork_ce_count else None,
            fork_soft_ce_rows=int(fork_ce_count),
            fork_pearson_r=pearson_r(np.concatenate(fork_pred_scores), np.concatenate(fork_targ_scores))
            if fork_pred_scores else None,
            fork_top1_agreement=(fork_top_agree / fork_top_count) if fork_top_count else None,
            fork_top1_positions=int(fork_top_count),
            fork_by_kind=fork_by_kind,
        ),
    )
    return out


def heuristic_baseline_metrics(X, flags, results, aux_true, eval_mask, fit_mask):
    """Fit constant-prior + L2 logistic heuristics on fit_mask, evaluate on eval_mask."""
    eval_idx = np.where(eval_mask)[0]
    fit_idx = np.where(fit_mask)[0]
    n_eval = len(eval_idx)
    fit_note = "train_split" if (fit_idx.size > 0 and not np.array_equal(fit_idx, eval_idx)) else "eval/all"
    if fit_idx.size == 0:
        fit_idx = eval_idx
        fit_note = "eval/all"
    # Constant prior ------------------------------------------------------------------------------------------
    cls_fit = class_index(results[fit_idx])
    counts = np.bincount(cls_fit, minlength=3).astype(np.float64)
    prior = counts / max(1.0, counts.sum())
    cls_eval = class_index(results[eval_idx])
    if n_eval == 0:
        const = dict(n=0, prior=prior.tolist(), wdl_ce=None, wdl_brier=None,
                     pred_mean=prior.tolist(), empirical_mean=None)
    else:
        onehot = np.zeros((n_eval, 3), dtype=np.float64)
        onehot[np.arange(n_eval), cls_eval] = 1.0
        probs = np.tile(prior, (n_eval, 1))
        ce = float(-np.log(np.clip(prior[cls_eval], 1e-300, 1.0)).mean())
        brier = float(((probs - onehot) ** 2).sum(axis=-1).mean())
        const = dict(n=int(n_eval), prior=prior.tolist(), wdl_ce=ce, wdl_brier=brier,
                     pred_mean=prior.tolist(), empirical_mean=onehot.mean(axis=0).tolist())
    # Heuristic logistic baseline ------------------------------------------------------------------------------
    X_eval = X[eval_idx]
    y_eval = results[eval_idx]
    # multinomial WDL logistic
    model_wdl = fit_multinomial_logistic(X[fit_idx], class_index(results[fit_idx]), n_classes=3, l2=1.0)
    wdl_logp_eval_all = None
    if n_eval > 0 and fit_idx.size > 0:
        logp = predict_multinomial_logistic(model_wdl, X_eval)
        wdl_logp_eval_all = logp
        probs = np.exp(logp)
        onehot = np.zeros((n_eval, 3), dtype=np.float64)
        onehot[np.arange(n_eval), cls_eval] = 1.0
        wdl_ce = float(-logp[np.arange(n_eval), cls_eval].mean())
        wdl_brier = float(((probs - onehot) ** 2).sum(axis=-1).mean())
        loss_auc = roc_auc(y_eval < 0, probs[:, 2])
        win_auc = roc_auc(y_eval > 0, probs[:, 0])
        pred_mean = probs.mean(axis=0).tolist()
    else:
        wdl_ce = wdl_brier = loss_auc = win_auc = None
        pred_mean = None
    # binary died20 logistic (unmasked FLAG_CENSORED_20S == 0)
    m20_fit = (flags[fit_idx] & FLAG_CENSORED_20S) == 0
    fit20 = fit_idx[m20_fit]
    m20_eval = (flags[eval_idx] & FLAG_CENSORED_20S) == 0
    eval20 = eval_idx[m20_eval]
    model20 = None
    p20_eval_all = None
    p0 = None
    died20_const_n = 0
    died20_const_bce = None
    died20_const_brier = None
    if fit20.size > 0:
        y20_fit = (aux_true[fit20, 0] >= 0.5).astype(np.float64)
        # Constant died20 prior on the exact same uncensored fit slice as the logistic baseline.
        p0 = float(np.clip(np.mean(y20_fit), 1e-12, 1.0 - 1e-12))
        model20 = fit_binary_logistic(X[fit20], y20_fit, l2=1.0)
        if n_eval > 0:
            # Predictions for ALL eval rows so temporal buckets can reuse the fitted model without refitting.
            p20_eval_all = predict_binary_logistic(model20, X[eval_idx])
    if fit20.size > 0 and eval20.size > 0:
        y20_eval = (aux_true[eval20, 0] >= 0.5).astype(np.float64)
        p20 = predict_binary_logistic(model20, X[eval20])
        died20_auc = roc_auc(y20_eval, p20)
        died20_bce = binary_bce_from_logits(np.log(np.clip(p20, 1e-12, 1 - 1e-12) /
                                                    np.clip(1 - p20, 1e-12, 1)), y20_eval)
        died20_brier = float(np.mean((p20 - y20_eval) ** 2))
        died20_n = int(eval20.size)
        died20_const_n = int(eval20.size)
        died20_const_bce = binary_bce_from_logits(np.log(p0 / (1.0 - p0)), y20_eval)
        died20_const_brier = float(np.mean((p0 - y20_eval) ** 2))
    else:
        died20_auc = died20_bce = died20_brier = None
        died20_n = 0
    const["died20_n"] = died20_const_n
    const["died20_prior"] = p0
    const["died20_bce"] = died20_const_bce
    const["died20_brier"] = died20_const_brier
    return dict(constant=const,
                heuristic=dict(fit_on=fit_note, fit_n=int(fit_idx.size), n=int(n_eval),
                               wdl_ce=wdl_ce, wdl_brier=wdl_brier, pred_mean=pred_mean,
                               roc_auc_loss=loss_auc, roc_auc_win=win_auc,
                               died20_roc_auc=died20_auc, died20_bce=died20_bce,
                               died20_brier=died20_brier, died20_n=died20_n),
                model20=model20,
                p20_eval_all=p20_eval_all,
                wdl_logp_eval_all=wdl_logp_eval_all)


# ----------------------------------------------------------------------------------------------------------------
# Baseline deltas, Gate G5 checklist, and temporal breakdowns
# ----------------------------------------------------------------------------------------------------------------
G5_THRESHOLDS = dict(ce_delta=-0.05, brier_delta=-0.03, died20_auc=0.80,
                     loss_auc=0.65, loss_auc_target=0.70)

TTE_BINS = [(0.0, 10.0, "0-10s"), (10.0, 20.0, "10-20s"), (20.0, 40.0, "20-40s"),
            (40.0, 80.0, "40-80s"), (80.0, None, "80s+")]
CLOCK_BINS = [(0.0, 30.0, "0-30s"), (30.0, 90.0, "30-90s"), (90.0, None, "90s+")]
TEMPORAL_TTE_NOTE = ("tte_est is estimated from max(t_ms) per game (~1-2 s resolution), not from the true "
                     "game-over timestamp; game key = (dirname(abspath(file)), game_id).")


def _delta_vs(net, base):
    if net is None or base is None:
        return None
    return float(net) - float(base)


def compute_deltas_and_g5(state_overall, aux_metrics, baselines):
    """Signed deltas (net - baseline; negative is better for losses) and the exact Gate G5 checklist."""
    so = state_overall or {}
    au = (aux_metrics or {}).get("died20") or {}
    const = (baselines or {}).get("constant") or {}
    heur = (baselines or {}).get("heuristic") or {}
    net_vals = dict(
        wdl_ce=so.get("wdl_ce"), wdl_brier=so.get("wdl_brier"),
        roc_auc_loss=so.get("roc_auc_loss"), roc_auc_win=so.get("roc_auc_win"),
        died20_roc_auc=au.get("roc_auc"), died20_bce=au.get("bce"), died20_brier=au.get("brier"),
    )
    const_vals = dict(
        wdl_ce=const.get("wdl_ce"), wdl_brier=const.get("wdl_brier"),
        died20_bce=const.get("died20_bce"), died20_brier=const.get("died20_brier"),
    )
    heur_vals = dict(
        wdl_ce=heur.get("wdl_ce"), wdl_brier=heur.get("wdl_brier"),
        roc_auc_loss=heur.get("roc_auc_loss"), roc_auc_win=heur.get("roc_auc_win"),
        died20_roc_auc=heur.get("died20_roc_auc"), died20_bce=heur.get("died20_bce"),
        died20_brier=heur.get("died20_brier"),
    )
    vs_constant = {k: _delta_vs(net_vals[k], const_vals[k])
                   for k in ("wdl_ce", "wdl_brier", "died20_bce", "died20_brier")}
    vs_heuristic = {k: _delta_vs(net_vals[k], heur_vals[k])
                    for k in ("wdl_ce", "wdl_brier", "roc_auc_loss", "roc_auc_win",
                              "died20_roc_auc", "died20_bce", "died20_brier")}
    deltas = dict(vs_constant=vs_constant, vs_heuristic=vs_heuristic)
    th = dict(G5_THRESHOLDS)
    ce_delta_ok = bool(vs_constant["wdl_ce"] is not None and vs_constant["wdl_ce"] <= th["ce_delta"])
    brier_delta_ok = bool(vs_constant["wdl_brier"] is not None
                          and vs_constant["wdl_brier"] <= th["brier_delta"])
    died20_auc_ok = bool(au.get("roc_auc") is not None and float(au["roc_auc"]) >= th["died20_auc"])
    loss_auc_ok = bool(so.get("roc_auc_loss") is not None
                       and float(so["roc_auc_loss"]) >= th["loss_auc"])
    loss_auc_target_ok = bool(so.get("roc_auc_loss") is not None
                              and float(so["roc_auc_loss"]) >= th["loss_auc_target"])
    g5 = dict(
        ce_delta_ok=ce_delta_ok,
        brier_delta_ok=brier_delta_ok,
        died20_auc_ok=died20_auc_ok,
        loss_auc_ok=loss_auc_ok,
        loss_auc_target_ok=loss_auc_target_ok,
        thresholds=th,
    )
    g5["pass"] = bool(ce_delta_ok and brier_delta_ok and died20_auc_ok and loss_auc_ok)
    return deltas, g5


def _const_wdl_metrics(prior, results):
    results = np.asarray(results)
    n = len(results)
    if n == 0:
        return dict(wdl_ce=None, wdl_brier=None)
    prior = np.asarray(prior, dtype=np.float64)
    cls = class_index(results)
    onehot = np.zeros((n, 3), dtype=np.float64)
    onehot[np.arange(n), cls] = 1.0
    probs = np.tile(prior, (n, 1))
    ce = float(-np.log(np.clip(prior[cls], 1e-300, 1.0)).mean())
    brier = float(((probs - onehot) ** 2).sum(axis=-1).mean())
    return dict(wdl_ce=ce, wdl_brier=brier)


def _died20_subset_metrics(v20_logits_all, aux_true, flags, mask, p20_all=None):
    """died20 metrics for eval records selected by `mask` (censored-20s records excluded)."""
    flags = np.asarray(flags, dtype=np.uint32)
    mask = np.asarray(mask, dtype=bool)
    m = mask & ((flags & FLAG_CENSORED_20S) == 0)
    n20 = int(m.sum())
    out = dict(n=0, pos_rate=None, bce=None, brier=None, roc_auc=None,
               heur_bce=None, heur_brier=None, heur_roc_auc=None)
    if n20 == 0:
        return out
    logit = np.asarray(v20_logits_all, dtype=np.float64)[m]
    y = (np.asarray(aux_true, dtype=np.float64)[m, 0] >= 0.5).astype(np.float64)
    p = sigmoid_np(logit)
    out.update(n=n20, pos_rate=float(y.mean()), bce=binary_bce_from_logits(logit, y),
               brier=float(np.mean((p - y) ** 2)), roc_auc=roc_auc(y, p))
    if p20_all is not None:
        ph = np.clip(np.asarray(p20_all, dtype=np.float64)[m], 1e-12, 1.0 - 1e-12)
        logit_h = np.log(ph / (1.0 - ph))
        out["heur_bce"] = binary_bce_from_logits(logit_h, y)
        out["heur_brier"] = float(np.mean((ph - y) ** 2))
        out["heur_roc_auc"] = roc_auc(y, ph)
    return out


def temporal_breakdowns(v_logits, v_aux, results, flags, aux_true, const_prior,
                        p20_eval_all, tte_s, t_ms, heur_wdl_logp=None):
    """Time-to-end, within-loss died20, and match-clock breakdowns over the eval records."""
    v_logits = np.asarray(v_logits, dtype=np.float64)
    v_aux = np.asarray(v_aux, dtype=np.float64)
    results = np.asarray(results, dtype=np.int64)
    flags = np.asarray(flags, dtype=np.uint32)
    aux_true = np.asarray(aux_true, dtype=np.float64)
    n = len(results)
    tte_s = np.asarray(tte_s, dtype=np.float64).reshape(-1)
    t_ms = np.asarray(t_ms, dtype=np.float64).reshape(-1)
    heur_wdl_logp = None if heur_wdl_logp is None else np.asarray(heur_wdl_logp, dtype=np.float64)
    if heur_wdl_logp is not None and (heur_wdl_logp.ndim != 2 or heur_wdl_logp.shape != (n, 3)):
        heur_wdl_logp = None
    if n == 0:
        v20_all = np.zeros((0,), dtype=np.float64)
    elif v_aux.ndim == 2 and v_aux.shape[0] == n and v_aux.shape[1] >= 1:
        v20_all = v_aux[:, 0]
    else:
        v20_all = np.zeros(n, dtype=np.float64)
    if const_prior is None:
        const_prior = [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]
    p20_all = None if p20_eval_all is None else np.asarray(p20_eval_all, dtype=np.float64).reshape(-1)
    empty_logits = np.zeros((0, 3), dtype=np.float64)
    empty_results = np.zeros((0,), dtype=np.int64)

    # A) WDL + died20 by estimated time to game end, decided games only.
    decided = results != 0
    by_tte = []
    for lo, hi, label in TTE_BINS:
        m = decided & (tte_s >= lo)
        if hi is not None:
            m = m & (tte_s < hi)
        sub = np.where(m)[0]
        sm = (state_value_metrics(v_logits[sub], results[sub]) if sub.size
              else state_value_metrics(empty_logits, empty_results))
        cm = _const_wdl_metrics(const_prior, results[sub])
        hm = (state_value_metrics(heur_wdl_logp[sub], results[sub])
              if (heur_wdl_logp is not None and sub.size) else None)
        d20 = _died20_subset_metrics(v20_all, aux_true, flags, m, p20_all)
        by_tte.append(dict(
            label=label, lo_s=lo, hi_s=hi, n=int(sub.size),
            wdl_ce=sm["wdl_ce"], wdl_brier=sm["wdl_brier"],
            const_wdl_ce=cm["wdl_ce"], const_wdl_brier=cm["wdl_brier"],
            heur_wdl_ce=(hm["wdl_ce"] if hm is not None else None),
            roc_auc_loss=sm["roc_auc_loss"], roc_auc_win=sm["roc_auc_win"],
            heur_roc_auc_loss=(hm["roc_auc_loss"] if hm is not None else None),
            heur_roc_auc_win=(hm["roc_auc_win"] if hm is not None else None),
            died20_n=d20["n"], died20_pos_rate=d20["pos_rate"],
            died20_bce=d20["bce"], died20_roc_auc=d20["roc_auc"],
            heur_died20_roc_auc=d20["heur_roc_auc"]))
    # B) died20 inside losing games only (uncensored), immune to opponent-identity shortcuts.
    m_loss = (results == -1) & ((flags & FLAG_CENSORED_20S) == 0)
    dl = _died20_subset_metrics(v20_all, aux_true, flags, m_loss, p20_all)
    died_within = dict(n=dl["n"], pos_rate=dl["pos_rate"],
                       net_bce=dl["bce"], net_brier=dl["brier"], net_roc_auc=dl["roc_auc"],
                       heur_bce=dl["heur_bce"], heur_brier=dl["heur_brier"],
                       heur_roc_auc=dl["heur_roc_auc"])
    # C) WDL + died20 by match clock t_ms over all eval records.
    clock_s = t_ms / 1000.0
    by_clock = []
    for lo, hi, label in CLOCK_BINS:
        m = clock_s >= lo
        if hi is not None:
            m = m & (clock_s < hi)
        sub = np.where(m)[0]
        sm = (state_value_metrics(v_logits[sub], results[sub]) if sub.size
              else state_value_metrics(empty_logits, empty_results))
        d20 = _died20_subset_metrics(v20_all, aux_true, flags, m, p20_all)
        by_clock.append(dict(label=label, lo_s=lo, hi_s=hi, n=int(sub.size),
                             wdl_ce=sm["wdl_ce"], roc_auc_loss=sm["roc_auc_loss"],
                             died20_n=d20["n"], died20_pos_rate=d20["pos_rate"],
                             died20_roc_auc=d20["roc_auc"],
                             heur_died20_roc_auc=d20["heur_roc_auc"]))
    return dict(note=TEMPORAL_TTE_NOTE, by_tte_decided=by_tte,
                died20_within_losses=died_within, by_clock_t=by_clock)


def compute_tte_est(ds, game_ids, t_ms, eval_indices):
    """Per-eval-record estimated seconds to end of game: (max(t_ms) in game - t_ms) / 1000."""
    game_ids = np.asarray(game_ids, dtype=np.int64).reshape(-1)
    t_ms = np.asarray(t_ms, dtype=np.int64).reshape(-1)
    eval_indices = np.asarray(eval_indices, dtype=np.int64).reshape(-1)
    N = len(game_ids)
    if N == 0:
        return np.zeros((0,), dtype=np.float64)
    dir_ids = np.zeros(N, dtype=np.int64)
    paths = getattr(ds, "paths", None)
    file_idx = getattr(ds, "file_idx", None)
    try:
        if paths is not None and file_idx is not None:
            fi = np.asarray(file_idx, dtype=np.int64).reshape(-1)
            if fi.shape[0] == N and len(paths) > 0:
                dir_map = {}
                per_file = np.empty(len(paths), dtype=np.int64)
                for i, p in enumerate(paths):
                    d = os.path.dirname(os.path.abspath(p))
                    if d not in dir_map:
                        dir_map[d] = len(dir_map)
                    per_file[i] = dir_map[d]
                if fi.min() >= 0 and fi.max() < len(paths):
                    dir_ids = per_file[fi]
    except Exception:
        dir_ids = np.zeros(N, dtype=np.int64)
    keys = np.empty(N, dtype=[("dir", np.int64), ("game", np.int64)])
    keys["dir"] = dir_ids
    keys["game"] = game_ids
    _uniq, inverse = np.unique(keys, return_inverse=True)
    inverse = np.asarray(inverse).reshape(-1)
    end_max = np.zeros(int(inverse.max()) + 1, dtype=np.int64)
    np.maximum.at(end_max, inverse, t_ms)
    tte = np.maximum(0.0, (end_max[inverse[eval_indices]] - t_ms[eval_indices]) / 1000.0)
    return tte.astype(np.float64)


# ----------------------------------------------------------------------------------------------------------------
# Reporting
# ----------------------------------------------------------------------------------------------------------------
def _f(v, fmt="{:.4f}"):
    if v is None:
        return "n/a"
    try:
        if isinstance(v, float) and (math.isnan(v) or math.isinf(v)):
            return "nan"
    except Exception:
        pass
    return fmt.format(v)


def _render_rule_override_lines(ro, max_dloss, indent="    "):
    """Compact table for the simulated VNetChooser override sweep (section 7)."""
    rp = ro.get("rule_policy") or {}
    lines = []
    lines.append(
        f"{indent}rule_override [rule = Record.chosen (production rule on --boundary-sample shards)]  "
        f"max_dloss={_f(max_dloss, '{:.3f}')}  n={rp.get('n', 0)}  "
        f"rule_policy: mean_S_emp={_f(rp.get('mean_S_emp'), '{:.4f}')}  "
        f"emp_kill_rate={_f(rp.get('emp_kill_rate'), '{:.4f}')}  "
        f"emp_die_rate={_f(rp.get('emp_die_rate'), '{:.4f}')}  "
        f"rule_counts={rp.get('rule_counts')}")
    header = (f"{indent}  {'eps':>7}{'override_rate':>15}{'n_overrides':>12}{'mean_S_emp':>12}"
              f"{'delta_vs_rule':>15}{'emp_kill_rate':>14}{'emp_die_rate':>14}{'delta_die_rate':>16}")
    lines.append(header)
    for row in ro.get("override_sweep") or []:
        trans = row.get("transitions") or {}
        if isinstance(trans, dict):
            parts = [f"{k}={int(v)}" for k, v in trans.items() if int(v) != 0]
        else:
            parts = []
        trans_s = " ".join(parts) if parts else "none"
        lines.append(
            f"{indent}  {_f(row.get('eps'), '{:+.2f}'):>7}"
            f"{_f(row.get('override_rate'), '{:.4f}'):>15}"
            f"{int(row.get('n_overrides', 0)):>12}"
            f"{_f(row.get('mean_S_emp'), '{:.4f}'):>12}"
            f"{_f(row.get('delta_vs_rule'), '{:+.4f}'):>15}"
            f"{_f(row.get('emp_kill_rate'), '{:.4f}'):>14}"
            f"{_f(row.get('emp_die_rate'), '{:.4f}'):>14}"
            f"{_f(row.get('delta_die_rate'), '{:+.4f}'):>16}"
            f"  transitions={trans_s}")
    return lines


def _render_fork_stratified_lines(title, groups, max_dloss, indent="    "):
    """Compact stratified (by_clock / by_opp_group) tables for section 7."""
    lines = [f"{indent}{title}:"]
    for name in groups:
        g = groups.get(name) or {}
        lines.append(f"{indent}  {name}: n={int(g.get('n', 0))}")
        if g.get("per_action"):
            lines.extend(_render_action_wdl_lines(g["per_action"], indent=indent + "    "))
        if g.get("rule_override"):
            lines.extend(_render_rule_override_lines(
                g["rule_override"], max_dloss, indent=indent + "    "))
    return lines


def _render_action_wdl_lines(per_action, indent="    "):
    """Compact 1-line-per-action kill/die stats for section 7."""
    lines = [f"{indent}per_action (predK/empK/AUC_K  predD/empD/AUC_D):"]
    for name in per_action:
        st = per_action.get(name) or {}
        lines.append(
            f"{indent}  {name:<11} predK={_f(st.get('pred_kill_mean'), '{:.4f}')} "
            f"empK={_f(st.get('emp_kill_mean'), '{:.4f}')} "
            f"AUC_K={_f(st.get('roc_auc_kill'), '{:.4f}')}  "
            f"predD={_f(st.get('pred_die_mean'), '{:.4f}')} "
            f"empD={_f(st.get('emp_die_mean'), '{:.4f}')} "
            f"AUC_D={_f(st.get('roc_auc_die'), '{:.4f}')}")
    return lines


def _render_by_rule_lines(by_rule, indent="    "):
    """Compact by_rule (production rule choice) block for normal_start."""
    lines = [f"{indent}by_rule (production rule choice):"]
    for key in ("rule_Normal", "rule_StartStack"):
        if key not in by_rule:
            continue
        br = by_rule.get(key) or {}
        ss = br.get("StartStack") or {}
        lines.append(
            f"{indent}  {key:<15} n={int(br.get('n', 0))}  "
            f"pred_d={_f(br.get('pred_d_mean'), '{:+.4f}')}  "
            f"emp_d={_f(br.get('emp_d_mean'), '{:+.4f}')}  "
            f"r={_f(br.get('d_pearson_r'), '{:+.4f}')}  "
            f"Start AUC_K={_f(ss.get('roc_auc_kill'), '{:.4f}')} "
            f"AUC_D={_f(ss.get('roc_auc_die'), '{:.4f}')}")
    return lines


def render_report(report):
    lines = []
    lines.append("=== az_eval offline V/Q evaluator ===")
    ablate_mode = report["config"].get("ablate_plane", "none") or "none"
    if ablate_mode != "none":
        lines.append(f"ablate_plane: {ablate_mode}  (24x10 board plane(s) zeroed in net input only)")
    lines.append(f"model: {report['config']['model']}  [{report['config']['net_impl']}, "
                 f"v3 variant={report['config']['variant']}, params={report['config']['param_count']}]")
    lines.append(f"layout: ENCODE_VERSION={report['config']['layout']['ENCODE_VERSION']} "
                 f"SIDE={report['config']['layout']['SIDE']} STATE={report['config']['layout']['STATE']} "
                 f"CAND={report['config']['layout']['CAND']}  device={report['config']['device']}")
    lines.append(f"data: files={report['dataset']['n_files']} valid_records={report['dataset']['n_valid']} "
                 f"eval_records={report['dataset']['n_eval']} "
                 f"split={report['config']['split']}  baseline_fit={report['baselines']['constant']['fit_note']}")
    hm = int(report['config'].get('wdl_horizon_ms', 0) or 0)
    if hm > 0:
        lines.append(f"wdl_horizon_ms: {hm}  (labels relabeled to [kill_H, alive_H, die_H]; "
                     f"eval/baseline rows filtered to v_valid; predicted/empirical means are "
                     f"kill_H/alive_H/die_H; AUC_loss=die_H, AUC_win=kill_H)")
    off = report["config"]["feature_offsets"]
    lines.append(f"state offsets: mode={off['mode']}..{off['mode'] + 2} (stacked at {off['mode'] + 3}), "
                 f"me_height_max={off['me_height_max']}, opp_height_max={off['opp_height_max']}, "
                 f"me_garbage_buckets={off['me_garbage_buckets']}..{off['me_garbage_buckets'] + 4}, "
                 f"me_holes_sum={off['me_holes_sum']}, ren_exp_me={off['ren_exp_me']}, ren_exp_opp={off['ren_exp_opp']}, "
                 f"fc_lines={off['fc_lines']}, now={off['now']}")
    lines.append("")
    lines.append("1) State V(s) WDL metrics (overall and by Tools.mode)")
    hdr = (f"{'mode':<8}{'N':>7}{'WDL_CE':>10}{'Brier':>9}{'pW':>8}{'pD':>8}{'pL':>8}"
           f"{'empW':>8}{'empD':>8}{'empL':>8}{'AUC_loss':>10}{'AUC_win':>10}{'ECE':>8}")
    lines.append(hdr)
    lines.append("-" * len(hdr))
    for key, label in [("overall", "ALL")] + [(f"mode_{m}", MODE_NAMES[m]) for m in MODE_ORDER]:
        m = report["state"]["overall"] if key == "overall" else report["state"]["by_mode"].get(str(key[-1]))
        if not m or m.get("n", 0) == 0:
            lines.append(f"{label:<8}{0:>7d}{'n/a':>10}{'n/a':>9}{'n/a':>8}{'n/a':>8}{'n/a':>8}"
                         f"{'n/a':>8}{'n/a':>8}{'n/a':>8}{'n/a':>10}{'n/a':>10}{'n/a':>8}")
            continue
        pm, em = m["pred_mean"], m["empirical_mean"]
        lines.append(
            f"{label:<8}{m['n']:>7d}{_f(m['wdl_ce'], '{:.4f}'):>10}{_f(m['wdl_brier'], '{:.4f}'):>9}"
            f"{_f(pm['win'], '{:.4f}'):>8}{_f(pm['draw'], '{:.4f}'):>8}{_f(pm['loss'], '{:.4f}'):>8}"
            f"{_f(em['win'], '{:.4f}'):>8}{_f(em['draw'], '{:.4f}'):>8}{_f(em['loss'], '{:.4f}'):>8}"
            f"{_f(m['roc_auc_loss'], '{:.4f}'):>10}{_f(m['roc_auc_win'], '{:.4f}'):>10}{_f(m['ece'], '{:.4f}'):>8}")
    lines.append("")
    lines.append("Calibration of P_V(loss) (10 equal-width bins):")
    lines.append(f"{'bin':>3} {'range':<12}{'count':>8}{'mean_pred':>11}{'empirical':>11}{'abs_gap':>10}")
    cal = report["state"]["overall"].get("calibration") if report["state"]["overall"].get("n", 0) else []
    for b in cal or []:
        rng = f"[{b['lo']:.1f},{b['hi']:.1f})"
        lines.append(f"{b['bin']:>3} {rng:<12}{b['count']:>8d}{_f(b['mean_pred'], '{:.4f}'):>11}"
                     f"{_f(b['empirical_loss_rate'], '{:.4f}'):>11}{_f(b['abs_gap'], '{:.4f}'):>10}")
    lines.append(f"ECE (P_V loss) = {_f(report['state']['overall'].get('ece'), '{:.5f}')}")
    cal_diag = report.get("calibration_diag") or {}
    cov = cal_diag.get("overall") or {}
    c20 = cal_diag.get("tte_20_80s") or {}
    lines.append(
        f"Calibration diag (post-hoc scalar T on WDL logits): overall n={cov.get('n', 0)}  "
        f"optimal_T={_f(cov.get('optimal_T'), '{:.4f}')}  "
        f"WDL_CE {_f(cov.get('raw_wdl_ce'), '{:.5f}')}->{_f(cov.get('scaled_wdl_ce'), '{:.5f}')} "
        f"(gain {_f(cov.get('ce_gain'), '{:+.5f}')})  "
        f"ECE {_f(cov.get('raw_ece'), '{:.5f}')}->{_f(cov.get('scaled_ece'), '{:.5f}')}")
    lines.append(
        f"  tte 20-80s (decided): n={c20.get('n', 0)}  "
        f"optimal_T={_f(c20.get('optimal_T'), '{:.4f}')}  "
        f"WDL_CE {_f(c20.get('raw_wdl_ce'), '{:.5f}')}->{_f(c20.get('scaled_wdl_ce'), '{:.5f}')} "
        f"(gain {_f(c20.get('ce_gain'), '{:+.5f}')})  "
        f"ECE {_f(c20.get('raw_ece'), '{:.5f}')}->{_f(c20.get('scaled_ece'), '{:.5f}')}")
    lines.append("")
    lines.append("2) Auxiliary heads (state V head)")
    aux = report["aux"]
    d20, a30, r60 = aux["died20"], aux["attack_diff30"], aux["max_ren60"]
    lines.append(f"  died20       n={d20['n']:>6d}  BCE={_f(d20['bce'], '{:.4f}')}  Brier={_f(d20['brier'], '{:.4f}')}  "
                 f"ROC-AUC={_f(d20['roc_auc'], '{:.4f}')}  positive_rate={_f(d20['positive_rate'], '{:.3f}')}")
    lines.append(f"  attack_diff30 n={a30['n']:>5d}  MAE={_f(a30['mae_lines'], '{:.3f}')} lines  Pearson_r={_f(a30['pearson_r'], '{:.4f}')}")
    lines.append(f"  max_ren60    n={r60['n']:>6d}  MAE={_f(r60['mae_ren'], '{:.3f}')} REN    Pearson_r={_f(r60['pearson_r'], '{:.4f}')}")
    lines.append("")
    lines.append("3) Baselines on the exact same validation set")
    const = report["baselines"]["constant"]
    heur = report["baselines"]["heuristic"]
    lines.append(f"{'model':<22}{'WDL_CE':>10}{'Brier':>9}{'Loss_AUC':>10}{'Win_AUC':>10}{'died20_AUC':>12}")
    lines.append("-" * 73)
    st_overall = report["state"]["overall"]
    lines.append(f"{'net V(s)':<22}{_f(st_overall['wdl_ce'], '{:.4f}'):>10}{_f(st_overall['wdl_brier'], '{:.4f}'):>9}"
                 f"{_f(st_overall['roc_auc_loss'], '{:.4f}'):>10}{_f(st_overall['roc_auc_win'], '{:.4f}'):>10}"
                 f"{_f(d20['roc_auc'], '{:.4f}'):>12}")
    lines.append(f"{'constant prior':<22}{_f(const['wdl_ce'], '{:.4f}'):>10}{_f(const['wdl_brier'], '{:.4f}'):>9}"
                 f"{'n/a':>10}{'n/a':>10}{'n/a':>12}  prior(W/D/L)="
                 f"{'/'.join(_f(x, '{:.3f}') for x in const['pred_mean']) if const.get('pred_mean') else 'n/a'}")
    lines.append(f"{'heuristic logistic':<22}{_f(heur['wdl_ce'], '{:.4f}'):>10}{_f(heur['wdl_brier'], '{:.4f}'):>9}"
                 f"{_f(heur['roc_auc_loss'], '{:.4f}'):>10}{_f(heur['roc_auc_win'], '{:.4f}'):>10}"
                 f"{_f(heur['died20_roc_auc'], '{:.4f}'):>12}  fit_on={heur['fit_on']} fit_n={heur['fit_n']}")
    lines.append(f"  constant died20: n={const.get('died20_n', 0)}  prior={_f(const.get('died20_prior'), '{:.4f}')}  "
                 f"BCE={_f(const.get('died20_bce'), '{:.4f}')}  Brier={_f(const.get('died20_brier'), '{:.4f}')}")
    lines.append("")
    lines.append("4) Candidate Q(s,a) / policy metrics (positions with n_cands >= 2)")
    c = report["candidates"]
    if c.get("skipped_state_only"):
        lines.append("  (skipped: --state-only requested; candidate forward passes were not run)")
    lines.append(f"  positions with n_cands>=2: {c['positions_with_cands_ge2']}   state-only positions: {c['positions_state_only']}")
    lam_disp = report["config"].get("lambda_val", 3.0)
    try:
        lam_disp = float(lam_disp)
    except (TypeError, ValueError):
        lam_disp = 3.0
    lines.append(f"  mean within-position std of Q_score=P_Q(W)-{lam_disp:g}*P_Q(L): "
                 f"{_f(c['mean_within_pos_q_score_std'], '{:.5f}')} "
                 f"(over {c['mean_within_pos_std_n']} positions)")
    lines.append(f"  trajectory records (chosen < n_cands): n={c['trajectory_n']}  "
                 f"mean_rank_Q={_f(c['trajectory_mean_rank_q'], '{:.3f}')}  top1_Q={_f(c['trajectory_top1_match_q'], '{:.4f}')}  "
                 f"mean_rank_policy={_f(c['trajectory_mean_rank_policy'], '{:.3f}')}  "
                 f"top1_policy={_f(c['trajectory_top1_match_policy'], '{:.4f}')}")
    lines.append(f"    Q CE on chosen={_f(c['trajectory_q_ce'], '{:.4f}')}  vs  V CE on same positions={_f(c['trajectory_v_ce'], '{:.4f}')}")
    lines.append(f"  fork records (FLAG_HAS_CAND_WDL): n_positions={c['fork_top1_positions']}  "
                 f"soft_ce_rows={c['fork_soft_ce_rows']}  Q soft-CE={_f(c['fork_soft_ce'], '{:.4f}')}  "
                 f"Pearson_r(Q_score,target)={_f(c['fork_pearson_r'], '{:.4f}')}  "
                 f"top1_agreement={_f(c['fork_top1_agreement'], '{:.4f}')}")
    fbk = c.get("fork_by_kind") or {}
    if fbk:
        lines.append("  fork breakdown by decision kind:")
        hdr_f = (f"{'kind':<13}{'N':>6}{'rows':>7}{'soft_CE':>10}{'pol_CE':>10}"
                 f"{'Pearson_r':>11}{'top1':>8}")
        lines.append("  " + hdr_f)
        lines.append("  " + "-" * len(hdr_f))
        for kind in sorted(fbk):
            b = fbk[kind]
            lines.append(
                f"  {kind:<13}{b['n_positions']:>6d}{b['soft_ce_rows']:>7d}"
                f"{_f(b['q_soft_ce'], '{:.4f}'):>10}{_f(b['pol_ce'], '{:.4f}'):>10}"
                f"{_f(b['pearson_r'], '{:.4f}'):>11}{_f(b['top1_agreement'], '{:.4f}'):>8}")
    lines.append("")
    lines.append("5) Baseline deltas & Gate G5 check  (delta = net - baseline; negative is better)")
    deltas = report.get("deltas", {})
    g5 = report.get("g5", {})
    vc = deltas.get("vs_constant", {})
    vh = deltas.get("vs_heuristic", {})
    lines.append(f"{'metric delta':<24}{'vs_constant':>14}{'vs_heuristic':>14}")
    lines.append("-" * 52)
    for k in ("wdl_ce", "wdl_brier", "roc_auc_loss", "roc_auc_win", "died20_roc_auc",
              "died20_bce", "died20_brier"):
        lines.append(f"{k:<24}{_f(vc.get(k), '{:+.4f}'):>14}{_f(vh.get(k), '{:+.4f}'):>14}")
    th = g5.get("thresholds", {})
    checks = [
        ("ce_delta_ok", g5.get("ce_delta_ok"), f"vs_constant wdl_ce <= {th.get('ce_delta')}"),
        ("brier_delta_ok", g5.get("brier_delta_ok"), f"vs_constant wdl_brier <= {th.get('brier_delta')}"),
        ("died20_auc_ok", g5.get("died20_auc_ok"), f"died20 ROC-AUC >= {th.get('died20_auc')}"),
        ("loss_auc_ok", g5.get("loss_auc_ok"), f"loss ROC-AUC >= {th.get('loss_auc')}"),
        ("loss_auc_target_ok", g5.get("loss_auc_target_ok"), f"loss ROC-AUC target >= {th.get('loss_auc_target')}"),
    ]
    for name, ok, desc in checks:
        lines.append(f"  [{'PASS' if ok else 'FAIL'}] {name:<20} {desc}")
    lines.append(f"  Gate G5 overall: {'PASS' if g5.get('pass') else 'FAIL'}")
    lines.append("")
    lines.append("6) Temporal breakdown (estimated time-to-end, within-loss died20, match clock)")
    temporal = report.get("temporal", {})
    lines.append(f"  note: {temporal.get('note', TEMPORAL_TTE_NOTE)}")
    lines.append("  A) WDL + died20 by estimated time-to-end (decided games only, result != 0)")
    hdr = (f"{'tte_bin':<10}{'N':>7}{'WDL_CE':>9}{'Brier':>8}{'cCE':>9}{'cBrier':>8}{'hCE':>9}"
           f"{'AUC_L':>8}{'hAUC_L':>8}{'AUC_W':>8}"
           f"{'d20N':>7}{'d20pos':>8}{'d20BCE':>9}{'d20AUC':>8}{'hAUC':>8}")
    lines.append("  " + hdr)
    lines.append("  " + "-" * len(hdr))
    for b in temporal.get("by_tte_decided", []):
        lines.append(
            f"  {b['label']:<10}{b['n']:>7d}{_f(b['wdl_ce'], '{:.4f}'):>9}{_f(b['wdl_brier'], '{:.4f}'):>8}"
            f"{_f(b['const_wdl_ce'], '{:.4f}'):>9}{_f(b['const_wdl_brier'], '{:.4f}'):>8}"
            f"{_f(b.get('heur_wdl_ce'), '{:.4f}'):>9}"
            f"{_f(b['roc_auc_loss'], '{:.4f}'):>8}{_f(b.get('heur_roc_auc_loss'), '{:.4f}'):>8}"
            f"{_f(b['roc_auc_win'], '{:.4f}'):>8}"
            f"{b['died20_n']:>7d}{_f(b['died20_pos_rate'], '{:.3f}'):>8}{_f(b['died20_bce'], '{:.4f}'):>9}"
            f"{_f(b['died20_roc_auc'], '{:.4f}'):>8}{_f(b['heur_died20_roc_auc'], '{:.4f}'):>8}")
    wl = temporal.get("died20_within_losses", {})
    lines.append("  B) died20 within losing games only (result == -1, uncensored)")
    lines.append(f"     n={wl.get('n', 0)}  pos_rate={_f(wl.get('pos_rate'), '{:.4f}')}  "
                 f"NET: BCE={_f(wl.get('net_bce'), '{:.4f}')} Brier={_f(wl.get('net_brier'), '{:.4f}')} "
                 f"AUC={_f(wl.get('net_roc_auc'), '{:.4f}')}  |  "
                 f"HEUR: BCE={_f(wl.get('heur_bce'), '{:.4f}')} Brier={_f(wl.get('heur_brier'), '{:.4f}')} "
                 f"AUC={_f(wl.get('heur_roc_auc'), '{:.4f}')}")
    lines.append("  C) WDL + died20 by match clock t_ms (all eval records)")
    hdr_c = (f"{'clock':<10}{'N':>7}{'WDL_CE':>9}{'AUC_L':>8}{'d20N':>7}{'d20pos':>8}{'d20AUC':>8}{'hAUC':>8}")
    lines.append("  " + hdr_c)
    lines.append("  " + "-" * len(hdr_c))
    for b in temporal.get("by_clock_t", []):
        lines.append(
            f"  {b['label']:<10}{b['n']:>7d}{_f(b['wdl_ce'], '{:.4f}'):>9}{_f(b['roc_auc_loss'], '{:.4f}'):>8}"
            f"{b['died20_n']:>7d}{_f(b['died20_pos_rate'], '{:.3f}'):>8}{_f(b['died20_roc_auc'], '{:.4f}'):>8}"
            f"{_f(b['heur_died20_roc_auc'], '{:.4f}'):>8}")
    fl = report.get("fork_lift")
    if fl:
        fl_max_dloss = fl.get("max_dloss")
        if fl_max_dloss is None:
            fl_max_dloss = _dig(report, "config", "max_dloss")
        if fl_max_dloss is None:
            fl_max_dloss = 0.02
        lines.append("")
        lines.append("7) Held-out fork Q calibration & unbiased policy lift")
        lines.append(
            f"  lambda_val={_f(fl.get('lambda_val'), '{:.4f}')}  unmasked_fork_rows={fl.get('n_rows', 0)}  "
            f"q_ce={_f(fl.get('q_ce'), '{:.4f}')}  v_only_ce={_f(fl.get('v_only_ce'), '{:.4f}')}  "
            f"const_ce={_f(fl.get('const_ce'), '{:.4f}')}  "
            f"delta_q_vs_v={_f(fl.get('delta_q_vs_v'), '{:+.4f}')}  "
            f"delta_q_vs_const={_f(fl.get('delta_q_vs_const'), '{:+.4f}')}")
        ns = fl.get("normal_start") or {}
        na = ns.get("net_argmax") or {}
        lines.append(
            f"  normal_start n={ns.get('n', 0)}  "
            f"always_Normal={_f(ns.get('always_Normal'), '{:.4f}')}  "
            f"always_StartStack={_f(ns.get('always_StartStack'), '{:.4f}')}  "
            f"net_argmax mean_S={_f(na.get('mean_S_emp'), '{:.4f}')}  "
            f"start_rate={_f(na.get('start_rate'), '{:.4f}')}")
        lines.append("    threshold sweep (Start when S_pred(Start)-S_pred(Normal) >= eps else Normal):")
        lines.append(f"    {'eps':>7}{'start_rate':>12}{'mean_S_emp':>12}{'mean_d_emp_taken':>18}{'n_taken':>8}")
        for sw in ns.get("threshold_sweep") or []:
            lines.append(
                f"    {_f(sw.get('eps'), '{:+.2f}'):>7}{_f(sw.get('start_rate'), '{:.4f}'):>12}"
                f"{_f(sw.get('mean_S_emp'), '{:.4f}'):>12}"
                f"{_f(sw.get('mean_d_emp_taken'), '{:+.4f}'):>18}{int(sw.get('n_taken', 0)):>8}")
        lines.append(f"    calibration of d_pred vs d_emp ({len(ns.get('calibration') or [])} quantile bins):")
        lines.append(f"    {'bin':>4}{'count':>8}{'mean_pred':>12}{'mean_actual':>12}")
        for b in ns.get("calibration") or []:
            lines.append(f"    {int(b['bin']):>4}{int(b['count']):>8}"
                         f"{_f(b.get('mean_pred'), '{:+.4f}'):>12}{_f(b.get('mean_actual'), '{:+.4f}'):>12}")
        if ns.get("per_action"):
            lines.extend(_render_action_wdl_lines(ns["per_action"]))
        if ns.get("by_rule"):
            lines.extend(_render_by_rule_lines(ns["by_rule"]))
        if ns.get("rule_override"):
            lines.extend(_render_rule_override_lines(ns["rule_override"], fl_max_dloss))
        if ns.get("by_clock"):
            lines.extend(_render_fork_stratified_lines("by_clock", ns["by_clock"], fl_max_dloss))
        if ns.get("by_opp_group"):
            lines.extend(_render_fork_stratified_lines("by_opp_group", ns["by_opp_group"], fl_max_dloss))
        ss = fl.get("stack_step") or {}
        sa = ss.get("net_argmax") or {}
        lines.append(
            f"  stack_step n={ss.get('n', 0)}  always_Stack={_f(ss.get('always_Stack'), '{:.4f}')}  "
            f"always_Fire={_f(ss.get('always_Fire'), '{:.4f}')}  "
            f"always_Abort={_f(ss.get('always_Abort'), '{:.4f}')}  "
            f"net_argmax mean_S={_f(sa.get('mean_S_emp'), '{:.4f}')}  "
            f"stack%={_f(sa.get('stack_pct'), '{:.1f}')}  fire%={_f(sa.get('fire_pct'), '{:.1f}')}  "
            f"abort%={_f(sa.get('abort_pct'), '{:.1f}')}")
        if ss.get("per_action"):
            lines.extend(_render_action_wdl_lines(ss["per_action"]))
        for pair_key, pair_label, rate_key, other_key in [
            ("fire_stack", "Fire-Stack", "fire_rate", "always_Fire"),
            ("abort_stack", "Abort-Stack", "abort_rate", "always_Abort"),
        ]:
            pr = ss.get(pair_key) or {}
            lines.append(
                f"    {pair_label} n={pr.get('n', 0)}  "
                f"net_argmax mean_S={_f(pr.get('net_argmax_mean_S_emp'), '{:.4f}')}  "
                f"{rate_key}={_f(pr.get(rate_key), '{:.4f}')}  "
                f"always_Stack={_f(pr.get('always_Stack'), '{:.4f}')}  "
                f"{other_key}={_f(pr.get(other_key), '{:.4f}')}")
            lines.append(f"      calibration of d_pred vs d_emp (5-quantile):")
            lines.append(f"      {'bin':>4}{'count':>8}{'mean_pred':>12}{'mean_actual':>12}")
            for b in pr.get("calibration") or []:
                lines.append(f"      {int(b['bin']):>4}{int(b['count']):>8}"
                             f"{_f(b.get('mean_pred'), '{:+.4f}'):>12}"
                             f"{_f(b.get('mean_actual'), '{:+.4f}'):>12}")
        if ss.get("rule_override"):
            lines.extend(_render_rule_override_lines(ss["rule_override"], fl_max_dloss))
        if ss.get("by_clock"):
            lines.extend(_render_fork_stratified_lines("by_clock", ss["by_clock"], fl_max_dloss))
        if ss.get("by_opp_group"):
            lines.extend(_render_fork_stratified_lines("by_opp_group", ss["by_opp_group"], fl_max_dloss))
    return "\n".join(lines)


def _json_safe(obj):
    if isinstance(obj, dict):
        return {str(k): _json_safe(v) for k, v in obj.items()}
    if isinstance(obj, (list, tuple)):
        return [_json_safe(v) for v in obj]
    if isinstance(obj, (np.integer,)):
        return int(obj)
    if isinstance(obj, (np.floating,)):
        v = float(obj)
        return None if (math.isnan(v) or math.isinf(v)) else v
    if isinstance(obj, (np.bool_,)):
        return bool(obj)
    if isinstance(obj, np.ndarray):
        return _json_safe(obj.tolist())
    if isinstance(obj, float):
        return None if (math.isnan(obj) or math.isinf(obj)) else obj
    return obj


def pick_device(arg):
    if arg == "cpu":
        return torch.device("cpu")
    if arg == "cuda":
        if not torch.cuda.is_available():
            raise EvalError("--device cuda requested but torch.cuda.is_available() is False")
        return torch.device("cuda")
    return torch.device("cuda" if torch.cuda.is_available() else "cpu") if arg == "auto" else torch.device(arg)


def parse_args(argv=None):
    ap = argparse.ArgumentParser(description="Offline V/Q evaluator and baseline comparison for v3 AZ nets")
    ap.add_argument("--model", default=None,
                    help="v3 .az weights file (required unless --summary-json is given)")
    ap.add_argument("--data", nargs="+", default=None,
                    help=".azd files, directories or globs (required unless --summary-json is given)")
    ap.add_argument("--layout", default=os.path.join(ROOT, "models", "az", "layout.json"))
    ap.add_argument("--val-mod", type=int, default=10, help="validation split is game_id %% val_mod == val_fold")
    ap.add_argument("--val-fold", type=int, default=0,
                    help="validation fold: game_id %% val_mod == val_fold (default 0)")
    ap.add_argument("--all-records", action="store_true", help="evaluate all valid records instead of the val split")
    ap.add_argument("--batch", type=int, default=256, help="positions per forward batch")
    ap.add_argument("--device", default="auto", choices=["auto", "cuda", "cpu"])
    ap.add_argument("--out", default=None, help="optional JSON report path (or summary JSON path with --summary-json)")
    ap.add_argument("--state-only", action="store_true",
                    help="evaluate only the state V(s)/aux head (skip candidate forward passes; marks candidates skipped)")
    ap.add_argument("--fail-on-g5", action="store_true", default=False,
                    help="exit with code 1 when Gate G5 checks do not pass")
    ap.add_argument("--wdl-horizon-ms", type=int, default=0,
                    help="near-horizon WDL_H targets in ms (0 = legacy full-game WDL)")
    ap.add_argument("--lambda-val", type=float, default=3.0,
                    help="lambda for the fork-lift score S = p0 - lambda * p2 (default 3.0)")
    ap.add_argument("--max-dloss", type=float, default=0.02,
                    help="max Q loss-rate increase allowed by the simulated VNetChooser override (default 0.02)")
    ap.add_argument("--ablate-plane", default="none", choices=["none", "all", "me", "opp", "cand"],
                    help="zero out 24x10 board plane(s) in net inputs before forward pass to diagnose 2D board reliance")
    ap.add_argument("--summary-json", nargs="+", default=None, metavar="REPORT.json",
                    help="aggregate existing JSON reports across folds (no --model/--data required)")
    args = ap.parse_args(argv)
    if not args.summary_json:
        missing = []
        if args.model is None:
            missing.append("--model")
        if args.data is None:
            missing.append("--data")
        if missing:
            ap.error("the following arguments are required: " + ", ".join(missing))
    return args


def _dig(obj, *keys):
    cur = obj
    for k in keys:
        if not isinstance(cur, dict):
            return None
        cur = cur.get(k)
        if cur is None:
            return None
    return cur


def _summary_tte_bin(report, label):
    bins = _dig(report, "temporal", "by_tte_decided") or []
    for b in bins:
        if isinstance(b, dict) and b.get("label") == label:
            return b
    return {}


def _summary_fold_metrics():
    """Ordered (metric name, extractor) pairs aggregated across fold JSON reports."""
    specs = [
        ("wdl_ce", lambda r: _dig(r, "state", "overall", "wdl_ce")),
        ("wdl_brier", lambda r: _dig(r, "state", "overall", "wdl_brier")),
        ("roc_auc_loss", lambda r: _dig(r, "state", "overall", "roc_auc_loss")),
        ("died20_auc", lambda r: _dig(r, "aux", "died20", "roc_auc")),
        ("within_loss_died20_auc", lambda r: _dig(r, "temporal", "died20_within_losses", "net_roc_auc")),
        ("vs_constant.wdl_ce", lambda r: _dig(r, "deltas", "vs_constant", "wdl_ce")),
        ("vs_heuristic.wdl_ce", lambda r: _dig(r, "deltas", "vs_heuristic", "wdl_ce")),
        ("vs_heuristic.died20_roc_auc", lambda r: _dig(r, "deltas", "vs_heuristic", "died20_roc_auc")),
        ("tte 0-10s.wdl_ce", lambda r: _summary_tte_bin(r, "0-10s").get("wdl_ce")),
        ("tte 0-10s.heur_wdl_ce", lambda r: _summary_tte_bin(r, "0-10s").get("heur_wdl_ce")),
        ("tte 0-10s.roc_auc_loss", lambda r: _summary_tte_bin(r, "0-10s").get("roc_auc_loss")),
        ("tte 10-20s.wdl_ce", lambda r: _summary_tte_bin(r, "10-20s").get("wdl_ce")),
        ("tte 10-20s.heur_wdl_ce", lambda r: _summary_tte_bin(r, "10-20s").get("heur_wdl_ce")),
        ("tte 10-20s.died20_roc_auc", lambda r: _summary_tte_bin(r, "10-20s").get("died20_roc_auc")),
        ("tte 10-20s.heur_died20_roc_auc", lambda r: _summary_tte_bin(r, "10-20s").get("heur_died20_roc_auc")),
        ("tte 20-40s.wdl_ce", lambda r: _summary_tte_bin(r, "20-40s").get("wdl_ce")),
        ("tte 20-40s.heur_wdl_ce", lambda r: _summary_tte_bin(r, "20-40s").get("heur_wdl_ce")),
        ("tte 20-40s.roc_auc_loss", lambda r: _summary_tte_bin(r, "20-40s").get("roc_auc_loss")),
        ("calibration_diag.overall.optimal_T", lambda r: _dig(r, "calibration_diag", "overall", "optimal_T")),
        ("calibration_diag.overall.scaled_wdl_ce", lambda r: _dig(r, "calibration_diag", "overall", "scaled_wdl_ce")),
    ]
    return specs


def _agg_mean_std_se(values):
    clean = []
    nums = []
    for v in values:
        if isinstance(v, bool) or not isinstance(v, (int, float)) or not math.isfinite(float(v)):
            clean.append(None)
        else:
            fv = float(v)
            clean.append(fv)
            nums.append(fv)
    n = len(nums)
    if n == 0:
        return dict(values=clean, n=0, mean=None, std=None, se=None)
    mean = sum(nums) / n
    std = math.sqrt(sum((x - mean) ** 2 for x in nums) / n)
    se = std / math.sqrt(n)
    return dict(values=clean, n=n, mean=float(mean), std=float(std), se=float(se))


def summarize_reports(paths, out_path=None):
    """Load per-fold JSON reports, print a fold comparison table, and return the aggregated dict."""
    paths = list(paths)
    reports = []
    for p in paths:
        with open(p) as f:
            rep = json.load(f)
        if not isinstance(rep, dict):
            raise EvalError(f"{p}: report JSON is not an object")
        reports.append(rep)
    n_folds = len(reports)
    metrics = {}
    rows = []
    for name, getter in _summary_fold_metrics():
        stats = _agg_mean_std_se([getter(rep) for rep in reports])
        metrics[name] = stats
        rows.append((name, stats))
    summary = dict(n_folds=int(n_folds),
                   fold_paths=[os.path.abspath(p) for p in paths],
                   metrics=metrics)
    for name, st in metrics.items():
        summary[name] = st
    lines = [f"=== multi-fold summary ({n_folds} report{'s' if n_folds != 1 else ''}) ==="]
    fold_cols = "".join(f"{('fold' + str(i)):>10}" for i in range(n_folds))
    hdr = f"{'metric':<38}{fold_cols}  {'mean ± std':>21}  {'mean ± se':>21}"
    lines.append(hdr)
    lines.append("-" * len(hdr))
    for name, st in rows:
        fvals = "".join(f"{_f(v, '{:.5f}'):>10}" for v in st["values"])
        if st["mean"] is None:
            ms, mse = "n/a", "n/a"
        else:
            ms = f"{st['mean']:.5f} ± {st['std']:.5f}"
            mse = f"{st['mean']:.5f} ± {st['se']:.5f}"
        lines.append(f"{name:<38}{fvals}  {ms:>21}  {mse:>21}")
    print("\n".join(lines))
    if out_path:
        os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
        with open(out_path, "w") as f:
            json.dump(_json_safe(summary), f, indent=2)
            f.write("\n")
        print(f"\nwrote summary JSON: {out_path}")
    return summary


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    t0 = time.time()
    try:
        if args.summary_json:
            summarize_reports(args.summary_json, out_path=args.out)
            return 0
        if args.batch < 1:
            raise EvalError("--batch must be >= 1")
        if args.val_mod < 0:
            raise EvalError("--val-mod must be >= 0")
        if int(getattr(args, "wdl_horizon_ms", 0)) < 0:
            raise EvalError("--wdl-horizon-ms must be >= 0")
        if not math.isfinite(float(getattr(args, "lambda_val", 3.0))):
            raise EvalError("--lambda-val must be finite")
        if not math.isfinite(float(getattr(args, "max_dloss", 0.02))):
            raise EvalError("--max-dloss must be finite")
        if (not args.all_records) and args.val_mod > 0:
            if not (0 <= args.val_fold < args.val_mod):
                raise EvalError(f"--val-fold must satisfy 0 <= val_fold < val_mod "
                                f"(got val_fold={args.val_fold}, val_mod={args.val_mod})")
        if not os.path.exists(args.layout):
            raise EvalError(f"layout file missing: {args.layout}")
        L = load_layout_file(args.layout)
        off = feature_offsets(L)
        device = pick_device(args.device)
        net = load_vnet_az(args.model, L)
        net = net.to(device)
        # safe header data for config
        arch, _ = parse_v3_file(args.model, L)
        ds = open_dataset(args.data, valid_only=True)
        dataset_paths = []
        try:
            try:
                dataset_paths = [os.path.abspath(p) for p in getattr(ds, "paths", [])]
            except Exception:
                dataset_paths = []
            N = len(ds)
            flags = _meta(ds, "flags")
            results = _meta(ds, "result")
            game_ids = _meta(ds, "game_id")
            aux_all = _meta(ds, "aux")
            t_ms_all = _meta(ds, "t_ms")
            if N == 0:
                raise EvalError("no valid records in dataset")
            wdl_h = int(getattr(args, "wdl_horizon_ms", 0))
            valid_eff = None
            results_override = None
            if wdl_h > 0:
                if compute_horizon_targets is None:
                    raise EvalError("compute_horizon_targets unavailable (az_train.py import failed)")
                cls_h, v_valid_h = compute_horizon_targets(ds, wdl_h)
                results = np.where(cls_h == 0, 1,
                                   np.where(cls_h == 2, -1, 0)).astype(np.int64)
                results_override = results
                valid_eff = np.asarray(v_valid_h, dtype=bool)
                if not bool(valid_eff.any()):
                    raise EvalError(f"--wdl-horizon-ms {wdl_h} censored all records")
            if args.all_records or args.val_mod == 0:
                split_mask = np.ones(N, dtype=bool)
                split_desc = "all_valid" + ("" if args.all_records else " (val_mod=0)")
            else:
                split_mask = (game_ids % args.val_mod) == args.val_fold
                split_desc = f"game_id % {args.val_mod} == {args.val_fold}"
            eval_mask = split_mask
            if not eval_mask.any():
                raise EvalError(f"validation split {split_desc} selected 0 of {N} valid records")
            if (not args.all_records) and args.val_mod > 0 and (~split_mask).any():
                fit_mask = ~split_mask
                fit_note = "train_split"
            else:
                fit_mask = eval_mask
                fit_note = "eval/all"
            eval_indices = np.where(eval_mask)[0]
            n_eval = len(eval_indices)
            # Section 1/2/3/5/6 use the v_valid subset for WDL_H (section 4/7 use the full split so
            # fork calibration sees every fork record in the evaluation split).
            valid_sel = (np.asarray(valid_eff[eval_indices], dtype=bool) if valid_eff is not None
                         else np.ones(n_eval, dtype=bool))
            if not bool(valid_sel.any()):
                raise EvalError(f"--wdl-horizon-ms {wdl_h} censored all evaluation records")
            eval_valid_indices = eval_indices[valid_sel]
            n_eval_valid = len(eval_valid_indices)
            vi = None if bool(valid_sel.all()) else np.where(valid_sel)[0]
            # Per-eval-record estimated time-to-end from max(t_ms) per unique game key (full valid dataset).
            tte_s_all = compute_tte_est(ds, game_ids, t_ms_all, eval_indices)
            tte_s = tte_s_all if vi is None else tte_s_all[vi]
            # state/aux/mode evaluation over the full eval split (candidates / fork_lift need all records)
            res = run_evaluation(net, ds, eval_indices, L, args.batch, device,
                                 state_only=args.state_only, lambda_val=float(args.lambda_val),
                                 results_override=results_override,
                                 max_dloss=float(args.max_dloss),
                                 ablate_plane=str(args.ablate_plane))
            res["aux_true"] = np.asarray(aux_all[eval_indices], dtype=np.float64)

            def _s(name):
                arr = res[name]
                return arr if vi is None else arr[vi]

            s_vlogits = _s("v_logits")
            s_vaux = _s("v_aux")
            s_results = _s("results")
            s_flags = _s("flags")
            s_modes = _s("modes")
            s_aux_true = _s("aux_true")
            state_overall = state_value_metrics(s_vlogits, s_results)
            by_mode = {}
            for m in MODE_ORDER:
                mm = s_modes == m
                by_mode[str(m)] = state_value_metrics(s_vlogits[mm], s_results[mm])
                by_mode[str(m)]["name"] = MODE_NAMES[m]
            aux_metrics = auxiliary_metrics(s_vaux, s_aux_true, s_flags)

            # Baselines: heuristic features for the v_valid eval rows and (when a train split exists)
            # the v_valid train rows; WDL targets are the horizon pseudo-results.
            def gather_states(indices):
                indices = np.asarray(indices, dtype=np.int64)
                try:
                    arr = getattr(ds, "state")
                    if arr is not None and len(arr) >= N:
                        return np.asarray(arr, dtype=np.float32)[indices]
                except Exception:
                    pass
                parts = []
                step = max(1, args.batch)
                for s in range(0, len(indices), step):
                    bb = _fetch_batch_state_only(ds, indices[s:s + step])
                    parts.append(np.asarray(bb["state"], dtype=np.float32))
                return np.concatenate(parts) if parts else np.zeros((0, L["STATE"]), np.float32)

            X_eval = extract_heuristic_features(gather_states(eval_valid_indices), L)
            fit_mask_valid = (fit_mask & valid_eff) if valid_eff is not None else fit_mask
            fit_indices_all = np.where(fit_mask_valid)[0]
            if np.array_equal(fit_indices_all, eval_valid_indices):
                flags2 = flags[eval_valid_indices]
                results2 = results[eval_valid_indices]
                aux2 = aux_all[eval_valid_indices]
                X_all = X_eval
                em = np.ones(n_eval_valid, dtype=bool)
                fm = np.ones(n_eval_valid, dtype=bool)
            else:
                X_fit = extract_heuristic_features(gather_states(fit_indices_all), L)
                X_all = np.concatenate([X_eval, X_fit], axis=0)
                flags2 = np.concatenate([flags[eval_valid_indices], flags[fit_indices_all]])
                results2 = np.concatenate([results[eval_valid_indices], results[fit_indices_all]])
                aux2 = np.concatenate([aux_all[eval_valid_indices], aux_all[fit_indices_all]])
                em = np.zeros(len(X_all), dtype=bool); em[:n_eval_valid] = True
                fm = np.zeros(len(X_all), dtype=bool); fm[n_eval_valid:] = True
            heur = heuristic_baseline_metrics(X_all, flags2, results2, aux2, em, fm)
            p20_eval_all = heur.pop("p20_eval_all", None)
            heur_wdl_logp = heur.pop("wdl_logp_eval_all", None)
            heur.pop("model20", None)  # fitted logistic params stay internal; p20_eval_all feeds temporal tables
            heur["constant"]["fit_note"] = fit_note
            t_ms_eval = np.asarray(t_ms_all[eval_valid_indices], dtype=np.int64)
            temporal = temporal_breakdowns(
                s_vlogits, s_vaux, s_results, s_flags, s_aux_true,
                heur["constant"].get("prior"), p20_eval_all, tte_s, t_ms_eval,
                heur_wdl_logp=heur_wdl_logp)
            deltas, g5 = compute_deltas_and_g5(state_overall, aux_metrics, heur)
            m_20_80 = (s_results != 0) & (tte_s >= 20.0) & (tte_s < 80.0)
            calibration_diag = dict(
                overall=fit_temperature(s_vlogits, s_results),
                tte_20_80s=fit_temperature(s_vlogits[m_20_80], s_results[m_20_80]),
            )
        finally:
            try:
                ds.close()
            except Exception:
                pass
        # attach fit note / config
        report = dict(
            config=dict(model=os.path.abspath(args.model), net_impl=getattr(net, "_az_eval_source", "unknown"),
                        variant=arch["variant"], param_count=int(arch["n_params"]), device=str(device),
                        layout=dict(L), feature_offsets=off, split=split_desc, val_mod=args.val_mod,
                        val_fold=int(args.val_fold), all_records=bool(args.all_records), batch=int(args.batch),
                        state_only=bool(args.state_only), eval_mask_count=int(n_eval),
                        eval_mask_valid_count=int(n_eval_valid),
                        wdl_horizon_ms=int(getattr(args, "wdl_horizon_ms", 0)),
                        lambda_val=float(getattr(args, "lambda_val", 3.0)),
                        max_dloss=float(getattr(args, "max_dloss", 0.02)),
                        ablate_plane=str(getattr(args, "ablate_plane", "none"))),
            dataset=dict(paths=dataset_paths, n_files=len(dataset_paths),
                         n_valid=int(N), n_eval=int(n_eval), n_eval_valid=int(n_eval_valid)),
            state=dict(overall=state_overall, by_mode=by_mode),
            aux=aux_metrics,
            baselines=heur,
            deltas=deltas,
            g5=g5,
            temporal=temporal,
            calibration_diag=calibration_diag,
            candidates=res["candidates"],
            fork_lift=res.get("fork_lift"),
            timing=dict(elapsed_s=float(time.time() - t0)),
        )
        text = render_report(report)
        print(text)
        if args.out:
            os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
            with open(args.out, "w") as f:
                json.dump(_json_safe(report), f, indent=2)
                f.write("\n")
            print(f"\nwrote JSON report: {args.out}")
        print(f"elapsed: {time.time() - t0:.2f}s")
        if args.fail_on_g5 and not report["g5"]["pass"]:
            print("az_eval: Gate G5 FAILED (--fail-on-g5)", file=sys.stderr)
            return 1
        return 0
    except (OSError, EvalError, ValueError) as e:
        print(f"az_eval: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
