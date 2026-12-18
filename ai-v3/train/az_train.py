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
import concurrent.futures
import contextlib
import struct
import math
import os
import random
import sys
import tempfile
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


# ---------------------------------------------------------------------- near-horizon targets
def compute_horizon_targets(ds, horizon_ms):
    """Relabel every dataset record into the near-horizon target `WDL_H = [kill_H, alive_H, die_H]`.

    Returns `(cls_h, v_valid_h)` as numpy arrays over `0..len(ds)-1`:
      * records are grouped by the game key `(dirname(abspath(ds.paths[ds.file_idx[i]])), game_id[i])`
        -- NEVER bare game_id, because multiple cache directories share game_id 0..N-1;
      * `dt = max(t_ms over the game) - t_ms[i]`;
      * kill_H (class 0) when `result > 0 and dt <= H`;
      * die_H (class 2) when `result < 0` and (normally) `dt <= H`; for `H == 20000` an uncensored
        record uses the exact `died20` auxiliary target `aux[:, 0] > 0.5` instead;
      * alive_H (class 1) otherwise;
      * time-cap draws are censored (`v_valid_h[i] = False`) when `result == 0 and dt < H`, and for
        `H <= 20000` any record flagged `FLAG_CENSORED_20S` is censored.
    With `horizon_ms <= 0` the legacy full-game classes `(win=0, draw=1, loss=2)` are returned with
    every row valid (bit-compatible legacy labels).
    """
    H = int(horizon_ms)
    N = len(ds)
    result = np.asarray(ds.result, dtype=np.int64).reshape(-1)
    flags = np.asarray(ds.flags, dtype=np.uint32).reshape(-1)
    if N == 0:
        return np.zeros((0,), dtype=np.int64), np.zeros((0,), dtype=bool)
    if H <= 0:
        cls = np.where(result > 0, 0, np.where(result < 0, 2, 1)).astype(np.int64)
        return cls, np.ones((N,), dtype=bool)

    t_ms = np.asarray(ds.t_ms, dtype=np.int64).reshape(-1)
    game_id = np.asarray(ds.game_id, dtype=np.int64).reshape(-1)
    aux = np.asarray(ds.aux, dtype=np.float64)
    if aux.ndim == 1:
        aux = aux.reshape(-1, 1)
    if aux.shape[0] != N:
        raise ValueError(f"aux rows {aux.shape[0]} != records {N}")

    # Directory ids per file path: the game key is (dirname(abspath(file)), game_id).
    dir_ids = np.zeros(N, dtype=np.int64)
    paths = getattr(ds, "paths", None)
    file_idx = getattr(ds, "file_idx", None)
    if paths is not None and file_idx is not None and len(paths) > 0:
        fi = np.asarray(file_idx, dtype=np.int64).reshape(-1)
        if fi.shape[0] == N and fi.min() >= 0 and fi.max() < len(paths):
            dir_map = {}
            per_file = np.empty(len(paths), dtype=np.int64)
            for j, p in enumerate(paths):
                d = os.path.dirname(os.path.abspath(p))
                if d not in dir_map:
                    dir_map[d] = len(dir_map)
                per_file[j] = dir_map[d]
            dir_ids = per_file[fi]
    keys = np.empty(N, dtype=[("dir", np.int64), ("game", np.int64)])
    keys["dir"] = dir_ids
    keys["game"] = game_id
    _uniq, inverse = np.unique(keys, return_inverse=True)
    inverse = np.asarray(inverse, dtype=np.int64).reshape(-1)
    t_end = np.zeros(int(inverse.max()) + 1, dtype=np.int64)
    np.maximum.at(t_end, inverse, t_ms)
    dt = t_end[inverse] - t_ms

    r = result
    cens20 = (flags & np.uint32(FLAG_CENSORED_20S)) != 0
    cls_h = np.ones((N,), dtype=np.int64)
    # r > 0 and dt <= H -> kill_H; r > 0 with dt > H -> alive_H (class 1 default).
    cls_h[(r > 0) & (dt <= H)] = 0
    loss = r < 0
    if H == 20000:
        exact = loss & (~cens20)
        cls_h[exact] = np.where(aux[exact, 0] > 0.5, 2, 1)
        other = loss & cens20
        cls_h[other] = np.where(dt[other] <= H, 2, 1)
    else:
        cls_h[loss] = np.where(dt[loss] <= H, 2, 1)
    # r == 0 stays alive_H (class 1).
    censored = ((r == 0) & (dt < H)) | ((H <= 20000) & cens20)
    v_valid_h = ~censored
    return cls_h.astype(np.int64), v_valid_h.astype(bool)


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


def aux_loss(v_aux, aux_t, flags, d20_weight=1.0, a30_weight=1.0, r60_weight=1.0,
             return_parts=False):
    """Masked died20 BCE + masked attack_diff30 SmoothL1 + all max_ren60 SmoothL1.

    Each sub-loss can be scaled independently (defaults 1.0 -> exactly the old total).
    With return_parts=True returns (total, l_d20, l_a30, l_r60).
    """
    flags_l = flags.to(torch.long)
    zero = v_aux.sum() * 0.0
    if v_aux.shape[0] == 0:
        if return_parts:
            return zero, zero, zero, zero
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
    total = (float(d20_weight) * l_d20 + float(a30_weight) * l_a30 +
             float(r60_weight) * l_r60)
    if return_parts:
        return total, l_d20, l_a30, l_r60
    return total


def q_supervised_losses(q_wdl, cand_wdl, flags, chosen_row, cls, fork_only=False, v_valid=None):
    """Per-supervised-row Q loss: fork soft CE rows + (unless fork_only) trajectory chosen-row CE rows.

    With `v_valid` (near-horizon mode) non-fork trajectory rows whose label is censored are skipped;
    fork rows with `cand_wdl[:, 0] >= 0` are always supervised directly by `cand_wdl`.
    """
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
    if v_valid is not None:
        traj = traj & v_valid.to(torch.bool)
    if fork_only:
        traj = torch.zeros_like(traj)
    if bool(traj.any().item()):
        traj_pos = torch.nonzero(traj, as_tuple=False).squeeze(1)
        chosen_rows = ch[traj_pos]
        terms.append(F.cross_entropy(q_wdl[chosen_rows], cls[traj_pos], reduction="none"))
    if not terms:
        return q_wdl.new_zeros((0,))
    return torch.cat(terms)


def q_loss(q_wdl, v_wdl, owner, cand_wdl, flags, chosen_row, cls, dq_reg=1e-4, fork_only=False,
           v_valid=None):  # noqa: E501
    """Supervised Q loss (mean over all supervised Q rows, 0 if none) + dq regularization."""
    owner = owner.long()
    losses = q_supervised_losses(q_wdl, cand_wdl, flags, chosen_row, cls, fork_only=fork_only,
                                 v_valid=v_valid)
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


