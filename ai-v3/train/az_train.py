"""Train the Dueling V/Q AlphaZero chooser net on v2 `.azd` files.

Losses (all vectorized, safe on empty masks, no Python loops over batch items):
  * l_v:    cross entropy of state-only V(s) WDL logits against win/draw/loss class (0/1/2).
  * l_aux:  BCE-with-logits on died20 (masked by FLAG_CENSORED_20S) +
            SmoothL1 on attack_diff30/10 (masked by FLAG_CENSORED_30S) +
            SmoothL1 on max_ren60/10.
  * l_q:    Q(s,a) = V(s).detach() + dq(s,a) on fork rows with soft `cand_wdl` targets
            and on chosen candidate rows of trajectory records; never on unchosen candidates
            of non-fork records.  Plus dq_reg * ((Q - V.detach()[owner])^2).mean().
  * l_pol:  segmented masked softmax cross entropy; policy < 0 rows are excluded BEFORE
            the softmax and receive exactly zero gradient.

Data split is strictly by game_id: games with `game_id % val_mod == 0` form the validation set
(when val_mod > 0 and at least two unique games exist); zero game_id overlap is asserted.
Optimizer: AdamW + cosine annealing LRU (eta_min = lr * 0.05) + gradient clipping.
Best checkpoint by val_v_ce (or val_v_ce + val_q_ce when q_weight > 0 and fork rows exist) is
exported to --out and to the .io check file via write_io.
"""
import argparse
import math
import os
import random
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)
import numpy as np
import torch
import torch.nn.functional as F

import az_data
import az_model
from az_data import (
    FLAG_CENSORED_20S,
    FLAG_CENSORED_30S,
    FLAG_HAS_CAND_WDL,
    FLAG_LABEL_VALID,
)
from az_model import AzNet, ROOT, load_layout


# ---------------------------------------------------------------------- losses
def _policy_active_mask(policy, owner, num_positions=None):
    """Return bool [B] active positions: >=2 valid rows and sum(valid policy) > 0.5."""
    owner = owner.long()
    if num_positions is None:
        B = int(owner.max().item()) + 1 if owner.numel() else 0
    else:
        B = int(num_positions)
    if B <= 0:
        return torch.zeros((0,), dtype=torch.bool, device=policy.device)
    vm = policy >= 0.0
    cnt = torch.zeros(B, dtype=torch.long, device=policy.device)
    psum = torch.zeros(B, dtype=policy.dtype, device=policy.device)
    if policy.numel():
        cnt.index_add_(0, owner, vm.to(torch.long))
        valid_p = torch.where(vm, policy, torch.zeros_like(policy))
        psum.index_add_(0, owner, valid_p)
    return (cnt >= 2) & (psum > 0.5)


def masked_policy_loss(pol, policy, owner, num_positions=None):
    """Vectorized segmented masked softmax cross entropy (policy < 0 excluded before softmax)."""
    owner = owner.long()
    if pol.shape[0] == 0 or pol.numel() == 0:
        return pol.sum() * 0.0
    active = _policy_active_mask(policy, owner, num_positions)
    n_active = int(active.sum().item())
    if n_active == 0:
        return pol.sum() * 0.0
    B = int(active.shape[0])
    vm = policy >= 0.0
    active_rows = vm & active[owner]
    rows = torch.nonzero(active_rows, as_tuple=False).squeeze(1)
    if rows.numel() == 0:
        return pol.sum() * 0.0
    pos = owner[rows]
    scores = pol[rows]
    targets = policy[rows]

    maxes = torch.full((B,), float("-inf"), dtype=pol.dtype, device=pol.device)
    maxes.scatter_reduce_(0, pos, scores, reduce="amax", include_self=True)
    shifted = scores - maxes[pos]
    exps = torch.exp(shifted)
    denom = torch.zeros((B,), dtype=pol.dtype, device=pol.device)
    denom.scatter_add_(0, pos, exps)
    logp = shifted - torch.log(denom[pos])
    return -(targets * logp).sum() / float(n_active)


