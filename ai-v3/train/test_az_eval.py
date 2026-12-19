"""CPU-only tests for train/az_eval.py: Brier parity, deltas/G5, temporal breakdowns, --state-only.

Run with either:
  py -3.11 train/test_az_eval.py
  py -3.11 -m unittest train/test_az_eval.py -v
"""
import contextlib
import io
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import numpy as np
import torch
import torch.nn.functional as F

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
if HERE not in sys.path:
    sys.path.insert(0, HERE)

import az_data
import az_eval
import az_model

torch.set_num_threads(1)


# Fast deterministic stand-ins for the L2 logistic fitters.  The real fitters use torch.optim.LBFGS,
# whose first construction lazily imports torch._dynamo (~8 s on this machine); the Brier/delta/temporal
# code under test only needs a well-defined prediction model, not the particular optimiser trajectory.
# A zero model is returned for an all-zero feature matrix so the uniform-prediction case stays uniform.
def _fake_fit_multinomial(X, y, n_classes=3, l2=1.0, max_iter=150):
    X = np.asarray(X, dtype=np.float64)
    n, d = X.shape
    mean = np.zeros(d, dtype=np.float64)
    std = np.ones(d, dtype=np.float64)
    if X.size == 0 or not np.any(X):
        W = np.zeros((d, n_classes), dtype=np.float64)
        b = np.zeros(n_classes, dtype=np.float64)
    else:
        W = ((np.arange(d * n_classes, dtype=np.float64).reshape(d, n_classes) % 7) - 3.0) * 0.05
        b = np.array([0.15, -0.05, 0.0], dtype=np.float64)[:n_classes]
    return dict(mean=mean, std=std, W=W, b=b)


def _fake_fit_binary(X, y, l2=1.0, max_iter=150):
    X = np.asarray(X, dtype=np.float64)
    n, d = X.shape
    mean = np.zeros(d, dtype=np.float64)
    std = np.ones(d, dtype=np.float64)
    if X.size == 0 or not np.any(X):
        W = np.zeros((d, 1), dtype=np.float64)
        b = np.zeros(1, dtype=np.float64)
    else:
        W = (((np.arange(d, dtype=np.float64) % 5) - 2.0) * 0.05).reshape(d, 1)
        b = np.array([0.1], dtype=np.float64)
    return dict(mean=mean, std=std, W=W, b=b)


class _FakeQNet:
    """Minimal net stub for rule_override tests: Q logits are read from candidate floats 10:13."""

    def eval(self):
        return self

    def to(self, device):
        return self

    def __call__(self, st, ca, owner):
        n_pos = st.shape[0]
        n_c = ca.shape[0]
        v = torch.zeros((n_pos, 3), dtype=st.dtype, device=st.device)
        aux = torch.zeros((n_pos, 3), dtype=st.dtype, device=st.device)
        q = ca[:, 10:13].to(dtype=st.dtype, device=st.device)
        pol = torch.zeros((n_c,), dtype=st.dtype, device=st.device)
        return v, aux, q, pol


class _PlaneProbeNet:
    """Stub net whose V logits read the me/opp board planes and Q logits the candidate board plane."""

    def __init__(self, L):
        self.L = L
        self.plane = int(L["PLANE"])
        self.side = int(L["SIDE"])
        self.cand_off = int(L["CAND_MODES"]) + 8
        self.seen = []
        self.outputs = []

    def eval(self):
        return self

    def to(self, device):
        return self

    def __call__(self, st, ca, owner):
        n_pos = st.shape[0]
        n_c = ca.shape[0]
        self.seen.append((st.detach().cpu().clone(), ca.detach().cpu().clone()))
        me = st[:, :self.plane].sum(dim=1, keepdim=True)
        opp = st[:, self.side:self.side + self.plane].sum(dim=1, keepdim=True)
        v = torch.cat([me, opp, torch.zeros_like(me)], dim=1).to(dtype=st.dtype, device=st.device)
        aux = torch.zeros((n_pos, 3), dtype=st.dtype, device=st.device)
        if n_c > 0:
            cs = ca[:, self.cand_off:self.cand_off + self.plane].sum(dim=1, keepdim=True)
            q = torch.cat([cs, -cs, torch.zeros_like(cs)], dim=1).to(dtype=st.dtype, device=st.device)
        else:
            q = torch.zeros((0, 3), dtype=st.dtype, device=st.device)
        pol = torch.zeros((n_c,), dtype=st.dtype, device=st.device)
        self.outputs.append((v.detach().cpu().clone(), q.detach().cpu().clone()))
        return v, aux, q, pol


class _CachedDs:
    """In-memory dataset stub whose fetch_batch returns the *same* cached arrays (no hidden copy).

    Used to prove run_evaluation never mutates the underlying dataset arrays when ablating planes.
    """

    def __init__(self, arrays, L):
        self.state = np.asarray(arrays["state"], dtype=np.float32)
        self.cands = np.asarray(arrays["cands"], dtype=np.float32)
        self.policy = np.asarray(arrays["policy"], dtype=np.float32)
        self.cand_wdl = np.asarray(arrays["cand_wdl"], dtype=np.float32)
        self.flags = np.asarray(arrays["flags"], dtype=np.uint32)
        self.result = np.asarray(arrays["result"], dtype=np.int64)
        self.game_id = np.asarray(arrays["game_id"], dtype=np.int64)
        self.aux = np.asarray(arrays["aux"], dtype=np.float32)
        self.n_cands = np.asarray(arrays["n_cands"], dtype=np.int64)
        self.chosen = np.asarray(arrays["chosen"], dtype=np.int64)
        self.t_ms = np.asarray(arrays["t_ms"], dtype=np.int64)
        self.decision = np.asarray(arrays["decision"], dtype=np.int64)
        self._cand_cum = np.concatenate([[0], np.cumsum(self.n_cands)]).astype(np.int64)
        self.L = L

    def __len__(self):
        return int(self.state.shape[0])

    def fetch_batch(self, indices, state_only=False):
        idx = np.asarray(indices, dtype=np.int64).reshape(-1)
        contiguous = (len(idx) > 0 and np.array_equal(
            idx, np.arange(int(idx[0]), int(idx[0]) + len(idx))))
        if state_only:
            st = (self.state[int(idx[0]):int(idx[0]) + len(idx)] if contiguous
                  else self.state[idx])
            return dict(state=st, flags=self.flags[idx], result=self.result[idx],
                        aux=self.aux[idx], game_id=self.game_id[idx])
        if contiguous:
            i0 = int(idx[0])
            st = self.state[i0:i0 + len(idx)]
            c0, c1 = int(self._cand_cum[i0]), int(self._cand_cum[i0 + len(idx)])
            ca = self.cands[c0:c1]
            pol = self.policy[c0:c1]
            cw = self.cand_wdl[c0:c1]
        else:
            st = self.state[idx]
            rows = [np.arange(int(self._cand_cum[i]), int(self._cand_cum[i + 1])) for i in idx]
            row_ids = np.concatenate(rows) if rows else np.zeros((0,), dtype=np.int64)
            ca = self.cands[row_ids]
            pol = self.policy[row_ids]
            cw = self.cand_wdl[row_ids]
        n_cands = self.n_cands[idx]
        owner = np.repeat(np.arange(len(idx), dtype=np.int64), n_cands)
        return dict(state=st, cands=ca, owner=owner, policy=pol,
                    cand_wdl=cw, chosen_row=np.full((len(idx),), -1, dtype=np.int64),
                    flags=self.flags[idx], result=self.result[idx], aux=self.aux[idx],
                    game_id=self.game_id[idx])

    def close(self):
        pass


def _manual_auc(y_true, score):
    """O(n^2) rank-sum AUC with ties counted as 0.5 (independent reference for tests)."""
    y = np.asarray(y_true, dtype=bool).ravel()
    s = np.asarray(score, dtype=np.float64).ravel()
    pos = np.where(y)[0]
    neg = np.where(~y)[0]
    if len(pos) == 0 or len(neg) == 0:
        return None
    wins = 0.0
    for i in pos:
        for j in neg:
            if s[i] > s[j]:
                wins += 1.0
            elif s[i] == s[j]:
                wins += 0.5
    return wins / (len(pos) * len(neg))


def _manual_pearson(x, y):
    x = np.asarray(x, dtype=np.float64).ravel()
    y = np.asarray(y, dtype=np.float64).ravel()
    if len(x) < 2:
        return None
    xm = x - x.mean()
    ym = y - y.mean()
    den = math.sqrt(float(np.dot(xm, xm) * np.dot(ym, ym)))
    if den <= 1e-15:
        return None
    return float(np.dot(xm, ym) / den)


def _make_ablate_records(L):
    """4 records with distinct non-zero me/opp/cand board planes, 2 candidates each."""
    state_size, cand_size, n_aux = L["STATE"], L["CAND"], 3
    plane, side = int(L["PLANE"]), int(L["SIDE"])
    cand_off = int(L["CAND_MODES"]) + 8
    records = []
    results = [1, -1, 0, 1]
    for i in range(4):
        state = np.zeros((state_size,), dtype=np.float32)
        state[0:plane] = np.linspace(0.01, 0.02, plane, dtype=np.float32) * (i + 1)
        state[side:side + plane] = np.linspace(0.02, 0.03, plane, dtype=np.float32) * (i + 1)
        cands = np.zeros((2, cand_size), dtype=np.float32)
        cands[0, 0] = 1.0  # mode Normal
        cands[1, 1] = 1.0  # mode StartStack
        for c in range(2):
            cands[c, cand_off:cand_off + plane] = (
                np.linspace(0.001, 0.002, plane, dtype=np.float32) * (2 * i + c + 1))
            cands[c, 14] = 0.25 + 0.1 * c
        records.append(dict(
            n_cands=2, chosen=i % 2,
            flags=az_data.FLAG_LABEL_VALID,
            t_ms=1000 * i, decision=i, game_id=i, result=results[i],
            aux=np.zeros((n_aux,), dtype=np.float32), state=state,
            cands=cands, policy=np.array([0.5, 0.5], dtype=np.float32)))
    return records


def _arrays_from_records(records, L):
    n = len(records)
    states = np.stack([np.asarray(r["state"], dtype=np.float32) for r in records])
    cands = np.concatenate([np.asarray(r["cands"], dtype=np.float32).reshape(r["n_cands"], L["CAND"])
                            for r in records], axis=0)
    policy = np.concatenate([np.asarray(r["policy"], dtype=np.float32).reshape(r["n_cands"])
                             for r in records], axis=0)
    n_cands = np.asarray([r["n_cands"] for r in records], dtype=np.int64)
    n_aux = int(np.asarray(records[0]["aux"]).size)
    cand_wdl_rows = []
    for r in records:
        if int(r["flags"]) & az_data.FLAG_HAS_CAND_WDL:
            cand_wdl_rows.append(np.asarray(r["cand_wdl"], dtype=np.float32).reshape(r["n_cands"], 3))
        else:
            cand_wdl_rows.append(np.full((r["n_cands"], 3), -1.0, dtype=np.float32))
    return dict(
        state=states, cands=cands, policy=policy,
        cand_wdl=np.concatenate(cand_wdl_rows, axis=0),
        flags=np.asarray([r["flags"] for r in records], dtype=np.uint32),
        result=np.asarray([r["result"] for r in records], dtype=np.int64),
        game_id=np.asarray([r["game_id"] for r in records], dtype=np.int64),
        aux=np.stack([np.asarray(r["aux"], dtype=np.float32).reshape(n_aux) for r in records]),
        n_cands=n_cands,
        chosen=np.asarray([r["chosen"] for r in records], dtype=np.int64),
        t_ms=np.asarray([r["t_ms"] for r in records], dtype=np.int64),
        decision=np.asarray([r["decision"] for r in records], dtype=np.int64),
    )


def _make_lambda_records(L):
    """2 fork records (2 candidates each) where lambda changes section-4/section-7 metrics."""
    state_size, cand_size, n_aux = L["STATE"], L["CAND"], 3
    dies_off = int(L["CAND_MODES"]) + 8 + int(L["PLANE"]) + int(L["COLSUM"]) + 2
    probs = [np.array([0.6, 0.2, 0.2], dtype=np.float64),
             np.array([0.2, 0.2, 0.6], dtype=np.float64)]
    logits = np.stack([np.log(p) for p in probs]).astype(np.float32)
    cw = np.array([[0.5, 0.1, 0.4], [0.3, 0.4, 0.3]], dtype=np.float32)
    records = []
    for i in range(2):
        cands = np.zeros((2, cand_size), dtype=np.float32)
        cands[:, 0] = 1.0
        cands[:, 10:13] = logits
        cands[:, dies_off] = 0.0
        records.append(dict(
            n_cands=2, chosen=0,
            flags=az_data.FLAG_LABEL_VALID | az_data.FLAG_HAS_CAND_WDL,
            t_ms=1000 * i, decision=i, game_id=i, result=1,
            aux=np.zeros((n_aux,), dtype=np.float32),
            state=np.zeros((state_size,), dtype=np.float32),
            cands=cands, policy=np.array([0.5, 0.5], dtype=np.float32), cand_wdl=cw))
    return records


# ----------------------------------------------------------------------------------------------------------------
# Synthetic v2 .azd writer (independent of az_data internals)
# ----------------------------------------------------------------------------------------------------------------
def write_v2_azd(path, records, encode_version, state_size, cand_size, n_aux):
    with open(path, "wb") as f:
        f.write(struct.pack("<4s6I", b"V3AD", 2, encode_version, state_size, cand_size, n_aux, 0))
        for r in records:
            nc = int(r["n_cands"])
            flags = int(r["flags"])
            f.write(struct.pack("<6Ii", nc, int(r["chosen"]), flags, int(r["t_ms"]),
                                int(r["decision"]), int(r["game_id"]), int(r["result"])))
            f.write(np.asarray(r["aux"], dtype="<f4").reshape(n_aux).tobytes())
            f.write(np.asarray(r["state"], dtype="<f4").reshape(state_size).tobytes())
            f.write(np.asarray(r["cands"], dtype="<f4").reshape(nc, cand_size).tobytes())
            f.write(np.asarray(r["policy"], dtype="<f4").reshape(nc).tobytes())
            if flags & az_data.FLAG_HAS_CAND_WDL:
                f.write(np.asarray(r["cand_wdl"], dtype="<f4").reshape(nc, 3).tobytes())