def _pearson_r(x, y):
    x = np.asarray(x, dtype=np.float64).ravel()
    y = np.asarray(y, dtype=np.float64).ravel()
    if x.size != y.size or x.size < 2:
        return float("nan")
    if np.all(x == x[0]) or np.all(y == y[0]):
        return float("nan")
    xm = x - x.mean()
    ym = y - y.mean()
    sx = float(np.sqrt(np.sum(xm * xm)))
    sy = float(np.sqrt(np.sum(ym * ym)))
    if sx <= 0.0 or sy <= 0.0:
        return float("nan")
    r = float(np.sum(xm * ym) / (sx * sy))
    return r if math.isfinite(r) else float("nan")


def evaluate(net, ds, indices, batch_size=256, device=None, state_only=False,
             cls_h=None, v_valid_h=None):
    """Validate `net` over record indices of an AzDataset; returns metric dict.

    With state_only=True only the V branch is evaluated: candidate/fork metrics are NaN and
    their row/position counts are 0.  With cls_h / v_valid_h (near-horizon mode) the state
    value metrics are computed strictly over v_valid rows using cls_h, and non-fork Q rows with
    censored labels are skipped.
    """
    indices = np.asarray(indices, dtype=np.int64).reshape(-1)
    if device is None:
        device = next(net.parameters()).device
    horizon = cls_h is not None
    if horizon and v_valid_h is None:
        v_valid_h = np.ones((int(np.asarray(cls_h).shape[0]),), dtype=bool)
    net.eval()
    v_ce_sum = 0.0
    brier_sum = 0.0
    n_positions = 0
    n_valid = 0
    loss_scores, loss_true = [], []
    win_scores, win_true = [], []
    d20_scores, d20_true = [], []
    q_ce_sum, q_rows = 0.0, 0
    pol_loss_sum, pol_active_pos = 0.0, 0
    q_std_sum, q_std_pos = 0.0, 0
    rank_sum, rank_pos = 0.0, 0
    fork_q_sum, fork_rows = 0.0, 0
    fork_pol_sum, fork_pol_active = 0.0, 0
    fork_positions = 0
    fork_top1_hits, fork_top1_pos = 0, 0
    fork_pred_parts, fork_tgt_parts = [], []
    with torch.no_grad():
        for start in range(0, len(indices), batch_size):
            idx = indices[start:start + batch_size]
            batch = ds.fetch_batch(idx, state_only=bool(state_only))
            st = torch.from_numpy(np.ascontiguousarray(batch["state"], dtype=np.float32)).to(device)
            res_np = batch["result"].astype(np.int64)
            if horizon:
                cls_np = np.asarray(cls_h, dtype=np.int64)[idx]
                vv_np = np.asarray(v_valid_h, dtype=bool)[idx]
                cls = torch.from_numpy(np.ascontiguousarray(cls_np)).long().to(device)
                vv = torch.from_numpy(np.ascontiguousarray(vv_np)).to(device)
            else:
                res = torch.from_numpy(np.ascontiguousarray(res_np)).to(device)
                cls = torch.where(res > 0, torch.zeros_like(res),
                                  torch.where(res < 0, torch.full_like(res, 2), torch.ones_like(res))).long()
                vv = None
            flags_np = batch["flags"]
            aux_np = batch["aux"].astype(np.float32)
            if state_only:
                _, v_wdl, v_aux = net.eval_state(st)
            else:
                ca = torch.from_numpy(np.ascontiguousarray(batch["cands"], dtype=np.float32)).to(device)
                owner = torch.from_numpy(np.ascontiguousarray(batch["owner"], dtype=np.int64)).to(device)
                flags = torch.from_numpy(np.ascontiguousarray(flags_np, dtype=np.int64)).to(device)
                policy_t = torch.from_numpy(np.ascontiguousarray(batch["policy"], dtype=np.float32)).to(device)
                cw_t = torch.from_numpy(np.ascontiguousarray(batch["cand_wdl"], dtype=np.float32)).to(device)
                chosen_row_t = torch.from_numpy(
                    np.ascontiguousarray(batch["chosen_row"], dtype=np.int64)).to(device)
                v_wdl, v_aux, q_wdl, pol = net(st, ca, owner, detach_v=False)
            B = int(st.shape[0])

            n_positions += B
            if horizon:
                # State value metrics strictly over v_valid == True rows, using cls_h.
                if bool(vv.any().item()):
                    v_wdl_v = v_wdl[vv]
                    cls_v = cls[vv]
                    v_ce_sum += float(F.cross_entropy(v_wdl_v, cls_v, reduction="sum").detach().cpu())
                    probs_v = F.softmax(v_wdl_v, dim=-1)
                    onehot_v = F.one_hot(cls_v, 3).float()
                    brier_sum += float(((probs_v - onehot_v) ** 2).sum(dim=-1).sum().detach().cpu())
                    nv = int(vv.sum().item())
                    n_valid += nv
                    p_v = probs_v.detach().cpu().numpy()
                    c_v = cls_v.detach().cpu().numpy()
                    loss_scores.append(p_v[:, 2])
                    loss_true.append(c_v == 2)
                    win_scores.append(p_v[:, 0])
                    win_true.append(c_v == 0)
            else:
                v_ce_sum += float(F.cross_entropy(v_wdl, cls, reduction="sum").detach().cpu())
                probs = F.softmax(v_wdl, dim=-1)
                onehot = F.one_hot(cls, 3).float()
                brier_sum += float(((probs - onehot) ** 2).sum(dim=-1).sum().detach().cpu())
                p = probs.detach().cpu().numpy()
                loss_scores.append(p[:, 2])
                loss_true.append(res_np == -1)
                win_scores.append(p[:, 0])
                win_true.append(res_np > 0)

            unc20 = (flags_np & FLAG_CENSORED_20S) == 0
            if bool(np.any(unc20)):
                p20 = torch.sigmoid(v_aux[:, 0]).detach().cpu().numpy()[unc20]
                d20_scores.append(p20)
                d20_true.append(aux_np[unc20, 0] > 0.5)

            if state_only:
                continue

            ql = q_supervised_losses(q_wdl, cw_t, flags, chosen_row_t, cls,
                                     v_valid=vv if horizon else None)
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

            # separated fork metrics (rows with soft cand_wdl targets and fork-flagged positions)
            flags64 = flags_np.astype(np.int64)
            is_fork_pos = (flags64 & FLAG_HAS_CAND_WDL) != 0
            fork_positions += int(is_fork_pos.sum())
            cw_np = batch["cand_wdl"].astype(np.float32)
            vf_idx = np.nonzero(cw_np[:, 0] >= 0.0)[0]
            if vf_idx.size:
                vf_t = torch.from_numpy(vf_idx).to(device)
                logp_f = F.log_softmax(q_wdl[vf_t], dim=-1)
                ce_f = -(cw_t[vf_t] * logp_f).sum(-1)
                fork_q_sum += float(ce_f.sum().detach().cpu())
                fork_rows += int(vf_idx.size)
                probs_f = F.softmax(q_wdl[vf_t], dim=-1)
                pred_f = (probs_f[:, 0] - 3.0 * probs_f[:, 2]).detach().cpu().numpy().astype(np.float64)
                tgt_f = (cw_np[vf_idx, 0] - 3.0 * cw_np[vf_idx, 2]).astype(np.float64)
                fork_pred_parts.append(pred_f)
                fork_tgt_parts.append(tgt_f)
                owner_rows = owner_np[vf_idx]
                for b in np.unique(owner_rows):
                    b_int = int(b)
                    if not bool(is_fork_pos[b_int]):
                        continue
                    sel = owner_rows == b
                    if int(sel.sum()) >= 2:
                        fork_top1_pos += 1
                        if int(np.argmax(pred_f[sel])) == int(np.argmax(tgt_f[sel])):
                            fork_top1_hits += 1
            if bool(is_fork_pos.any()):
                row_fork = is_fork_pos[owner_np] if owner_np.size else np.zeros((0,), dtype=bool)
                rf_t = torch.from_numpy(row_fork).to(device)
                policy_fork = torch.where(rf_t, policy_t, torch.full_like(policy_t, -1.0))
                active_f = _policy_active_mask(policy_fork, owner, B)
                nact_f = int(active_f.sum().item())
                if nact_f > 0:
                    lpol_f = masked_policy_loss(pol, policy_fork, owner, B)
                    fork_pol_sum += float(lpol_f.detach().cpu()) * nact_f
                    fork_pol_active += nact_f

    def _mean(total, cnt):
        return float(total / cnt) if cnt > 0 else float("nan")

    loss_auc = (roc_auc_mann_whitney(np.concatenate(loss_true), np.concatenate(loss_scores))
                if loss_scores else float("nan"))
    win_auc = (roc_auc_mann_whitney(np.concatenate(win_true), np.concatenate(win_scores))
               if win_scores else float("nan"))
    v_denom = n_valid if horizon else n_positions
    if d20_scores:
        died20_auc = roc_auc_mann_whitney(np.concatenate(d20_true), np.concatenate(d20_scores))
    else:
        died20_auc = float("nan")
    q_std = _mean(q_std_sum, q_std_pos)
    chosen_rank = _mean(rank_sum, rank_pos)
    if fork_pred_parts:
        fork_pred = np.concatenate(fork_pred_parts)
        fork_tgt = np.concatenate(fork_tgt_parts)
    else:
        fork_pred = np.zeros((0,), dtype=np.float64)
        fork_tgt = np.zeros((0,), dtype=np.float64)
    fork_r = _pearson_r(fork_pred, fork_tgt)
    fork_top1 = float(fork_top1_hits / fork_top1_pos) if fork_top1_pos > 0 else float("nan")
    return {
        "val_v_ce": _mean(v_ce_sum, v_denom),
        "val_v_brier": _mean(brier_sum, v_denom),
        "val_loss_auc": loss_auc,
        "val_win_auc": win_auc,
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
        # separated fork validation metrics
        "val_fork_q_ce": _mean(fork_q_sum, fork_rows),
        "val_fork_pol_ce": _mean(fork_pol_sum, fork_pol_active),
        "val_fork_top1": fork_top1,
        "val_fork_r": fork_r,
        "val_fork_rows": int(fork_rows),
        "val_fork_positions": int(fork_positions),
    }


