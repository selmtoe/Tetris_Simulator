#!/usr/bin/env python3
"""CPU-only end-to-end integration test for the Phase-2A AZ training pipeline.

Run:
  py -3.11 train/test_phase2_e2e.py
  py -3.11 -m unittest train/test_phase2_e2e.py -v

What it covers:
  1. test_phase2a_stage1_and_stage2_roundtrip
     - writes synthetic v2 `.azd` shards: p1/ (20 trajectory games) and fork/ (20 modefork-like
       games with NormalStart, StackStep and Pc fork records, soft cand_wdl + Boltzmann policy,
       and masked non-fork rows set to -1.0);
     - trains a V-only Phase-1 model (v1.az);
     - Stage 1: frozen-V fork-head training from v1.az, checks the V branch is bit-exact frozen
       (max abs diff == 0.0), q/pol changed, and val_fork_q_ce decreased;
     - Stage 2: unfrozen joint fine-tune initialized from v2a_stage1.pt with --fork-batch-frac;
     - az_eval on the exported Stage-2 model reports finite fork_soft_ce / fork_pearson_r /
       fork_top1_agreement.
  2. test_gate_sh_syntax_and_dry_run
     - bash -n on runs/az/gate.sh and runs/az/train_phase2a.sh (when bash can run);
     - runs/az/train_phase2a.sh --dry-run ... prints the required commands;
     - static checks for the new chooser env logging and the Phase-2A script flags;
     - a small paired gate_stats roundtrip (PASS_STRONG exit 0, FAIL exit 1).
"""
import contextlib
import io
import json
import math
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import unittest

import numpy as np
import torch

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
if HERE not in sys.path:
    sys.path.insert(0, HERE)
RUNS_AZ = os.path.join(ROOT, "runs", "az")
if RUNS_AZ not in sys.path:
    sys.path.insert(0, RUNS_AZ)

import az_data
import az_eval
import az_model
import az_train
import gate_stats

LAYOUT = az_model.load_layout()
STATE = int(LAYOUT["STATE"])
CAND = int(LAYOUT["CAND"])
N_AUX = 3
SIDE = int(LAYOUT["SIDE"])
REST_OFF = 2 * SIDE  # 716 in layout v5: state rest block fed directly into the state Linear
MODE_OFF = 745      # Tools.mode one-hot (Normal=0, Stack=1, Ren=2)

FLAG_LABEL_VALID = az_data.FLAG_LABEL_VALID
FLAG_CENSORED_20S = az_data.FLAG_CENSORED_20S
FLAG_CENSORED_30S = az_data.FLAG_CENSORED_30S
FLAG_HAS_CAND_WDL = az_data.FLAG_HAS_CAND_WDL
FLAG_OPP_SIDE = az_data.FLAG_OPP_SIDE

# CandMode: Normal=0, StartStack=1, Stack=2, Fire=3, Ren=4, Abort=5, Pc=6
BASE_Q = {0: 0.35, 1: 0.15, 2: 0.25, 3: 0.55, 5: -0.35, 6: 0.85}
FORK_SPECS = {
    # name: (candidate modes, indices of forked candidates)
    "NormalStart": ([0, 1, 0, 0], [0, 1]),
    "StackStep": ([2, 3, 5, 2], [0, 1, 2]),
    "Pc": ([0, 1, 6, 0], [0, 1, 2]),
}


def _write_v2_file(path, records, encode_version=None, state_size=None, cand_size=None, n_aux=N_AUX):
    """Write an independent v2 `.azd` file from an iterable of record dicts."""
    if encode_version is None:
        encode_version = int(LAYOUT["ENCODE_VERSION"])
    if state_size is None:
        state_size = STATE
    if cand_size is None:
        cand_size = CAND
    parent = os.path.dirname(os.path.abspath(path))
    if parent:
        os.makedirs(parent, exist_ok=True)
    with open(path, "wb") as f:
        f.write(struct.pack("<4s6I", b"V3AD", 2, encode_version, state_size, cand_size, n_aux, 0))
        for r in records:
            nc = int(r["n_cands"])
            chosen = int(r["chosen"])
            flags = int(r["flags"])
            f.write(struct.pack("<6Ii", nc, chosen, flags, int(r["t_ms"]), int(r["decision"]),
                                int(r["game_id"]), int(r["result"])))
            f.write(np.asarray(r["aux"], dtype="<f4").reshape(n_aux).tobytes())
            f.write(np.asarray(r["state"], dtype="<f4").reshape(state_size).tobytes())
            f.write(np.asarray(r["cands"], dtype="<f4").reshape(nc, cand_size).tobytes())
            f.write(np.asarray(r["policy"], dtype="<f4").reshape(nc).tobytes())
            if flags & FLAG_HAS_CAND_WDL:
                f.write(np.asarray(r["cand_wdl"], dtype="<f4").reshape(nc, 3).tobytes())
    return path