def aux_loss(v_aux, aux_t, flags):
    """Masked died20 BCE + masked attack_diff30 SmoothL1 + all max_ren60 SmoothL1."""
    flags_l = flags.to(torch.long)
    zero = v_aux.sum() * 0.0
    if v_aux.shape[0] == 0:
        return zero
    m20 = (flags_l & FLAG_CENSORED_20S) == 0
    m30 = (flags_l & FLAG_CENSORED_30S) == 0
    if bool(m20.any().item()):
        l_d20 = F.binary_cross_entropy_with_logits(v_aux[m20, 0], aux_t[m20, 0])
    else:
        l_d20 = zero
    if bool(m30.any().item()):
        l_a30 = F.smooth_l1_loss(v_aux[m30, 1], aux_t[m30, 1] / 10.0)
    else:
        l_a30 = zero
    l_r60 = F.smooth_l1_loss(v_aux[:, 2], aux_t[:, 2] / 10.0)
    return l_d20 + l_a30 + l_r60


def q_supervised_losses(q_wdl, cand_wdl, flags, chosen_row, cls):
    """Per-supervised-row Q loss: fork soft CE rows + trajectory chosen-row CE rows."""
    M = q_wdl.shape[0]
    terms = []
    if M > 0:
        m_fork = cand_wdl[:, 0] >= 0.0
        if bool(m_fork.any().item()):
            logp = F.log_softmax(q_wdl[m_fork], dim=-1)
            terms.append(-(cand_wdl[m_fork] * logp).sum(-1))
    is_fork = (flags.to(torch.long) & FLAG_HAS_CAND_WDL) != 0
    ch = chosen_row.long()
    traj = (~is_fork) & (ch >= 0)
    if bool(traj.any().item()):
        traj_pos = torch.nonzero(traj, as_tuple=False).squeeze(1)
        chosen_rows = ch[traj_pos]
        terms.append(F.cross_entropy(q_wdl[chosen_rows], cls[traj_pos], reduction="none"))
    if not terms:
        return q_wdl.new_zeros((0,))
    return torch.cat(terms)


def q_loss(q_wdl, v_wdl, owner, cand_wdl, flags, chosen_row, cls, dq_reg=1e-4):  # noqa: E501
    """Supervised Q loss (mean over all supervised Q rows, 0 if none) + dq regularization."""
    owner = owner.long()
    losses = q_supervised_losses(q_wdl, cand_wdl, flags, chosen_row, cls)
    if losses.numel() > 0:
        total = losses.mean()
    else:
        total = q_wdl.sum() * 0.0
    if dq_reg is not None and float(dq_reg) != 0.0 and q_wdl.shape[0] > 0:
        v_rep = v_wdl[owner].detach()
        total = total + float(dq_reg) * ((q_wdl - v_rep) ** 2).mean()
    return total


# Common aliases for the loss helpers
policy_loss = masked_policy_loss
masked_policy_ce = masked_policy_loss
compute_policy_loss = masked_policy_loss
compute_aux_loss = aux_loss
compute_q_loss = q_loss


# ---------------------------------------------------------------------- metrics
def roc_auc_mann_whitney(y_true, scores):
    """Pure numpy Mann-Whitney U ROC-AUC (average ranks for ties). NaN if one class missing."""
    y = np.asarray(y_true).astype(bool).ravel()
    s = np.asarray(scores, dtype=np.float64).ravel()
    if y.shape[0] != s.shape[0]:
        raise ValueError("y_true and scores length mismatch")
    n = int(y.size)
    n_pos = int(y.sum())
    n_neg = n - n_pos
    if n_pos == 0 or n_neg == 0:
        return float("nan")
    order = np.argsort(s, kind="mergesort")
    s_sorted = s[order]
    ranks = np.empty(n, dtype=np.float64)
    i = 0
    while i < n:
        j = i + 1
        while j < n and s_sorted[j] == s_sorted[i]:
            j += 1
        avg = (i + 1 + j) / 2.0  # average of 1-based ranks i+1 .. j
        ranks[i:j] = avg
        i = j
    rank_sum_pos = float(ranks[y[order]].sum())
    return float((rank_sum_pos - n_pos * (n_pos + 1) / 2.0) / (n_pos * n_neg))


