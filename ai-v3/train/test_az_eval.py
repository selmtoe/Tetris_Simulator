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


if __name__ == "__main__":
    unittest.main(verbosity=2)