def _softmax(x):
    x = np.asarray(x, dtype=np.float64)
    m = np.max(x)
    e = np.exp(x - m)
    return e / np.sum(e)


def _make_p1_record(rng, gid, r):
    """One synthetic Phase-1 trajectory record (learnable V signal + chosen-row trajectory)."""
    outcome = (1, -1, 0)[gid % 3]
    state = np.zeros((STATE,), dtype=np.float32)
    # outcome signal in the state rest block (directly visible to the state Linear)
    state[REST_OFF + 0] = 2.0 * outcome
    state[REST_OFF + 1] = 1.0 if outcome == 0 else 0.0
    state[REST_OFF + 2] = 1.0 if outcome > 0 else 0.0
    state[REST_OFF + 3] = 1.0 if outcome < 0 else 0.0
    state[REST_OFF + 4] = float(0.5 * math.sin(0.7 * gid + 0.3 * r))
    state[MODE_OFF + (r % 3)] = 1.0
    aux = np.array([1.0 if outcome < 0 else 0.0, 5.0 * outcome, 10.0 * outcome], dtype=np.float32)
    flags = FLAG_LABEL_VALID
    if r % 11 == 0:
        flags |= FLAG_CENSORED_20S
    if r % 13 == 0:
        flags |= FLAG_CENSORED_30S
    base = dict(flags=flags, t_ms=gid * 100000 + r * 1000, decision=r, game_id=gid,
                result=outcome, aux=aux, state=state)
    if r % 6 == 0:
        return dict(base, n_cands=0, chosen=0xFFFFFFFF, cands=np.zeros((0, CAND), np.float32),
                    policy=np.zeros((0,), np.float32))
    nc = 3 + (r % 2)
    qualities = rng.uniform(-1.0, 1.0, size=nc).astype(np.float32)
    cands = np.zeros((nc, CAND), dtype=np.float32)
    for j in range(nc):
        mode = (j + r) % 7
        cands[j, mode] = 1.0
        cands[j, 15] = float((j + r) % 5) / 10.0
        cands[j, CAND - 2] = 0.5 * qualities[j]
        cands[j, CAND - 1] = 2.0 * qualities[j]
    policy = _softmax(qualities / 0.5).astype(np.float32)
    chosen = int(np.argmax(qualities))
    return dict(base, n_cands=nc, chosen=chosen, cands=cands, policy=policy)


def _make_fork_record(rng, gid, r, kind):
    """One synthetic modefork-like fork record (NormalStart / StackStep / Pc)."""
    modes, forked = FORK_SPECS[kind]
    nc = len(modes)
    mode = 0 if kind in ("NormalStart", "Pc") else 1
    state = np.zeros((STATE,), dtype=np.float32)
    state[REST_OFF + 4] = float(0.3 * math.sin(0.5 * gid + 0.2 * r))
    state[REST_OFF + 5] = float((gid % 7) - 3) / 10.0
    state[MODE_OFF + mode] = 1.0
    aux = np.zeros((N_AUX,), dtype=np.float32)
    flags = FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL
    if (gid + r) % 2 == 1:
        flags |= FLAG_OPP_SIDE
    shift = float(rng.normal(0.0, 0.18))
    q = np.zeros((nc,), dtype=np.float32)
    cands = np.zeros((nc, CAND), dtype=np.float32)
    for j, mode_j in enumerate(modes):
        qj = float(np.clip(BASE_Q[mode_j] + shift + rng.normal(0.0, 0.06), -1.0, 1.0))
        q[j] = qj
        cands[j, mode_j] = 1.0
        cands[j, 15] = float((gid + r + j) % 5) / 10.0
        cands[j, 285] = qj
        cands[j, CAND - 2] = 1.5 * qj
        cands[j, CAND - 1] = 2.5 * qj
    # soft WDL targets: pW rises and pL falls with candidate quality q; keep a little smoothing
    cand_wdl = np.full((nc, 3), -1.0, dtype=np.float32)
    p_fork = np.zeros((len(forked), 3), dtype=np.float64)
    for k, ci in enumerate(forked):
        logits = np.array([2.2 * q[ci], 0.15 * rng.normal(), -2.2 * q[ci]], dtype=np.float64)
        p = 0.95 * _softmax(logits) + 0.05 / 3.0
        p = p / p.sum()
        p_fork[k] = p
        cand_wdl[ci] = p.astype(np.float32)
    # Boltzmann policy over the forked candidates only; non-fork rows stay masked (-1.0)
    scores = p_fork[:, 0] - 1.0 * p_fork[:, 2]
    e = np.exp((scores - np.max(scores)) / 0.25)
    pol_fork = e / e.sum()
    policy = np.full((nc,), -1.0, dtype=np.float32)
    for k, ci in enumerate(forked):
        policy[ci] = float(pol_fork[k])
    chosen = int(forked[int(np.argmax(scores))])
    return dict(n_cands=nc, chosen=chosen, flags=flags, t_ms=gid * 100000 + r * 1000,
                decision=r, game_id=gid, result=0, aux=aux, state=state, cands=cands,
                policy=policy, cand_wdl=cand_wdl)