def evaluate(net, ds, indices, batch_size=256, device=None):
    """Validate `net` over record indices of an AzDataset; returns metric dict."""
    indices = np.asarray(indices, dtype=np.int64).reshape(-1)
    if device is None:
        device = next(net.parameters()).device
    net.eval()
    v_ce_sum = 0.0
    brier_sum = 0.0
    n_positions = 0
    loss_scores, loss_true = [], []
    d20_scores, d20_true = [], []
    q_ce_sum, q_rows = 0.0, 0
    pol_loss_sum, pol_active_pos = 0.0, 0
    q_std_sum, q_std_pos = 0.0, 0
    rank_sum, rank_pos = 0.0, 0
    with torch.no_grad():
        for start in range(0, len(indices), batch_size):
            idx = indices[start:start + batch_size]
            batch = ds.fetch_batch(idx)
            st = torch.from_numpy(np.ascontiguousarray(batch["state"], dtype=np.float32)).to(device)
            ca = torch.from_numpy(np.ascontiguousarray(batch["cands"], dtype=np.float32)).to(device)
            owner = torch.from_numpy(np.ascontiguousarray(batch["owner"], dtype=np.int64)).to(device)
            flags = torch.from_numpy(np.ascontiguousarray(batch["flags"], dtype=np.int64)).to(device)
            res_np = batch["result"].astype(np.int64)
            res = torch.from_numpy(np.ascontiguousarray(res_np)).to(device)
            cls = torch.where(res > 0, torch.zeros_like(res),
                              torch.where(res < 0, torch.full_like(res, 2), torch.ones_like(res))).long()
            policy_t = torch.from_numpy(np.ascontiguousarray(batch["policy"], dtype=np.float32)).to(device)
            cw_t = torch.from_numpy(np.ascontiguousarray(batch["cand_wdl"], dtype=np.float32)).to(device)
            chosen_row_t = torch.from_numpy(np.ascontiguousarray(batch["chosen_row"], dtype=np.int64)).to(device)
            aux_np = batch["aux"].astype(np.float32)

            v_wdl, v_aux, q_wdl, pol = net(st, ca, owner, detach_v=False)
            B = int(st.shape[0])

            v_ce_sum += float(F.cross_entropy(v_wdl, cls, reduction="sum").detach().cpu())
            probs = F.softmax(v_wdl, dim=-1)
            onehot = F.one_hot(cls, 3).float()
            brier_sum += float(((probs - onehot) ** 2).sum(dim=-1).sum().detach().cpu())
            n_positions += B
            loss_scores.append(probs[:, 2].detach().cpu().numpy())
            loss_true.append(res_np == -1)

            flags_np = batch["flags"]
            unc20 = (flags_np & FLAG_CENSORED_20S) == 0
            if bool(np.any(unc20)):
                p20 = torch.sigmoid(v_aux[:, 0]).detach().cpu().numpy()[unc20]
                d20_scores.append(p20)
                d20_true.append(aux_np[unc20, 0] > 0.5)

            ql = q_supervised_losses(q_wdl, cw_t, flags, chosen_row_t, cls)
            if ql.numel() > 0:
                q_ce_sum += float(ql.sum().detach().cpu())
                q_rows += int(ql.numel())

            active = _policy_active_mask(policy_t, owner, B)
            nact = int(active.sum().item())
            if nact > 0:
                lpol = masked_policy_loss(pol, policy_t, owner, B)
                pol_loss_sum += float(lpol.detach().cpu()) * nact
                pol_active_pos += nact

            # candidate ranking diagnostics within each position
            owner_np = batch["owner"].astype(np.int64)
            chosen_np = batch["chosen_row"].astype(np.int64)
            counts = np.bincount(owner_np, minlength=B) if owner_np.size else np.zeros(B, dtype=np.int64)
            if q_wdl.shape[0] > 0:
                q_probs = F.softmax(q_wdl, dim=-1)
                q_score = (q_probs[:, 0] - 3.0 * q_probs[:, 2]).detach().cpu().numpy()
            else:
                q_score = np.zeros((0,), dtype=np.float32)
            row = 0
            for b in range(B):
                nc = int(counts[b]) if b < len(counts) else 0
                if nc <= 0:
                    continue
                sc = q_score[row:row + nc]
                if nc >= 2:
                    q_std_sum += float(np.std(sc))
                    q_std_pos += 1
                cr = int(chosen_np[b])
                if row <= cr < row + nc:
                    order = np.argsort(-sc, kind="stable")
                    ranks = np.empty(nc, dtype=np.float64)
                    ranks[order] = np.arange(1, nc + 1)
                    rank_sum += float(ranks[cr - row])
                    rank_pos += 1
                row += nc

    def _mean(total, cnt):
        return float(total / cnt) if cnt > 0 else float("nan")

    loss_auc = (roc_auc_mann_whitney(np.concatenate(loss_true), np.concatenate(loss_scores))
                if loss_scores else float("nan"))
    if d20_scores:
        died20_auc = roc_auc_mann_whitney(np.concatenate(d20_true), np.concatenate(d20_scores))
    else:
        died20_auc = float("nan")
    q_std = _mean(q_std_sum, q_std_pos)
    chosen_rank = _mean(rank_sum, rank_pos)
    return {
        "val_v_ce": _mean(v_ce_sum, n_positions),
        "val_v_brier": _mean(brier_sum, n_positions),
        "val_loss_auc": loss_auc,
        "val_died20_auc": died20_auc,
        "val_q_ce": _mean(q_ce_sum, q_rows),
        "val_pol_ce": _mean(pol_loss_sum, pol_active_pos),
        "val_q_score_std": q_std,
        "val_chosen_rank": chosen_rank,
        # convenient aliases
        "q_score_std": q_std,
        "chosen_rank": chosen_rank,
        "val_n": n_positions,
        "val_q_rows": q_rows,
        "val_pol_positions": pol_active_pos,
    }