def build_synthetic_azd(path, L):
    """21 games (10 wins, 10 losses, 1 draw), 6 records/game, t_ms spanning 0..100_000.

    died20 = 1 iff result == -1 and (end_ms - t_ms) <= 20_000. All records are valid and uncensored.
    Half of the records carry 2 candidate rows so the normal (non state-only) path exercises candidates too.
    """
    state_size, cand_size, n_aux = L["STATE"], L["CAND"], 3
    off = az_eval.feature_offsets(L)
    times = [0, 10_000, 30_000, 65_000, 85_000, 100_000]
    end_ms = max(times)
    records = []
    for gid in range(21):
        if gid < 10:
            result = 1
        elif gid < 20:
            result = -1
        else:
            result = 0
        for j, t_ms in enumerate(times):
            died20 = 1.0 if (result == -1 and (end_ms - t_ms) <= 20_000) else 0.0
            state = np.zeros((state_size,), dtype=np.float32)
            # Populate the v5 heuristic feature offsets with deterministic, non-constant values.
            state[off["me_height_max"]] = (0.2 + 0.6 * ((gid + j) % 5) / 4.0)
            state[off["opp_height_max"]] = (0.2 + 0.6 * ((gid * 3 + j) % 5) / 4.0)
            gm = off["me_garbage_buckets"]
            go = off["opp_garbage_buckets"]
            for k in range(5):
                state[gm + k] = ((gid + j + k) % 4) / 40.0
                state[go + k] = ((gid * 2 + j + k) % 4) / 40.0
            state[off["me_holes_sum"]] = ((gid + 2 * j) % 7) / 70.0
            state[off["opp_holes_sum"]] = ((gid * 2 + 3 * j) % 7) / 70.0
            state[off["ren_exp_me"]] = ((gid + j) % 3) / 20.0
            state[off["ren_exp_opp"]] = ((gid + 2 * j) % 3) / 20.0
            state[off["fc_lines"]] = ((gid + 3 * j) % 6) / 60.0
            state[off["now"]] = t_ms / 180000.0
            aux = np.array([died20, float(((gid + j) % 10) - 5), float(result * 5 + j)],
                           dtype=np.float32)[:n_aux]
            flags = az_data.FLAG_LABEL_VALID
            if j % 2 == 0:
                nc, chosen = 2, 0
                cands = np.zeros((nc, cand_size), dtype=np.float32)
                # candidate mode one-hot in the first 7 floats, plus a couple of varying scalars
                cands[0, 0] = 1.0
                cands[1, 1] = 1.0
                cands[:, 14] = np.array([0.25, 0.75], dtype=np.float32)
                cands[:, cand_size - 1] = np.array([0.1, -0.2], dtype=np.float32)
                policy = np.array([0.5, 0.5], dtype=np.float32)
            else:
                nc, chosen = 0, 0xFFFFFFFF
                cands = np.zeros((0, cand_size), dtype=np.float32)
                policy = np.zeros((0,), dtype=np.float32)
            records.append(dict(n_cands=nc, chosen=chosen, flags=flags, t_ms=t_ms,
                                decision=j, game_id=gid, result=result, aux=aux, state=state,
                                cands=cands, policy=policy))
    write_v2_azd(path, records, L["ENCODE_VERSION"], state_size, cand_size, n_aux)
    return len(records)


def build_fork_kind_azd(path, L):
    """Write 4 FLAG_HAS_CAND_WDL records: normal_start, pc, stack_step, wait_fork."""
    state_size, cand_size, n_aux = L["STATE"], L["CAND"], 3
    wait_off = cand_size - 8

    def cand_row(mode, wait=0, extra=0.0):
        row = np.zeros(cand_size, dtype=np.float32)
        row[mode] = 1.0
        row[wait_off + wait] = 1.0
        row[14] = extra
        return row

    cases = [
        ("normal_start", [(0, 0, 0.10), (1, 0, 0.90)]),
        ("pc", [(6, 0, 0.20), (0, 0, 0.80)]),
        ("stack_step", [(2, 0, 0.30), (3, 0, 0.70)]),
        ("wait_fork", [(0, 1, 0.40), (1, 0, 0.60)]),
    ]
    records = []
    for idx, (_kind, specs) in enumerate(cases):
        cands = np.stack([cand_row(m, w, e) for m, w, e in specs]).astype(np.float32)
        cand_wdl = np.array([[0.7, 0.2, 0.1], [0.1, 0.3, 0.6]], dtype=np.float32)
        policy = np.array([0.6, 0.4], dtype=np.float32)
        records.append(dict(
            n_cands=2, chosen=0, flags=az_data.FLAG_LABEL_VALID | az_data.FLAG_HAS_CAND_WDL,
            t_ms=1000 * idx, decision=idx, game_id=idx, result=1,
            aux=np.zeros((n_aux,), dtype=np.float32),
            state=np.zeros((state_size,), dtype=np.float32),
            cands=cands, policy=policy, cand_wdl=cand_wdl))
    write_v2_azd(path, records, L["ENCODE_VERSION"], state_size, cand_size, n_aux)
    return [name for name, _specs in cases]


def assert_json_close(tc, a, b, path="", tol=1e-6):
    """Recursively assert two parsed JSON values agree (numbers within tol)."""
    if isinstance(a, dict) and isinstance(b, dict):
        tc.assertEqual(set(a.keys()), set(b.keys()), msg=f"keys differ at {path}: "
                         f"{sorted(set(a) ^ set(b))}")
        for k in a:
            assert_json_close(tc, a[k], b[k], f"{path}.{k}", tol)
    elif isinstance(a, list) and isinstance(b, list):
        tc.assertEqual(len(a), len(b), msg=f"list length differs at {path}")
        for i, (x, y) in enumerate(zip(a, b)):
            assert_json_close(tc, x, y, f"{path}[{i}]", tol)
    elif isinstance(a, bool) or isinstance(b, bool):
        tc.assertIs(a, b, msg=f"bool differs at {path}: {a!r} vs {b!r}")
    elif isinstance(a, (int, float)) and isinstance(b, (int, float)):
        tc.assertAlmostEqual(float(a), float(b), delta=tol, msg=f"number differs at {path}")
    else:
        tc.assertEqual(a, b, msg=f"value differs at {path}")