def _write_synthetic_dirs(base_dir, p1_games=20, fork_games=20, p1_records=8, fork_records=8,
                          num_shards=4):
    """Write p1/ (trajectory games) and fork/ (modefork-like games) v2 `.azd` directories."""
    p1_dir = os.path.join(base_dir, "p1")
    fork_dir = os.path.join(base_dir, "fork")
    os.makedirs(p1_dir, exist_ok=True)
    os.makedirs(fork_dir, exist_ok=True)
    rng = np.random.default_rng(20261218)
    p1_paths, fork_paths = [], []
    kinds = list(FORK_SPECS.keys())
    for shard in range(num_shards):
        p1_path = os.path.join(p1_dir, f"shard_{shard:02d}.azd")
        recs = []
        for gid in range(shard, p1_games, num_shards):
            for r in range(p1_records):
                recs.append(_make_p1_record(rng, gid, r))
        _write_v2_file(p1_path, recs)
        p1_paths.append(p1_path)

        fork_path = os.path.join(fork_dir, f"shard_{shard:02d}.azd")
        frecs = []
        for g in range(shard, fork_games, num_shards):
            gid = 1000 + g
            for r in range(fork_records):
                kind = kinds[(r + g) % len(kinds)]
                frecs.append(_make_fork_record(rng, gid, r, kind))
        _write_v2_file(fork_path, frecs)
        fork_paths.append(fork_path)
    return p1_dir, fork_dir, p1_paths, fork_paths


_METRIC_RE = re.compile(r"(\w+)=([-+]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?|nan)")


def _parse_metrics(text):
    return {k: float(v) for k, v in _METRIC_RE.findall(text)}


def _load_net_az(path):
    net = az_eval.load_vnet_az(path, LAYOUT)
    net.eval()
    return net