def format_metrics(metrics):
    keys = ["val_v_ce", "val_v_brier", "val_loss_auc", "val_win_auc", "val_died20_auc",
            "val_q_ce", "val_pol_ce", "val_q_score_std", "val_chosen_rank"]
    parts = []
    for k in keys:
        v = metrics.get(k, float("nan"))
        try:
            ok = math.isfinite(float(v))
        except Exception:
            ok = False
        parts.append(f"{k}={float(v):.6f}" if ok else f"{k}=nan")
    try:
        has_fork_rows = int(metrics.get("val_fork_rows", 0)) > 0
    except Exception:
        has_fork_rows = False
    if has_fork_rows:
        for k in ("val_fork_q_ce", "val_fork_pol_ce", "val_fork_top1", "val_fork_r"):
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


def game_split(game_id, val_mod, val_fold=0):
    """Return (train_idx, val_idx) split strictly by game_id; assert zero game overlap.

    Records whose game_id satisfies `game_id % val_mod == val_fold` form the validation set
    (when val_mod > 0 and at least two unique games exist).  Default val_fold=0 is the
    original behaviour.
    """
    gid = np.asarray(game_id)
    n = int(gid.shape[0])
    all_idx = np.arange(n, dtype=np.int64)
    if val_mod is None or int(val_mod) <= 0:
        return all_idx, np.zeros((0,), dtype=np.int64)
    vm = int(val_mod)
    vf = int(val_fold)
    if not (0 <= vf < vm):
        raise ValueError(f"val_fold {vf} must satisfy 0 <= val_fold < val_mod ({vm})")
    uniq = np.unique(gid)
    if uniq.size < 2:
        return all_idx, np.zeros((0,), dtype=np.int64)
    val_mask = (gid % vm) == vf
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


def _to_torch_batch(batch, device, pin_memory=False, non_blocking=False,
                    idx=None, cls_h=None, v_valid_h=None):
    def _conv(arr, dtype):
        t = torch.from_numpy(np.ascontiguousarray(arr, dtype=dtype))
        if pin_memory:
            t = t.pin_memory()
        return t.to(device, non_blocking=non_blocking)

    st = _conv(batch["state"], np.float32)
    ca = _conv(batch["cands"], np.float32)
    owner = _conv(batch["owner"], np.int64)
    flags = _conv(batch["flags"], np.int64)
    res = _conv(batch["result"], np.int64)
    cls = torch.where(res > 0, torch.zeros_like(res),
                      torch.where(res < 0, torch.full_like(res, 2), torch.ones_like(res))).long()
    aux = _conv(batch["aux"], np.float32)
    policy = _conv(batch["policy"], np.float32)
    cand_wdl = _conv(batch["cand_wdl"], np.float32)
    chosen_row = _conv(batch["chosen_row"], np.int64)
    out = dict(st=st, ca=ca, owner=owner, flags=flags, cls=cls, aux=aux,
               policy=policy, cand_wdl=cand_wdl, chosen_row=chosen_row)
    if cls_h is not None and idx is not None:
        idx_np = np.asarray(idx, dtype=np.int64).reshape(-1)
        cls_np = np.asarray(cls_h, dtype=np.int64)[idx_np]
        out["cls"] = torch.from_numpy(np.ascontiguousarray(cls_np)).long().to(device)
        if v_valid_h is not None:
            vv_np = np.asarray(v_valid_h, dtype=bool)[idx_np]
        else:
            vv_np = np.ones((len(idx_np),), dtype=bool)
        out["v_valid"] = torch.from_numpy(np.ascontiguousarray(vv_np)).to(device)
    return out


