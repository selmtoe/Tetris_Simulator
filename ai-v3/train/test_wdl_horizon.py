"""CPU-only tests for near-horizon WDL_H relabeling (az_train/az_eval) and fork policy lift.

Run with either:
  py -3.11 train/test_wdl_horizon.py
  py -3.11 -m unittest train/test_wdl_horizon.py -v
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

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
if HERE not in sys.path:
    sys.path.insert(0, HERE)

import az_data
import az_eval
import az_model
import az_train

torch.set_num_threads(1)


# Deterministic fast stand-ins for the L2 logistic fitters (same idea as test_az_eval.py).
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


def write_v2_azd(path, records, L):
    state_size, cand_size, n_aux = L["STATE"], L["CAND"], 3
    with open(path, "wb") as f:
        f.write(struct.pack("<4s6I", b"V3AD", 2, L["ENCODE_VERSION"],
                            state_size, cand_size, n_aux, 0))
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


def _state(seed_val, state_size):
    rs = np.random.RandomState(seed_val)
    return (rs.rand(state_size).astype(np.float32) - 0.5)


def _label_only_record(directory, game_id, t_ms, result, decision, flags_extra=0, aux=None):
    seed_val = (abs(int(game_id)) * 131 + abs(int(t_ms)) * 7 + (int(result) + 3) * 17
                + sum(ord(c) for c in os.path.basename(directory))) % 99991
    st = _state(seed_val, 780)
    return dict(n_cands=0, chosen=0xFFFFFFFF,
                flags=az_data.FLAG_LABEL_VALID | int(flags_extra),
                t_ms=int(t_ms), decision=int(decision), game_id=int(game_id),
                result=int(result),
                aux=(np.asarray(aux if aux is not None else [0.0, 0.0, 0.0], dtype=np.float32)),
                state=st, cands=np.zeros((0, 299), np.float32),
                policy=np.zeros((0,), np.float32))


class TestWdlHorizon(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.L = az_model.load_layout(os.path.join(ROOT, "models", "az", "layout.json"))
        cls.layout_path = os.path.join(ROOT, "models", "az", "layout.json")

    # 1 -----------------------------------------------------------------
    def test_horizon_targets_multi_dir_no_game_id_collision(self):
        with tempfile.TemporaryDirectory() as td:
            da = os.path.join(td, "dir_a")
            db = os.path.join(td, "dir_b")
            dc = os.path.join(td, "dir_c")
            os.makedirs(da)
            os.makedirs(db)
            os.makedirs(dc)
            H = 25000
            # Same bare game_id=0 in three directories with different game durations.
            recs_a = [_label_only_record(da, 0, t, +1, j)
                      for j, t in enumerate([0, 10000, 20000, 30000])]
            recs_b = [_label_only_record(db, 0, t, -1, j)
                      for j, t in enumerate([0, 50000, 100000, 150000, 200000])]
            # Time-cap draw (result==0): only dt >= H rows are kept valid.
            recs_c = [_label_only_record(dc, 0, t, 0, j)
                      for j, t in enumerate([0, 30000])]
            pa = os.path.join(da, "s0.azd")
            pb = os.path.join(db, "s0.azd")
            pc = os.path.join(dc, "s0.azd")
            write_v2_azd(pa, recs_a, self.L)
            write_v2_azd(pb, recs_b, self.L)
            write_v2_azd(pc, recs_c, self.L)
            ds = az_data.open_dataset([da, db, dc], valid_only=True)
            try:
                self.assertEqual(len(ds), 11)
                cls_h, vv = az_train.compute_horizon_targets(ds, H)
                # dir_a win duration 30s: dt=[30,20,10,0]s -> [alive,kill,kill,kill].
                np.testing.assert_array_equal(cls_h[:4], np.array([1, 0, 0, 0]))
                np.testing.assert_array_equal(vv[:4], np.ones(4, dtype=bool))
                # dir_b loss duration 200s: dt=[200,150,100,50,0]s -> only last die_H.
                np.testing.assert_array_equal(cls_h[4:9], np.array([1, 1, 1, 1, 2]))
                np.testing.assert_array_equal(vv[4:9], np.ones(5, dtype=bool))
                # dir_c time-cap draw: dt=[30,0]s -> first valid alive_H, last censored.
                np.testing.assert_array_equal(cls_h[9:11], np.array([1, 1]))
                np.testing.assert_array_equal(vv[9:11], np.array([True, False]))
                # If keyed by bare game_id all dir_a records would be compared against t_end=200s and
                # the three kill_H labels would be lost; verify they are present.
                self.assertEqual(int(np.sum((cls_h[:4] == 0))), 3)
                self.assertEqual(int(np.sum(~vv)), 1)
                # Legacy H=0 is class_index(full-game result) with every row valid.
                c0, v0 = az_train.compute_horizon_targets(ds, 0)
                np.testing.assert_array_equal(c0, az_eval.class_index(ds.result))
                np.testing.assert_array_equal(v0, np.ones(len(ds), dtype=bool))
            finally:
                ds.close()

    # 2 -----------------------------------------------------------------
    def test_horizon_targets_exact_died20(self):
        with tempfile.TemporaryDirectory() as td:
            d = os.path.join(td, "d")
            os.makedirs(d)
            H = 20000
            # r=-1, duration 30s, dt=[30,20,10,0]s; aux died20=[1,0,1,0].
            aux_vals = [[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0]]
            flags_extra = [0, az_data.FLAG_CENSORED_20S, 0, az_data.FLAG_CENSORED_20S]
            recs = []
            for j, t in enumerate([0, 10000, 20000, 30000]):
                recs.append(_label_only_record(d, 0, t, -1, j,
                                               flags_extra=flags_extra[j],
                                               aux=aux_vals[j]))
            write_v2_azd(os.path.join(d, "e.azd"), recs, self.L)
            ds = az_data.open_dataset(d, valid_only=True)
            try:
                cls_h, vv = az_train.compute_horizon_targets(ds, H)
                # j=0 (uncensored, aux=1.0, dt=30s > H): exact died20 -> die_H (exact aux overrides dt).
                # j=1 (censored 20s, dt=20s <= H): falls back -> die_H; invalid.
                # j=2 (uncensored, aux=1.0, dt=10s): exact died20 -> die_H.
                # j=3 (censored 20s, dt=0 <= H): falls back -> die_H; invalid.
                np.testing.assert_array_equal(cls_h, np.array([2, 2, 2, 2]))
                np.testing.assert_array_equal(vv, np.array([True, False, True, False]))
                # An uncensored record with aux=0 and dt>H must be alive_H (exact aux, not dt).
                recs2 = [_label_only_record(d, 1, 0, -1, 0, aux=[0.0, 0.0, 0.0]),
                         _label_only_record(d, 1, 40000, -1, 1, aux=[1.0, 0.0, 0.0])]
                p2 = os.path.join(d, "e2.azd")
                write_v2_azd(p2, recs2, self.L)
            finally:
                ds.close()
            ds2 = az_data.open_dataset(p2, valid_only=True)
            try:
                c2, v2 = az_train.compute_horizon_targets(ds2, H)
                np.testing.assert_array_equal(c2, np.array([1, 2]))
                np.testing.assert_array_equal(v2, np.array([True, True]))
            finally:
                ds2.close()

    # 3 -----------------------------------------------------------------
    @staticmethod
    def _run_capture(fn, argv):
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(az_eval, "fit_multinomial_logistic", _fake_fit_multinomial), \
                mock.patch.object(az_eval, "fit_binary_logistic", _fake_fit_binary):
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc = fn(argv)
        if rc is None:
            rc = 0  # az_train.main returns None on success
        return rc, out.getvalue(), err.getvalue()

    def _write_traj(self, path):
        recs = []
        # 6 games (ids 0..5), 4 records each at 0/10/30/60s; outcomes win/loss/draw alternating.
        for gid in range(6):
            result = [+1, -1, 0][gid % 3]
            for j, t in enumerate([0, 10000, 30000, 60000]):
                extra = 0
                if gid == 1 and j == 1:
                    extra = az_data.FLAG_CENSORED_20S
                aux = [1.0 if (result < 0 and t >= 40000) else 0.0,
                       float((gid + j) % 5 - 2), float((gid * 3 + j) % 7)]
                recs.append(_label_only_record(os.path.dirname(path), gid, t, result, j,
                                               flags_extra=extra, aux=aux))
        write_v2_azd(path, recs, self.L)
        return recs

    def _write_fork(self, path):
        recs = []
        # 4 games x 5 records = 20 fork positions: alternating normal_start (modes 0,1) and
        # stack_step (modes 2,3,5), all candidates unmasked (cand_wdl[:,0] >= 0).
        for gid in range(4):
            for j in range(5):
                kind = (gid * 5 + j) % 2
                if kind == 0:
                    modes = [0, 1]
                    cw = np.array([[0.2 + 0.05 * j, 0.5, 0.3 - 0.05 * j],
                                   [0.6, 0.2, 0.2]], dtype=np.float32)
                    policy = np.array([0.4, 0.6], dtype=np.float32)
                else:
                    modes = [2, 3, 5]
                    cw = np.array([[0.3, 0.4, 0.3],
                                   [0.55, 0.25, 0.2],
                                   [0.2, 0.5, 0.3]], dtype=np.float32)
                    policy = np.array([0.2, 0.3, 0.5], dtype=np.float32)
                nc = len(modes)
                cands = np.zeros((nc, self.L["CAND"]), dtype=np.float32)
                for k, m in enumerate(modes):
                    cands[k, m] = 1.0
                    cands[k, self.L["CAND"] - 1] = 0.1 * (k + 1)
                result = [+1, -1, 0][gid % 3]
                t_ms = [0, 10000, 40000, 70000, 80000][j]
                recs.append(dict(
                    n_cands=nc, chosen=0,
                    flags=az_data.FLAG_LABEL_VALID | az_data.FLAG_HAS_CAND_WDL,
                    t_ms=t_ms, decision=j, game_id=gid, result=result,
                    aux=np.array([0.0, 0.0, 0.0], dtype=np.float32),
                    state=_state(1000 + gid * 17 + j, self.L["STATE"]),
                    cands=cands, policy=policy, cand_wdl=cw.astype(np.float32)))
        write_v2_azd(path, recs, self.L)
        return recs

    def test_train_and_eval_wdl_horizon_end_to_end(self):
        with tempfile.TemporaryDirectory() as td:
            traj_dir = os.path.join(td, "traj")
            fork_dir = os.path.join(td, "fork")
            os.makedirs(traj_dir)
            os.makedirs(fork_dir)
            traj_path = os.path.join(traj_dir, "traj.azd")
            fork_path = os.path.join(fork_dir, "fork.azd")
            self._write_traj(traj_path)
            self._write_fork(fork_path)

            # ---- az_train --wdl-horizon-ms 0 matches legacy behavior ----------------
            legacy_kw = [
                "--data", traj_path, "--device", "cpu", "--layout", self.layout_path,
                "--variant", "conv1d", "--c1", "8", "--c2", "8", "--hs", "16", "--hc", "8",
                "--hj", "8", "--steps", "2", "--batch", "4", "--seed", "3",
                "--val-mod", "2", "--val-fold", "0", "--q-weight", "0.0", "--pol-weight", "0.0",
                "--prefetch", "0", "--cache-states-mb", "0",
            ]
            out0a = os.path.join(td, "legacy_a.az")
            out0b = os.path.join(td, "legacy_b.az")
            rc, txt0a, err = self._run_capture(
                az_train.main, legacy_kw + ["--out", out0a, "--io", os.path.join(td, "a.io")])
            self.assertEqual(rc, 0, msg=err)
            rc, txt0b, err = self._run_capture(
                az_train.main, legacy_kw + ["--out", out0b, "--io", os.path.join(td, "b.io")])
            self.assertEqual(rc, 0, msg=err)
            with open(out0a, "rb") as f:
                b0a = f.read()
            with open(out0b, "rb") as f:
                b0b = f.read()
            self.assertEqual(b0a, b0b, "H=0 training is not deterministic")
            rc, txt0c, err = self._run_capture(
                az_train.main, legacy_kw + ["--wdl-horizon-ms", "0",
                                            "--out", os.path.join(td, "legacy_c.az"),
                                            "--io", os.path.join(td, "c.io")])
            self.assertEqual(rc, 0, msg=err)
            with open(os.path.join(td, "legacy_c.az"), "rb") as f:
                b0c = f.read()
            self.assertEqual(b0a, b0c, "--wdl-horizon-ms 0 differs from legacy default")
            # evaluate(): explicit legacy classes/all-valid must match the legacy call exactly.
            L = self.L
            torch.manual_seed(11)
            net_chk = az_model.AzNet(L, variant="conv1d", c1=8, c2=8, hs=16, hc=8, hj=8, naux=3)
            ds = az_data.open_dataset(traj_path, valid_only=True)
            try:
                val_idx = np.where((ds.game_id % 2) == 0)[0]
                m_legacy = az_train.evaluate(net_chk, ds, val_idx, batch_size=4,
                                             device=torch.device("cpu"), state_only=True)
                c0, v0 = az_train.compute_horizon_targets(ds, 0)
                m_explicit = az_train.evaluate(net_chk, ds, val_idx, batch_size=4,
                                               device=torch.device("cpu"), state_only=True,
                                               cls_h=c0, v_valid_h=v0)
                for k in ("val_v_ce", "val_v_brier", "val_loss_auc", "val_win_auc",
                          "val_died20_auc"):
                    a, b = m_legacy.get(k), m_explicit.get(k)
                    if a is None or (isinstance(a, float) and math.isnan(a)):
                        self.assertTrue(b is None or (isinstance(b, float) and math.isnan(b)), k)
                    else:
                        self.assertAlmostEqual(a, b, places=7, msg=k)
            finally:
                ds.close()

            # ---- state-only V with WDL_H=25000 -> v_h.az ----------------------------
            v_path = os.path.join(td, "v_h.az")
            rc, txt_v, err = self._run_capture(az_train.main, [
                "--data", traj_path, "--out", v_path, "--io", os.path.join(td, "v.io"),
                "--device", "cpu", "--layout", self.layout_path,
                "--variant", "conv1d", "--c1", "8", "--c2", "8", "--hs", "16", "--hc", "8",
                "--hj", "8", "--steps", "3", "--batch", "4", "--seed", "5",
                "--val-mod", "2", "--val-fold", "0", "--q-weight", "0.0", "--pol-weight", "0.0",
                "--wdl-horizon-ms", "25000", "--prefetch", "0", "--cache-states-mb", "0",
            ])
            self.assertEqual(rc, 0, msg=err)
            self.assertIn("WDL_H horizon_ms=25000", txt_v)
            self.assertIn("v_valid", txt_v)
            self.assertIn("val_win_auc=", txt_v)
            self.assertTrue(os.path.exists(v_path))

            # ---- frozen-V fork Q with --pol-weight 0.0 -> fork_h.az -----------------
            fork_az = os.path.join(td, "fork_h.az")
            rc, txt_f, err = self._run_capture(az_train.main, [
                "--data", fork_path, "--out", fork_az, "--io", os.path.join(td, "f.io"),
                "--device", "cpu", "--layout", self.layout_path,
                "--variant", "conv1d", "--c1", "8", "--c2", "8", "--hs", "16", "--hc", "8",
                "--hj", "8", "--steps", "4", "--batch", "8", "--seed", "7",
                "--val-mod", "2", "--val-fold", "0", "--init-az", v_path, "--freeze-v",
                "--q-weight", "1.0", "--pol-weight", "0.0", "--wdl-horizon-ms", "25000",
                "--prefetch", "0", "--cache-states-mb", "0",
            ])
            self.assertEqual(rc, 0, msg=err)
            self.assertIn("freeze_v enabled", txt_f)
            self.assertTrue(os.path.exists(fork_az))

            # Exported .az files load cleanly via load_az_weights (verified export roundtrip).
            for pth in (v_path, fork_az):
                n = az_model.AzNet(L, variant="conv1d", c1=8, c2=8, hs=16, hc=8, hj=8, naux=3)
                az_train.load_az_weights(n, pth)

            # ---- az_eval --wdl-horizon-ms 25000 on both data sets -------------------
            tr_json = os.path.join(td, "traj_eval.json")
            rc, tr_txt, err = self._run_capture(az_eval.main, [
                "--model", v_path, "--data", traj_path, "--layout", self.layout_path,
                "--device", "cpu", "--all-records", "--wdl-horizon-ms", "25000",
                "--out", tr_json,
            ])
            self.assertEqual(rc, 0, msg=err)
            with open(tr_json) as f:
                tr_rep = json.load(f)
            self.assertEqual(int(tr_rep["config"]["wdl_horizon_ms"]), 25000)
            # 24 trajectory records, 2 time-cap draw records at dt < 25s are censored.
            self.assertEqual(tr_rep["dataset"]["n_eval"], 24)
            self.assertEqual(tr_rep["dataset"]["n_eval_valid"], 22)
            self.assertEqual(tr_rep["state"]["overall"]["n"], 22)
            self.assertIsNone(tr_rep.get("fork_lift"))
            for key in ("wdl_ce", "wdl_brier"):
                self.assertTrue(math.isfinite(float(tr_rep["state"]["overall"][key])))
            self.assertIsNotNone(tr_rep["state"]["overall"]["roc_auc_loss"])
            self.assertIsNotNone(tr_rep["state"]["overall"]["roc_auc_win"])
            for key in ("wdl_ce", "wdl_brier"):
                self.assertTrue(math.isfinite(float(tr_rep["baselines"]["constant"][key])))
                self.assertTrue(math.isfinite(float(tr_rep["baselines"]["heuristic"][key])))
            self.assertIn("kill_H/alive_H/die_H", tr_txt)

            fk_json = os.path.join(td, "fork_eval.json")
            rc, fk_txt, err = self._run_capture(az_eval.main, [
                "--model", fork_az, "--data", fork_path, "--layout", self.layout_path,
                "--device", "cpu", "--all-records", "--wdl-horizon-ms", "25000",
                "--lambda-val", "3.0", "--out", fk_json,
            ])
            self.assertEqual(rc, 0, msg=err)
            self.assertIn("7) Held-out fork Q calibration & unbiased policy lift", fk_txt)
            with open(fk_json) as f:
                fk_rep = json.load(f)
            fl = fk_rep.get("fork_lift")
            self.assertIsInstance(fl, dict)
            for key in ("q_ce", "v_only_ce", "const_ce", "delta_q_vs_v", "delta_q_vs_const"):
                self.assertIsNotNone(fl.get(key), key)
                self.assertTrue(math.isfinite(float(fl[key])), key)
            self.assertEqual(fl["n_rows"], 2 * 10 + 3 * 10)  # 50 unmasked fork rows
            # Normal_start / stack_step groups + calibration bins are populated and finite.
            ns = fl["normal_start"]
            self.assertEqual(ns["n"], 10)
            for key in ("always_Normal", "always_StartStack"):
                self.assertTrue(math.isfinite(float(ns[key])), key)
            self.assertTrue(math.isfinite(float(ns["net_argmax"]["mean_S_emp"])))
            self.assertTrue(0.0 <= float(ns["net_argmax"]["start_rate"]) <= 1.0)
            self.assertEqual(len(ns["threshold_sweep"]), 7)
            for sw in ns["threshold_sweep"]:
                self.assertTrue(math.isfinite(float(sw["start_rate"])))
                self.assertTrue(math.isfinite(float(sw["mean_S_emp"])))
                if sw["mean_d_emp_taken"] is not None:
                    self.assertTrue(math.isfinite(float(sw["mean_d_emp_taken"])))
            self.assertGreaterEqual(len(ns["calibration"]), 1)
            for b in ns["calibration"]:
                self.assertGreater(int(b["count"]), 0)
                self.assertTrue(math.isfinite(float(b["mean_pred"])))
                self.assertTrue(math.isfinite(float(b["mean_actual"])))
            ss = fl["stack_step"]
            self.assertEqual(ss["n"], 10)
            for key in ("always_Stack", "always_Fire", "always_Abort"):
                self.assertTrue(math.isfinite(float(ss[key])), key)
            sa = ss["net_argmax"]
            self.assertTrue(math.isfinite(float(sa["mean_S_emp"])))
            for key in ("stack_pct", "fire_pct", "abort_pct"):
                self.assertTrue(math.isfinite(float(sa[key])), key)
            for pair_key, rate_key in (("fire_stack", "fire_rate"),
                                       ("abort_stack", "abort_rate")):
                pr = ss[pair_key]
                self.assertTrue(math.isfinite(float(pr["net_argmax_mean_S_emp"])), pair_key)
                self.assertTrue(math.isfinite(float(pr[rate_key])), pair_key)
                self.assertTrue(math.isfinite(float(pr["always_Stack"])), pair_key)
                self.assertGreaterEqual(len(pr["calibration"]), 1)
                for b in pr["calibration"]:
                    self.assertGreater(int(b["count"]), 0)
                    self.assertTrue(math.isfinite(float(b["mean_pred"])))
                    self.assertTrue(math.isfinite(float(b["mean_actual"])))
            self.assertIn("normal_start", fk_txt)
            self.assertIn("stack_step", fk_txt)
            self.assertIn("Fire-Stack", fk_txt)
            self.assertIn("Abort-Stack", fk_txt)


if __name__ == "__main__":
    unittest.main(verbosity=2)