def format_metrics(metrics):
    keys = ["val_v_ce", "val_v_brier", "val_loss_auc", "val_died20_auc",
            "val_q_ce", "val_pol_ce", "val_q_score_std", "val_chosen_rank"]
    parts = []
    for k in keys:
        v = metrics.get(k, float("nan"))
        try:
            ok = math.isfinite(float(v))
        except Exception:
            ok = False
        parts.append(f"{k}={float(v):.6f}" if ok else f"{k}=nan")
    return " ".join(parts)


# ---------------------------------------------------------------------- split / device / IO helpers
def select_device(name="auto"):
    name = (name or "auto").lower()
    if name == "auto":
        return torch.device("cuda" if torch.cuda.is_available() else "cpu")
    if name == "cuda":
        if not torch.cuda.is_available():
            raise SystemExit("CUDA requested but torch.cuda.is_available() is False")
        return torch.device("cuda")
    if name == "cpu":
        return torch.device("cpu")
    raise ValueError(f"unknown device {name!r}")


resolve_device = select_device


def game_split(game_id, val_mod):
    """Return (train_idx, val_idx) split strictly by game_id; assert zero game overlap."""
    gid = np.asarray(game_id)
    n = int(gid.shape[0])
    all_idx = np.arange(n, dtype=np.int64)
    if val_mod is None or int(val_mod) <= 0:
        return all_idx, np.zeros((0,), dtype=np.int64)
    uniq = np.unique(gid)
    if uniq.size < 2:
        return all_idx, np.zeros((0,), dtype=np.int64)
    val_mask = (gid % int(val_mod)) == 0
    train_idx = np.nonzero(~val_mask)[0].astype(np.int64)
    val_idx = np.nonzero(val_mask)[0].astype(np.int64)
    train_games = set(int(x) for x in np.unique(gid[train_idx])) if train_idx.size else set()
    val_games = set(int(x) for x in np.unique(gid[val_idx])) if val_idx.size else set()
    assert not (train_games & val_games), f"game_id leak between train {sorted(train_games)[:5]} and val {sorted(val_games)[:5]}"
    return train_idx, val_idx