class TestPhase2AE2E(unittest.TestCase):
    def test_phase2a_stage1_and_stage2_roundtrip(self):
        t_start = time.perf_counter()
        with tempfile.TemporaryDirectory() as td:
            p1_dir, fork_dir, p1_paths, fork_paths = _write_synthetic_dirs(td)

            # sanity: both synthetic datasets parse, fork data has all three fork kinds and masking
            with az_data.open_dataset(p1_dir, valid_only=True) as ds_p1:
                p1_n = len(ds_p1)
                p1_games = int(np.unique(ds_p1.game_id).size)
                self.assertEqual(p1_games, 20)
            with az_data.open_dataset(fork_dir, valid_only=True) as ds_fork:
                fork_n = len(ds_fork)
                self.assertEqual(int(np.unique(ds_fork.game_id).size), 20)
                flags = ds_fork.flags.astype(np.uint64)
                self.assertTrue(bool(np.all((flags & FLAG_HAS_CAND_WDL) != 0)))
                idx = np.arange(fork_n, dtype=np.int64)
                b = ds_fork.fetch_batch(idx)
                cw = b["cand_wdl"]
                pol = b["policy"]
                # masked rows are exactly -1.0 in both policy and cand_wdl
                self.assertTrue(bool(np.all(pol[pol < 0.0] == -1.0)))
                self.assertTrue(bool(np.all(cw[cw[:, 0] < 0.0] == -1.0)))
                # classify records by the modes present among the forked candidates
                mode_counts = {}
                owner = b["owner"]
                nc = ds_fork.n_cands.astype(np.int64)
                row = 0
                for i in range(fork_n):
                    n = int(nc[i])
                    sl = slice(row, row + n)
                    modes = set()
                    for j in range(n):
                        if cw[row + j, 0] >= 0.0:
                            modes.add(int(np.argmax(b["cands"][row + j, :7])))
                    if modes == {0, 1}:
                        kind = "NormalStart"
                    elif modes == {2, 3, 5}:
                        kind = "StackStep"
                    elif modes == {0, 1, 6}:
                        kind = "Pc"
                    else:
                        kind = "other"
                    mode_counts[kind] = mode_counts.get(kind, 0) + 1
                    row += n
                self.assertEqual(mode_counts.get("other", 0), 0, mode_counts)
                self.assertGreater(mode_counts.get("NormalStart", 0), 0, mode_counts)
                self.assertGreater(mode_counts.get("StackStep", 0), 0, mode_counts)
                self.assertGreater(mode_counts.get("Pc", 0), 0, mode_counts)
                fork_kind_counts = mode_counts
            print(f"[e2e] synthetic data: p1 records={p1_n} (20 games), fork records={fork_n} "
                  f"(20 games; kinds={fork_kind_counts})")

            # ---- Step 1: V-only Phase-1 model on p1/ --------------------------------
            v1_az = os.path.join(td, "v1.az")
            out1 = io.StringIO()
            with contextlib.redirect_stdout(out1):
                az_train.main([
                    "--data", p1_dir, "--out", v1_az,
                    "--epochs", "2", "--val-mod", "5",
                    "--q-weight", "0", "--pol-weight", "0", "--device", "cpu",
                ])
            s1 = out1.getvalue()
            self.assertTrue(os.path.exists(v1_az))
            v1_val_lines = [ln for ln in s1.splitlines() if ln.startswith("val ")]
            print(f"[e2e] Step1 V-only v1.az exported; last val line: {v1_val_lines[-1]}")

            # ---- Step 2: Phase-2A Stage 1 (frozen-V fork-head warmup) ---------------
            v2a_s1_az = os.path.join(td, "v2a_s1.az")
            v2a_s1_pt = os.path.join(td, "v2a_s1.pt")
            out2 = io.StringIO()
            with contextlib.redirect_stdout(out2):
                az_train.main([
                    "--data", fork_dir, "--init-az", v1_az,
                    "--freeze-v", "--q-fork-only", "--pol-fork-only",
                    "--q-weight", "1.0", "--pol-weight", "0.5",
                    "--epochs", "4", "--val-mod", "5", "--device", "cpu",
                    "--out", v2a_s1_az, "--save-ckpt", v2a_s1_pt,
                ])
            s2 = out2.getvalue()
            self.assertTrue(os.path.exists(v2a_s1_az))
            self.assertTrue(os.path.exists(v2a_s1_pt))
            self.assertIn("freeze_v enabled", s2)
            self.assertIn("initialized weights from az file", s2)

            init_metrics = None
            epoch_metrics = {}
            best_epochs = []
            for line in s2.splitlines():
                if line.startswith("val init:"):
                    init_metrics = _parse_metrics(line)
                elif line.startswith("val epoch "):
                    m = re.match(r"val epoch (\d+): (.*)", line)
                    if m:
                        epoch_metrics[int(m.group(1))] = _parse_metrics(m.group(2))
                elif line.startswith("best epoch "):
                    m = re.match(r"best epoch (\d+) ", line)
                    if m:
                        best_epochs.append(int(m.group(1)))
            self.assertIsNotNone(init_metrics, s2)
            self.assertTrue(epoch_metrics, s2)
            self.assertTrue(best_epochs, s2)
            best_epoch = best_epochs[-1]
            self.assertIn(best_epoch, epoch_metrics, s2)
            init_q = float(init_metrics["val_fork_q_ce"])
            best_q = float(epoch_metrics[best_epoch]["val_fork_q_ce"])
            self.assertTrue(math.isfinite(init_q) and math.isfinite(best_q))
            self.assertLess(best_q, init_q, f"val_fork_q_ce did not decrease:\n{s2}")

            # V branch must be bit-exactly frozen: weights and forward outputs identical
            net_v1 = _load_net_az(v1_az)
            net_s1 = _load_net_az(v2a_s1_az)
            sd1 = net_v1.state_dict()
            sd2 = net_s1.state_dict()
            self.assertEqual(set(sd1.keys()), set(sd2.keys()))
            frozen_prefixes = ("convs.", "state.", "v_wdl.", "v_aux.")
            frozen_keys = [k for k in sd1 if k.startswith(frozen_prefixes)]
            self.assertGreater(len(frozen_keys), 0)
            for k in frozen_keys:
                self.assertTrue(torch.equal(sd1[k], sd2[k]), f"frozen weight changed: {k}")

            with az_data.open_dataset(fork_dir, valid_only=True) as ds_fork:
                idx = np.arange(len(ds_fork), dtype=np.int64)
                batch = ds_fork.fetch_batch(idx)
            st = torch.from_numpy(np.ascontiguousarray(batch["state"], dtype=np.float32))
            ca = torch.from_numpy(np.ascontiguousarray(batch["cands"], dtype=np.float32))
            owner = torch.from_numpy(np.ascontiguousarray(batch["owner"], dtype=np.int64))
            with torch.no_grad():
                _, v1_wdl, v1_aux = net_v1.eval_state(st)
                _, s1_wdl, s1_aux = net_s1.eval_state(st)
                _, _, q1, pol1 = net_v1(st, ca, owner)
                _, _, q2, pol2 = net_s1(st, ca, owner)
            max_dv_wdl = float((v1_wdl - s1_wdl).abs().max())
            max_dv_aux = float((v1_aux - s1_aux).abs().max())
            max_dq = float((q1 - q2).abs().max())
            max_dpol = float((pol1 - pol2).abs().max())
            self.assertEqual(max_dv_wdl, 0.0, "V wdl branch changed during frozen-V Stage 1")
            self.assertEqual(max_dv_aux, 0.0, "V aux branch changed during frozen-V Stage 1")
            self.assertGreater(max_dq, 0.0, "Q branch did not change during Stage 1")
            self.assertGreater(max_dpol, 0.0, "policy branch did not change during Stage 1")
            print(f"[e2e] Stage1 val_fork_q_ce: init={init_q:.6f} best(epoch {best_epoch})={best_q:.6f} "
                  f"(delta={best_q - init_q:+.6f})")
            print(f"[e2e] Stage1 frozen-V max|d_v_wdl|={max_dv_wdl} max|d_v_aux|={max_dv_aux}; "
                  f"changed: max|d_q_wdl|={max_dq:.6f} max|d_pol|={max_dpol:.6f}")

            # ---- Step 3: Phase-2A Stage 2 (unfrozen joint fine-tune) ----------------
            v2a_s2_az = os.path.join(td, "v2a_s2.az")
            out3 = io.StringIO()
            with contextlib.redirect_stdout(out3):
                az_train.main([
                    "--data", p1_dir, fork_dir,
                    "--init-ckpt", v2a_s1_pt,
                    "--q-fork-only", "--pol-fork-only",
                    "--fork-batch-frac", "0.5",
                    "--epochs", "2", "--val-mod", "5", "--device", "cpu",
                    "--out", v2a_s2_az,
                ])
            s3 = out3.getvalue()
            self.assertTrue(os.path.exists(v2a_s2_az))
            self.assertIn("initialized weights from checkpoint", s3)
            self.assertIn("fork_batch_frac 0.500 mode mix", s3)

            report_json = os.path.join(td, "eval_stage2_fork.json")
            out4 = io.StringIO()
            with contextlib.redirect_stdout(out4):
                rc = az_eval.main([
                    "--model", v2a_s2_az,
                    "--data", fork_dir,
                    "--val-mod", "5",
                    "--device", "cpu",
                    "--out", report_json,
                ])
            eval_stdout = out4.getvalue()
            self.assertEqual(rc, 0, f"az_eval failed rc={rc}:\n{eval_stdout}")
            self.assertTrue(os.path.exists(report_json))
            with open(report_json, "r") as f:
                report = json.load(f)
            cand = report["candidates"]
            self.assertGreater(report["dataset"]["n_eval"], 0)
            self.assertGreater(cand["fork_soft_ce_rows"], 0)
            self.assertGreater(cand["fork_top1_positions"], 0)
            for key in ("fork_soft_ce", "fork_pearson_r", "fork_top1_agreement"):
                val = cand.get(key)
                self.assertIsNotNone(val, f"{key} is None in az_eval report")
                self.assertTrue(math.isfinite(float(val)), f"{key} is not finite: {val}")
            print(f"[e2e] Stage2 az_eval rc={rc} n_eval={report['dataset']['n_eval']} "
                  f"fork_soft_ce={cand['fork_soft_ce']:.6f} fork_pearson_r={cand['fork_pearson_r']:.6f} "
                  f"fork_top1_agreement={cand['fork_top1_agreement']:.6f}")
            elapsed = time.perf_counter() - t_start
            print(f"[e2e] test_phase2a_stage1_and_stage2_roundtrip elapsed={elapsed:.2f}s")
            self.assertLess(elapsed, 15.0, f"Phase-2A e2e test took {elapsed:.2f}s (limit 15s)")

    # ------------------------------------------------------------------------------------------------
    def _bash_candidates(self):
        cands = []
        w = shutil.which("bash")
        if w:
            cands.append([w])
        for p in (r"C:\Program Files\Git\bin\bash.exe", r"C:\Program Files\Git\usr\bin\bash.exe"):
            if os.path.exists(p) and [p] not in cands:
                cands.append([p])
        return cands

    def test_gate_sh_syntax_and_dry_run(self):
        gate_sh = os.path.join(ROOT, "runs", "az", "gate.sh")
        p2a_sh = os.path.join(ROOT, "runs", "az", "train_phase2a.sh")
        for path in (gate_sh, p2a_sh):
            with open(path, "r", encoding="utf-8") as f:
                text = f.read()
            self.assertTrue(text.startswith("#!/usr/bin/env bash\n"), path)
            self.assertNotIn("\r\n", text, path)
            self.assertIn("set -u", text, path)

        with open(gate_sh, "r", encoding="utf-8") as f:
            gate_text = f.read()
        # W3 chooser env logging and defensive baseline unset
        self.assertIn("V3_VNET_SCOPE", gate_text)
        self.assertIn("V3_VNET_WAIT", gate_text)
        self.assertIn("V3_VNET_POL_W", gate_text)
        self.assertIn("V3_VNET_MAX_DLOSS", gate_text)
        self.assertIn("scope=${V3_VNET_SCOPE:-all} wait=${V3_VNET_WAIT:-0} "
                      "pol_w=${V3_VNET_POL_W:-0} max_dloss=${V3_VNET_MAX_DLOSS:-0.02}", gate_text)
        self.assertIn("unset V3_VNET V3_VNET_SCOPE V3_VNET_WAIT V3_VNET_POL_W "
                      "V3_VNET_MAX_DLOSS V3_VNET_LAMBDA V3_VNET_EPS", gate_text)
        self.assertIn("gate_meta.txt", gate_text)
        for key in ("ME=%s", "GATE_OPP=%s", "WEIGHTS=%s", "BASE_VNET=%s",
                    "SEED0=%s", "GAMES=%s", "NODES=%s"):
            self.assertIn(key, gate_text)

        with open(p2a_sh, "r", encoding="utf-8") as f:
            p2a_text = f.read()
        for token in ("--help", "--dry-run", "--init-az", "--fork-data", "--out-dir",
                      "--p1-data", "--arch-flags", "--stage1-epochs", "--stage1-lr",
                      "--stage1-batch", "--stage2-epochs", "--stage2-lr", "--stage2-batch",
                      "--fork-batch-frac", "--pol-weight", "--q-weight", "--dq-reg",
                      "--dropout", "--val-mod", "--seed", "--device",
                      "--freeze-v", "--q-fork-only", "--pol-fork-only", "--init-ckpt",
                      "--state-only", "V3_VNET_SCOPE=mode", "azcheck"):
            self.assertIn(token, p2a_text, f"train_phase2a.sh missing {token!r}")

        # ---- bash -n and --dry-run (skip execution only when the MSYS runtime cannot start) ----------
        candidates = self._bash_candidates()
        working_bash = None
        notes = []
        for cmd in candidates:
            try:
                p = subprocess.run(cmd + ["-n", gate_sh], capture_output=True, text=True, timeout=30)
            except Exception as e:
                notes.append(f"{cmd[0]}: launch error {e}")
                continue
            if p.returncode == 0:
                working_bash = cmd
                break
            combined = (p.stdout or "") + (p.stderr or "")
            notes.append(f"{cmd[0]}: exit {p.returncode}: {combined.strip()[:300]}")
        if working_bash is not None:
            for path in (gate_sh, p2a_sh):
                p = subprocess.run(working_bash + ["-n", path], capture_output=True, text=True, timeout=30)
                self.assertEqual(p.returncode, 0,
                                 msg=f"bash -n {path} failed:\n{p.stdout}\n{p.stderr}")
            p = subprocess.run(
                working_bash + [p2a_sh, "--dry-run", "--init-az", "foo.az",
                                "--fork-data", "bar", "--out-dir", "baz"],
                cwd=ROOT, capture_output=True, text=True, timeout=30,
            )
            self.assertEqual(p.returncode, 0,
                             msg=f"--dry-run failed:\n{p.stdout}\n{p.stderr}")
            dry = (p.stdout or "") + (p.stderr or "")
            for token in ("--freeze-v", "--q-fork-only", "--pol-fork-only", "V3_VNET_SCOPE=mode"):
                self.assertIn(token, dry, f"--dry-run output missing {token!r}:\n{dry}")
            print("[e2e] bash -n gate.sh/train_phase2a.sh and train_phase2a.sh --dry-run passed.")
            print("[e2e] dry-run output:")
            print(dry)
        else:
            msys_env = any(("NtCreateDirectoryObject" in n or "msys-" in n or "fatal error" in n)
                           for n in notes)
            self.assertTrue(msys_env or not candidates,
                            "bash failed for a reason other than the MSYS sandbox runtime: " + "; ".join(notes))
            print("[e2e] bash -n / --dry-run execution unavailable in this Windows sandbox "
                  "(MSYS runtime cannot create its named objects: "
                  + ("; ".join(notes)[:200] if notes else "bash not on PATH") + ").")
            print("[e2e] static syntax/flag checks for gate.sh and train_phase2a.sh passed; "
                  "dry-run token checks passed statically.")

        # ---- paired gate_stats pipeline roundtrip ------------------------------------------------
        with tempfile.TemporaryDirectory() as td:
            base = os.path.join(td, "base_games.csv")
            cand = os.path.join(td, "cand_games.csv")
            stats_json = os.path.join(td, "stats.json")
            with open(base, "w") as f:
                for i in range(12):
                    res = -1 if i < 6 else 1
                    f.write(f"{1000 + i},{i % 2},{res},0,0,0,0,0,60000,0,0,0,0\n")
            with open(cand, "w") as f:
                for i in range(12):
                    f.write(f"{1000 + i},{i % 2},1,0,0,0,0,0,60000,0,0,0,0\n")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                rc_pass = gate_stats.main([base, cand, "--json", stats_json])
            self.assertEqual(rc_pass, 0, out.getvalue())
            with open(stats_json, "r") as f:
                st = json.load(f)
            self.assertEqual(st["verdict"], "PASS_STRONG")
            self.assertEqual((st["losses"]["b"], st["losses"]["c"]), (6, 0))
            self.assertLess(st["losses"]["p_one_sided_improvement"], 0.05)

            # reversed: candidate loses 6, baseline loses 0 -> FAIL exit 1
            base2 = os.path.join(td, "base2.csv")
            cand2 = os.path.join(td, "cand2.csv")
            with open(base2, "w") as f:
                for i in range(12):
                    f.write(f"{2000 + i},{i % 2},1,0,0,0,0,0,60000,0,0,0,0\n")
            with open(cand2, "w") as f:
                for i in range(12):
                    res = -1 if i < 6 else 1
                    f.write(f"{2000 + i},{i % 2},{res},0,0,0,0,0,60000,0,0,0,0\n")
            out2 = io.StringIO()
            with contextlib.redirect_stdout(out2):
                rc_fail = gate_stats.main([base2, cand2])
            self.assertEqual(rc_fail, 1, out2.getvalue())
            self.assertIn("VERDICT: FAIL", out2.getvalue())
            print(f"[e2e] gate_stats roundtrip: PASS_STRONG rc={rc_pass} "
                  f"p_one={st['losses']['p_one_sided_improvement']:.6f}; FAIL rc={rc_fail}")


if __name__ == "__main__":
    unittest.main(verbosity=2)