def _aux_kwargs(args):
    return dict(d20_weight=float(getattr(args, "d20_weight", 1.0)),
                a30_weight=float(getattr(args, "a30_weight", 1.0)),
                r60_weight=float(getattr(args, "r60_weight", 1.0)))


def _set_aux_parts(args, l_d20, l_a30, l_r60):
    try:
        args._last_aux_parts = (l_d20, l_a30, l_r60)
    except Exception:
        pass


def _get_aux_parts(args, fallback):
    parts = getattr(args, "_last_aux_parts", None)
    if parts is None:
        parts = (fallback, fallback, fallback)
    return parts


def _batch_losses(net, tb, args):
    st, ca, owner = tb["st"], tb["ca"], tb["owner"]
    q_weight = float(args.q_weight)
    pol_weight = float(args.pol_weight)
    freeze_v = bool(getattr(args, "freeze_v", False))
    aux_kw = _aux_kwargs(args)
    B = int(st.shape[0])
    v_valid = tb.get("v_valid")

    def _v_ce(v_wdl):
        if v_valid is not None:
            vv = v_valid.to(torch.bool)
            if bool(vv.any().item()):
                return F.cross_entropy(v_wdl[vv], tb["cls"][vv])
            return v_wdl.sum() * 0.0
        if B > 0:
            return F.cross_entropy(v_wdl, tb["cls"])
        return v_wdl.sum() * 0.0

    if q_weight == 0.0 and pol_weight == 0.0:
        # V-only fast path: never execute the candidate branch.
        _, v_wdl, v_aux = net.eval_state(st)
        l_v = _v_ce(v_wdl)
        l_aux, l_d20, l_a30, l_r60 = aux_loss(v_aux, tb["aux"], tb["flags"],
                                              return_parts=True, **aux_kw)
        total = args.wdl_weight * l_v + args.aux_weight * l_aux
        zero = v_wdl.sum() * 0.0
        _set_aux_parts(args, l_d20, l_a30, l_r60)
        return total, l_v, l_aux, zero, zero

    if freeze_v:
        # Frozen V branch: compute (hs, v_wdl, v_aux) without gradients and without dropout,
        # then train only the candidate/fork branch on top of detached V features.
        saved_dropout = float(net.dropout)
        net.dropout = 0.0
        try:
            with torch.no_grad():
                hs, v_wdl, v_aux = net.eval_state(st)
        finally:
            net.dropout = saved_dropout
        owner_l = owner.long()
        q_wdl, pol = net.cand_out(hs[owner_l], v_wdl[owner_l], ca, detach_v=True)
        zero = v_wdl.sum() * 0.0
        l_v = zero
        l_aux = zero
        l_d20 = l_a30 = l_r60 = zero
    else:
        v_wdl, v_aux, q_wdl, pol = net(st, ca, owner, detach_v=True)
        l_v = _v_ce(v_wdl)
        l_aux, l_d20, l_a30, l_r60 = aux_loss(v_aux, tb["aux"], tb["flags"],
                                              return_parts=True, **aux_kw)

    l_q = q_loss(q_wdl, v_wdl, owner, tb["cand_wdl"], tb["flags"],
                 tb["chosen_row"], tb["cls"], dq_reg=args.dq_reg,
                 fork_only=bool(getattr(args, "q_fork_only", False)),
                 v_valid=v_valid)
    pol_policy = tb["policy"]
    if bool(getattr(args, "pol_fork_only", False)):
        has_fork_pos = (tb["flags"].to(torch.long) & FLAG_HAS_CAND_WDL) != 0
        row_keep = has_fork_pos[owner.long()]
        pol_policy = torch.where(row_keep, pol_policy, torch.full_like(pol_policy, -1.0))
    l_pol = masked_policy_loss(pol, pol_policy, owner, num_positions=B)
    total = (args.wdl_weight * l_v + args.aux_weight * l_aux +
             q_weight * l_q + pol_weight * l_pol)
    _set_aux_parts(args, l_d20, l_a30, l_r60)
    return total, l_v, l_aux, l_q, l_pol


def _best_score(metrics, q_weight, has_fork, freeze_v=False, pol_weight=0.0, q_fork_only=False):
    """Checkpoint selection score (backwards compatible when optional kwargs are omitted)."""
    fork_q = metrics.get("val_fork_q_ce", float("nan"))
    try:
        fork_q_finite = math.isfinite(float(fork_q))
    except Exception:
        fork_q_finite = False
    if freeze_v and fork_q_finite:
        score = float(fork_q)
        if pol_weight > 0.0:
            fork_p = metrics.get("val_fork_pol_ce", float("nan"))
            try:
                if math.isfinite(float(fork_p)):
                    score += float(pol_weight) * float(fork_p)
            except Exception:
                pass
        return score
    v = metrics.get("val_v_ce", float("nan"))
    try:
        v_finite = math.isfinite(float(v))
    except Exception:
        v_finite = False
    if not v_finite:
        return float("inf")
    if q_weight > 0.0 and has_fork and fork_q_finite:
        return float(v) + float(q_weight) * float(fork_q)
    if q_weight > 0.0 and has_fork:
        q = metrics.get("val_q_ce", float("nan"))
        if math.isfinite(float(q)):
            return float(v) + float(q)
    return float(v)


# ---------------------------------------------------------------------- weight initialization / freezing
def _load_ckpt_cpu(path):
    try:
        return torch.load(path, map_location="cpu", weights_only=False)
    except TypeError:
        return torch.load(path, map_location="cpu")


def load_init_checkpoint(net, path):
    """Load a training checkpoint (ckpt['state_dict'] or a raw state dict) into `net` strictly."""
    ckpt = _load_ckpt_cpu(path)
    if isinstance(ckpt, dict) and "state_dict" in ckpt and isinstance(ckpt["state_dict"], dict):
        state = ckpt["state_dict"]
    else:
        state = ckpt
    net.load_state_dict(state, strict=True)
    return net