split_by_game = game_split


def write_io(net, ds, indices_or_path, path=None, max_pos=4, device=None):
    """Write a deterministic sample of positions (default first max_pos records) in .io format.

    Supported call forms:
      write_io(net, ds, path)
      write_io(net, ds, indices, path)
    """
    if path is None:
        path = os.fspath(indices_or_path)
        indices = None
    else:
        indices = indices_or_path
    if indices is None:
        indices = np.arange(min(max_pos, len(ds)), dtype=np.int64)
    else:
        indices = np.asarray(indices, dtype=np.int64).reshape(-1)
    if device is None:
        device = next(net.parameters()).device
    batch = ds.fetch_batch(indices)
    st = torch.from_numpy(np.ascontiguousarray(batch["state"], dtype=np.float32)).to(device)
    ca = torch.from_numpy(np.ascontiguousarray(batch["cands"], dtype=np.float32)).to(device)
    owner = torch.from_numpy(np.ascontiguousarray(batch["owner"], dtype=np.int64)).to(device)
    return az_model.write_io(net, st, ca, owner, path)


# ---------------------------------------------------------------------- training
def _parse_int_tuple(s):
    if isinstance(s, (tuple, list)):
        return tuple(int(x) for x in s)
    if s is None:
        return None
    s = str(s).strip()
    if not s:
        return ()
    return tuple(int(part.strip()) for part in s.split(",") if part.strip() != "")


def _to_torch_batch(batch, device):
    st = torch.from_numpy(np.ascontiguousarray(batch["state"], dtype=np.float32)).to(device)
    ca = torch.from_numpy(np.ascontiguousarray(batch["cands"], dtype=np.float32)).to(device)
    owner = torch.from_numpy(np.ascontiguousarray(batch["owner"], dtype=np.int64)).to(device)
    flags = torch.from_numpy(np.ascontiguousarray(batch["flags"], dtype=np.int64)).to(device)
    res = torch.from_numpy(np.ascontiguousarray(batch["result"], dtype=np.int64)).to(device)
    cls = torch.where(res > 0, torch.zeros_like(res),
                      torch.where(res < 0, torch.full_like(res, 2), torch.ones_like(res))).long()
    aux = torch.from_numpy(np.ascontiguousarray(batch["aux"], dtype=np.float32)).to(device)
    policy = torch.from_numpy(np.ascontiguousarray(batch["policy"], dtype=np.float32)).to(device)
    cand_wdl = torch.from_numpy(np.ascontiguousarray(batch["cand_wdl"], dtype=np.float32)).to(device)
    chosen_row = torch.from_numpy(np.ascontiguousarray(batch["chosen_row"], dtype=np.int64)).to(device)
    return dict(st=st, ca=ca, owner=owner, flags=flags, cls=cls, aux=aux,
                policy=policy, cand_wdl=cand_wdl, chosen_row=chosen_row)


def _batch_losses(net, tb, args):
    st, ca, owner = tb["st"], tb["ca"], tb["owner"]
    v_wdl, v_aux, q_wdl, pol = net(st, ca, owner, detach_v=True)
    B = int(st.shape[0])
    if B > 0:
        l_v = F.cross_entropy(v_wdl, tb["cls"])
    else:
        l_v = v_wdl.sum() * 0.0
    l_aux = aux_loss(v_aux, tb["aux"], tb["flags"])
    l_q = q_loss(q_wdl, v_wdl, owner, tb["cand_wdl"], tb["flags"],
                 tb["chosen_row"], tb["cls"], dq_reg=args.dq_reg)
    l_pol = masked_policy_loss(pol, tb["policy"], owner, num_positions=B)
    total = (args.wdl_weight * l_v + args.aux_weight * l_aux +
             args.q_weight * l_q + args.pol_weight * l_pol)
    return total, l_v, l_aux, l_q, l_pol


def _best_score(metrics, q_weight, has_fork):
    v = metrics.get("val_v_ce", float("nan"))
    if not math.isfinite(float(v)):
        return float("inf")
    if q_weight > 0.0 and has_fork:
        q = metrics.get("val_q_ce", float("nan"))
        if math.isfinite(float(q)):
            return float(v) + float(q)
    return float(v)