class TestAzEval(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.L = az_model.load_layout(os.path.join(ROOT, "models", "az", "layout.json"))
        cls.tmp = tempfile.mkdtemp(prefix="az_eval_test_")
        cls.data_path = os.path.join(cls.tmp, "synthetic.azd")
        cls.n_records = build_synthetic_azd(cls.data_path, cls.L)
        cls.model_paths = {}
        for variant, seed in (("conv2d", 1234), ("conv1d", 4321)):
            torch.manual_seed(seed)
            net = az_model.AzNet(cls.L, variant=variant)
            path = os.path.join(cls.tmp, f"net_{variant}.az")
            net.export(path)
            cls.model_paths[variant] = path
        cls._report_cache = {}

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    @staticmethod
    def _call_heuristic(*args):
        with mock.patch.object(az_eval, "fit_multinomial_logistic", _fake_fit_multinomial), \
                mock.patch.object(az_eval, "fit_binary_logistic", _fake_fit_binary):
            return az_eval.heuristic_baseline_metrics(*args)

    @classmethod
    def _run_main(cls, args):
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(az_eval, "fit_multinomial_logistic", _fake_fit_multinomial), \
                mock.patch.object(az_eval, "fit_binary_logistic", _fake_fit_binary):
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc = az_eval.main(args)
        return rc, out.getvalue(), err.getvalue()

    @classmethod
    def _get_report(cls, variant="conv2d", state_only=False, extra=()):
        key = (variant, bool(state_only), tuple(extra))
        if key in cls._report_cache:
            return cls._report_cache[key]
        out_json = os.path.join(cls.tmp, f"report_{variant}_{int(state_only)}_{len(cls._report_cache)}.json")
        args = [
            "--model", cls.model_paths[variant], "--data", cls.data_path,
            "--layout", os.path.join(ROOT, "models", "az", "layout.json"),
            "--device", "cpu", "--all-records", "--out", out_json,
        ]
        if state_only:
            args.append("--state-only")
        args.extend(extra)
        rc, _out, err = cls._run_main(args)
        if rc != 0:
            raise AssertionError(f"az_eval.main returned {rc}: {err}")
        with open(out_json) as f:
            report = json.load(f)
        cls._report_cache[key] = report
        return report

    # 1 -----------------------------------------------------------------
    def test_brier_formula_parity(self):
        # Uniform predictions: standard multi-class Brier is 2/3, not 2/9 (old mean-over-N*3 bug).
        n = 5
        results = np.array([1, -1, 0, 1, -1], dtype=np.int64)
        v_logits = np.zeros((n, 3), dtype=np.float64)
        m = az_eval.state_value_metrics(v_logits, results)
        self.assertAlmostEqual(m["wdl_brier"], 2.0 / 3.0, places=12)
        self.assertNotAlmostEqual(m["wdl_brier"], 2.0 / 9.0, places=6)

        # Matches the training-side formula (az_train.py:222):
        #   ((probs - onehot) ** 2).sum(dim=-1).sum() / N
        cls_t = torch.tensor([0, 2, 1, 0, 2], dtype=torch.long)
        probs_t = F.softmax(torch.zeros(n, 3, dtype=torch.float32), dim=-1)
        onehot_t = F.one_hot(cls_t, 3).float()
        train_ref = float(((probs_t - onehot_t) ** 2).sum(dim=-1).sum()) / n
        self.assertAlmostEqual(m["wdl_brier"], train_ref, places=6)  # torch training path uses float32

        # Non-uniform logits: exact manual standard Brier, and exactly 3x the old buggy value.
        logits = np.array([[0.3, -0.2, 0.1], [1.1, 0.0, -0.7], [-0.5, 0.2, 0.9],
                           [0.0, 0.0, 0.0], [2.0, -1.0, -1.0]], dtype=np.float64)
        results2 = np.array([1, 0, -1, 0, -1], dtype=np.int64)
        m2 = az_eval.state_value_metrics(logits, results2)
        probs = az_eval.softmax_np(logits)
        cls = az_eval.class_index(results2)
        onehot = np.zeros((len(results2), 3), dtype=np.float64)
        onehot[np.arange(len(results2)), cls] = 1.0
        manual = float(((probs - onehot) ** 2).sum(axis=-1).mean())
        old_bug = float(((probs - onehot) ** 2).mean())
        self.assertAlmostEqual(m2["wdl_brier"], manual, places=12)
        self.assertAlmostEqual(m2["wdl_brier"], old_bug * 3.0, places=12)

        # heuristic_baseline_metrics: constant prior + heuristic logistic both use standard Brier.
        # Constant prior on a balanced fit slice is [1/3, 1/3, 1/3]; with all-zero features the
        # multinomial logistic also predicts uniform probabilities => both Brier values are 2/3.
        X0 = np.zeros((3, 10), dtype=np.float64)
        flags0 = np.full(3, az_data.FLAG_LABEL_VALID, dtype=np.uint32)
        res0 = np.array([1, -1, 0], dtype=np.int64)
        aux0 = np.zeros((3, 3), dtype=np.float64)
        all_mask = np.ones(3, dtype=bool)
        b0 = self._call_heuristic(X0, flags0, res0, aux0, all_mask, all_mask)
        self.assertAlmostEqual(b0["constant"]["wdl_brier"], 2.0 / 3.0, places=12)
        self.assertAlmostEqual(b0["heuristic"]["wdl_brier"], 2.0 / 3.0, places=12)

        # Non-uniform synthetic split: compare both against the independent standard formula.
        rng = np.random.RandomState(7)
        n_all = 45
        X = rng.randn(n_all, 10)
        res = np.tile(np.array([1, -1, 0], dtype=np.int64), 15)
        flags = np.full(n_all, az_data.FLAG_LABEL_VALID, dtype=np.uint32)
        aux = np.zeros((n_all, 3), dtype=np.float64)
        aux[:, 0] = ((np.arange(n_all) % 4) == 0).astype(np.float64)
        eval_mask = np.zeros(n_all, dtype=bool)
        eval_mask[:20] = True
        fit_mask = ~eval_mask
        b1 = self._call_heuristic(X, flags, res, aux, eval_mask, fit_mask)
        eval_idx = np.where(eval_mask)[0]
        fit_idx = np.where(fit_mask)[0]
        cls_eval = az_eval.class_index(res[eval_idx])
        onehot_eval = np.zeros((len(eval_idx), 3), dtype=np.float64)
        onehot_eval[np.arange(len(eval_idx)), cls_eval] = 1.0
        prior = np.asarray(b1["constant"]["prior"], dtype=np.float64)
        manual_const = float(((np.tile(prior, (len(eval_idx), 1)) - onehot_eval) ** 2).sum(axis=-1).mean())
        self.assertAlmostEqual(b1["constant"]["wdl_brier"], manual_const, places=12)
        model_wdl = _fake_fit_multinomial(X[fit_idx], az_eval.class_index(res[fit_idx]),
                                          n_classes=3, l2=1.0)
        probs_eval = np.exp(az_eval.predict_multinomial_logistic(model_wdl, X[eval_idx]))
        manual_heur = float(((probs_eval - onehot_eval) ** 2).sum(axis=-1).mean())
        old_heur_bug = float(((probs_eval - onehot_eval) ** 2).mean())
        self.assertAlmostEqual(b1["heuristic"]["wdl_brier"], manual_heur, places=12)
        self.assertAlmostEqual(b1["heuristic"]["wdl_brier"], old_heur_bug * 3.0, places=12)

        # Constant died20 prior recorded on the same uncensored fit/eval slices.
        fit20 = fit_idx[(flags[fit_idx] & az_eval.FLAG_CENSORED_20S) == 0]
        eval20 = eval_idx[(flags[eval_idx] & az_eval.FLAG_CENSORED_20S) == 0]
        y20_fit = (aux[fit20, 0] >= 0.5).astype(np.float64)
        y20_eval = (aux[eval20, 0] >= 0.5).astype(np.float64)
        p0 = float(np.clip(y20_fit.mean(), 1e-12, 1.0 - 1e-12))
        const = b1["constant"]
        self.assertEqual(const["died20_n"], int(eval20.size))
        self.assertAlmostEqual(const["died20_prior"], p0, places=12)
        self.assertAlmostEqual(
            const["died20_bce"],
            az_eval.binary_bce_from_logits(np.log(p0 / (1.0 - p0)), y20_eval), places=12)
        self.assertAlmostEqual(const["died20_brier"], float(np.mean((p0 - y20_eval) ** 2)), places=12)

    # 2 -----------------------------------------------------------------
    @staticmethod
    def _mk_inputs(so_ce, so_brier, so_loss_auc, so_win_auc, d20_auc, d20_bce, d20_brier,
                   c_ce, c_brier, c_d20_bce, c_d20_brier,
                   h_ce, h_brier, h_loss_auc, h_win_auc, h_d20_auc, h_d20_bce, h_d20_brier):
        state_overall = dict(n=100, wdl_ce=so_ce, wdl_brier=so_brier,
                             roc_auc_loss=so_loss_auc, roc_auc_win=so_win_auc)
        aux_metrics = dict(died20=dict(n=100, bce=d20_bce, brier=d20_brier, roc_auc=d20_auc))
        baselines = dict(constant=dict(wdl_ce=c_ce, wdl_brier=c_brier,
                                       died20_bce=c_d20_bce, died20_brier=c_d20_brier),
                         heuristic=dict(wdl_ce=h_ce, wdl_brier=h_brier,
                                        roc_auc_loss=h_loss_auc, roc_auc_win=h_win_auc,
                                        died20_roc_auc=h_d20_auc, died20_bce=h_d20_bce,
                                        died20_brier=h_d20_brier))
        return state_overall, aux_metrics, baselines

    def test_deltas_and_g5_verdict(self):
        # Case A: strong calibrated predictions clear every Gate G5 check.
        so, aux, base = self._mk_inputs(
            so_ce=0.5, so_brier=0.3, so_loss_auc=0.8, so_win_auc=0.85,
            d20_auc=0.9, d20_bce=0.2, d20_brier=0.05,
            c_ce=0.9, c_brier=0.6, c_d20_bce=0.5, c_d20_brier=0.2,
            h_ce=0.7, h_brier=0.4, h_loss_auc=0.75, h_win_auc=0.82,
            h_d20_auc=0.8, h_d20_bce=0.3, h_d20_brier=0.1)
        deltas, g5 = az_eval.compute_deltas_and_g5(so, aux, base)
        self.assertTrue(g5["pass"])
        self.assertTrue(g5["ce_delta_ok"])
        self.assertTrue(g5["brier_delta_ok"])
        self.assertTrue(g5["died20_auc_ok"])
        self.assertTrue(g5["loss_auc_ok"])
        self.assertTrue(g5["loss_auc_target_ok"])
        self.assertEqual(g5["thresholds"], dict(ce_delta=-0.05, brier_delta=-0.03,
                                                died20_auc=0.80, loss_auc=0.65,
                                                loss_auc_target=0.70))
        vc = deltas["vs_constant"]
        self.assertAlmostEqual(vc["wdl_ce"], -0.4, places=12)
        self.assertAlmostEqual(vc["wdl_brier"], -0.3, places=12)
        self.assertAlmostEqual(vc["died20_bce"], -0.3, places=12)
        self.assertAlmostEqual(vc["died20_brier"], -0.15, places=12)
        vh = deltas["vs_heuristic"]
        self.assertAlmostEqual(vh["wdl_ce"], -0.2, places=12)
        self.assertAlmostEqual(vh["wdl_brier"], -0.1, places=12)
        self.assertAlmostEqual(vh["roc_auc_loss"], 0.05, places=12)
        self.assertAlmostEqual(vh["roc_auc_win"], 0.03, places=12)
        self.assertAlmostEqual(vh["died20_roc_auc"], 0.1, places=12)
        self.assertAlmostEqual(vh["died20_bce"], -0.1, places=12)
        self.assertAlmostEqual(vh["died20_brier"], -0.05, places=12)

        # Case B: constant predictions (net identical to constant prior) fail ce/brier deltas and G5.
        so_b, aux_b, base_b = self._mk_inputs(
            so_ce=0.9, so_brier=0.6, so_loss_auc=0.5, so_win_auc=0.5,
            d20_auc=0.5, d20_bce=0.5, d20_brier=0.2,
            c_ce=0.9, c_brier=0.6, c_d20_bce=0.5, c_d20_brier=0.2,
            h_ce=0.8, h_brier=0.5, h_loss_auc=0.5, h_win_auc=0.5,
            h_d20_auc=0.5, h_d20_bce=0.5, h_d20_brier=0.2)
        deltas_b, g5_b = az_eval.compute_deltas_and_g5(so_b, aux_b, base_b)
        self.assertFalse(g5_b["pass"])
        self.assertFalse(g5_b["ce_delta_ok"])
        self.assertFalse(g5_b["brier_delta_ok"])
        for k in ("wdl_ce", "wdl_brier", "died20_bce", "died20_brier"):
            self.assertAlmostEqual(deltas_b["vs_constant"][k], 0.0, places=12)

        # Missing (None) metrics propagate as None deltas and fail the corresponding checks.
        so_n, aux_n, base_n = self._mk_inputs(
            so_ce=None, so_brier=None, so_loss_auc=None, so_win_auc=None,
            d20_auc=None, d20_bce=None, d20_brier=None,
            c_ce=0.9, c_brier=0.6, c_d20_bce=0.5, c_d20_brier=0.2,
            h_ce=None, h_brier=None, h_loss_auc=None, h_win_auc=None,
            h_d20_auc=None, h_d20_bce=None, h_d20_brier=None)
        deltas_n, g5_n = az_eval.compute_deltas_and_g5(so_n, aux_n, base_n)
        self.assertFalse(g5_n["pass"])
        self.assertFalse(g5_n["ce_delta_ok"])
        self.assertFalse(g5_n["brier_delta_ok"])
        self.assertFalse(g5_n["died20_auc_ok"])
        self.assertFalse(g5_n["loss_auc_ok"])
        self.assertFalse(g5_n["loss_auc_target_ok"])
        self.assertTrue(all(v is None for v in deltas_n["vs_constant"].values()))
        self.assertTrue(all(v is None for v in deltas_n["vs_heuristic"].values()))

    # 3 -----------------------------------------------------------------
    def test_temporal_breakdowns(self):
        report = self._get_report("conv2d", state_only=False)
        temporal = report["temporal"]
        self.assertIn("max(t_ms)", temporal["note"])
        self.assertEqual(report["dataset"]["n_eval"], self.n_records)
        # 21 games x 6 records: 20 decided games (10 wins, 10 losses) + 1 draw game.
        decided = 20 * 6
        self.assertEqual(sum(b["n"] for b in temporal["by_tte_decided"]), decided)
        self.assertEqual(sum(b["n"] for b in temporal["by_clock_t"]), report["dataset"]["n_eval"])
        self.assertEqual(len(temporal["by_tte_decided"]), 5)
        self.assertEqual(len(temporal["by_clock_t"]), 3)
        for b in temporal["by_tte_decided"]:
            for key in ("label", "n", "wdl_ce", "wdl_brier", "const_wdl_ce", "const_wdl_brier",
                        "roc_auc_loss", "roc_auc_win", "died20_n", "died20_pos_rate",
                        "died20_bce", "died20_roc_auc", "heur_died20_roc_auc"):
                self.assertIn(key, b)
        for b in temporal["by_clock_t"]:
            for key in ("label", "n", "wdl_ce", "roc_auc_loss", "died20_n",
                        "died20_pos_rate", "died20_roc_auc", "heur_died20_roc_auc"):
                self.assertIn(key, b)
        wl = temporal["died20_within_losses"]
        self.assertGreater(wl["n"], 0)
        self.assertIsNotNone(wl["pos_rate"])
        self.assertGreater(wl["pos_rate"], 0.0)
        self.assertLess(wl["pos_rate"], 1.0)
        for key in ("net_roc_auc", "heur_roc_auc"):
            self.assertIsNotNone(wl[key])
            self.assertTrue(math.isfinite(wl[key]))
        for key in ("net_bce", "net_brier", "heur_bce", "heur_brier"):
            self.assertIsNotNone(wl[key])
            self.assertTrue(math.isfinite(wl[key]))

    # 4 -----------------------------------------------------------------
    def test_state_only_parity_and_fail_on_g5(self):
        for variant in ("conv2d", "conv1d"):
            normal = self._get_report(variant, state_only=False)
            state_only = self._get_report(variant, state_only=True)
            for section in ("state", "aux", "baselines", "deltas", "g5", "temporal"):
                assert_json_close(self, normal[section], state_only[section],
                                  path=f"{variant}.{section}", tol=1e-6)
            self.assertFalse(normal["candidates"].get("skipped_state_only", False))
            self.assertTrue(state_only["candidates"]["skipped_state_only"])

        # Random-weight net must fail Gate G5 and --fail-on-g5 must return exit code 1.
        report = self._get_report("conv2d", state_only=False)
        self.assertFalse(report["g5"]["pass"])
        out_json = os.path.join(self.tmp, "report_fail_on_g5.json")
        rc, _out, _err = self._run_main([
            "--model", self.model_paths["conv2d"], "--data", self.data_path,
            "--layout", os.path.join(ROOT, "models", "az", "layout.json"),
            "--device", "cpu", "--all-records", "--fail-on-g5", "--out", out_json,
        ])
        self.assertEqual(rc, 1)
        with open(out_json) as f:
            failed = json.load(f)
        self.assertFalse(failed["g5"]["pass"])

    # 5 (extra edge cases) ----------------------------------------------
    def test_edge_cases_empty_bins_all_draws_and_state_only_fallback(self):
        # All-draw eval split: decided buckets are empty; within-loss died20 is empty; no crash/NaN.
        n = 6
        results = np.zeros(n, dtype=np.int64)
        flags = np.full(n, az_data.FLAG_LABEL_VALID, dtype=np.uint32)
        v_logits = np.zeros((n, 3), dtype=np.float64)
        v_aux = np.zeros((n, 3), dtype=np.float64)
        aux_true = np.zeros((n, 3), dtype=np.float64)
        tte = np.array([0.0, 15.0, 35.0, 70.0, 90.0, 100.0])
        t_ms = np.array([0, 30_000, 60_000, 80_000, 90_000, 100_000], dtype=np.int64)
        p20 = np.full(n, 0.5, dtype=np.float64)
        temporal = az_eval.temporal_breakdowns(v_logits, v_aux, results, flags, aux_true,
                                               [1.0 / 3, 1.0 / 3, 1.0 / 3], p20, tte, t_ms)
        self.assertEqual(sum(b["n"] for b in temporal["by_tte_decided"]), 0)
        self.assertEqual(len(temporal["by_tte_decided"]), 5)
        for b in temporal["by_tte_decided"]:
            self.assertEqual(b["n"], 0)
            self.assertIsNone(b["wdl_ce"])
            self.assertIsNone(b["died20_roc_auc"])
        self.assertEqual(sum(b["n"] for b in temporal["by_clock_t"]), n)
        wl = temporal["died20_within_losses"]
        self.assertEqual(wl["n"], 0)
        self.assertIsNone(wl["pos_rate"])
        self.assertIsNone(wl["net_roc_auc"])
        self.assertIsNone(wl["heur_roc_auc"])

        # Zero eval records.
        empty = az_eval.temporal_breakdowns(
            np.zeros((0, 3)), np.zeros((0, 3)), np.zeros((0,), np.int64), np.zeros((0,), np.uint32),
            np.zeros((0, 3)), None, None, np.zeros((0,)), np.zeros((0,)))
        self.assertEqual(sum(b["n"] for b in empty["by_tte_decided"]), 0)
        self.assertEqual(sum(b["n"] for b in empty["by_clock_t"]), 0)
        self.assertEqual(empty["died20_within_losses"]["n"], 0)

        # _fetch_batch_state_only: forwards state_only when supported; falls back on TypeError
        # (older AzDataset without the state_only kwarg).
        class OldDS:
            def __init__(self):
                self.calls = []

            def fetch_batch(self, indices):
                self.calls.append(tuple(int(i) for i in indices))
                return dict(state=np.zeros((len(indices), 4), dtype=np.float32))

        class NewDS(OldDS):
            def fetch_batch(self, indices, state_only=False):
                self.calls.append((tuple(int(i) for i in indices), bool(state_only)))
                return dict(state=np.zeros((len(indices), 4), dtype=np.float32))

        old = OldDS()
        out = az_eval._fetch_batch_state_only(old, [0, 1])
        self.assertEqual(old.calls, [(0, 1)])
        self.assertEqual(out["state"].shape, (2, 4))
        new = NewDS()
        out2 = az_eval._fetch_batch_state_only(new, [2, 3])
        self.assertEqual(new.calls, [((2, 3), True)])
        self.assertEqual(out2["state"].shape, (2, 4))
        adapter = az_eval._P2DatasetAdapter(new)
        out3 = az_eval._fetch_batch_state_only(adapter, [4])
        self.assertEqual(new.calls[-1], ((4,), True))
        self.assertEqual(out3["state"].shape, (1, 4))

    # 6 -----------------------------------------------------------------
    def test_val_fold_and_summary_json(self):
        layout_path = os.path.join(ROOT, "models", "az", "layout.json")
        # All-records default report still records the default fold 0.
        self.assertEqual(self._get_report("conv2d", state_only=False)["config"]["val_fold"], 0)

        reports, paths = [], []
        for fold in range(3):
            p = os.path.join(self.tmp, f"report_fold_{fold}.json")
            rc, _out, err = self._run_main([
                "--model", self.model_paths["conv2d"], "--data", self.data_path,
                "--layout", layout_path, "--device", "cpu",
                "--val-mod", "3", "--val-fold", str(fold), "--out", p,
            ])
            self.assertEqual(rc, 0, msg=err)
            with open(p) as f:
                rep = json.load(f)
            reports.append(rep)
            paths.append(p)
            self.assertEqual(rep["config"]["val_fold"], fold)
            self.assertEqual(rep["config"]["val_mod"], 3)
            self.assertEqual(rep["config"]["split"], f"game_id % 3 == {fold}")
            self.assertFalse(rep["config"]["all_records"])
            # 21 synthetic games x 6 records: each fold selects 7 games = 42 records; 14 games fit.
            self.assertEqual(rep["dataset"]["n_eval"], 7 * 6)
            self.assertEqual(rep["config"]["eval_mask_count"], 7 * 6)
            self.assertEqual(rep["baselines"]["heuristic"]["fit_n"], 14 * 6)
            self.assertEqual(rep["calibration_diag"]["overall"]["n"], 7 * 6)
        # Disjoint per-fold game subsets covering all 21 games (126 records).
        expected_games = {fold: {g for g in range(21) if g % 3 == fold} for fold in range(3)}
        self.assertEqual(sum(len(v) for v in expected_games.values()), 21)
        for a in range(3):
            for b in range(a + 1, 3):
                self.assertFalse(expected_games[a] & expected_games[b])
        self.assertEqual(sum(r["dataset"]["n_eval"] for r in reports), self.n_records)

        # Invalid --val-fold is rejected with EvalError -> exit code 2.
        rc_bad, _out, err_bad = self._run_main([
            "--model", self.model_paths["conv2d"], "--data", self.data_path,
            "--layout", layout_path, "--device", "cpu", "--val-mod", "3", "--val-fold", "3",
        ])
        self.assertEqual(rc_bad, 2)
        self.assertIn("val-fold", err_bad)

        # --summary-json works without --model/--data, prints the table, and writes JSON with --out.
        out_summary = os.path.join(self.tmp, "summary.json")
        rc, out, err = self._run_main(["--summary-json"] + paths + ["--out", out_summary])
        self.assertEqual(rc, 0, msg=err)
        self.assertIn("multi-fold summary", out)
        self.assertIn("mean ± std", out)
        self.assertIn("mean ± se", out)
        with open(out_summary) as f:
            summary = json.load(f)
        self.assertEqual(summary["n_folds"], 3)

        def tte_bin(rep, label):
            return next(b for b in rep["temporal"]["by_tte_decided"] if b["label"] == label)

        expected = {
            "wdl_ce": [r["state"]["overall"]["wdl_ce"] for r in reports],
            "wdl_brier": [r["state"]["overall"]["wdl_brier"] for r in reports],
            "roc_auc_loss": [r["state"]["overall"]["roc_auc_loss"] for r in reports],
            "died20_auc": [r["aux"]["died20"]["roc_auc"] for r in reports],
            "within_loss_died20_auc": [r["temporal"]["died20_within_losses"]["net_roc_auc"]
                                       for r in reports],
            "vs_constant.wdl_ce": [r["deltas"]["vs_constant"]["wdl_ce"] for r in reports],
            "vs_heuristic.wdl_ce": [r["deltas"]["vs_heuristic"]["wdl_ce"] for r in reports],
            "vs_heuristic.died20_roc_auc": [r["deltas"]["vs_heuristic"]["died20_roc_auc"]
                                            for r in reports],
            "tte 0-10s.wdl_ce": [tte_bin(r, "0-10s")["wdl_ce"] for r in reports],
            "tte 0-10s.heur_wdl_ce": [tte_bin(r, "0-10s")["heur_wdl_ce"] for r in reports],
            "tte 0-10s.roc_auc_loss": [tte_bin(r, "0-10s")["roc_auc_loss"] for r in reports],
            "tte 10-20s.wdl_ce": [tte_bin(r, "10-20s")["wdl_ce"] for r in reports],
            "tte 10-20s.heur_wdl_ce": [tte_bin(r, "10-20s")["heur_wdl_ce"] for r in reports],
            "tte 10-20s.died20_roc_auc": [tte_bin(r, "10-20s")["died20_roc_auc"] for r in reports],
            "tte 10-20s.heur_died20_roc_auc": [tte_bin(r, "10-20s")["heur_died20_roc_auc"]
                                               for r in reports],
            "tte 20-40s.wdl_ce": [tte_bin(r, "20-40s")["wdl_ce"] for r in reports],
            "tte 20-40s.heur_wdl_ce": [tte_bin(r, "20-40s")["heur_wdl_ce"] for r in reports],
            "tte 20-40s.roc_auc_loss": [tte_bin(r, "20-40s")["roc_auc_loss"] for r in reports],
            "calibration_diag.overall.optimal_T": [r["calibration_diag"]["overall"]["optimal_T"]
                                                   for r in reports],
            "calibration_diag.overall.scaled_wdl_ce": [r["calibration_diag"]["overall"]["scaled_wdl_ce"]
                                                       for r in reports],
        }
        self.assertEqual(set(summary["metrics"].keys()), set(expected.keys()))
        for name, vals in expected.items():
            self.assertEqual(len(vals), 3)
            for v in vals:
                self.assertIsNotNone(v)
                self.assertTrue(math.isfinite(float(v)), msg=f"{name}: {v}")
            mean = sum(vals) / 3.0
            std = math.sqrt(sum((v - mean) ** 2 for v in vals) / 3.0)
            se = std / math.sqrt(3.0)
            st = summary["metrics"][name]
            self.assertEqual(st["n"], 3)
            for got, want in zip(st["values"], vals):
                self.assertAlmostEqual(got, want, places=12, msg=name)
            self.assertAlmostEqual(st["mean"], mean, places=12, msg=name)
            self.assertAlmostEqual(st["std"], std, places=12, msg=name)
            self.assertAlmostEqual(st["se"], se, places=12, msg=name)
            self.assertIn(name, out)

    # 7 -----------------------------------------------------------------
    def test_per_tte_heuristic_and_temp_diag(self):
        report = self._get_report("conv2d", state_only=False)
        bins = report["temporal"]["by_tte_decided"]
        self.assertTrue(any(b["n"] > 0 for b in bins))
        for b in bins:
            for key in ("heur_wdl_ce", "heur_roc_auc_loss", "heur_roc_auc_win"):
                self.assertIn(key, b)
            if b["n"] > 0:
                self.assertIsNotNone(b["heur_wdl_ce"])
                self.assertTrue(math.isfinite(b["heur_wdl_ce"]))
            else:
                self.assertIsNone(b["heur_wdl_ce"])
        text = az_eval.render_report(report)
        self.assertIn("hCE", text)
        self.assertIn("hAUC_L", text)

        # Deliberately overconfident logits: 80% of records right with logit 2.5, then x3.
        n = 300
        rng = np.random.RandomState(7)
        cls = rng.randint(0, 3, size=n)
        results = np.array([1, 0, -1], dtype=np.int64)[cls]
        logits = np.zeros((n, 3), dtype=np.float64)
        for i in range(n):
            j = cls[i] if i < 240 else (cls[i] + 1) % 3
            logits[i, j] = 2.5
        over = 3.0 * logits
        diag = az_eval.fit_temperature(over, results)
        for key in ("n", "optimal_T", "raw_wdl_ce", "scaled_wdl_ce", "ce_gain",
                    "raw_ece", "scaled_ece"):
            self.assertIn(key, diag)
        self.assertEqual(diag["n"], n)
        self.assertGreater(diag["optimal_T"], 2.0)
        self.assertLess(diag["scaled_wdl_ce"], diag["raw_wdl_ce"])
        self.assertAlmostEqual(diag["ce_gain"], diag["scaled_wdl_ce"] - diag["raw_wdl_ce"],
                               places=12)
        self.assertLess(diag["ce_gain"], 0.0)
        for key in ("optimal_T", "raw_wdl_ce", "scaled_wdl_ce", "raw_ece", "scaled_ece"):
            self.assertTrue(math.isfinite(diag[key]))
        empty = az_eval.fit_temperature(np.zeros((0, 3)), np.zeros((0,), dtype=np.int64))
        self.assertEqual(empty["n"], 0)
        self.assertIsNone(empty["raw_wdl_ce"])

        cd = report["calibration_diag"]
        self.assertEqual(cd["overall"]["n"], report["dataset"]["n_eval"])
        self.assertGreater(cd["tte_20_80s"]["n"], 0)
        for scope in ("overall", "tte_20_80s"):
            for key in ("optimal_T", "raw_wdl_ce", "scaled_wdl_ce", "ce_gain",
                        "raw_ece", "scaled_ece"):
                self.assertIn(key, cd[scope])
                self.assertTrue(math.isfinite(cd[scope][key]))
        self.assertIn("Calibration diag", text)
        self.assertIn("optimal_T=", text)

    # 8 -----------------------------------------------------------------
    def test_fork_by_kind_breakdown(self):
        # The plain synthetic dataset has no fork records: empty breakdown (also with --state-only).
        self.assertEqual(self._get_report("conv2d", state_only=False)["candidates"]["fork_by_kind"], {})
        self.assertEqual(self._get_report("conv2d", state_only=True)["candidates"]["fork_by_kind"], {})

        azd = os.path.join(self.tmp, "fork_kinds.azd")
        kinds = build_fork_kind_azd(azd, self.L)
        out_json = os.path.join(self.tmp, "fork_kinds_report.json")
        rc, _out, err = self._run_main([
            "--model", self.model_paths["conv2d"], "--data", azd,
            "--layout", os.path.join(ROOT, "models", "az", "layout.json"),
            "--device", "cpu", "--all-records", "--out", out_json,
        ])
        self.assertEqual(rc, 0, msg=err)
        with open(out_json) as f:
            rep = json.load(f)
        fbk = rep["candidates"]["fork_by_kind"]
        self.assertEqual(set(fbk.keys()), set(kinds))
        expected_keys = {"n_positions", "soft_ce_rows", "q_soft_ce", "pearson_r",
                         "top1_agreement", "pol_ce"}
        for kind in kinds:
            b = fbk[kind]
            self.assertEqual(set(b.keys()), expected_keys, msg=kind)
            self.assertEqual(b["n_positions"], 1, msg=kind)
            self.assertEqual(b["soft_ce_rows"], 2, msg=kind)
            self.assertIsNotNone(b["q_soft_ce"], msg=kind)
            self.assertTrue(math.isfinite(b["q_soft_ce"]), msg=kind)
            self.assertIsNotNone(b["top1_agreement"], msg=kind)
            self.assertTrue(math.isfinite(b["top1_agreement"]), msg=kind)
            self.assertGreaterEqual(b["top1_agreement"], 0.0)
            self.assertLessEqual(b["top1_agreement"], 1.0)
            self.assertIsNotNone(b["pol_ce"], msg=kind)
            self.assertTrue(math.isfinite(b["pol_ce"]), msg=kind)
            if b["pearson_r"] is not None:
                self.assertTrue(math.isfinite(b["pearson_r"]), msg=kind)
        text = az_eval.render_report(rep)
        self.assertIn("fork breakdown by decision kind", text)
        for kind in kinds:
            self.assertIn(kind, text)

    # 9 -----------------------------------------------------------------
    def test_rule_override_math_gates_and_render(self):
        L = self.L
        dies_off = int(L["CAND_MODES"]) + 8 + int(L["PLANE"]) + int(L["COLSUM"]) + 2
        self.assertEqual(dies_off, 287)
        lam = 3.0
        # normal_start (K=2: Normal, StartStack). P4 has an invalid rule index and is dropped.
        normal_q = [
            [[0.10, 0.80, 0.10], [0.80, 0.05, 0.15]],  # rule Normal; Start blocked by max_dloss
            [[0.50, 0.40, 0.10], [0.95, 0.03, 0.02]],  # rule Normal; Start dies -> safety gate 1 blocks
            [[0.55, 0.25, 0.20], [0.60, 0.20, 0.20]],  # rule Normal; Start overrides (diff .05)
            [[0.10, 0.70, 0.20], [0.40, 0.50, 0.10]],  # rule StartStack; Normal blocked (q die .20 > .10+.02)
            [[0.00, 0.00, 0.00], [0.00, 0.00, 0.00]],  # dropped (rule_idx=-1)
        ]
        normal_cw = [
            [[0.40, 0.50, 0.10], [0.70, 0.20, 0.10]],
            [[0.30, 0.60, 0.10], [1.00, 0.00, 0.00]],
            [[0.20, 0.60, 0.20], [0.70, 0.00, 0.30]],
            [[0.30, 0.50, 0.20], [0.60, 0.30, 0.10]],
            [[0.00, 1.00, 0.00], [0.00, 1.00, 0.00]],
        ]
        normal_dies = [
            [False, False], [False, True], [False, False], [False, False], [False, False]
        ]
        normal_rule = [0, 0, 0, 1, -1]
        # stack_step (K=3: Stack, Fire, Abort). S2/S3 have invalid rule indices (dropped).
        stack_q = [
            [[0.90, 0.05, 0.05], [0.50, 0.40, 0.10], [0.20, 0.60, 0.20]],  # rule Fire; Stack dies
            [[0.45, 0.40, 0.15], [0.60, 0.30, 0.10], [0.10, 0.70, 0.20]],  # rule Stack; Fire overrides
            [[0.20, 0.40, 0.40], [0.40, 0.40, 0.20], [0.20, 0.20, 0.60]],
            [[0.20, 0.40, 0.40], [0.40, 0.40, 0.20], [0.20, 0.20, 0.60]],
        ]
        stack_cw = [
            [[1.00, 0.00, 0.00], [0.40, 0.40, 0.20], [0.10, 0.60, 0.30]],
            [[0.50, 0.30, 0.20], [0.70, 0.20, 0.10], [0.20, 0.50, 0.30]],
            [[0.30, 0.40, 0.30], [0.30, 0.40, 0.30], [0.30, 0.40, 0.30]],
            [[0.30, 0.40, 0.30], [0.30, 0.40, 0.30], [0.30, 0.40, 0.30]],
        ]
        stack_dies = [
            [True, False, False], [False, False, False],
            [False, False, False], [False, False, False],
        ]
        stack_rule = [1, 0, -1, 3]
        acc = dict(
            n_rows=10, n_pos_ge2=4, mass=np.array([5.0, 3.0, 2.0]),
            q_ce_sum=2.0, v_ce_sum=3.0,
            normal_q=[np.asarray(x, dtype=np.float64) for x in normal_q],
            normal_cw=[np.asarray(x, dtype=np.float64) for x in normal_cw],
            normal_dies=[np.asarray(x, dtype=bool) for x in normal_dies],
            normal_rule=np.asarray(normal_rule, dtype=np.int64),
            stack_q=[np.asarray(x, dtype=np.float64) for x in stack_q],
            stack_cw=[np.asarray(x, dtype=np.float64) for x in stack_cw],
            stack_dies=[np.asarray(x, dtype=bool) for x in stack_dies],
            stack_rule=np.asarray(stack_rule, dtype=np.int64),
        )
        fl = az_eval.build_fork_lift(acc, lam, max_dloss=0.02)
        self.assertEqual(fl["max_dloss"], 0.02)
        # ---- normal_start exact hand calculations ----
        nro = fl["normal_start"]["rule_override"]
        nrp = nro["rule_policy"]
        self.assertEqual(nrp["n"], 4)
        self.assertEqual(nrp["rule_counts"], [3, 1])
        self.assertAlmostEqual(nrp["mean_S_emp"], 0.0, places=12)
        self.assertAlmostEqual(nrp["emp_kill_rate"], 0.375, places=12)
        self.assertAlmostEqual(nrp["emp_die_rate"], 0.125, places=12)
        nsweep = nro["override_sweep"]
        self.assertEqual([r["eps"] for r in nsweep], az_eval.RULE_OVERRIDE_EPS_GRID)
        for r in nsweep[:2]:  # eps 0.00 and 0.02: P2 overrides (diff .05)
            self.assertAlmostEqual(r["override_rate"], 0.25, places=12)
            self.assertEqual(r["n_overrides"], 1)
            self.assertAlmostEqual(r["mean_S_emp"], 0.05, places=12)
            self.assertAlmostEqual(r["delta_vs_rule"], 0.05, places=12)
            self.assertAlmostEqual(r["emp_kill_rate"], 0.5, places=12)
            self.assertAlmostEqual(r["emp_die_rate"], 0.15, places=12)
            self.assertAlmostEqual(r["delta_die_rate"], 0.025, places=12)
        for r in nsweep[2:]:  # eps >= 0.05: strict > blocks the .05 edge override
            self.assertEqual(r["n_overrides"], 0)
            self.assertAlmostEqual(r["override_rate"], 0.0, places=12)
            self.assertAlmostEqual(r["mean_S_emp"], 0.0, places=12)
            self.assertAlmostEqual(r["delta_vs_rule"], 0.0, places=12)
            self.assertAlmostEqual(r["emp_die_rate"], 0.125, places=12)
            self.assertAlmostEqual(r["delta_die_rate"], 0.0, places=12)
        # ---- stack_step exact hand calculations ----
        sro = fl["stack_step"]["rule_override"]
        srp = sro["rule_policy"]
        self.assertEqual(srp["n"], 2)
        self.assertEqual(srp["rule_counts"], [1, 1, 0])
        self.assertAlmostEqual(srp["mean_S_emp"], -0.15, places=12)
        self.assertAlmostEqual(srp["emp_kill_rate"], 0.45, places=12)
        self.assertAlmostEqual(srp["emp_die_rate"], 0.2, places=12)
        ssweep = sro["override_sweep"]
        for r in ssweep[:-1]:  # eps < .30: S1 Fire overrides
            self.assertAlmostEqual(r["override_rate"], 0.5, places=12)
            self.assertEqual(r["n_overrides"], 1)
            self.assertAlmostEqual(r["mean_S_emp"], 0.1, places=12)
            self.assertAlmostEqual(r["delta_vs_rule"], 0.25, places=12)
            self.assertAlmostEqual(r["emp_kill_rate"], 0.55, places=12)
            self.assertAlmostEqual(r["emp_die_rate"], 0.15, places=12)
            self.assertAlmostEqual(r["delta_die_rate"], -0.05, places=12)
        last = ssweep[-1]  # eps == .30: strict > blocks the boundary override
        self.assertEqual(last["n_overrides"], 0)
        self.assertAlmostEqual(last["mean_S_emp"], -0.15, places=12)
        self.assertAlmostEqual(last["delta_vs_rule"], 0.0, places=12)
        self.assertAlmostEqual(last["emp_die_rate"], 0.2, places=12)
        self.assertAlmostEqual(last["delta_die_rate"], 0.0, places=12)
        # max_dloss is respected: a negative allowance blocks the surviving-candidate overrides.
        fl_tight = az_eval.build_fork_lift(acc, lam, max_dloss=-0.10)
        for key in ("normal_start", "stack_step"):
            for r in fl_tight[key]["rule_override"]["override_sweep"]:
                self.assertEqual(r["n_overrides"], 0, msg=f"{key} eps={r['eps']}")
        # Backwards compatibility: default max_dloss, missing dies keys, and all -1 rule indices.
        self.assertIn("rule_override", az_eval.build_fork_lift(acc, lam)["normal_start"])
        old_acc = {k: v for k, v in acc.items()
                   if k not in ("normal_dies", "normal_rule", "stack_dies", "stack_rule")}
        fl_old = az_eval.build_fork_lift(old_acc, lam)
        self.assertNotIn("rule_override", fl_old["normal_start"])
        self.assertNotIn("rule_override", fl_old["stack_step"])
        no_rule = dict(acc)
        no_rule["normal_rule"] = [-1] * len(normal_rule)
        no_rule["stack_rule"] = [-1] * len(stack_rule)
        fl_none = az_eval.build_fork_lift(no_rule, lam)
        self.assertNotIn("rule_override", fl_none["normal_start"])
        self.assertNotIn("rule_override", fl_none["stack_step"])
        self.assertIsNone(az_eval._simulate_rule_override(
            np.asarray([acc["normal_q"][2]]), np.asarray([acc["normal_cw"][2]]),
            np.array([[False, False]]), np.array([-1]), lam, 0.02,
            az_eval.RULE_OVERRIDE_EPS_GRID))

    # 10 ----------------------------------------------------------------
    def test_rule_override_end_to_end_dies_offset_and_render(self):
        L = self.L
        dies_off = int(L["CAND_MODES"]) + 8 + int(L["PLANE"]) + int(L["COLSUM"]) + 2
        self.assertEqual(dies_off, 287)
        state_size, cand_size, n_aux = L["STATE"], L["CAND"], 3

        def qlogits(probs):
            p = np.asarray(probs, dtype=np.float64)
            p = p / p.sum()
            return np.log(np.clip(p, 1e-12, None)).astype(np.float32)

        def cand_row(mode, probs, dies):
            row = np.zeros(cand_size, dtype=np.float32)
            row[mode] = 1.0
            row[10:13] = qlogits(probs)  # _FakeQNet reads the Q logits from here
            row[dies_off] = 1.0 if dies else 0.0
            return row

        records = []

        def add_record(game_id, chosen, specs, cw_list):
            n = len(specs)
            cands = np.stack([cand_row(m, p, d) for (m, p, d) in specs]).astype(np.float32)
            cw = np.asarray(cw_list, dtype=np.float32)
            records.append(dict(
                n_cands=n, chosen=chosen,
                flags=az_data.FLAG_LABEL_VALID | az_data.FLAG_HAS_CAND_WDL,
                t_ms=1000 * game_id, decision=game_id, game_id=game_id, result=1,
                aux=np.zeros((n_aux,), dtype=np.float32),
                state=np.zeros((state_size,), dtype=np.float32),
                cands=cands, policy=np.full((n,), 1.0 / n, dtype=np.float32),
                cand_wdl=cw))

        # Normal records: NR0 rule Normal with a dying StartStack candidate (safety gate 1 blocks it);
        # NR1 rule StartStack with the rule already best.
        add_record(0, 0, [(0, [0.4, 0.4, 0.2], False), (1, [0.9, 0.09, 0.01], True)],
                   [[0.5, 0.3, 0.2], [1.0, 0.0, 0.0]])
        add_record(1, 1, [(0, [0.1, 0.4, 0.5], False), (1, [0.5, 0.3, 0.2], False)],
                   [[0.2, 0.4, 0.4], [0.6, 0.2, 0.2]])
        # Stack records: SR0 rule Fire with a dying Stack candidate; SR1 rule Stack where Fire overrides.
        add_record(2, 1, [(2, [0.9, 0.05, 0.05], True), (3, [0.5, 0.4, 0.1], False),
                          (5, [0.2, 0.6, 0.2], False)],
                   [[1.0, 0.0, 0.0], [0.4, 0.4, 0.2], [0.1, 0.6, 0.3]])
        add_record(3, 0, [(2, [0.2, 0.6, 0.2], False), (3, [0.6, 0.3, 0.1], False),
                          (5, [0.2, 0.6, 0.2], False)],
                   [[0.5, 0.3, 0.2], [0.7, 0.2, 0.1], [0.2, 0.5, 0.3]])
        azd = os.path.join(self.tmp, "rule_override.azd")
        write_v2_azd(azd, records, L["ENCODE_VERSION"], state_size, cand_size, n_aux)
        out_json = os.path.join(self.tmp, "rule_override_report.json")
        fake_net = _FakeQNet()
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(az_eval, "load_vnet_az", lambda path, layout: fake_net), \
                mock.patch.object(az_eval, "fit_multinomial_logistic", _fake_fit_multinomial), \
                mock.patch.object(az_eval, "fit_binary_logistic", _fake_fit_binary):
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc = az_eval.main([
                    "--model", self.model_paths["conv2d"], "--data", azd,
                    "--layout", os.path.join(ROOT, "models", "az", "layout.json"),
                    "--device", "cpu", "--all-records", "--max-dloss", "0.05",
                    "--out", out_json,
                ])
        self.assertEqual(rc, 0, msg=err.getvalue())
        with open(out_json) as f:
            rep = json.load(f)
        self.assertEqual(rep["config"]["max_dloss"], 0.05)
        nro = rep["fork_lift"]["normal_start"]["rule_override"]
        nrp = nro["rule_policy"]
        self.assertEqual(nrp["n"], 2)
        self.assertEqual(nrp["rule_counts"], [1, 1])
        self.assertAlmostEqual(nrp["mean_S_emp"], -0.05, places=6)
        self.assertAlmostEqual(nrp["emp_kill_rate"], 0.55, places=6)
        self.assertAlmostEqual(nrp["emp_die_rate"], 0.2, places=6)
        # If dies at offset 287 were not read, the higher-scoring StartStack candidate in NR0 would override.
        for r in nro["override_sweep"]:
            self.assertEqual(r["n_overrides"], 0, msg=f"normal eps={r['eps']}")
            self.assertAlmostEqual(r["override_rate"], 0.0, places=6)
        sro = rep["fork_lift"]["stack_step"]["rule_override"]
        srp = sro["rule_policy"]
        self.assertEqual(srp["n"], 2)
        self.assertEqual(srp["rule_counts"], [1, 1, 0])
        self.assertAlmostEqual(srp["mean_S_emp"], -0.15, places=6)
        self.assertAlmostEqual(srp["emp_kill_rate"], 0.45, places=6)
        self.assertAlmostEqual(srp["emp_die_rate"], 0.2, places=6)
        for r in sro["override_sweep"]:
            self.assertEqual(r["n_overrides"], 1, msg=f"stack eps={r['eps']}")
            self.assertAlmostEqual(r["override_rate"], 0.5, places=6)
            self.assertAlmostEqual(r["mean_S_emp"], 0.1, places=6)
            self.assertAlmostEqual(r["delta_vs_rule"], 0.25, places=6)
            self.assertAlmostEqual(r["emp_kill_rate"], 0.55, places=6)
            self.assertAlmostEqual(r["emp_die_rate"], 0.15, places=6)
            self.assertAlmostEqual(r["delta_die_rate"], -0.05, places=6)
        text = az_eval.render_report(rep)
        self.assertIn("rule = Record.chosen (production rule on --boundary-sample shards)", text)
        self.assertIn("max_dloss=0.050", text)
        self.assertIn("rule_override", text)
        self.assertIn("delta_die_rate", text)
        # CLI validation: default max_dloss and rejection of non-finite values.
        parsed = az_eval.parse_args(["--model", self.model_paths["conv2d"], "--data", azd])
        self.assertEqual(parsed.max_dloss, 0.02)
        rc_bad, _out, err_bad = self._run_main([
            "--model", self.model_paths["conv2d"], "--data", azd,
            "--layout", os.path.join(ROOT, "models", "az", "layout.json"),
            "--device", "cpu", "--max-dloss", "nan",
        ])
        self.assertEqual(rc_bad, 2)
        self.assertIn("max-dloss", err_bad)

    # 11 ----------------------------------------------------------------
    def test_ablate_plane_modes(self):
        L = self.L
        P, S = int(L["PLANE"]), int(L["SIDE"])
        C0 = int(L["CAND_MODES"]) + 8
        # cand_plane_off is exactly the board-plane slice before COLSUM + 2 + dies.
        dies_off = int(L["CAND_MODES"]) + 8 + P + int(L["COLSUM"]) + 2
        self.assertEqual(C0 + P + int(L["COLSUM"]) + 2, dies_off)

        records = _make_ablate_records(L)
        arrays = _arrays_from_records(records, L)
        state0 = arrays["state"].copy()
        cands0 = arrays["cands"].copy()
        ds = _CachedDs(arrays, L)
        idx = np.arange(len(records), dtype=np.int64)
        net = _PlaneProbeNet(L)
        outs, seen_st, seen_ca, seen_q = {}, {}, {}, {}
        for mode in ("none", "me", "opp", "cand", "all"):
            net.seen.clear()
            net.outputs.clear()
            out = az_eval.run_evaluation(
                net, ds, idx, L, batch_size=2, device=torch.device("cpu"),
                lambda_val=3.0, ablate_plane=mode)
            outs[mode] = out
            seen_st[mode] = torch.cat([s for s, _ in net.seen], dim=0).numpy()
            seen_ca[mode] = torch.cat([c for _, c in net.seen], dim=0).numpy()
            seen_q[mode] = torch.cat([q for _, q in net.outputs], dim=0).numpy()
            # Never mutate the cached dataset arrays (fetch_batch returned views of them).
            self.assertTrue(np.array_equal(ds.state, state0), msg=f"dataset state mutated by {mode}")
            self.assertTrue(np.array_equal(ds.cands, cands0), msg=f"dataset cands mutated by {mode}")

        # none: all three plane slices are non-zero and drive V / Q outputs.
        self.assertTrue(np.any(seen_st["none"][:, :P] != 0.0))
        self.assertTrue(np.any(seen_st["none"][:, S:S + P] != 0.0))
        self.assertTrue(np.any(seen_ca["none"][:, C0:C0 + P] != 0.0))
        self.assertTrue(np.all(outs["none"]["v_logits"][:, 0] != 0.0))
        self.assertTrue(np.all(outs["none"]["v_logits"][:, 1] != 0.0))
        self.assertTrue(np.any(seen_q["none"][:, 0] != 0.0))

        # me: zero only the me plane; opp/cand inputs and V opp/Q outputs unchanged.
        self.assertTrue(np.all(seen_st["me"][:, :P] == 0.0))
        self.assertTrue(np.array_equal(seen_st["me"][:, P:S], state0[:, P:S]))
        self.assertTrue(np.array_equal(seen_st["me"][:, S:S + P], state0[:, S:S + P]))
        self.assertTrue(np.array_equal(seen_st["me"][:, S + P:], state0[:, S + P:]))
        self.assertTrue(np.array_equal(seen_ca["me"], cands0))
        self.assertTrue(np.all(outs["me"]["v_logits"][:, 0] == 0.0))
        self.assertTrue(np.array_equal(outs["me"]["v_logits"][:, 1],
                                       outs["none"]["v_logits"][:, 1]))
        self.assertTrue(np.array_equal(seen_q["me"], seen_q["none"]))

        # opp: zero only the opp plane; me/cand inputs and V me/Q outputs unchanged.
        self.assertTrue(np.all(seen_st["opp"][:, S:S + P] == 0.0))
        self.assertTrue(np.array_equal(seen_st["opp"][:, :P], state0[:, :P]))
        self.assertTrue(np.array_equal(seen_st["opp"][:, P:S], state0[:, P:S]))
        self.assertTrue(np.array_equal(seen_st["opp"][:, S + P:], state0[:, S + P:]))
        self.assertTrue(np.array_equal(seen_ca["opp"], cands0))
        self.assertTrue(np.all(outs["opp"]["v_logits"][:, 1] == 0.0))
        self.assertTrue(np.array_equal(outs["opp"]["v_logits"][:, 0],
                                       outs["none"]["v_logits"][:, 0]))
        self.assertTrue(np.array_equal(seen_q["opp"], seen_q["none"]))

        # cand: zero only the candidate plane; V inputs/outputs unchanged.
        self.assertTrue(np.array_equal(seen_st["cand"], state0))
        self.assertTrue(np.all(seen_ca["cand"][:, C0:C0 + P] == 0.0))
        self.assertTrue(np.array_equal(seen_ca["cand"][:, :C0], cands0[:, :C0]))
        self.assertTrue(np.array_equal(seen_ca["cand"][:, C0 + P:], cands0[:, C0 + P:]))
        self.assertTrue(np.array_equal(outs["cand"]["v_logits"], outs["none"]["v_logits"]))
        self.assertTrue(np.all(seen_q["cand"][:, 0] == 0.0))

        # all: all three planes zeroed; dataset remains untouched.
        self.assertTrue(np.all(seen_st["all"][:, :P] == 0.0))
        self.assertTrue(np.all(seen_st["all"][:, S:S + P] == 0.0))
        self.assertTrue(np.all(seen_ca["all"][:, C0:C0 + P] == 0.0))
        self.assertTrue(np.all(outs["all"]["v_logits"] == 0.0))
        self.assertTrue(np.all(seen_q["all"] == 0.0))
        self.assertTrue(np.array_equal(ds.state, state0))
        self.assertTrue(np.array_equal(ds.cands, cands0))

        # state_only=True + ablate_plane="all": empty candidates, planes zeroed, no crash.
        net.seen.clear()
        net.outputs.clear()
        out_so = az_eval.run_evaluation(
            net, ds, idx, L, batch_size=2, device=torch.device("cpu"),
            state_only=True, ablate_plane="all")
        self.assertTrue(out_so["candidates"]["skipped_state_only"])
        self.assertIsNone(out_so["fork_lift"])
        self.assertTrue(np.all(out_so["v_logits"] == 0.0))
        self.assertTrue(len(net.seen) > 0)
        for st_b, ca_b in net.seen:
            self.assertEqual(ca_b.shape[0], 0)
            st_b_np = st_b.numpy()
            self.assertTrue(np.all(st_b_np[:, :P] == 0.0))
            self.assertTrue(np.all(st_b_np[:, S:S + P] == 0.0))
        self.assertTrue(np.array_equal(ds.state, state0))

        # CLI/main path: report config, rendered header note, baselines unaffected by ablation.
        azd = os.path.join(self.tmp, "ablate_planes.azd")
        write_v2_azd(azd, records, L["ENCODE_VERSION"], L["STATE"], L["CAND"], 3)

        def run_main_ablate(extra, out_name):
            out_json = os.path.join(self.tmp, out_name)
            fake = _PlaneProbeNet(L)
            out_buf, err_buf = io.StringIO(), io.StringIO()
            with mock.patch.object(az_eval, "load_vnet_az", lambda path, layout: fake), \
                    mock.patch.object(az_eval, "fit_multinomial_logistic", _fake_fit_multinomial), \
                    mock.patch.object(az_eval, "fit_binary_logistic", _fake_fit_binary):
                with contextlib.redirect_stdout(out_buf), contextlib.redirect_stderr(err_buf):
                    rc = az_eval.main([
                        "--model", self.model_paths["conv2d"], "--data", azd,
                        "--layout", os.path.join(ROOT, "models", "az", "layout.json"),
                        "--device", "cpu", "--all-records", "--out", out_json,
                    ] + list(extra))
            return rc, out_buf.getvalue(), err_buf.getvalue(), out_json, fake

        rc_all, out_all, err_all, json_all, fake_all = run_main_ablate(
            ["--ablate-plane", "all"], "report_ablate_all.json")
        self.assertEqual(rc_all, 0, msg=err_all)
        with open(json_all) as f:
            rep_all = json.load(f)
        self.assertEqual(rep_all["config"]["ablate_plane"], "all")
        note = "ablate_plane: all  (24x10 board plane(s) zeroed in net input only)"
        self.assertIn(note, out_all)
        seen_st_all = torch.cat([s for s, _ in fake_all.seen], dim=0).numpy()
        seen_ca_all = torch.cat([c for _, c in fake_all.seen], dim=0).numpy()
        self.assertTrue(np.all(seen_st_all[:, :P] == 0.0))
        self.assertTrue(np.all(seen_st_all[:, S:S + P] == 0.0))
        self.assertTrue(np.all(seen_ca_all[:, C0:C0 + P] == 0.0))

        rc_none, out_none, err_none, json_none, _ = run_main_ablate(
            [], "report_ablate_none.json")
        self.assertEqual(rc_none, 0, msg=err_none)
        with open(json_none) as f:
            rep_none = json.load(f)
        self.assertEqual(rep_none["config"]["ablate_plane"], "none")
        self.assertNotIn("ablate_plane: all", out_none)
        # Baselines are computed from the original unablated states in both runs.
        assert_json_close(self, rep_all["baselines"], rep_none["baselines"],
                          path="baselines", tol=1e-6)

        rc_so, out_so, err_so, json_so, _ = run_main_ablate(
            ["--state-only", "--ablate-plane", "all"], "report_ablate_all_state_only.json")
        self.assertEqual(rc_so, 0, msg=err_so)
        with open(json_so) as f:
            rep_so = json.load(f)
        self.assertEqual(rep_so["config"]["ablate_plane"], "all")
        self.assertTrue(rep_so["candidates"]["skipped_state_only"])
        self.assertIn(note, out_so)

    # 12 ----------------------------------------------------------------
    def test_section4_uses_lambda_val(self):
        L = self.L
        records = _make_lambda_records(L)
        azd = os.path.join(self.tmp, "lambda_val.azd")
        write_v2_azd(azd, records, L["ENCODE_VERSION"], L["STATE"], L["CAND"], 3)
        ds = az_eval.open_dataset([azd], valid_only=True)
        idx = np.arange(len(records), dtype=np.int64)
        try:
            net = _FakeQNet()
            out1 = az_eval.run_evaluation(
                net, ds, idx, L, batch_size=2, device=torch.device("cpu"), lambda_val=1.0)
            out5 = az_eval.run_evaluation(
                net, ds, idx, L, batch_size=2, device=torch.device("cpu"), lambda_val=5.0)
        finally:
            ds.close()
        c1, c5 = out1["candidates"], out5["candidates"]
        # q_score = p0 - lambda*p2: per-position std is 0.2 + 0.2*lambda on these records.
        self.assertAlmostEqual(c1["mean_within_pos_q_score_std"], 0.4, places=5)
        self.assertAlmostEqual(c5["mean_within_pos_q_score_std"], 1.2, places=5)
        # Fork target score targ = cw0 - lambda*cw2: top-1 flips between lambda=1 and lambda=5.
        self.assertAlmostEqual(c1["fork_top1_agreement"], 1.0, places=6)
        self.assertAlmostEqual(c5["fork_top1_agreement"], 0.0, places=6)
        self.assertAlmostEqual(c1["fork_pearson_r"], 1.0, places=5)
        self.assertAlmostEqual(c5["fork_pearson_r"], -1.0, places=5)

        # render_report displays the configured lambda (no hardcoded 3) and config records it.
        out_json = os.path.join(self.tmp, "lambda5_report.json")
        out_buf, err_buf = io.StringIO(), io.StringIO()
        with mock.patch.object(az_eval, "load_vnet_az", lambda path, layout: _FakeQNet()), \
                mock.patch.object(az_eval, "fit_multinomial_logistic", _fake_fit_multinomial), \
                mock.patch.object(az_eval, "fit_binary_logistic", _fake_fit_binary):
            with contextlib.redirect_stdout(out_buf), contextlib.redirect_stderr(err_buf):
                rc = az_eval.main([
                    "--model", self.model_paths["conv2d"], "--data", azd,
                    "--layout", os.path.join(ROOT, "models", "az", "layout.json"),
                    "--device", "cpu", "--all-records", "--lambda-val", "5.0",
                    "--out", out_json,
                ])
        self.assertEqual(rc, 0, msg=err_buf.getvalue())
        with open(out_json) as f:
            rep = json.load(f)
        self.assertEqual(rep["config"]["lambda_val"], 5.0)
        self.assertIn("Q_score=P_Q(W)-5*P_Q(L)", out_buf.getvalue())
        self.assertNotIn("Q_score=P_Q(W)-3*P_Q(L)", out_buf.getvalue())
        self.assertAlmostEqual(rep["candidates"]["mean_within_pos_q_score_std"], 1.2, places=5)

    # 13 ----------------------------------------------------------------
    def test_fork_lift_per_action_auc_and_by_rule(self):
        lam = 3.0
        normal_q = np.array([
            [[0.9, 0.05, 0.05], [0.2, 0.5, 0.3]],
            [[0.2, 0.6, 0.2], [0.4, 0.4, 0.2]],
            [[0.1, 0.2, 0.7], [0.1, 0.3, 0.6]],
            [[0.8, 0.1, 0.1], [0.3, 0.5, 0.2]],
            [[0.5, 0.3, 0.2], [0.6, 0.2, 0.2]],
            [[0.3, 0.4, 0.3], [0.2, 0.3, 0.5]],
        ], dtype=np.float64)
        normal_cw = np.array([
            [[1, 0, 0], [0, 1, 0]],
            [[0, 1, 0], [1, 0, 0]],
            [[0, 0, 1], [0, 0, 1]],
            [[1, 0, 0], [0, 1, 0]],
            [[0, 0, 1], [1, 0, 0]],
            [[1, 0, 0], [0, 0, 1]],
        ], dtype=np.float64)
        normal_rule = np.array([0, 0, 0, 1, 1, 1], dtype=np.int64)
        stack_q = np.array([
            [[0.8, 0.1, 0.1], [0.2, 0.6, 0.2], [0.1, 0.2, 0.7]],
            [[0.5, 0.4, 0.1], [0.6, 0.3, 0.1], [0.2, 0.5, 0.3]],
            [[0.3, 0.5, 0.2], [0.4, 0.4, 0.2], [0.1, 0.3, 0.6]],
        ], dtype=np.float64)
        stack_cw = np.array([
            [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
            [[1, 0, 0], [0, 0, 1], [0, 1, 0]],
            [[0, 0, 1], [0, 1, 0], [1, 0, 0]],
        ], dtype=np.float64)

        def make_acc(rule=None):
            a = dict(
                n_rows=20, n_pos_ge2=9, mass=np.array([8.0, 4.0, 8.0]),
                q_ce_sum=14.0, v_ce_sum=16.0,
                normal_q=[normal_q[i] for i in range(len(normal_q))],
                normal_cw=[normal_cw[i] for i in range(len(normal_cw))],
                stack_q=[stack_q[i] for i in range(len(stack_q))],
                stack_cw=[stack_cw[i] for i in range(len(stack_cw))],
            )
            if rule is not None:
                a["normal_rule"] = np.asarray(rule, dtype=np.int64)
            return a

        def expected_stats(qa, cwa):
            qa = np.asarray(qa, dtype=np.float64).reshape(-1, 3)
            cwa = np.asarray(cwa, dtype=np.float64).reshape(-1, 3)
            n = int(qa.shape[0])
            if n == 0:
                return dict(n=0, pred_kill_mean=None, emp_kill_mean=None,
                            pred_die_mean=None, emp_die_mean=None,
                            roc_auc_kill=None, roc_auc_die=None)
            return dict(
                n=n,
                pred_kill_mean=float(qa[:, 0].mean()),
                emp_kill_mean=float(cwa[:, 0].mean()),
                pred_die_mean=float(qa[:, 2].mean()),
                emp_die_mean=float(cwa[:, 2].mean()),
                roc_auc_kill=_manual_auc(cwa[:, 0] >= 0.5, qa[:, 0]),
                roc_auc_die=_manual_auc(cwa[:, 2] >= 0.5, qa[:, 2]),
            )

        def check_stats(got, want, msg):
            self.assertEqual(set(got.keys()), set(want.keys()), msg=msg)
            self.assertEqual(got["n"], want["n"], msg=msg)
            for k in ("pred_kill_mean", "emp_kill_mean", "pred_die_mean", "emp_die_mean"):
                if want[k] is None:
                    self.assertIsNone(got[k], msg=f"{msg}.{k}")
                else:
                    self.assertAlmostEqual(got[k], want[k], places=12, msg=f"{msg}.{k}")
            for k in ("roc_auc_kill", "roc_auc_die"):
                if want[k] is None:
                    self.assertIsNone(got[k], msg=f"{msg}.{k}")
                else:
                    self.assertAlmostEqual(got[k], want[k], places=12, msg=f"{msg}.{k}")

        fl = az_eval.build_fork_lift(make_acc(normal_rule), lam, max_dloss=0.02)
        ns, ss = fl["normal_start"], fl["stack_step"]
        check_stats(ns["per_action"]["Normal"],
                    expected_stats(normal_q[:, 0], normal_cw[:, 0]), "normal.Normal")
        check_stats(ns["per_action"]["StartStack"],
                    expected_stats(normal_q[:, 1], normal_cw[:, 1]), "normal.StartStack")
        for j, name in enumerate(("Stack", "Fire", "Abort")):
            check_stats(ss["per_action"][name],
                        expected_stats(stack_q[:, j], stack_cw[:, j]), f"stack.{name}")
        # Fire kill is a single-class (all-zero) empirical outcome -> AUC is None safely.
        self.assertIsNone(ss["per_action"]["Fire"]["roc_auc_kill"])
        self.assertAlmostEqual(ss["per_action"]["Fire"]["emp_kill_mean"], 0.0, places=12)

        # by_rule: exact counts, d_pred/d_emp means, Pearson r, per-action stats.
        s_pred = normal_q[:, :, 0] - lam * normal_q[:, :, 2]
        s_emp = normal_cw[:, :, 0] - lam * normal_cw[:, :, 2]
        d_pred = s_pred[:, 1] - s_pred[:, 0]
        d_emp = s_emp[:, 1] - s_emp[:, 0]
        by = ns["by_rule"]
        self.assertEqual(set(by.keys()), {"rule_Normal", "rule_StartStack"})
        for rule_val, key in ((0, "rule_Normal"), (1, "rule_StartStack")):
            split = normal_rule == rule_val
            br = by[key]
            self.assertEqual(br["n"], int(split.sum()), msg=key)
            self.assertAlmostEqual(br["pred_d_mean"], float(d_pred[split].mean()), places=12,
                                   msg=key)
            self.assertAlmostEqual(br["emp_d_mean"], float(d_emp[split].mean()), places=12,
                                   msg=key)
            want_r = _manual_pearson(d_pred[split], d_emp[split])
            self.assertIsNotNone(want_r, msg=key)
            self.assertAlmostEqual(br["d_pearson_r"], want_r, places=12, msg=key)
            check_stats(br["Normal"],
                        expected_stats(normal_q[split, 0], normal_cw[split, 0]), key + ".Normal")
            check_stats(br["StartStack"],
                        expected_stats(normal_q[split, 1], normal_cw[split, 1]),
                        key + ".StartStack")
        self.assertEqual(by["rule_Normal"]["n"], 3)
        self.assertEqual(by["rule_StartStack"]["n"], 3)

        # Edge case: empty rule_StartStack split -> n=0 and all stats None safely.
        fl_empty = az_eval.build_fork_lift(make_acc(np.zeros(len(normal_q), dtype=np.int64)), lam)
        eb = fl_empty["normal_start"]["by_rule"]
        self.assertEqual(eb["rule_Normal"]["n"], 6)
        self.assertEqual(eb["rule_StartStack"]["n"], 0)
        for k in ("pred_d_mean", "emp_d_mean", "d_pearson_r"):
            self.assertIsNone(eb["rule_StartStack"][k], msg=k)
        for action in ("Normal", "StartStack"):
            check_stats(eb["rule_StartStack"][action],
                        expected_stats(np.zeros((0, 3)), np.zeros((0, 3))),
                        f"empty.{action}")
        # Edge case: missing normal_rule -> no by_rule dict.
        fl_norule = az_eval.build_fork_lift(make_acc(None), lam)
        self.assertNotIn("by_rule", fl_norule["normal_start"])
        # Helper empty contract.
        self.assertEqual(
            az_eval._action_wdl_stats([], []),
            dict(n=0, pred_kill_mean=None, emp_kill_mean=None, pred_die_mean=None,
                 emp_die_mean=None, roc_auc_kill=None, roc_auc_die=None))

        # Render section 7 and JSON-safe serialization.
        rep = json.loads(json.dumps(self._get_report("conv2d", state_only=False)))
        rep["fork_lift"] = az_eval._json_safe(fl)
        text = az_eval.render_report(rep)
        self.assertIn("per_action (predK/empK/AUC_K  predD/empD/AUC_D):", text)
        self.assertIn("by_rule (production rule choice):", text)
        for token in ("Normal", "StartStack", "Stack", "Fire", "Abort",
                      "rule_Normal", "rule_StartStack", "predK=", "empK=", "AUC_K=",
                      "predD=", "empD=", "AUC_D=", "pred_d=", "emp_d=", "r="):
            self.assertIn(token, text, msg=token)
        txt = json.dumps(az_eval._json_safe(fl), allow_nan=False)
        parsed = json.loads(txt)
        self.assertEqual(parsed["normal_start"]["by_rule"]["rule_StartStack"]["n"], 3)
        self.assertEqual(parsed["stack_step"]["per_action"]["Fire"]["n"], 3)
        self.assertIsNone(parsed["stack_step"]["per_action"]["Fire"]["roc_auc_kill"])
        rep_empty = json.loads(json.dumps(self._get_report("conv2d", state_only=False)))
        rep_empty["fork_lift"] = az_eval._json_safe(fl_empty)
        text_empty = az_eval.render_report(rep_empty)
        self.assertIn("rule_StartStack", text_empty)

    # 14 ----------------------------------------------------------------
    def test_train_phase2a_dry_run_flags(self):
        script = os.path.join(ROOT, "runs", "az", "train_phase2a.sh")
        if not os.path.isfile(script):
            self.skipTest("runs/az/train_phase2a.sh not found")
        try:
            probe = subprocess.run(
                ["bash", "-c", "echo bash-ok"], cwd=ROOT,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=30)
        except (OSError, subprocess.SubprocessError) as e:
            self.skipTest(f"bash unavailable: {e}")
        if probe.returncode != 0 or "bash-ok" not in (probe.stdout or ""):
            self.skipTest("bash unavailable (rc=%s): %s" % (
                probe.returncode, (probe.stderr or "").strip()[:200]))

        def run_dry(args):
            proc = subprocess.run(
                ["bash", "runs/az/train_phase2a.sh", "--dry-run"] + list(args),
                cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                text=True, timeout=120)
            self.assertEqual(proc.returncode, 0,
                             msg=f"stderr={proc.stderr}\nstdout={proc.stdout}")
            return proc.stdout

        base = ["--init-az", "models/x.az", "--fork-data", "data/fork",
                "--out-dir", "runs/out"]
        # Legacy invocation: backwards compatible commands and gate command.
        legacy_out = run_dry(base)
        self.assertIn("train/az_train.py", legacy_out)
        self.assertNotIn("--wdl-horizon-ms", legacy_out)
        self.assertNotIn("--ablate-plane", legacy_out)
        self.assertIn("--lambda-val 3.0 --max-dloss 0.02", legacy_out)
        legacy_gate = [ln for ln in legacy_out.splitlines() if ln.startswith("V3_VNET_SCOPE=")]
        self.assertEqual(len(legacy_gate), 1)
        self.assertIn("V3_VNET_POL_W=0.1", legacy_gate[0])
        self.assertIn("V3_VNET_MAX_DLOSS=0.02", legacy_gate[0])
        self.assertIn("V3_VNET_LAMBDA=3", legacy_gate[0])
        self.assertIn("pool:switch", legacy_gate[0])

        # New Phase-2A 25 s pure-Q flags.
        new_args = base + ["--p1-data", "data/p1", "--wdl-horizon-ms", "25000",
                           "--pol-weight", "0", "--max-dloss", "0.08",
                           "--lambda-val", "3", "--run-ablate-plane"]
        new_out = run_dry(new_args)
        lines = new_out.splitlines()
        cmd_lines = [ln for ln in lines if ln.startswith("+ ")]
        train_lines = [ln for ln in cmd_lines if "train/az_train.py" in ln]
        self.assertEqual(len(train_lines), 2)
        self.assertNotIn("--wdl-horizon-ms 25000", train_lines[0])  # Stage 1 frozen-V warmup
        self.assertIn("--wdl-horizon-ms 25000", train_lines[1])    # Stage 2 train
        eval_lines = [ln for ln in cmd_lines if "train/az_eval.py" in ln]
        # Stage1 fork, Stage1 ablate, Stage2 fork, Stage2 fork ablate, Stage2 Phase-1.
        self.assertEqual(len(eval_lines), 5)
        for ln in eval_lines:
            self.assertIn("--wdl-horizon-ms 25000", ln)
        ablate_lines = [ln for ln in eval_lines if "--ablate-plane all" in ln]
        self.assertEqual(len(ablate_lines), 2)
        self.assertTrue(any("eval_stage1_fork_ablate_plane.json" in ln for ln in ablate_lines))
        self.assertTrue(any("eval_stage2_fork_ablate_plane.json" in ln for ln in ablate_lines))
        fork_eval_lines = [ln for ln in eval_lines if "--state-only" not in ln]
        self.assertEqual(len(fork_eval_lines), 4)
        for ln in fork_eval_lines:
            self.assertIn("--lambda-val 3", ln)
            self.assertIn("--max-dloss 0.08", ln)
        gate_lines = [ln for ln in lines if ln.startswith("V3_VNET_SCOPE=")]
        self.assertEqual(len(gate_lines), 1)
        gate = gate_lines[0]
        self.assertIn("V3_VNET_POL_W=0", gate)
        self.assertIn("V3_VNET_MAX_DLOSS=0.08", gate)
        self.assertIn("V3_VNET_LAMBDA=3", gate)
        self.assertIn("pool:switch", gate)

    # 15 ----------------------------------------------------------------
    def test_fork_lift_stratified_clock_opp_tag_and_transitions(self):
        L = self.L
        dies_off = int(L["CAND_MODES"]) + 8 + int(L["PLANE"]) + int(L["COLSUM"]) + 2
        self.assertEqual(dies_off, 287)
        state_size, cand_size, n_aux = L["STATE"], L["CAND"], 3
        self.assertEqual(az_eval.FLAG_OPP_SHIFT, 12)
        self.assertEqual(az_eval.FLAG_OPP_MASK, 0b111 << 12)
        self.assertEqual(
            (az_eval.OPP_TAG_SWITCH, az_eval.OPP_TAG_PROD, az_eval.OPP_TAG_ATK,
             az_eval.OPP_TAG_OPENREN), (1, 2, 3, 4))

        def q_logits(probs):
            p = np.asarray(probs, dtype=np.float64)
            p = p / p.sum()
            return np.log(np.clip(p, 1e-12, None)).astype(np.float32)

        # (chosen index, [(mode, q_probs, dies)], cand_wdl rows, opp_tag, t_ms)
        normal_specs = [
            # N0: rule Normal -> StartStack override (N->SS)
            (0, [(0, [0.30, 0.40, 0.30], False), (1, [0.80, 0.10, 0.10], False)],
             [[0.4, 0.3, 0.3], [0.7, 0.2, 0.1]], 1, 10_000),
            # N1: rule Normal, StartStack dies -> safety gate blocks override
            (0, [(0, [0.50, 0.30, 0.20], False), (1, [0.90, 0.05, 0.05], True)],
             [[0.5, 0.3, 0.2], [1.0, 0.0, 0.0]], 4, 50_000),
            # N2: rule StartStack -> Normal override (SS->N)
            (1, [(0, [0.90, 0.05, 0.05], False), (1, [0.20, 0.30, 0.50], False)],
             [[0.7, 0.2, 0.1], [0.2, 0.3, 0.5]], 2, 10_000),
            # N3: rule StartStack, Normal dies and rule is best -> no override
            (1, [(0, [0.10, 0.20, 0.70], True), (1, [0.60, 0.30, 0.10], False)],
             [[0.2, 0.3, 0.5], [0.6, 0.2, 0.2]], 3, 50_000),
        ]
        stack_specs = [
            # S0: rule Stack -> Fire override (St->Fi)
            (0, [(2, [0.30, 0.40, 0.30], False), (3, [0.80, 0.10, 0.10], False),
                 (5, [0.40, 0.30, 0.30], False)],
             [[0.5, 0.3, 0.2], [0.7, 0.2, 0.1], [0.2, 0.5, 0.3]], 1, 10_000),
            # S1: rule Fire -> Stack override (Fi->St)
            (1, [(2, [0.80, 0.10, 0.10], False), (3, [0.40, 0.30, 0.30], False),
                 (5, [0.10, 0.20, 0.70], False)],
             [[0.8, 0.1, 0.1], [0.3, 0.4, 0.3], [0.2, 0.4, 0.4]], 2, 50_000),
            # S2: rule Fire, Stack dies -> no override
            (1, [(2, [0.90, 0.05, 0.05], True), (3, [0.50, 0.40, 0.10], False),
                 (5, [0.20, 0.30, 0.50], False)],
             [[1.0, 0.0, 0.0], [0.4, 0.4, 0.2], [0.1, 0.6, 0.3]], 4, 10_000),
            # S3: rule Abort -> Fire override (Ab->Fi)
            (2, [(2, [0.10, 0.10, 0.80], False), (3, [0.80, 0.10, 0.10], False),
                 (5, [0.20, 0.30, 0.50], False)],
             [[0.1, 0.3, 0.6], [0.7, 0.2, 0.1], [0.2, 0.4, 0.4]], 3, 50_000),
        ]

        def make_records(use_tags):
            recs = []
            gid = 0
            for chosen, modes, cw_list, tag, t_ms in normal_specs + stack_specs:
                n = len(modes)
                cands = np.zeros((n, cand_size), dtype=np.float32)
                for i, (mode, probs, dies) in enumerate(modes):
                    cands[i, mode] = 1.0
                    cands[i, 10:13] = q_logits(probs)
                    cands[i, dies_off] = 1.0 if dies else 0.0
                flags = az_data.FLAG_LABEL_VALID | az_data.FLAG_HAS_CAND_WDL
                if use_tags:
                    flags |= (int(tag) & 0b111) << az_eval.FLAG_OPP_SHIFT
                recs.append(dict(
                    n_cands=n, chosen=chosen, flags=flags, t_ms=t_ms,
                    decision=gid, game_id=gid, result=1,
                    aux=np.zeros((n_aux,), dtype=np.float32),
                    state=np.zeros((state_size,), dtype=np.float32),
                    cands=cands, policy=np.full((n,), 1.0 / n, dtype=np.float32),
                    cand_wdl=np.asarray(cw_list, dtype=np.float32)))
                gid += 1
            return recs

        def run_azd(records, name):
            azd = os.path.join(self.tmp, name + ".azd")
            write_v2_azd(azd, records, L["ENCODE_VERSION"], state_size, cand_size, n_aux)
            out_json = os.path.join(self.tmp, name + "_report.json")
            fake_net = _FakeQNet()
            with mock.patch.object(az_eval, "load_vnet_az", lambda path, layout: fake_net):
                rc, _out, err = self._run_main([
                    "--model", self.model_paths["conv2d"], "--data", azd,
                    "--layout", os.path.join(ROOT, "models", "az", "layout.json"),
                    "--device", "cpu", "--all-records", "--max-dloss", "0.02",
                    "--out", out_json,
                ])
            self.assertEqual(rc, 0, msg=err)
            with open(out_json) as f:
                rep = json.load(f)
            return rep, az_eval.render_report(rep)

        rep, text = run_azd(make_records(True), "strat_tags")
        fl = rep["fork_lift"]
        ns, ss = fl["normal_start"], fl["stack_step"]

        # by_clock and by_opp_group counts (hand-computed from the 8 records above).
        self.assertEqual(set(ns["by_clock"].keys()), {"0-30s", "30s+"})
        self.assertEqual(set(ns["by_opp_group"].keys()), {"ren", "nonren"})
        self.assertEqual(ns["by_clock"]["0-30s"]["n"], 2)  # N0, N2
        self.assertEqual(ns["by_clock"]["30s+"]["n"], 2)   # N1, N3
        self.assertEqual(ns["by_opp_group"]["ren"]["n"], 2)     # tags switch=1, openren=4
        self.assertEqual(ns["by_opp_group"]["nonren"]["n"], 2)  # tags prod=2, atk=3
        self.assertEqual(set(ss["by_clock"].keys()), {"0-30s", "30s+"})
        self.assertEqual(set(ss["by_opp_group"].keys()), {"ren", "nonren"})
        self.assertEqual(ss["by_clock"]["0-30s"]["n"], 2)  # S0, S2
        self.assertEqual(ss["by_clock"]["30s+"]["n"], 2)   # S1, S3
        self.assertEqual(ss["by_opp_group"]["ren"]["n"], 2)
        self.assertEqual(ss["by_opp_group"]["nonren"]["n"], 2)
        for kind_obj, actions in ((ns, ("Normal", "StartStack")),
                                  (ss, ("Stack", "Fire", "Abort"))):
            for bucket in list(kind_obj["by_clock"].values()) + list(kind_obj["by_opp_group"].values()):
                for name in actions:
                    self.assertEqual(bucket["per_action"][name]["n"], bucket["n"])
                if bucket["n"] > 0:
                    self.assertIn("rule_override", bucket)
                else:
                    self.assertNotIn("rule_override", bucket)

        # Transition counts at every eps in the standard grid (all override scores exceed 0.30).
        def check_transitions(ro, expected_over, expected_trans):
            rows = ro["override_sweep"]
            self.assertEqual([r["eps"] for r in rows], az_eval.RULE_OVERRIDE_EPS_GRID)
            for r in rows:
                self.assertEqual(r["n_overrides"], expected_over, msg=f"eps={r['eps']}")
                self.assertEqual(r["transitions"], expected_trans, msg=f"eps={r['eps']}")

        all_n = {"N->SS": 1, "SS->N": 1}
        zero_n = {"N->SS": 0, "SS->N": 0}
        all_s = {"St->Fi": 1, "St->Ab": 0, "Fi->St": 1, "Fi->Ab": 0, "Ab->St": 0, "Ab->Fi": 1}
        zero_s = {"St->Fi": 0, "St->Ab": 0, "Fi->St": 0, "Fi->Ab": 0, "Ab->St": 0, "Ab->Fi": 0}
        # normal_start top-level / clock / opponent strata
        check_transitions(ns["rule_override"], 2, all_n)
        check_transitions(ns["by_clock"]["0-30s"]["rule_override"], 2, {"N->SS": 1, "SS->N": 1})
        check_transitions(ns["by_clock"]["30s+"]["rule_override"], 0, zero_n)
        check_transitions(ns["by_opp_group"]["ren"]["rule_override"], 1, {"N->SS": 1, "SS->N": 0})
        check_transitions(ns["by_opp_group"]["nonren"]["rule_override"], 1, {"N->SS": 0, "SS->N": 1})
        # stack_step top-level / clock / opponent strata
        check_transitions(ss["rule_override"], 3, all_s)
        check_transitions(ss["by_clock"]["0-30s"]["rule_override"], 1,
                          {"St->Fi": 1, "St->Ab": 0, "Fi->St": 0, "Fi->Ab": 0, "Ab->St": 0, "Ab->Fi": 0})
        check_transitions(ss["by_clock"]["30s+"]["rule_override"], 2,
                          {"St->Fi": 0, "St->Ab": 0, "Fi->St": 1, "Fi->Ab": 0, "Ab->St": 0, "Ab->Fi": 1})
        check_transitions(ss["by_opp_group"]["ren"]["rule_override"], 1,
                          {"St->Fi": 1, "St->Ab": 0, "Fi->St": 0, "Fi->Ab": 0, "Ab->St": 0, "Ab->Fi": 0})
        check_transitions(ss["by_opp_group"]["nonren"]["rule_override"], 2,
                          {"St->Fi": 0, "St->Ab": 0, "Fi->St": 1, "Fi->Ab": 0, "Ab->St": 0, "Ab->Fi": 1})
        # rule policy n inside a stratum matches the number of positions (all rule indices valid).
        self.assertEqual(ns["by_opp_group"]["ren"]["rule_override"]["rule_policy"]["n"], 2)
        self.assertEqual(ss["by_clock"]["30s+"]["rule_override"]["rule_policy"]["n"], 2)

        # Section 7 render includes the stratified blocks and compact transition strings.
        for token in ("by_clock", "by_opp_group", "0-30s", "30s+", "ren:", "nonren:",
                      "transitions=", "N->SS=1", "SS->N=1", "St->Fi=1", "Fi->St=1", "Ab->Fi=1"):
            self.assertIn(token, text, msg=token)

        # Legacy records with opp_tag == 0 (no tag bits) still work and omit by_opp_group.
        rep_legacy, text_legacy = run_azd(make_records(False), "legacy_notag")
        fl_l = rep_legacy["fork_lift"]
        for kind in ("normal_start", "stack_step"):
            self.assertNotIn("by_opp_group", fl_l[kind])
            self.assertEqual(set(fl_l[kind]["by_clock"].keys()), {"0-30s", "30s+"})
            self.assertEqual(fl_l[kind]["by_clock"]["0-30s"]["n"], 2)
            self.assertEqual(fl_l[kind]["by_clock"]["30s+"]["n"], 2)
        self.assertNotIn("by_opp_group", text_legacy)
        self.assertIn("by_clock", text_legacy)
        self.assertIn("transitions=", text_legacy)
        # Legacy records keep their original top-level values (rule_override still computed).
        self.assertEqual(fl_l["normal_start"]["rule_override"]["rule_policy"]["n"], 4)
        self.assertEqual(fl_l["stack_step"]["rule_override"]["rule_policy"]["n"], 4)
        for r in fl_l["normal_start"]["rule_override"]["override_sweep"]:
            self.assertEqual(r["n_overrides"], 2)
            self.assertEqual(r["transitions"], {"N->SS": 1, "SS->N": 1})
        # Backwards-compatible direct call: opt_names=None gives empty transitions and no error.
        ro_none = az_eval._simulate_rule_override(
            np.asarray([[[0.4, 0.4, 0.2], [0.9, 0.09, 0.01]]]),
            np.asarray([[[0.5, 0.3, 0.2], [1.0, 0.0, 0.0]]]),
            np.array([[False, False]]), np.array([0]), 3.0, 0.02,
            az_eval.RULE_OVERRIDE_EPS_GRID)
        self.assertIsNotNone(ro_none)
        self.assertEqual(ro_none["override_sweep"][0]["transitions"], {})

    def test_opp_tag_strong_is_grouped_into_nonren(self):
        self.assertEqual(az_eval.OPP_TAG_STRONG, 5)
        n = 4
        q = np.asarray(
            [[[0.30, 0.30, 0.40], [0.70, 0.10, 0.20]]] * n, dtype=np.float64)
        cw = np.asarray(
            [[[0.20, 0.40, 0.40], [0.60, 0.20, 0.20]]] * n, dtype=np.float64)
        t_ms = [10_000, 10_000, 40_000, 40_000]
        opp_tag = [az_eval.OPP_TAG_SWITCH, az_eval.OPP_TAG_OPENREN,
                   az_eval.OPP_TAG_STRONG, az_eval.OPP_TAG_PROD]
        dies = np.zeros((n, 2), dtype=bool)
        rule = np.zeros((n,), dtype=np.int64)
        fields = az_eval._fork_stratified_fields(
            q, cw, t_ms, opp_tag, dies, rule, 3.0, 0.02,
            ("Normal", "StartStack"), ("N", "SS"))
        bg = fields["by_opp_group"]
        self.assertEqual(bg["ren"]["n"], 2)
        self.assertEqual(bg["nonren"]["n"], 2)
        self.assertEqual(bg["nonren"]["per_action"]["Normal"]["n"], 2)
        # A dataset with only pool:strong records still creates by_opp_group, in nonren.
        fields_strong = az_eval._fork_stratified_fields(
            q, cw, t_ms, [az_eval.OPP_TAG_STRONG] * n, dies, rule, 3.0, 0.02,
            ("Normal", "StartStack"), ("N", "SS"))
        self.assertEqual(fields_strong["by_opp_group"]["nonren"]["n"], n)
        self.assertEqual(fields_strong["by_opp_group"]["ren"]["n"], 0)


if __name__ == "__main__":
    unittest.main(verbosity=2)