def load_az_weights(net, path):
    """Parse a v3 'V3AZ' weight file, verify layout/variant/shape against `net`, load it.

    Tensor order matches `az_model.AzNet.export`: convs (or conv1/conv2), state, v_wdl, v_aux,
    cand, joint, dq_wdl, pol; each module contributes weight then bias.  The load is verified by
    exporting `net` to a temporary file and comparing bytes exactly.
    """
    with open(path, "rb") as f:
        data = f.read()
    if len(data) < 4 or data[:4] != az_model.MAGIC:
        raise ValueError(f"{path}: bad magic {data[:4]!r}")
    if len(data) < 4 + 36:
        raise ValueError(f"{path}: truncated V3AZ header")
    (version, enc, st_sz, ca_sz, hs, hc, hj, naux, variant_id) = struct.unpack_from("<9I", data, 4)
    if version != az_model.FILE_VERSION:
        raise ValueError(f"{path}: weight version {version}, expected {az_model.FILE_VERSION}")
    L, s = net.L, net.sizes
    if enc != L["ENCODE_VERSION"]:
        raise ValueError(f"{path}: ENCODE_VERSION {enc} != net {L['ENCODE_VERSION']}")
    if (st_sz, ca_sz) != (L["STATE"], L["CAND"]):
        raise ValueError(f"{path}: state/cand sizes {st_sz}/{ca_sz} != net {L['STATE']}/{L['CAND']}")
    if (hs, hc, hj, naux) != (s["hs"], s["hc"], s["hj"], s["naux"]):
        raise ValueError(f"{path}: widths {(hs, hc, hj, naux)} != net {(s['hs'], s['hc'], s['hj'], s['naux'])}")
    expect_variant = az_model.VARIANT_CONV1D if net.variant == "conv1d" else az_model.VARIANT_CONV2D
    if variant_id != expect_variant:
        raise ValueError(f"{path}: variant {variant_id} != net {net.variant} ({expect_variant})")
    off = 40
    if net.variant == "conv1d":
        if len(data) < off + 8:
            raise ValueError(f"{path}: truncated conv1d header")
        c1, c2 = struct.unpack_from("<2I", data, off)
        off += 8
        if (c1, c2) != (net.c1, net.c2):
            raise ValueError(f"{path}: conv1d channels {c1}/{c2} != net {net.c1}/{net.c2}")
        mods = [net.conv1, net.conv2, net.state, net.v_wdl, net.v_aux,
                net.cand, net.joint, net.dq_wdl, net.pol]
    else:
        if len(data) < off + 4:
            raise ValueError(f"{path}: truncated conv2d header")
        nconv = struct.unpack_from("<I", data, off)[0]
        off += 4
        if nconv != len(net.channels):
            raise ValueError(f"{path}: conv2d layers {nconv} != net {len(net.channels)}")
        need = off + 4 * nconv + 4 * nconv + 8
        if len(data) < need:
            raise ValueError(f"{path}: truncated conv2d header")
        channels = struct.unpack_from("<" + "I" * nconv, data, off)
        off += 4 * nconv
        strides = struct.unpack_from("<" + "I" * nconv, data, off)
        off += 4 * nconv
        pool = struct.unpack_from("<2I", data, off)
        off += 8
        if tuple(channels) != tuple(int(x) for x in net.channels):
            raise ValueError(f"{path}: channels {channels} != net {net.channels}")
        if tuple(strides) != tuple(int(x) for x in net.strides):
            raise ValueError(f"{path}: strides {strides} != net {net.strides}")
        if tuple(pool) != tuple(int(x) for x in net.pool):
            raise ValueError(f"{path}: pool {pool} != net {net.pool}")
        mods = list(net.convs) + [net.state, net.v_wdl, net.v_aux,
                                  net.cand, net.joint, net.dq_wdl, net.pol]
    with torch.no_grad():
        for m in mods:
            for p in (m.weight, m.bias):
                shape = tuple(p.shape)
                numel = int(p.numel())
                end = off + 4 * numel
                if end > len(data):
                    raise ValueError(f"{path}: truncated tensor data at byte {off}")
                arr = np.frombuffer(data, dtype="<f4", count=numel, offset=off).reshape(shape)
                p.copy_(torch.from_numpy(arr.copy()))
                off = end
    if off != len(data):
        raise ValueError(f"{path}: {len(data) - off} trailing bytes after weights")
    # exact roundtrip verification through net.export()
    with tempfile.TemporaryDirectory() as td:
        tmp = os.path.join(td, "roundtrip.az")
        net.export(tmp)
        with open(tmp, "rb") as f:
            check = f.read()
    if check != data:
        raise ValueError(f"{path}: export roundtrip mismatch after loading weights")
    return net


def freeze_v_branch(net):
    """Freeze trunk + state + v_wdl + v_aux parameters (requires_grad=False)."""
    if net.variant == "conv1d":
        mods = [net.conv1, net.conv2, net.state, net.v_wdl, net.v_aux]
    else:
        mods = list(net.convs) + [net.state, net.v_wdl, net.v_aux]
    if getattr(net, "bn", False):
        # also freeze the trunk / state BatchNorm affine parameters
        if net.variant == "conv1d":
            mods += [net.bn_conv1, net.bn_conv2]
        else:
            mods += list(net.conv_bns)
        mods += [net.bn_state]
    for m in mods:
        for p in m.parameters():
            p.requires_grad_(False)


def set_frozen_bn_eval(net):
    """Put frozen-V trunk BatchNorm layers and bn_state into eval() so running stats never drift."""
    if not getattr(net, "bn", False):
        return
    if net.variant == "conv1d":
        net.bn_conv1.eval()
        net.bn_conv2.eval()
    else:
        for m in net.conv_bns:
            m.eval()
    net.bn_state.eval()


def _bn_param_ids(net):
    """Return id()s of all BatchNorm parameters of `net` (empty when net.bn is False)."""
    ids = set()
    if not getattr(net, "bn", False):
        return ids
    mods = []
    if net.variant == "conv1d":
        mods += [net.bn_conv1, net.bn_conv2]
    else:
        mods += list(net.conv_bns)
    mods += [net.bn_state, net.bn_cand, net.bn_joint]
    for m in mods:
        for p in m.parameters():
            ids.add(id(p))
    return ids