def build_parser():
    ap = argparse.ArgumentParser(description="Train Dueling V/Q AZ chooser net on v2 .azd data")
    ap.add_argument("--data", nargs="+", required=True, help="azd files, directories or globs")
    ap.add_argument("--out", required=True, help="exported best weights (.az)")
    ap.add_argument("--epochs", type=int, default=12)
    ap.add_argument("--steps", type=int, default=0, help="if >0 run this exact optimizer step count instead of epochs")
    ap.add_argument("--batch", type=int, default=256)
    ap.add_argument("--lr", type=float, default=1e-3)
    ap.add_argument("--weight-decay", type=float, default=1e-4)
    ap.add_argument("--device", default="auto", choices=["auto", "cuda", "cpu"])
    ap.add_argument("--variant", default="conv2d", choices=["conv2d", "conv1d"])
    ap.add_argument("--channels", default="16,24,16")
    ap.add_argument("--strides", default="2,1,1")
    ap.add_argument("--pool", default="4,5")
    ap.add_argument("--c1", type=int, default=24)
    ap.add_argument("--c2", type=int, default=24)
    ap.add_argument("--hs", type=int, default=128)
    ap.add_argument("--hc", type=int, default=64)
    ap.add_argument("--hj", type=int, default=64)
    ap.add_argument("--dropout", type=float, default=0.0, help="training-only dropout on hidden layers")
    ap.add_argument("--val-mod", type=int, default=10)
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--layout", default=os.path.join(ROOT, "models", "az", "layout.json"))
    ap.add_argument("--io", default=None, help="PyTorch check file (default: <out>.io)")
    ap.add_argument("--include-invalid", action="store_true", help="also train records without FLAG_LABEL_VALID")
    ap.add_argument("--wdl-weight", type=float, default=1.0)
    ap.add_argument("--aux-weight", type=float, default=0.5)
    ap.add_argument("--q-weight", type=float, default=1.0)
    ap.add_argument("--pol-weight", type=float, default=0.0)
    ap.add_argument("--dq-reg", type=float, default=1e-4)
    ap.add_argument("--grad-clip", type=float, default=1.0)
    ap.add_argument("--eval-every", type=int, default=1)
    ap.add_argument("--save-ckpt", default=None, help="optional best checkpoint .pt path")
    return ap


def main(argv=None):
    args = build_parser().parse_args(argv)
    if not os.path.exists(args.layout):
        raise SystemExit(f"layout file missing: {args.layout}; run `azcheck layout > {args.layout}`")
    L = load_layout(args.layout)
    t0 = time.time()
    device = select_device(args.device)
    random.seed(args.seed)
    np.random.seed(args.seed)
    torch.manual_seed(args.seed)
    if device.type == "cuda":
        try:
            torch.cuda.manual_seed_all(args.seed)
        except Exception:
            pass
    print(f"device {device} ({args.device})")

    ds = az_data.open_dataset(args.data, valid_only=not args.include_invalid)
    try:
        hdr = ds.header
        if hdr["encode_version"] != L["ENCODE_VERSION"]:
            raise SystemExit(f"data ENCODE_VERSION {hdr['encode_version']} != layout {L['ENCODE_VERSION']}")
        if (hdr["state_size"], hdr["cand_size"]) != (L["STATE"], L["CAND"]):
            raise SystemExit(f"data sizes {hdr['state_size']}/{hdr['cand_size']} != layout {L['STATE']}/{L['CAND']}")
        naux = int(hdr["n_aux"])
        if naux != 3:
            raise SystemExit(f"this trainer expects 3 auxiliary labels, data has {naux}")
        N = len(ds)
        if N == 0:
            raise SystemExit("no usable records (check flags/label valid, or pass --include-invalid)")
        if args.batch <= 0:
            raise SystemExit("--batch must be > 0")

        train_idx, val_idx = game_split(ds.game_id, args.val_mod)
        if train_idx.size == 0:
            raise SystemExit("empty training split (check --val-mod / game ids)")
        train_games = set(int(x) for x in np.unique(ds.game_id[train_idx]))
        val_games = set(int(x) for x in np.unique(ds.game_id[val_idx])) if val_idx.size else set()
        assert not (train_games & val_games), "game_id leak between train and val"
        flags_all = ds.flags.astype(np.uint64)
        has_fork = bool(np.any((flags_all & FLAG_HAS_CAND_WDL) != 0))
        print(f"positions {N} files {len(ds.paths)} records_valid {int(np.sum((flags_all & FLAG_LABEL_VALID) != 0))} "
              f"train {int(train_idx.size)} val {int(val_idx.size)} "
              f"unique_games {int(np.unique(ds.game_id).size)} train_games {len(train_games)} val_games {len(val_games)} "
              f"fork_records {int(np.sum((flags_all & FLAG_HAS_CAND_WDL) != 0))}")
        res = ds.result.astype(np.int64)
        print(f"W/D/L share {np.mean(res > 0):.2f}/{np.mean(res == 0):.2f}/{np.mean(res < 0):.2f} "
              f"state_only {int(np.sum(ds.n_cands == 0))} val_mod {args.val_mod}")

        channels = _parse_int_tuple(args.channels)
        strides = _parse_int_tuple(args.strides)
        pool = _parse_int_tuple(args.pool)
        net = AzNet(L, c1=args.c1, c2=args.c2, hs=args.hs, hc=args.hc, hj=args.hj, naux=naux,
                    variant=args.variant, channels=channels, strides=strides, pool=pool, dropout=args.dropout)
        net.to(device)
        n_params = int(sum(p.numel() for p in net.parameters()))
        print(f"model variant {args.variant} channels {channels} strides {strides} pool {pool} "
              f"hs {args.hs} hc {args.hc} hj {args.hj} naux {naux} params {n_params}")

        opt = torch.optim.AdamW(net.parameters(), lr=args.lr, weight_decay=args.weight_decay)
        steps_per_epoch = int(math.ceil(train_idx.size / args.batch))
        total_steps = args.steps if args.steps > 0 else max(1, args.epochs * steps_per_epoch)
        sched = torch.optim.lr_scheduler.CosineAnnealingLR(
            opt, T_max=max(1, total_steps), eta_min=args.lr * 0.05)
    except Exception:
        ds.close()
        raise

    rng = np.random.default_rng(args.seed)
    best_state = None
    best_epoch = None
    best_score = float("inf")
    best_metrics = None

    # Baseline validation (reported for measurements; not a best-checkpoint candidate in epochs mode).
    if val_idx.size > 0:
        init_metrics = evaluate(net, ds, val_idx, batch_size=args.batch, device=device)
        print(f"val init: {format_metrics(init_metrics)}")

    net.train()
    try:
        if args.steps > 0:
            # exact step count; random batches with replacement-like sampling from train indices
            for step in range(args.steps):
                take = min(args.batch, int(train_idx.size))
                idx = rng.choice(train_idx, size=take, replace=False)
                batch = ds.fetch_batch(idx)
                tb = _to_torch_batch(batch, device)
                total, l_v, l_aux, l_q, l_pol = _batch_losses(net, tb, args)
                opt.zero_grad(set_to_none=True)
                total.backward()
                if args.grad_clip > 0:
                    torch.nn.utils.clip_grad_norm_(net.parameters(), args.grad_clip)
                opt.step()
                sched.step()
                if (step == 0 or (step + 1) % max(1, args.steps // 10) == 0 or
                        step + 1 == args.steps):
                    print(f"step {step + 1}/{args.steps} lr {opt.param_groups[0]['lr']:.3e} "
                          f"loss {float(total.detach()):.4f} l_v {float(l_v.detach()):.4f} "
                          f"l_aux {float(l_aux.detach()):.4f} l_q {float(l_q.detach()):.4f} "
                          f"l_pol {float(l_pol.detach()):.4f} ({time.time() - t0:.1f}s)")
            if val_idx.size > 0:
                metrics = evaluate(net, ds, val_idx, batch_size=args.batch, device=device)
                print(f"val final: {format_metrics(metrics)}")
                best_state = {k: v.detach().cpu().clone() for k, v in net.state_dict().items()}
                best_epoch = args.steps
                best_metrics = metrics
                best_score = _best_score(metrics, args.q_weight, has_fork)
        else:
            for epoch in range(1, args.epochs + 1):
                net.train()
                perm = rng.permutation(train_idx)
                loss_sum = lv_sum = laux_sum = lq_sum = lpol_sum = 0.0
                seen = 0
                for start in range(0, int(perm.size), args.batch):
                    idx = perm[start:start + args.batch]
                    batch = ds.fetch_batch(idx)
                    tb = _to_torch_batch(batch, device)
                    total, l_v, l_aux, l_q, l_pol = _batch_losses(net, tb, args)
                    opt.zero_grad(set_to_none=True)
                    total.backward()
                    if args.grad_clip > 0:
                        torch.nn.utils.clip_grad_norm_(net.parameters(), args.grad_clip)
                    opt.step()
                    sched.step()
                    bsz = int(idx.size)
                    seen += bsz
                    loss_sum += float(total.detach()) * bsz
                    lv_sum += float(l_v.detach()) * bsz
                    laux_sum += float(l_aux.detach()) * bsz
                    lq_sum += float(l_q.detach()) * bsz
                    lpol_sum += float(l_pol.detach()) * bsz
                seen = max(1, seen)
                print(f"epoch {epoch}/{args.epochs} lr {opt.param_groups[0]['lr']:.3e} "
                      f"loss {loss_sum / seen:.4f} l_v {lv_sum / seen:.4f} "
                      f"l_aux {laux_sum / seen:.4f} l_q {lq_sum / seen:.4f} "
                      f"l_pol {lpol_sum / seen:.4f} ({time.time() - t0:.1f}s)")

                do_eval = val_idx.size > 0 and (
                    (args.eval_every > 0 and epoch % args.eval_every == 0) or epoch == args.epochs)
                if do_eval:
                    metrics = evaluate(net, ds, val_idx, batch_size=args.batch, device=device)
                    print(f"val epoch {epoch}: {format_metrics(metrics)}")
                    score = _best_score(metrics, args.q_weight, has_fork)
                    if best_state is None or score < best_score:
                        best_score = score
                        best_epoch = epoch
                        best_metrics = metrics
                        best_state = {k: v.detach().cpu().clone() for k, v in net.state_dict().items()}
                        print(f"best epoch {epoch} score {score:.6f}")
        if best_state is None:
            best_state = {k: v.detach().cpu().clone() for k, v in net.state_dict().items()}
            best_epoch = args.steps if args.steps > 0 else args.epochs
            best_metrics = None
            print(f"best weights: final (no validation split)")
        else:
            net.load_state_dict(best_state)
        net.to(device)
        net.eval()
        os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
        net.export(args.out)
        io_path = args.io or (args.out[:-3] + ".io" if args.out.endswith(".az") else args.out + ".io")
        bp, bn = write_io(net, ds, io_path, max_pos=4, device=device)
        if args.save_ckpt:
            os.makedirs(os.path.dirname(os.path.abspath(args.save_ckpt)), exist_ok=True)
            ckpt = {
                "state_dict": best_state,
                "net": best_state,
                "epoch": best_epoch,
                "score": best_score,
                "metrics": best_metrics,
                "layout": L,
                "variant": args.variant,
                "channels": channels,
                "strides": strides,
                "pool": pool,
                "c1": args.c1, "c2": args.c2,
                "hs": args.hs, "hc": args.hc, "hj": args.hj,
                "naux": naux,
                "args": vars(args),
            }
            torch.save(ckpt, args.save_ckpt)
        print(f"exported {args.out} (best epoch {best_epoch}, params {n_params}); "
              f"io {io_path} ({bp} positions, {bn} candidates) in {time.time() - t0:.1f}s")
        print(f"run: azcheck check {args.out} {io_path}")
    finally:
        ds.close()


if __name__ == "__main__":
    main()