class ModelEMA:
    """Exponential moving average of trainable floating-point weights with early-step warmup."""

    def __init__(self, net, decay):
        self.decay = float(decay)
        self.shadow = {k: v.detach().clone() for k, v in net.state_dict().items()}

    @torch.no_grad()
    def update(self, net, step):
        d = min(self.decay, (1.0 + float(step)) / (10.0 + float(step)))
        params = dict(net.named_parameters())
        for k, cur in net.state_dict().items():
            sh = self.shadow[k]
            p = params.get(k)
            if p is not None and p.requires_grad and torch.is_floating_point(cur):
                sh.mul_(d).add_(cur.detach(), alpha=1.0 - d)
            else:
                # buffers (BN running_mean/running_var/num_batches_tracked) and frozen params
                sh.copy_(cur.detach())

    @contextlib.contextmanager
    def apply_to(self, net):
        backup = {k: v.detach().clone() for k, v in net.state_dict().items()}
        try:
            with torch.no_grad():
                net.load_state_dict(self.shadow, strict=True)
            yield net
        finally:
            with torch.no_grad():
                net.load_state_dict(backup, strict=True)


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
    ap.add_argument("--bn", action="store_true", help="use BatchNorm before hidden ReLUs (folded into the v3 export)")
    ap.add_argument("--val-mod", type=int, default=10)
    ap.add_argument("--val-fold", type=int, default=0, help="validation fold: game_id %% val_mod == val_fold")
    ap.add_argument("--ema-decay", type=float, default=0.0, help="EMA decay of trainable weights (0 disables)")
    ap.add_argument("--d20-weight", type=float, default=1.0, help="weight of the died20 BCE aux sub-loss")
    ap.add_argument("--a30-weight", type=float, default=1.0, help="weight of the attack_diff30 SmoothL1 aux sub-loss")
    ap.add_argument("--r60-weight", type=float, default=1.0, help="weight of the max_ren60 SmoothL1 aux sub-loss")
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--layout", default=os.path.join(ROOT, "models", "az", "layout.json"))
    ap.add_argument("--io", default=None, help="PyTorch check file (default: <out>.io)")
    ap.add_argument("--include-invalid", action="store_true", help="also train records without FLAG_LABEL_VALID")
    ap.add_argument("--wdl-weight", type=float, default=1.0)
    ap.add_argument("--wdl-horizon-ms", type=int, default=0,
                    help="near-horizon WDL_H targets in ms (0 = legacy full-game WDL, bit-identical)")
    ap.add_argument("--aux-weight", type=float, default=0.5)
    ap.add_argument("--q-weight", type=float, default=1.0)
    ap.add_argument("--pol-weight", type=float, default=0.0)
    ap.add_argument("--dq-reg", type=float, default=1e-4)
    ap.add_argument("--grad-clip", type=float, default=1.0)
    ap.add_argument("--eval-every", type=int, default=1)
    ap.add_argument("--save-ckpt", default=None, help="optional best checkpoint .pt path")
    # W1: Phase-2 initialization, freezing, fork-only supervision, fork oversampling, RAM/prefetch
    ap.add_argument("--init-ckpt", default=None, help="initialize weights from a .pt checkpoint state_dict")
    ap.add_argument("--init-az", default=None, help="initialize weights from a v3 .az weight file")
    ap.add_argument("--freeze-v", action="store_true", help="freeze trunk/state/v_wdl/v_aux; train fork branch only")
    ap.add_argument("--q-fork-only", action="store_true", help="supervise Q only on soft cand_wdl fork rows")
    ap.add_argument("--pol-fork-only", action="store_true", help="supervise policy only on FLAG_HAS_CAND_WDL positions")
    ap.add_argument("--fork-batch-frac", type=float, default=0.0, help="fraction of each batch drawn from fork_train (0..1)")
    ap.add_argument("--cache-states-mb", type=int, default=1500, help="RAM state cache budget in MB (0 disables)")
    ap.add_argument("--prefetch", type=int, default=1, help="1 = one background fetch thread, 0 = synchronous")
    return ap


def _plain_batches(ds, idx_iter, state_only):
    for idx in idx_iter:
        yield idx, ds.fetch_batch(idx, state_only=state_only)


def _prefetched_batches(executor, ds, idx_iter, state_only):
    """Yield (idx, batch) while one background thread fetches the next batch."""
    it = iter(idx_iter)
    try:
        cur_idx = next(it)
    except StopIteration:
        return
    future = executor.submit(ds.fetch_batch, cur_idx, state_only=state_only)
    while True:
        try:
            next_idx = next(it)
        except StopIteration:
            next_idx = None
        next_future = None
        if next_idx is not None:
            next_future = executor.submit(ds.fetch_batch, next_idx, state_only=state_only)
        batch = future.result()
        yield cur_idx, batch
        if next_idx is None:
            return
        cur_idx = next_idx
        future = next_future


def main(argv=None):
    args = build_parser().parse_args(argv)
    if args.init_ckpt and args.init_az:
        raise SystemExit("--init-ckpt and --init-az are mutually exclusive")
    if args.bn and args.init_az:
        raise SystemExit("--bn cannot be combined with --init-az: v3 .az weights already have BatchNorm "
                         "folded; use --init-ckpt to resume a --bn model, or omit --bn when initializing "
                         "from a folded .az file")
    if args.val_mod > 0 and not (0 <= args.val_fold < args.val_mod):
        raise SystemExit(f"--val-fold {args.val_fold} must satisfy 0 <= val_fold < val_mod ({args.val_mod})")
    if not (0.0 <= args.ema_decay < 1.0):
        raise SystemExit("--ema-decay must satisfy 0.0 <= ema_decay < 1.0")
    if int(getattr(args, "wdl_horizon_ms", 0)) < 0:
        raise SystemExit("--wdl-horizon-ms must be >= 0")
    for _wname in ("d20_weight", "a30_weight", "r60_weight"):
        if not (getattr(args, _wname) >= 0.0):
            raise SystemExit(f"--{_wname.replace('_', '-')} must be >= 0.0")
    if args.freeze_v and args.q_weight == 0.0 and args.pol_weight == 0.0:
        raise SystemExit("--freeze-v cannot be combined with V-only training (--q-weight 0 --pol-weight 0)")
    try:
        fork_frac = float(args.fork_batch_frac)
    except Exception:
        raise SystemExit("--fork-batch-frac must be in [0.0, 1.0]")
    if not (0.0 <= fork_frac <= 1.0):
        raise SystemExit("--fork-batch-frac must be in [0.0, 1.0]")
    if 0.0 < fork_frac < 1.0 and args.batch < 2:
        raise SystemExit("--fork-batch-frac between 0 and 1 requires --batch >= 2")
    if args.cache_states_mb < 0:
        raise SystemExit("--cache-states-mb must be >= 0")
    if args.prefetch < 0:
        raise SystemExit("--prefetch must be >= 0")
    v_only = (args.q_weight == 0.0 and args.pol_weight == 0.0)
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
        if args.cache_states_mb > 0 and ds.state_cache_bytes() <= args.cache_states_mb * 1024 * 1024:
            ds.enable_state_cache()
            print(f"state_cache enabled ({ds.state_cache_bytes() / (1024.0 * 1024.0):.1f} MB)")

        train_idx, val_idx = game_split(ds.game_id, args.val_mod, args.val_fold)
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
              f"state_only {int(np.sum(ds.n_cands == 0))} val_mod {args.val_mod} val_fold {args.val_fold}")
        cls_h = None
        v_valid_h = None
        if int(getattr(args, "wdl_horizon_ms", 0)) > 0:
            cls_h, v_valid_h = compute_horizon_targets(ds, args.wdl_horizon_ms)
            print(f"WDL_H horizon_ms={args.wdl_horizon_ms} kill/alive/die share "
                  f"{np.mean(cls_h == 0):.2f}/{np.mean(cls_h == 1):.2f}/{np.mean(cls_h == 2):.2f} "
                  f"v_valid {int(np.sum(v_valid_h))}/{N}")

        train_fork_mask = (flags_all[train_idx] & np.uint64(FLAG_HAS_CAND_WDL)) != 0
        fork_train = train_idx[train_fork_mask]
        traj_train = train_idx[~train_fork_mask]
        if val_idx.size:
            val_fork_mask = (flags_all[val_idx] & np.uint64(FLAG_HAS_CAND_WDL)) != 0
            fork_val = val_idx[val_fork_mask]
        else:
            fork_val = np.zeros((0,), dtype=np.int64)
        print(f"fork_train {int(fork_train.size)} fork_val {int(fork_val.size)}")

        channels = _parse_int_tuple(args.channels)
        strides = _parse_int_tuple(args.strides)
        pool = _parse_int_tuple(args.pool)
        net = AzNet(L, c1=args.c1, c2=args.c2, hs=args.hs, hc=args.hc, hj=args.hj, naux=naux,
                    variant=args.variant, channels=channels, strides=strides, pool=pool, dropout=args.dropout,
                    bn=args.bn)
        if args.init_ckpt:
            load_init_checkpoint(net, args.init_ckpt)
            print(f"initialized weights from checkpoint {args.init_ckpt}")
        elif args.init_az:
            load_az_weights(net, args.init_az)
            print(f"initialized weights from az file {args.init_az}")
        if args.freeze_v:
            freeze_v_branch(net)
            print("freeze_v enabled: trunk/state/v_wdl/v_aux frozen")
        net.to(device)
        ema = ModelEMA(net, args.ema_decay) if args.ema_decay > 0.0 else None
        n_params = int(sum(p.numel() for p in net.parameters()))
        trainable = [p for p in net.parameters() if p.requires_grad]
        print(f"model variant {args.variant} channels {channels} strides {strides} pool {pool} "
              f"hs {args.hs} hc {args.hc} hj {args.hj} naux {naux} params {n_params} "
              f"bn {bool(args.bn)} ema_decay {args.ema_decay}")

        fork_mode = "none"
        n_fork_batch = 0
        n_traj_batch = 0
        if fork_frac > 0.0 and fork_train.size > 0 and traj_train.size > 0:
            if fork_frac >= 1.0:
                fork_mode = "pure"
                n_fork_batch = args.batch
                n_traj_batch = 0
                eff_steps = int(math.ceil(fork_train.size / args.batch))
            else:
                fork_mode = "mix"
                n_fork_batch = max(1, min(args.batch - 1, int(round(args.batch * fork_frac))))
                n_traj_batch = args.batch - n_fork_batch
                eff_steps = int(math.ceil(traj_train.size / n_traj_batch))
        else:
            eff_steps = int(math.ceil(train_idx.size / args.batch))
        steps_per_epoch = int(max(1, eff_steps))
        if fork_mode != "none":
            print(f"fork_batch_frac {fork_frac:.3f} mode {fork_mode} n_fork {n_fork_batch} "
                  f"n_traj {n_traj_batch} steps_per_epoch {steps_per_epoch}")
        total_steps = args.steps if args.steps > 0 else max(1, args.epochs * steps_per_epoch)
        if args.bn:
            # Two param groups: decay only non-BN weights with ndim >= 2; never decay BN params
            # (or 1-D biases) so weight decay cannot squash BatchNorm gammas.
            bn_ids = _bn_param_ids(net)
            decay_params = [p for p in trainable if id(p) not in bn_ids and p.ndim >= 2]
            no_decay_params = [p for p in trainable if id(p) in bn_ids or p.ndim < 2]
            opt = torch.optim.AdamW([
                {"params": decay_params, "weight_decay": args.weight_decay},
                {"params": no_decay_params, "weight_decay": 0.0},
            ], lr=args.lr, weight_decay=args.weight_decay)
        else:
            # Exact single-group AdamW for bit-identity with the pre-W6a behaviour.
            opt = torch.optim.AdamW(trainable, lr=args.lr, weight_decay=args.weight_decay)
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

    fork_order = None
    fork_pos = 0

    def take_fork(n):
        nonlocal fork_order, fork_pos
        if n <= 0 or fork_train.size == 0:
            return np.zeros((0,), dtype=np.int64)
        size = int(fork_train.size)
        parts = []
        need = int(n)
        while need > 0:
            if fork_order is None or fork_pos >= size:
                fork_order = rng.permutation(fork_train)
                fork_pos = 0
            take = min(need, size - fork_pos)
            parts.append(fork_order[fork_pos:fork_pos + take])
            fork_pos += take
            need -= take
        return parts[0] if len(parts) == 1 else np.concatenate(parts)

    def _steps_index_iter():
        for step in range(args.steps):
            if fork_mode == "pure":
                take = min(args.batch, int(fork_train.size))
                idx = rng.choice(fork_train, size=take, replace=False)
            elif fork_mode == "mix":
                f_idx = take_fork(n_fork_batch)
                n_t = min(n_traj_batch, int(traj_train.size))
                t_idx = rng.choice(traj_train, size=n_t, replace=False)
                idx = np.concatenate([f_idx, t_idx])
            else:
                take = min(args.batch, int(train_idx.size))
                idx = rng.choice(train_idx, size=take, replace=False)
            yield idx

    def _epoch_index_iter():
        if fork_mode == "pure":
            perm = rng.permutation(fork_train)
            for start in range(0, int(perm.size), args.batch):
                yield perm[start:start + args.batch]
        elif fork_mode == "mix":
            traj_perm = rng.permutation(traj_train)
            n_steps = int(math.ceil(traj_perm.size / n_traj_batch))
            for s in range(n_steps):
                t_idx = traj_perm[s * n_traj_batch:(s + 1) * n_traj_batch]
                f_idx = take_fork(n_fork_batch)
                yield np.concatenate([f_idx, t_idx])
        else:
            perm = rng.permutation(train_idx)
            for start in range(0, int(perm.size), args.batch):
                yield perm[start:start + args.batch]

    pin = (device.type == "cuda")
    executor = concurrent.futures.ThreadPoolExecutor(max_workers=1) if args.prefetch > 0 else None

    def _batch_iter(idx_iter):
        if executor is not None:
            return _prefetched_batches(executor, ds, idx_iter, v_only)
        return _plain_batches(ds, idx_iter, v_only)

    def _evaluate_snapshot():
        """Evaluate net (under EMA weights when active) and return (metrics, cpu state_dict)."""
        if ema is not None:
            with ema.apply_to(net):
                metrics = evaluate(net, ds, val_idx, batch_size=args.batch, device=device,
                                   state_only=v_only, cls_h=cls_h, v_valid_h=v_valid_h)
                state = {k: v.detach().cpu().clone() for k, v in net.state_dict().items()}
            return metrics, state
        metrics = evaluate(net, ds, val_idx, batch_size=args.batch, device=device,
                           state_only=v_only, cls_h=cls_h, v_valid_h=v_valid_h)
        state = {k: v.detach().cpu().clone() for k, v in net.state_dict().items()}
        return metrics, state

    global_step = 0
    try:
        # Baseline validation (reported for measurements; not a best-checkpoint candidate in epochs mode).
        if val_idx.size > 0:
            init_metrics = evaluate(net, ds, val_idx, batch_size=args.batch, device=device,
                                    state_only=v_only, cls_h=cls_h, v_valid_h=v_valid_h)
            print(f"val init: {format_metrics(init_metrics)}")

        net.train()
        if args.freeze_v and args.bn:
            set_frozen_bn_eval(net)
        if args.steps > 0:
            # exact step count; random batches with replacement-like sampling from train indices
            for step, (idx, batch) in enumerate(_batch_iter(_steps_index_iter())):
                tb = _to_torch_batch(batch, device, pin_memory=pin, non_blocking=pin,
                                     idx=idx, cls_h=cls_h, v_valid_h=v_valid_h)
                total, l_v, l_aux, l_q, l_pol = _batch_losses(net, tb, args)
                l_d20, l_a30, l_r60 = _get_aux_parts(args, l_aux)
                opt.zero_grad(set_to_none=True)
                total.backward()
                if args.grad_clip > 0:
                    torch.nn.utils.clip_grad_norm_(trainable, args.grad_clip)
                opt.step()
                global_step += 1
                if ema is not None:
                    ema.update(net, global_step)
                sched.step()
                if (step == 0 or (step + 1) % max(1, args.steps // 10) == 0 or
                        step + 1 == args.steps):
                    print(f"step {step + 1}/{args.steps} lr {opt.param_groups[0]['lr']:.3e} "
                          f"loss {float(total.detach()):.4f} l_v {float(l_v.detach()):.4f} "
                          f"l_aux {float(l_aux.detach()):.4f} "
                          f"l_d20={float(l_d20.detach()):.4f} l_a30={float(l_a30.detach()):.4f} "
                          f"l_r60={float(l_r60.detach()):.4f} "
                          f"l_q {float(l_q.detach()):.4f} "
                          f"l_pol {float(l_pol.detach()):.4f} ({time.time() - t0:.1f}s)")
            if val_idx.size > 0:
                metrics, state_snap = _evaluate_snapshot()
                print(f"val final: {format_metrics(metrics)}")
                best_state = state_snap
                best_epoch = args.steps
                best_metrics = metrics
                best_score = _best_score(metrics, args.q_weight, has_fork,
                                         freeze_v=args.freeze_v, pol_weight=args.pol_weight,
                                         q_fork_only=args.q_fork_only)
        else:
            for epoch in range(1, args.epochs + 1):
                net.train()
                if args.freeze_v and args.bn:
                    set_frozen_bn_eval(net)
                loss_sum = lv_sum = laux_sum = lq_sum = lpol_sum = 0.0
                ld20_sum = la30_sum = lr60_sum = 0.0
                seen = 0
                fetch_t = 0.0
                step_t = 0.0
                batch_it = iter(_batch_iter(_epoch_index_iter()))
                while True:
                    t_f0 = time.perf_counter()
                    try:
                        idx, batch = next(batch_it)
                    except StopIteration:
                        break
                    tb = _to_torch_batch(batch, device, pin_memory=pin, non_blocking=pin,
                                         idx=idx, cls_h=cls_h, v_valid_h=v_valid_h)
                    fetch_t += time.perf_counter() - t_f0
                    t_s0 = time.perf_counter()
                    total, l_v, l_aux, l_q, l_pol = _batch_losses(net, tb, args)
                    l_d20, l_a30, l_r60 = _get_aux_parts(args, l_aux)
                    opt.zero_grad(set_to_none=True)
                    total.backward()
                    if args.grad_clip > 0:
                        torch.nn.utils.clip_grad_norm_(trainable, args.grad_clip)
                    opt.step()
                    global_step += 1
                    if ema is not None:
                        ema.update(net, global_step)
                    sched.step()
                    step_t += time.perf_counter() - t_s0
                    bsz = int(idx.size)
                    seen += bsz
                    loss_sum += float(total.detach()) * bsz
                    lv_sum += float(l_v.detach()) * bsz
                    laux_sum += float(l_aux.detach()) * bsz
                    ld20_sum += float(l_d20.detach()) * bsz
                    la30_sum += float(l_a30.detach()) * bsz
                    lr60_sum += float(l_r60.detach()) * bsz
                    lq_sum += float(l_q.detach()) * bsz
                    lpol_sum += float(l_pol.detach()) * bsz
                seen = max(1, seen)
                print(f"epoch {epoch}/{args.epochs} lr {opt.param_groups[0]['lr']:.3e} "
                      f"loss {loss_sum / seen:.4f} l_v {lv_sum / seen:.4f} "
                      f"l_aux {laux_sum / seen:.4f} "
                      f"l_d20={ld20_sum / seen:.4f} l_a30={la30_sum / seen:.4f} "
                      f"l_r60={lr60_sum / seen:.4f} "
                      f"l_q {lq_sum / seen:.4f} "
                      f"l_pol {lpol_sum / seen:.4f} fetch={fetch_t:.1f}s step={step_t:.1f}s "
                      f"({time.time() - t0:.1f}s)")

                do_eval = val_idx.size > 0 and (
                    (args.eval_every > 0 and epoch % args.eval_every == 0) or epoch == args.epochs)
                if do_eval:
                    metrics, state_snap = _evaluate_snapshot()
                    print(f"val epoch {epoch}: {format_metrics(metrics)}")
                    score = _best_score(metrics, args.q_weight, has_fork,
                                        freeze_v=args.freeze_v, pol_weight=args.pol_weight,
                                        q_fork_only=args.q_fork_only)
                    if best_state is None or score < best_score:
                        best_score = score
                        best_epoch = epoch
                        best_metrics = metrics
                        best_state = state_snap
                        print(f"best epoch {epoch} score {score:.6f}")
        if best_state is None:
            if ema is not None:
                best_state = {k: v.detach().cpu().clone() for k, v in ema.shadow.items()}
            else:
                best_state = {k: v.detach().cpu().clone() for k, v in net.state_dict().items()}
            best_epoch = args.steps if args.steps > 0 else args.epochs
            best_metrics = None
            print("best weights: final (no validation split)")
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
                "bn": bool(args.bn),
                "args": vars(args),
            }
            torch.save(ckpt, args.save_ckpt)
        print(f"exported {args.out} (best epoch {best_epoch}, params {n_params}); "
              f"io {io_path} ({bp} positions, {bn} candidates) in {time.time() - t0:.1f}s")
        print(f"run: azcheck check {args.out} {io_path}")
    finally:
        if executor is not None:
            executor.shutdown(wait=True)
        ds.close()


if __name__ == "__main__":
    main()
