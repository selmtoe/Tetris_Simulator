"""Unit and end-to-end tests for the P2 PyTorch training pipeline (CPU only).

Run with either:
  py -3.11 train/test_az_pipeline.py
  py -3.11 -m unittest train/test_az_pipeline.py -v
"""
import contextlib
import io
import os
import re
import statistics
import struct
import subprocess
import sys
import tempfile
import time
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
import az_model
import az_train

EXPECTED_LAYOUT_V5 = {
    "ENCODE_VERSION": 5, "ROWS": 24, "COLS": 10, "PLANE": 240, "COL_FEATS": 3,
    "COLSUM": 30, "SIDE": 358, "STATE": 780, "CAND": 299, "CAND_MODES": 7,
    "TOOLS": 62, "GLOBAL": 2,
}


def write_v2_file(path, records, encode_version=5, state_size=None, cand_size=None, n_aux=None,
                  reserved=0, magic=b"V3AD", format_version=2):
    """Independent v2 writer used by tests (streams an iterable of record dicts)."""
    if isinstance(records, list):
        records = iter(records)
    parent = os.path.dirname(os.path.abspath(path))
    if parent:
        os.makedirs(parent, exist_ok=True)
    first = None
    with open(path, "wb") as f:
        if state_size is None or cand_size is None or n_aux is None:
            raise ValueError("state_size/cand_size/n_aux required")
        f.write(struct.pack("<4s6I", magic, format_version, encode_version,
                            state_size, cand_size, n_aux, reserved))
        for r in records:
            nc = int(r["n_cands"])
            chosen = int(r["chosen"])
            flags = int(r["flags"])
            t_ms = int(r["t_ms"])
            decision = int(r["decision"])
            game_id = int(r["game_id"])
            result = int(r["result"])
            f.write(struct.pack("<6Ii", nc, chosen, flags, t_ms, decision, game_id, result))
            f.write(np.asarray(r["aux"], dtype="<f4").reshape(n_aux).tobytes())
            f.write(np.asarray(r["state"], dtype="<f4").reshape(state_size).tobytes())
            cands = np.asarray(r["cands"], dtype="<f4").reshape(nc, cand_size)
            f.write(cands.tobytes())
            policy = np.asarray(r["policy"], dtype="<f4").reshape(nc)
            f.write(policy.tobytes())
            if flags & az_data.FLAG_HAS_CAND_WDL:
                cw = np.asarray(r["cand_wdl"], dtype="<f4").reshape(nc, 3)
                f.write(cw.tobytes())
    return path


def _ref_fnv_hash(records, encode_version=5, state_size=None, cand_size=None, n_aux=None,
                  reserved=0, format_version=2):
    h = az_data.FNV_OFFSET

    def hv(b):
        nonlocal h
        for x in b:
            h = ((h ^ x) * az_data.FNV_PRIME) & az_data.MASK64

    for x in (format_version, encode_version, state_size, cand_size, n_aux, reserved):
        hv(struct.pack("<I", int(x)))
    for r in records:
        nc = int(r["n_cands"])
        flags = int(r["flags"])
        for x in (nc, int(r["chosen"]), flags, int(r["t_ms"]), int(r["decision"]), int(r["game_id"])):
            hv(struct.pack("<I", x))
        hv(struct.pack("<i", int(r["result"])))
        aux = np.asarray(r["aux"], dtype="<f4").reshape(n_aux)
        for x in aux:
            hv(struct.pack("<f", float(np.float32(x))))
        state_b = np.asarray(r["state"], dtype="<f4").reshape(state_size).tobytes()
        hv(state_b)
        cands_b = np.asarray(r["cands"], dtype="<f4").reshape(nc, cand_size).tobytes()
        hv(cands_b)
        for x in np.asarray(r["policy"], dtype="<f4").reshape(nc):
            hv(struct.pack("<f", float(np.float32(x))))
        if flags & az_data.FLAG_HAS_CAND_WDL:
            for x in np.asarray(r["cand_wdl"], dtype="<f4").reshape(nc, 3).ravel():
                hv(struct.pack("<f", float(np.float32(x))))
    return h


def make_synthetic_record(gid, r, state_size=780, cand_size=299, n_aux=3):
    """One learnable synthetic v5 record.

    state features encode the game result (win/draw/loss); candidate feature at the last
    cand scalar is +outcome*2 for the chosen candidate and negative for unchosen candidates,
    so both the state value head and the chosen-only Q head have a learnable signal.
    """
    rem = gid % 3
    outcome = 1 if rem == 1 else (-1 if rem == 2 else 0)
    flags = az_data.FLAG_LABEL_VALID
    if r % 11 == 1:
        flags |= az_data.FLAG_WAKE
    if r % 13 == 1:
        flags |= az_data.FLAG_FORCED
    if r % 8 == 5:
        flags |= az_data.FLAG_CENSORED_20S
    if r % 9 == 7:
        flags |= az_data.FLAG_CENSORED_30S
    state = np.zeros((state_size,), dtype=np.float32)
    # Put the synthetic outcome signal in the state tools/global tail (after both 358-value
    # side blocks), which feeds the state Linear directly without the board conv trunk.
    rest_off = 2 * 358
    state[rest_off + 0] = 2.0 * outcome
    state[rest_off + 1] = 1.0 if outcome == 0 else 0.0
    state[rest_off + 2] = 1.0 if outcome > 0 else 0.0
    state[rest_off + 3] = 1.0 if outcome < 0 else 0.0
    aux = np.array([1.0 if outcome < 0 else 0.0, 5.0 * outcome, 10.0 * outcome],
                   dtype=np.float32)[:n_aux]
    if r % 6 == 0:
        return dict(n_cands=0, chosen=0xFFFFFFFF, flags=flags, t_ms=gid * 100000 + r * 1000,
                    decision=r, game_id=gid, result=outcome, aux=aux, state=state,
                    cands=np.zeros((0, cand_size), np.float32), policy=np.zeros((0,), np.float32))
    fork = (r % 6 == 3)
    if fork:
        flags |= az_data.FLAG_HAS_CAND_WDL
    nc = 3 + (r % 3)
    chosen = 0
    cands = np.zeros((nc, cand_size), dtype=np.float32)
    qfeat = np.zeros(nc, dtype=np.float32)
    for j in range(nc):
        cands[j, (j + r) % 7] = 1.0  # first 7 floats: mode one-hot
        cands[j, 14] = 0.5 + 0.1 * j
        if j == chosen:
            q = 2.0 * outcome + 0.5
        else:
            q = -1.5 * outcome - 0.1 * (j + 1)
        qfeat[j] = q
        cands[j, cand_size - 1] = q
    mask_last = (r % 4 == 1) and nc >= 3
    valid = np.ones(nc, dtype=bool)
    if mask_last:
        valid[-1] = False
    target_logits = np.array([(1.5 if j == chosen else -0.5) + 0.5 * qfeat[j] for j in range(nc)],
                             dtype=np.float32)
    sv = target_logits[valid]
    ev = np.exp(sv - sv.max())
    pv = ev / ev.sum()
    policy = np.full(nc, -1.0, dtype=np.float32)
    policy[valid] = pv.astype(np.float32)
    rec = dict(n_cands=nc, chosen=chosen, flags=flags, t_ms=gid * 100000 + r * 1000,
               decision=r, game_id=gid, result=outcome, aux=aux, state=state,
               cands=cands, policy=policy)
    if fork:
        cw = np.full((nc, 3), -1.0, dtype=np.float32)
        if outcome > 0:
            p_ch, p_un = (0.8, 0.1, 0.1), (0.3, 0.3, 0.4)
        elif outcome < 0:
            p_ch, p_un = (0.1, 0.1, 0.8), (0.3, 0.3, 0.4)
        else:
            p_ch, p_un = (0.2, 0.6, 0.2), (0.3, 0.4, 0.3)
        for j in range(nc):
            if j == nc - 1:
                cw[j] = (-1.0, -1.0, -1.0)  # masked fork row
            else:
                cw[j] = p_ch if j == chosen else p_un
        rec["cand_wdl"] = cw
    return rec


def write_synthetic_v5_dataset(out_dir, num_games=20, records_per_game=12, num_shards=4):
    """Write `num_shards` v2 shards containing a learnable v5 synthetic dataset."""
    os.makedirs(out_dir, exist_ok=True)
    paths = []
    for shard in range(num_shards):
        path = os.path.join(out_dir, f"shard_{shard:02d}.azd")

        def gen(shard=shard):
            for gid in range(shard, num_games, num_shards):
                for r in range(records_per_game):
                    yield make_synthetic_record(gid, r)

        write_v2_file(path, gen(), encode_version=5, state_size=780, cand_size=299, n_aux=3)
        paths.append(path)
    return paths


class TestAzPipeline(unittest.TestCase):
    # 1 -----------------------------------------------------------------
    def test_v2_roundtrip_and_fnv_hash(self):
        with tempfile.TemporaryDirectory() as td:
            path = os.path.join(td, "synthetic.azd")
            state_size, cand_size, n_aux = 4, 3, 3
            recs = [
                dict(n_cands=2, chosen=1, flags=az_data.FLAG_LABEL_VALID, t_ms=100,
                     decision=2, game_id=1, result=1, aux=[0.0, 2.5, -1.0],
                     state=np.arange(state_size, dtype=np.float32) + 0.125,
                     cands=(np.arange(2 * cand_size, dtype=np.float32) * 0.5).reshape(2, cand_size),
                     policy=np.array([0.25, 0.75], np.float32)),
                dict(n_cands=0, chosen=0xFFFFFFFF, flags=az_data.FLAG_LABEL_VALID | az_data.FLAG_WAKE,
                     t_ms=200, decision=3, game_id=1, result=-1, aux=[1.0, 0.0, 4.0],
                     state=np.arange(state_size, dtype=np.float32) + 10.0,
                     cands=np.zeros((0, cand_size), np.float32),
                     policy=np.zeros((0,), np.float32)),
                dict(n_cands=3, chosen=2, flags=az_data.FLAG_LABEL_VALID | az_data.FLAG_HAS_CAND_WDL,
                     t_ms=300, decision=4, game_id=2, result=0, aux=[0.0, -1.5, 2.0],
                     state=np.arange(state_size, dtype=np.float32) + 20.0,
                     cands=(np.arange(3 * cand_size, dtype=np.float32) * 0.25).reshape(3, cand_size),
                     policy=np.array([0.2, 0.3, 0.5], np.float32),
                     cand_wdl=np.array([[0.5, 0.2, 0.3], [-1.0, -1.0, -1.0], [0.7, 0.1, 0.2]],
                                       dtype=np.float32)),
                dict(n_cands=1, chosen=0, flags=0, t_ms=400, decision=5, game_id=2, result=-1,
                     aux=[1.0, -2.0, -1.0],
                     state=np.arange(state_size, dtype=np.float32) + 30.0,
                     cands=(np.arange(cand_size, dtype=np.float32) * 1.0).reshape(1, cand_size),
                     policy=np.array([1.0], np.float32)),
            ]
            write_v2_file(path, recs, encode_version=5, state_size=state_size,
                          cand_size=cand_size, n_aux=n_aux)
            hdr, nrec, counts, h = az_data.check_file(path)
            self.assertEqual(hdr["format_version"], 2)
            self.assertEqual(hdr["encode_version"], 5)
            self.assertEqual((hdr["state_size"], hdr["cand_size"], hdr["n_aux"]),
                             (state_size, cand_size, n_aux))
            self.assertEqual(nrec, 4)
            self.assertEqual(counts, [2, 0, 3, 1])
            self.assertEqual(h, _ref_fnv_hash(recs, 5, state_size, cand_size, n_aux))

            # mmap dataset metadata and exact dtypes
            with az_data.open_dataset(path, valid_only=False) as ds:
                self.assertIsInstance(ds, az_data.AzDataset)
                self.assertEqual(len(ds), 4)
                expected_dtypes = dict(file_idx=np.int32, offset=np.int64, n_cands=np.int32,
                                       chosen=np.int32, flags=np.uint32, t_ms=np.int32,
                                       decision=np.int32, game_id=np.int32, result=np.int8,
                                       aux=np.float32)
                for name, dt in expected_dtypes.items():
                    self.assertEqual(getattr(ds, name).dtype, np.dtype(dt), name)
                self.assertEqual(ds.aux.shape, (4, n_aux))
                np.testing.assert_array_equal(ds.file_idx, [0, 0, 0, 0])
                np.testing.assert_array_equal(ds.n_cands, [2, 0, 3, 1])
                np.testing.assert_array_equal(ds.chosen, [1, -1, 2, 0])
                np.testing.assert_array_equal(ds.flags, [1, 9, 129, 0])
                np.testing.assert_array_equal(ds.t_ms, [100, 200, 300, 400])
                np.testing.assert_array_equal(ds.decision, [2, 3, 4, 5])
                np.testing.assert_array_equal(ds.game_id, [1, 1, 2, 2])
                np.testing.assert_array_equal(ds.result, [1, -1, 0, -1])
                np.testing.assert_allclose(ds.aux, np.array([r["aux"] for r in recs], np.float32))

                batch = ds.fetch_batch([0, 1, 2, 3])
                self.assertEqual(batch["state"].shape, (4, state_size))
                self.assertEqual(batch["cands"].shape, (6, cand_size))
                self.assertEqual(batch["owner"].shape, (6,))
                self.assertEqual(batch["policy"].shape, (6,))
                self.assertEqual(batch["cand_wdl"].shape, (6, 3))
                self.assertEqual(batch["chosen_row"].shape, (4,))
                self.assertEqual(batch["flags"].shape, (4,))
                self.assertEqual(batch["result"].shape, (4,))
                self.assertEqual(batch["aux"].shape, (4, n_aux))
                self.assertEqual(batch["game_id"].shape, (4,))
                expected_state = np.stack([r["state"] for r in recs])
                np.testing.assert_allclose(batch["state"], expected_state)
                expected_cands = np.concatenate([r["cands"] for r in recs], axis=0)
                np.testing.assert_allclose(batch["cands"], expected_cands)
                np.testing.assert_array_equal(batch["owner"], [0, 0, 2, 2, 2, 3])
                expected_policy = np.concatenate([r["policy"] for r in recs])
                np.testing.assert_allclose(batch["policy"], expected_policy)
                expected_cw = np.full((6, 3), -1.0, np.float32)
                expected_cw[2:5] = recs[2]["cand_wdl"]
                np.testing.assert_allclose(batch["cand_wdl"], expected_cw)
                np.testing.assert_array_equal(batch["chosen_row"], [1, -1, 4, 5])
                np.testing.assert_array_equal(batch["flags"], [1, 9, 129, 0])
                np.testing.assert_array_equal(batch["result"], [1, -1, 0, -1])
                np.testing.assert_array_equal(batch["game_id"], [1, 1, 2, 2])
                np.testing.assert_allclose(batch["aux"], ds.aux)

                # state-only single record, and non-sorted/repeated batch order
                one = ds.fetch_batch([1])
                self.assertEqual(one["state"].shape, (1, state_size))
                self.assertEqual(one["cands"].shape, (0, cand_size))
                self.assertEqual(one["owner"].shape, (0,))
                self.assertEqual(one["cand_wdl"].shape, (0, 3))
                np.testing.assert_array_equal(one["chosen_row"], [-1])
                np.testing.assert_allclose(one["state"][0], recs[1]["state"])

                two = ds.fetch_batch([2, 0])
                np.testing.assert_array_equal(two["owner"], [0, 0, 0, 1, 1])
                np.testing.assert_array_equal(two["chosen_row"], [2, 4])
                np.testing.assert_allclose(two["state"][0], recs[2]["state"])
                np.testing.assert_allclose(two["state"][1], recs[0]["state"])

            # valid_only=True (open_dataset default) drops the invalid record
            with az_data.open_dataset(path) as ds_valid:
                self.assertEqual(len(ds_valid), 3)
                np.testing.assert_array_equal(ds_valid.game_id, [1, 1, 2])
                b = ds_valid.fetch_batch([0, 1, 2])
                np.testing.assert_array_equal(b["flags"], [1, 9, 129])

            # load() small-set compatibility, all records and valid only
            ds_load = az_data.load(path, valid_only=False)
            self.assertEqual(ds_load["state"].shape, (4, state_size))
            self.assertEqual(ds_load["cands"].shape, (6, cand_size))
            self.assertEqual(ds_load["cand_wdl"].shape, (6, 3))
            np.testing.assert_array_equal(ds_load["owner"], [0, 0, 2, 2, 2, 3])
            np.testing.assert_array_equal(ds_load["game_id"], [1, 1, 2, 2])
            np.testing.assert_array_equal(ds_load["n_cands"], [2, 0, 3, 1])
            np.testing.assert_allclose(ds_load["state"], expected_state)
            np.testing.assert_allclose(ds_load["cands"], expected_cands)
            self.assertEqual(len(az_data.load(path, valid_only=True)["state"]), 3)

            # LRU handle limit with 80 tiny files
            lru_dir = os.path.join(td, "many")
            os.makedirs(lru_dir)
            for fi in range(80):
                rec = dict(n_cands=1, chosen=0, flags=az_data.FLAG_LABEL_VALID, t_ms=fi,
                           decision=0, game_id=fi, result=1, aux=[fi, 0.0, 0.0],
                           state=np.full(4, float(fi), np.float32),
                           cands=np.full((1, 3), float(fi), np.float32),
                           policy=np.array([1.0], np.float32))
                write_v2_file(os.path.join(lru_dir, f"f{fi:03d}.azd"), [rec],
                              encode_version=5, state_size=4, cand_size=3, n_aux=3)
            with az_data.open_dataset(lru_dir, valid_only=False) as many:
                self.assertEqual(len(many), 80)
                for i in range(80):
                    b = many.fetch_batch([i])
                    self.assertLessEqual(len(many._lru), 64)
                    self.assertEqual(float(b["state"][0, 0]), float(i))
                self.assertEqual(len(many._lru), 64)
            self.assertEqual(len(many._lru), 0)

    # 2 -----------------------------------------------------------------
    def test_masked_policy_zero_grad(self):
        g = torch.Generator().manual_seed(123)
        pol = torch.randn(13, generator=g, requires_grad=True)
        # positions: 0 has plain+wait, 1 plain+wait (active), 2 single plain (inactive),
        # 3 all plain active, 4 all wait (inactive)
        owner = torch.tensor([0, 0, 0, 1, 1, 1, 2, 3, 3, 3, 3, 4, 4], dtype=torch.long)
        policy = torch.tensor([
            0.7, 0.3, -1.0,
            0.4, 0.6, -1.0,
            1.0,
            0.1, 0.2, 0.3, 0.4,
            -1.0, -1.0,
        ], dtype=torch.float32)
        loss = az_train.masked_policy_loss(pol, policy, owner, num_positions=5)
        loss.backward()
        wait_rows = policy < 0.0
        self.assertTrue(bool(wait_rows.any()))
        self.assertEqual(float(pol.grad[wait_rows].abs().max()), 0.0)
        # inactive positions' rows also get zero gradient
        self.assertEqual(float(pol.grad[owner == 2].abs().max()), 0.0)
        self.assertEqual(float(pol.grad[owner == 4].abs().max()), 0.0)

        # naive reference loop over active positions
        ref = 0.0
        n_active = 0
        pdet = pol.detach()
        for b in range(5):
            m = (owner == b) & (policy >= 0.0)
            if int(m.sum()) >= 2 and float(policy[m].sum()) > 0.5:
                ref = ref - (policy[m] * F.log_softmax(pdet[m], dim=0)).sum()
                n_active += 1
        self.assertGreater(n_active, 0)
        ref = ref / n_active
        self.assertLess(abs(float(loss.detach()) - float(ref)), 1e-6)
        # gradient must also match the naive reference loop
        pol2 = pol.detach().clone().requires_grad_(True)
        ref2 = 0.0
        for b in range(5):
            m = (owner == b) & (policy >= 0.0)
            if int(m.sum()) >= 2 and float(policy[m].sum()) > 0.5:
                ref2 = ref2 - (policy[m] * F.log_softmax(pol2[m], dim=0)).sum()
        ref2 = ref2 / n_active
        ref2.backward()
        torch.testing.assert_close(pol.grad, pol2.grad, atol=1e-6, rtol=1e-6)
        # all-inactive batch is safe (zero loss, no NaN)
        loss0 = az_train.masked_policy_loss(pol, torch.full_like(policy, -1.0), owner, num_positions=5)
        self.assertEqual(float(loss0.detach()), 0.0)

    # 3 -----------------------------------------------------------------
    def test_chosen_only_q_loss_zero_grad_unchosen(self):
        torch.manual_seed(7)
        B, nc = 4, 5  # position 3 is state-only (no candidate rows)
        M = 3 * nc
        q = torch.randn(M, 3, requires_grad=True)
        v = torch.randn(B, 3)
        owner = torch.tensor([0] * nc + [1] * nc + [2] * nc, dtype=torch.long)
        cand_wdl = torch.full((M, 3), -1.0)
        flags = torch.tensor([az_data.FLAG_LABEL_VALID] * B, dtype=torch.long)
        chosen_row = torch.tensor([2, nc + 0, 2 * nc + 4, -1], dtype=torch.long)
        cls = torch.tensor([0, 1, 2, 0], dtype=torch.long)
        loss = az_train.q_loss(q, v, owner, cand_wdl, flags, chosen_row, cls, dq_reg=0.0)
        loss.backward()
        chosen_rows = torch.tensor([2, nc, 2 * nc + 4], dtype=torch.long)
        mask_unchosen = torch.ones(M, dtype=torch.bool)
        mask_unchosen[chosen_rows] = False
        self.assertEqual(float(q.grad[mask_unchosen].abs().max()), 0.0)
        self.assertGreater(float(q.grad[chosen_rows].abs().max()), 0.0)
        # value = mean CE over chosen rows
        ref = F.cross_entropy(q.detach()[chosen_rows], cls[:3])
        self.assertLess(abs(float(loss.detach()) - float(ref)), 1e-6)

    # 4 -----------------------------------------------------------------
    def test_fork_soft_q_loss(self):
        torch.manual_seed(11)
        B, nc = 2, 4
        M = B * nc
        q = torch.randn(M, 3, requires_grad=True)
        v = torch.randn(B, 3)
        owner = torch.tensor([0] * nc + [1] * nc, dtype=torch.long)
        flags = torch.tensor([az_data.FLAG_LABEL_VALID | az_data.FLAG_HAS_CAND_WDL] * B,
                             dtype=torch.long)
        cand_wdl = torch.tensor([
            [-1.0, -1.0, -1.0], [0.6, 0.2, 0.2], [-1.0, -1.0, -1.0], [0.1, 0.1, 0.8],
            [-1.0, -1.0, -1.0], [0.7, 0.2, 0.1], [0.2, 0.3, 0.5], [-1.0, -1.0, -1.0],
        ], dtype=torch.float32)
        # chosen rows of fork positions are deliberately the masked rows: they must NOT get
        # an additional chosen-row CE term.
        chosen_row = torch.tensor([0, 4], dtype=torch.long)
        cls = torch.tensor([0, 2], dtype=torch.long)
        loss = az_train.q_loss(q, v, owner, cand_wdl, flags, chosen_row, cls, dq_reg=0.0)
        loss.backward()
        unmasked = cand_wdl[:, 0] >= 0.0
        masked = ~unmasked
        self.assertEqual(int(unmasked.sum()), 4)
        self.assertEqual(float(q.grad[masked].abs().max()), 0.0)
        for row in torch.nonzero(unmasked, as_tuple=False).squeeze(1).tolist():
            self.assertGreater(float(q.grad[row].abs().max()), 0.0)
        ref_rows = -(cand_wdl[unmasked] * F.log_softmax(q.detach()[unmasked], dim=-1)).sum(-1)
        self.assertLess(abs(float(loss.detach()) - float(ref_rows.mean())), 1e-6)

        # combined fork + trajectory batch: mean over all supervised Q rows
        q2 = torch.randn(M + 2, 3, requires_grad=True)
        owner2 = torch.tensor([0] * nc + [1] * nc + [2, 2], dtype=torch.long)
        flags2 = torch.tensor([az_data.FLAG_HAS_CAND_WDL, 0, 0], dtype=torch.long)
        cw2 = torch.cat([cand_wdl, torch.full((2, 3), -1.0)], 0)
        chosen2 = torch.tensor([0, 4, M + 1], dtype=torch.long)
        cls2 = torch.tensor([0, 2, 1], dtype=torch.long)
        v2 = torch.randn(3, 3)
        loss2 = az_train.q_loss(q2, v2, owner2, cw2, flags2, chosen2, cls2, dq_reg=0.0)
        fork_ref = -(cw2[:M][unmasked] * F.log_softmax(q2.detach()[:M][unmasked], dim=-1)).sum(-1)
        traj_ref = F.cross_entropy(q2.detach()[torch.tensor([4, M + 1])],
                                   cls2[torch.tensor([1, 2])], reduction="none")
        combined = torch.cat([fork_ref, traj_ref]).mean()
        self.assertLess(abs(float(loss2.detach()) - float(combined)), 1e-6)

    # 5 -----------------------------------------------------------------
    def test_censored_aux_mask(self):
        torch.manual_seed(5)
        va = torch.randn(4, 3, requires_grad=True)
        aux_t = torch.tensor([
            [1.0, 5.0, 4.0],
            [0.0, -3.0, 0.0],
            [1.0, 2.0, -2.0],
            [0.0, 7.0, 10.0],
        ], dtype=torch.float32)
        flags = torch.tensor([
            az_data.FLAG_LABEL_VALID,
            az_data.FLAG_LABEL_VALID | az_data.FLAG_CENSORED_20S,
            az_data.FLAG_LABEL_VALID | az_data.FLAG_CENSORED_30S,
            az_data.FLAG_LABEL_VALID | az_data.FLAG_CENSORED_20S | az_data.FLAG_CENSORED_30S,
        ], dtype=torch.long)
        loss = az_train.aux_loss(va, aux_t, flags)
        loss.backward()
        m20 = (flags & az_data.FLAG_CENSORED_20S) != 0
        m30 = (flags & az_data.FLAG_CENSORED_30S) != 0
        self.assertEqual(float(va.grad[m20, 0].abs().max()), 0.0)
        self.assertEqual(float(va.grad[m30, 1].abs().max()), 0.0)
        self.assertGreater(float(va.grad[~m20, 0].abs().max()), 0.0)
        self.assertGreater(float(va.grad[~m30, 1].abs().max()), 0.0)
        # manual reference
        ref_d20 = F.binary_cross_entropy_with_logits(va.detach()[~m20, 0], aux_t[~m20, 0])
        ref_a30 = F.smooth_l1_loss(va.detach()[~m30, 1], aux_t[~m30, 1] / 10.0)
        ref_r60 = F.smooth_l1_loss(va.detach()[:, 2], aux_t[:, 2] / 10.0)
        self.assertLess(abs(float(loss.detach()) - float(ref_d20 + ref_a30 + ref_r60)), 1e-6)
        # all-censored 20s/30s is safe and finite
        flags_all = torch.full((4,), az_data.FLAG_CENSORED_20S | az_data.FLAG_CENSORED_30S,
                               dtype=torch.long)
        va2 = torch.randn(4, 3, requires_grad=True)
        loss_all = az_train.aux_loss(va2, aux_t, flags_all)
        loss_all.backward()
        self.assertTrue(torch.isfinite(loss_all).item())
        self.assertEqual(float(va2.grad[:, 0].abs().max()), 0.0)
        self.assertEqual(float(va2.grad[:, 1].abs().max()), 0.0)

    # 6 -----------------------------------------------------------------
    def test_game_level_split_no_leak(self):
        gids = np.array([0, 0, 1, 1, 2, 3, 3, 4, 5, 5, 6, 7, 8, 9, 10, 10], dtype=np.int32)
        train_idx, val_idx = az_train.game_split(gids, 3)
        self.assertEqual(train_idx.size + val_idx.size, gids.size)
        self.assertEqual(len(np.intersect1d(train_idx, val_idx)), 0)
        train_games = set(int(x) for x in np.unique(gids[train_idx]))
        val_games = set(int(x) for x in np.unique(gids[val_idx]))
        self.assertEqual(len(train_games & val_games), 0)
        self.assertEqual(val_games, {0, 3, 6, 9})
        self.assertTrue(all(g % 3 == 0 for g in val_games))
        self.assertTrue(all(g % 3 != 0 for g in train_games))
        # all record indices with the same game stay on one side
        for g in set(int(x) for x in np.unique(gids)):
            rec = np.nonzero(gids == g)[0]
            side = (g % 3 == 0)
            self.assertTrue(all(not side for _ in rec) or all(side for _ in rec))
        # val_mod=0 and <2 unique games -> all train, val empty
        tr0, va0 = az_train.game_split(gids, 0)
        self.assertEqual(tr0.size, gids.size)
        self.assertEqual(va0.size, 0)
        tr1, va1 = az_train.game_split(np.array([2, 2, 2]), 3)
        self.assertEqual(tr1.size, 3)
        self.assertEqual(va1.size, 0)
        # alias
        tr2, va2 = az_train.split_by_game(gids, 3)
        np.testing.assert_array_equal(tr2, train_idx)
        np.testing.assert_array_equal(va2, val_idx)
        # auto device selection logic (no CUDA allocation)
        with mock.patch("torch.cuda.is_available", return_value=False):
            self.assertEqual(az_train.select_device("auto").type, "cpu")
        with mock.patch("torch.cuda.is_available", return_value=True):
            self.assertEqual(az_train.select_device("auto").type, "cuda")
            self.assertEqual(az_train.select_device("cpu").type, "cpu")
        with mock.patch("torch.cuda.is_available", return_value=False):
            with self.assertRaises(SystemExit):
                az_train.select_device("cuda")

    # 7 -----------------------------------------------------------------
    def test_model_export_v3_and_selftest(self):
        self.assertEqual(az_model.load_layout(), EXPECTED_LAYOUT_V5)
        L = EXPECTED_LAYOUT_V5
        # independent expected byte-size formulas
        side_scalars = L["SIDE"] - L["PLANE"] - L["COLSUM"]
        state_rest = L["STATE"] - 2 * L["SIDE"]
        cand_pre = L["CAND_MODES"] + 1 + 1 + 5 + 1
        cand_post = L["CAND"] - cand_pre - L["PLANE"] - L["COLSUM"]
        # conv2d default (16,24,16), strides (2,1,1), pool (4,5)
        tr2d = 16 * 4 * 5
        f2d = (16 * 4 * 9 + 16 + 24 * 16 * 9 + 24 + 16 * 24 * 9 + 16)
        f2d += 128 * (2 * tr2d + 2 * side_scalars + state_rest) + 128
        f2d += 3 * 128 + 3
        f2d += 3 * 128 + 3
        f2d += 64 * (tr2d + cand_pre + cand_post) + 64
        f2d += 64 * (128 + 64) + 64
        f2d += 3 * 64 + 3
        f2d += 1 * 64 + 1
        bytes2d = 4 + 4 * 9 + 4 * (1 + 3 + 3 + 2) + 4 * f2d
        # conv1d default c1=24 c2=24
        tr1d = 24 * 10
        f1d = (24 * 27 * 3 + 24) + (24 * 24 * 3 + 24)
        f1d += 128 * (2 * tr1d + 2 * side_scalars + state_rest) + 128
        f1d += 3 * 128 + 3
        f1d += 3 * 128 + 3
        f1d += 64 * (tr1d + cand_pre + cand_post) + 64
        f1d += 64 * (128 + 64) + 64
        f1d += 3 * 64 + 3
        f1d += 1 * 64 + 1
        bytes1d = 4 + 4 * 9 + 4 * 2 + 4 * f1d
        self.assertEqual(f2d, 156098)
        self.assertEqual(f1d, 126674)
        self.assertEqual(bytes2d, 624468)
        self.assertEqual(bytes1d, 506744)

        with tempfile.TemporaryDirectory() as td:
            net2d = az_model.AzNet(L)  # defaults: conv2d (16,24,16), strides (2,1,1), pool (4,5)
            self.assertEqual(net2d.variant, "conv2d")
            self.assertEqual(tuple(net2d.channels), (16, 24, 16))
            self.assertEqual(tuple(net2d.strides), (2, 1, 1))
            self.assertEqual(tuple(net2d.pool), (4, 5))
            self.assertEqual(sum(p.numel() for p in net2d.parameters()), f2d)
            # dq head initialised small (Q ~= V)
            self.assertLess(float(net2d.dq_wdl.weight.detach().abs().max()) / 0.01, 6.0)
            self.assertEqual(float(net2d.dq_wdl.bias.detach().abs().max()), 0.0)
            p2d = os.path.join(td, "net2d.az")
            net2d.export(p2d)
            with open(p2d, "rb") as f:
                b2 = f.read()
            self.assertEqual(len(b2), bytes2d)
            self.assertEqual(b2[:4], b"V3AZ")
            meta2 = struct.unpack_from("<9I", b2, 4)
            self.assertEqual(meta2, (3, 5, 780, 299, 128, 64, 64, 3, 1))
            shape2 = struct.unpack_from("<9I", b2, 40)
            self.assertEqual(shape2, (3, 16, 24, 16, 2, 1, 1, 4, 5))
            # empty candidate handling on the real net (position 2 has 0 candidates)
            owner = torch.tensor([0, 0, 1, 1, 1, 3, 3], dtype=torch.long)
            st = torch.zeros(4, L["STATE"])
            ca = torch.zeros(7, L["CAND"])
            v_wdl, v_aux, q_wdl, pol = net2d(st, ca, owner)
            self.assertEqual(tuple(v_wdl.shape), (4, 3))
            self.assertEqual(tuple(v_aux.shape), (4, 3))
            self.assertEqual(tuple(q_wdl.shape), (7, 3))
            self.assertEqual(tuple(pol.shape), (7,))
            v0, a0, q0, p0 = net2d(st, ca[:0], owner[:0])
            self.assertEqual(tuple(q0.shape), (0, 3))
            self.assertEqual(tuple(p0.shape), (0,))
            self.assertEqual(q0.device, st.device)

            net1d = az_model.AzNet(L, variant="conv1d")
            self.assertEqual(net1d.variant, "conv1d")
            self.assertEqual((net1d.c1, net1d.c2), (24, 24))
            self.assertEqual(sum(p.numel() for p in net1d.parameters()), f1d)
            p1d = os.path.join(td, "net1d.az")
            net1d.export(p1d)
            with open(p1d, "rb") as f:
                b1 = f.read()
            self.assertEqual(len(b1), bytes1d)
            self.assertEqual(b1[:4], b"V3AZ")
            self.assertEqual(struct.unpack_from("<9I", b1, 4), (3, 5, 780, 299, 128, 64, 64, 3, 0))
            self.assertEqual(struct.unpack_from("<2I", b1, 40), (24, 24))

            # selftest produces conv1d and conv2d v3 weights and .io with B=4 incl. empty position
            st_dir = os.path.join(td, "self")
            az_model.selftest(st_dir)
            for name, expected_bytes in [("selftest", bytes1d), ("selftest2d", bytes2d)]:
                az_path = os.path.join(st_dir, name + ".az")
                io_path = os.path.join(st_dir, name + ".io")
                self.assertTrue(os.path.exists(az_path))
                self.assertTrue(os.path.exists(io_path))
                self.assertEqual(os.path.getsize(az_path), expected_bytes)
                with open(io_path, "rb") as f:
                    io_bytes = f.read()
                self.assertEqual(struct.unpack_from("<IIII", io_bytes, 0), (3, 4, 7, 3))
                expected_io = (16 + 4 * L["STATE"] * 4 + 7 * L["CAND"] * 4 + 7 * 4 +
                               4 * (3 + 3) * 4 + 7 * 4 * 4)
                self.assertEqual(len(io_bytes), expected_io)
                owner_off = 16 + 4 * L["STATE"] * 4 + 7 * L["CAND"] * 4
                owner_io = np.frombuffer(io_bytes, dtype="<u4", count=7, offset=owner_off)
                np.testing.assert_array_equal(owner_io, [0, 0, 1, 1, 1, 3, 3])
                self.assertEqual(np.bincount(owner_io, minlength=4).tolist(), [2, 3, 0, 2])

            # end-to-end CLI training on synthetic v2 shards (CPU only)
            data_dir = os.path.join(td, "data")
            write_synthetic_v5_dataset(data_dir, num_games=20, records_per_game=12, num_shards=4)
            out_az = os.path.join(td, "trained.az")
            out_io = os.path.join(td, "trained.io")
            ckpt = os.path.join(td, "best.pt")
            layout_path = os.path.join(td, "layout.json")
            with open(layout_path, "w") as f:
                import json
                json.dump(L, f)
            env = os.environ.copy()
            env["CUDA_VISIBLE_DEVICES"] = ""
            cmd = [
                sys.executable, os.path.join(HERE, "az_train.py"),
                "--data", data_dir, "--out", out_az, "--io", out_io,
                "--layout", layout_path, "--device", "cpu",
                "--epochs", "8", "--batch", "64", "--seed", "0", "--val-mod", "5",
                "--variant", "conv2d", "--q-weight", "1.0", "--pol-weight", "1.0",
                "--save-ckpt", ckpt,
            ]
            proc = subprocess.run(cmd, cwd=ROOT, env=env, capture_output=True, text=True, timeout=300)
            self.assertEqual(proc.returncode, 0, msg=f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")
            self.assertTrue(os.path.exists(out_az))
            self.assertTrue(os.path.exists(out_io))
            self.assertTrue(os.path.exists(ckpt))
            with open(out_az, "rb") as f:
                head = f.read(76)
            self.assertEqual(len(head), 76)
            self.assertEqual(head[:4], b"V3AZ")
            self.assertEqual(struct.unpack_from("<9I", head, 4), (3, 5, 780, 299, 128, 64, 64, 3, 1))
            self.assertEqual(struct.unpack_from("<9I", head, 40), (3, 16, 24, 16, 2, 1, 1, 4, 5))
            self.assertEqual(os.path.getsize(out_az), bytes2d)
            with open(out_io, "rb") as f:
                io_bytes = f.read()
            _, B_io, N_io, naux_io = struct.unpack_from("<IIII", io_bytes, 0)
            self.assertEqual((_, B_io, naux_io), (3, 4, 3))
            expected_io = (16 + B_io * L["STATE"] * 4 + N_io * L["CAND"] * 4 + N_io * 4 +
                           B_io * (3 + naux_io) * 4 + N_io * 4 * 4)
            self.assertEqual(len(io_bytes), expected_io)
            # parse validation metrics, verify decreasing loss on the learnable signal
            val_lines = []
            for line in proc.stdout.splitlines():
                if line.startswith("val init:") or line.startswith("val epoch") or line.startswith("val final:"):
                    d = {k: float(v) for k, v in re.findall(r"(\w+)=([-+]?[0-9]*\.?[0-9]+(?:[eE][-+]?[0-9]+)?|nan)", line)}
                    val_lines.append(d)
            self.assertGreaterEqual(len(val_lines), 3, msg=proc.stdout)
            init_m, final_m = val_lines[0], val_lines[-1]
            self.assertLess(final_m["val_v_ce"], init_m["val_v_ce"], msg=proc.stdout)
            self.assertLess(final_m["val_q_ce"], init_m["val_q_ce"], msg=proc.stdout)
            self.assertGreater(final_m["val_loss_auc"], init_m["val_loss_auc"], msg=proc.stdout)


# ---------------------------------------------------------------------- W1 tests/helpers
def _w1_write_full(data_dir, records, name="shard_00.azd"):
    os.makedirs(data_dir, exist_ok=True)
    path = os.path.join(data_dir, name)
    write_v2_file(path, records, encode_version=5, state_size=780, cand_size=299, n_aux=3)
    return path


def _w1_write_mixed_full(data_dir, games=(1, 2), records_per_game=12, name="mixed.azd"):
    recs = []
    for gid in games:
        for r in range(records_per_game):
            recs.append(make_synthetic_record(gid, r))
    return _w1_write_full(data_dir, recs, name=name)


def _expected_offsets(paths, valid_only):
    offs = []
    for p in paths:
        with open(p, "rb") as f:
            data = f.read()
        hdr = az_data.HEADER_STRUCT.unpack_from(data, 0)
        magic, fmt, enc, st, ca, na, reserved = hdr
        off = az_data.HEADER_BYTES
        while off < len(data):
            nc, chosen, flags, t_ms, decision, game_id, result = az_data.REC_PRE.unpack_from(data, off)
            off += az_data.REC_PRE_BYTES
            payload = off
            need = 4 * na + 4 * st + 4 * nc * ca + 4 * nc
            if flags & az_data.FLAG_HAS_CAND_WDL:
                need += 12 * nc
            off += need
            if valid_only and not (flags & az_data.FLAG_LABEL_VALID):
                continue
            offs.append(payload)
    return np.asarray(offs, dtype=np.int64)


def _to_i32_arr(values):
    v = np.asarray(values, dtype=np.int64) & 0xFFFFFFFF
    return np.where(v >= 0x80000000, v - 0x100000000, v).astype(np.int64)


def _expected_batch_from_load(ld, idx):
    idx = np.asarray(idx, dtype=np.int64).reshape(-1)
    B = int(idx.size)
    nc = ld["n_cands"][idx].astype(np.int64)
    M = int(nc.sum())
    starts = np.concatenate([[0], np.cumsum(ld["n_cands"].astype(np.int64))])
    owner = np.repeat(np.arange(B, dtype=np.int64), nc)
    chosen_row = np.full((B,), -1, dtype=np.int64)
    chosen_s = _to_i32_arr(ld["chosen"][idx]) if B else np.zeros((0,), dtype=np.int64)
    cand_parts, pol_parts, cw_parts = [], [], []
    row = 0
    for b, i in enumerate(idx):
        n = int(nc[b])
        s = int(starts[int(i)])
        e = s + n
        ch = int(chosen_s[b])
        if 0 <= ch < n:
            chosen_row[b] = row + ch
        row += n
        cand_parts.append(ld["cands"][s:e])
        pol_parts.append(ld["policy"][s:e])
        cw_parts.append(ld["cand_wdl"][s:e])
    ca_sz = ld["cands"].shape[1] if ld["cands"].ndim == 2 else 0
    cands = np.concatenate(cand_parts, axis=0) if M else np.zeros((0, ca_sz), np.float32)
    policy = np.concatenate(pol_parts) if M else np.zeros((0,), np.float32)
    cand_wdl = np.concatenate(cw_parts, axis=0) if M else np.zeros((0, 3), np.float32)
    return dict(state=ld["state"][idx], cands=cands, owner=owner, policy=policy,
                cand_wdl=cand_wdl, chosen_row=chosen_row,
                flags=ld["flags"][idx].astype(np.uint32),
                result=ld["result"][idx].astype(np.int8),
                aux=ld["aux"][idx], game_id=ld["game_id"][idx].astype(np.int32))


class TestW1Features(unittest.TestCase):
    def _run_main(self, argv):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            az_train.main(argv)
        return buf.getvalue()

    def _assert_batch_matches_load(self, batch, ld, idx):
        exp = _expected_batch_from_load(ld, idx)
        dtypes = dict(state=np.float32, cands=np.float32, owner=np.int64, policy=np.float32,
                      cand_wdl=np.float32, chosen_row=np.int64, flags=np.uint32,
                      result=np.int8, aux=np.float32, game_id=np.int32)
        self.assertEqual(set(batch.keys()), set(dtypes.keys()))
        for k, dt in dtypes.items():
            got = np.asarray(batch[k])
            self.assertEqual(got.dtype, np.dtype(dt), k)
            self.assertEqual(got.shape, exp[k].shape, k)
            want = np.ascontiguousarray(exp[k], dtype=dt)
            self.assertEqual(got.tobytes(), want.tobytes(), f"{k} bit mismatch")

    # W1-1 ----------------------------------------------------------------
    def test_w1_single_pass_parity_and_handles(self):
        with tempfile.TemporaryDirectory() as td:
            state_size, cand_size, n_aux = 9, 5, 3
            rng = np.random.default_rng(1234)
            for shard in range(3):
                recs = []
                for j in range(7):
                    kind = (shard * 7 + j) % 4  # 0 state-only, 1 traj, 2 fork, 3 traj
                    flags = az_data.FLAG_LABEL_VALID
                    if kind == 2:
                        flags |= az_data.FLAG_HAS_CAND_WDL
                    if j == 5:
                        flags &= ~az_data.FLAG_LABEL_VALID  # one invalid record per shard
                    if j % 3 == 0:
                        flags |= az_data.FLAG_WAKE
                    if j % 2 == 0:
                        flags |= az_data.FLAG_CENSORED_20S
                    gid = shard * 10 + (j // 3) + 1
                    nc = 0 if kind == 0 else 1 + ((shard + j) % 4)
                    chosen = 0xFFFFFFFF if nc == 0 else int(rng.integers(0, nc))
                    rec = dict(
                        n_cands=nc, chosen=chosen, flags=flags,
                        t_ms=shard * 100000 + j * 100 + 7,
                        decision=j + 1, game_id=gid,
                        result=int(rng.integers(-1, 2)),
                        aux=rng.standard_normal(n_aux).astype(np.float32),
                        state=rng.standard_normal(state_size).astype(np.float32),
                        cands=rng.standard_normal((nc, cand_size)).astype(np.float32),
                        policy=np.where(rng.random(nc) < 0.25, -1.0,
                                        rng.random(nc)).astype(np.float32),
                    )
                    if kind == 2:
                        cw = rng.random((nc, 3)).astype(np.float32)
                        if nc >= 2:
                            cw[-1] = -1.0
                        rec["cand_wdl"] = cw
                    recs.append(rec)
                write_v2_file(os.path.join(td, f"shard_{shard:02d}.azd"), recs,
                              encode_version=5, state_size=state_size,
                              cand_size=cand_size, n_aux=n_aux)
            paths = [os.path.join(td, f"shard_{s:02d}.azd") for s in range(3)]
            for valid_only in (False, True):
                ld = az_data.load(td, valid_only=valid_only)
                exp_off = _expected_offsets(paths, valid_only)
                # expected file_idx from per-file record counts
                fi_parts = []
                for fi, p in enumerate(paths):
                    with open(p, "rb") as f:
                        data = f.read()
                    off = az_data.HEADER_BYTES
                    n = 0
                    while off < len(data):
                        nc, chosen, flags, *_ = az_data.REC_PRE.unpack_from(data, off)
                        off += az_data.REC_PRE_BYTES
                        need = 4 * n_aux + 4 * state_size + 4 * nc * cand_size + 4 * nc
                        if flags & az_data.FLAG_HAS_CAND_WDL:
                            need += 12 * nc
                        off += need
                        if valid_only and not (flags & az_data.FLAG_LABEL_VALID):
                            continue
                        n += 1
                    fi_parts.append(np.full(n, fi, dtype=np.int32))
                exp_fidx = np.concatenate(fi_parts) if fi_parts else np.zeros((0,), np.int32)
                for cache in (False, True):
                    for max_open in (2, 64):
                        with az_data.open_dataset(td, valid_only=valid_only, max_open=max_open,
                                                  cache_states=cache) as ds:
                            N = len(ds)
                            self.assertEqual(N, int(ld["n_cands"].size))
                            self.assertEqual(ds._fast_handles is not None, len(paths) <= max_open)
                            meta = dict(
                                file_idx=(ds.file_idx, exp_fidx.astype(np.int32), np.int32),
                                offset=(ds.offset, exp_off, np.int64),
                                n_cands=(ds.n_cands, ld["n_cands"], np.int32),
                                chosen=(ds.chosen, _to_i32_arr(ld["chosen"]), np.int32),
                                flags=(ds.flags, ld["flags"], np.uint32),
                                t_ms=(ds.t_ms, ld["t_ms"], np.int32),
                                decision=(ds.decision, ld["decision"], np.int32),
                                game_id=(ds.game_id, ld["game_id"], np.int32),
                                result=(ds.result, ld["result"], np.int8),
                            )
                            for name, (got, ref, dt) in meta.items():
                                self.assertEqual(got.dtype, np.dtype(dt), name)
                                want = np.ascontiguousarray(np.asarray(ref).astype(dt))
                                self.assertEqual(np.ascontiguousarray(got).tobytes(), want.tobytes(), name)
                            self.assertEqual(ds.aux.dtype, np.dtype(np.float32))
                            self.assertEqual(ds.aux.tobytes(),
                                             np.ascontiguousarray(ld["aux"], dtype=np.float32).tobytes())
                            self.assertIsNotNone(ds.header)
                            if cache:
                                self.assertIsNotNone(ds._state_cache)
                                self.assertEqual(ds.state_cache_bytes(), N * state_size * 4)
                                self.assertEqual(ds._state_cache.dtype, np.dtype(np.float32))
                                self.assertEqual(ds._state_cache.shape, (N, state_size))
                                self.assertEqual(ds._state_cache.tobytes(),
                                                 np.ascontiguousarray(ld["state"], dtype=np.float32).tobytes())
                                obj = ds._state_cache
                                ds.enable_state_cache()  # idempotent
                                self.assertIs(ds._state_cache, obj)
                            else:
                                self.assertIsNone(ds._state_cache)
                            test_indices = [
                                np.arange(N, dtype=np.int64),
                                np.array([N - 1, 0, min(2, N - 1), min(2, N - 1)], dtype=np.int64),
                                np.array([N - 1], dtype=np.int64),
                            ]
                            if N >= 4:
                                test_indices.append(np.array([3, 1, 3, 0], dtype=np.int64))
                            for idx in test_indices:
                                self._assert_batch_matches_load(ds.fetch_batch(idx), ld, idx)
                        self.assertIsNone(ds._fast_handles[0] if ds._fast_handles is not None else None)
                        self.assertEqual(len(ds._lru), 0)

    # W1-2 ----------------------------------------------------------------
    def test_w1_state_only_parity(self):
        with tempfile.TemporaryDirectory() as td:
            state_size, cand_size, n_aux = 7, 4, 2
            rng = np.random.default_rng(77)
            recs = []
            for j in range(9):
                nc = 0 if j in (1, 4) else 1 + (j % 3)
                flags = az_data.FLAG_LABEL_VALID | (az_data.FLAG_HAS_CAND_WDL if j in (2, 6) else 0)
                rec = dict(n_cands=nc, chosen=0xFFFFFFFF if nc == 0 else j % nc,
                           flags=flags, t_ms=j * 10, decision=j, game_id=1 + j // 3,
                           result=int(rng.integers(-1, 2)),
                           aux=rng.standard_normal(n_aux).astype(np.float32),
                           state=rng.standard_normal(state_size).astype(np.float32),
                           cands=rng.standard_normal((nc, cand_size)).astype(np.float32),
                           policy=rng.random(nc).astype(np.float32))
                if j in (2, 6):
                    rec["cand_wdl"] = rng.random((nc, 3)).astype(np.float32)
                recs.append(rec)
            path = write_v2_file(os.path.join(td, "so.azd"), recs, encode_version=5,
                                 state_size=state_size, cand_size=cand_size, n_aux=n_aux)
            idx = np.array([6, 2, 1, 0, 7, 2], dtype=np.int64)
            for cache in (False, True):
                with az_data.open_dataset(path, valid_only=False, cache_states=cache) as ds:
                    full = ds.fetch_batch(idx)
                    so = ds.fetch_batch(idx, state_only=True)
                    self.assertEqual(so["state"].dtype, np.dtype(np.float32))
                    self.assertEqual(so["state"].tobytes(), full["state"].tobytes())
                    self.assertEqual(so["cands"].shape, (0, cand_size))
                    self.assertEqual(so["owner"].shape, (0,))
                    self.assertEqual(so["policy"].shape, (0,))
                    self.assertEqual(so["cand_wdl"].shape, (0, 3))
                    self.assertEqual(so["cands"].dtype, np.dtype(np.float32))
                    self.assertEqual(so["owner"].dtype, np.dtype(np.int64))
                    self.assertEqual(so["policy"].dtype, np.dtype(np.float32))
                    self.assertEqual(so["cand_wdl"].dtype, np.dtype(np.float32))
                    self.assertEqual(so["chosen_row"].dtype, np.dtype(np.int64))
                    self.assertEqual(so["chosen_row"].shape, (idx.size,))
                    self.assertTrue(bool(np.all(so["chosen_row"] == -1)))
                    for k in ("flags", "result", "aux", "game_id"):
                        self.assertEqual(so[k].tobytes(), full[k].tobytes(), k)
                    if cache:
                        self.assertIsNotNone(ds._state_cache)
                    else:
                        self.assertIsNone(ds._state_cache)
                        ds.enable_state_cache()
                        self.assertIsNotNone(ds._state_cache)
                        so2 = ds.fetch_batch(idx, state_only=True)
                        self.assertEqual(so2["state"].tobytes(), full["state"].tobytes())
                        self.assertEqual(ds.state_cache_bytes(), len(ds) * state_size * 4)
                    empty = ds.fetch_batch(np.zeros((0,), dtype=np.int64), state_only=True)
                    self.assertEqual(empty["state"].shape, (0, state_size))
                    self.assertEqual(empty["cands"].shape, (0, cand_size))
                    self.assertEqual(empty["cand_wdl"].shape, (0, 3))

    # W1-3 ----------------------------------------------------------------
    def test_w1_v_only_prefetch_identity_and_weight_decay(self):
        L = az_model.load_layout()
        with tempfile.TemporaryDirectory() as td:
            dd = os.path.join(td, "data")
            _w1_write_mixed_full(dd)
            layout = os.path.join(td, "layout.json")
            import json
            with open(layout, "w") as f:
                json.dump(L, f)
            common = ["--data", dd, "--device", "cpu", "--layout", layout,
                      "--steps", "3", "--batch", "8", "--seed", "0", "--val-mod", "0",
                      "--q-weight", "0", "--pol-weight", "0"]
            ck_paths = []
            for pf in ("0", "1"):
                out = os.path.join(td, f"vonly_{pf}.az")
                iop = os.path.join(td, f"vonly_{pf}.io")
                ck = os.path.join(td, f"vonly_{pf}.pt")
                self._run_main(common + ["--out", out, "--io", iop, "--save-ckpt", ck,
                                         "--prefetch", pf])
                ck_paths.append(ck)
            s0 = torch.load(ck_paths[0], map_location="cpu", weights_only=False)["state_dict"]
            s1 = torch.load(ck_paths[1], map_location="cpu", weights_only=False)["state_dict"]
            self.assertEqual(set(s0.keys()), set(s1.keys()))
            for k in s0:
                self.assertTrue(torch.equal(s0[k], s1[k]), f"prefetch parity failed for {k}")

            # weight decay must not touch the unused candidate branch in V-only training
            torch.manual_seed(2024)
            init_net = az_model.AzNet(L)
            init_az = os.path.join(td, "init_vonly.az")
            init_net.export(init_az)
            out = os.path.join(td, "vonly_wd.az")
            iop = os.path.join(td, "vonly_wd.io")
            ck = os.path.join(td, "vonly_wd.pt")
            self._run_main(["--data", dd, "--device", "cpu", "--layout", layout,
                            "--out", out, "--io", iop, "--save-ckpt", ck,
                            "--init-az", init_az, "--steps", "3", "--batch", "8",
                            "--seed", "0", "--val-mod", "0", "--q-weight", "0",
                            "--pol-weight", "0", "--weight-decay", "0.1", "--lr", "1e-2",
                            "--prefetch", "1"])
            trained = torch.load(ck, map_location="cpu", weights_only=False)["state_dict"]
            base = init_net.state_dict()
            candidate_prefixes = ("cand.", "joint.", "dq_wdl.", "pol.")
            other_max = 0.0
            for k in base:
                diff = float((trained[k].float() - base[k].float()).abs().max())
                if k.startswith(candidate_prefixes):
                    self.assertEqual(diff, 0.0, f"candidate parameter changed: {k}")
                else:
                    other_max = max(other_max, diff)
            self.assertGreater(other_max, 0.0)

    # W1-4 ----------------------------------------------------------------
    def test_w1_init_az_and_init_ckpt_roundtrip(self):
        L = az_model.load_layout()
        with tempfile.TemporaryDirectory() as td:
            dd = os.path.join(td, "data")
            _w1_write_full(dd, [make_synthetic_record(1, r) for r in range(4)])
            layout = os.path.join(td, "layout.json")
            import json
            with open(layout, "w") as f:
                json.dump(L, f)
            for vi, variant in enumerate(("conv2d", "conv1d")):
                torch.manual_seed(100 + vi)
                net = az_model.AzNet(L, variant=variant)
                az_path = os.path.join(td, f"init_{variant}.az")
                net.export(az_path)
                state = {k: v.detach().cpu().clone() for k, v in net.state_dict().items()}
                ckpt_path = os.path.join(td, f"init_{variant}.pt")
                torch.save({"state_dict": state}, ckpt_path)
                raw_path = os.path.join(td, f"init_{variant}_raw.pt")
                torch.save(state, raw_path)

                # --init-az
                out_az = os.path.join(td, f"out_az_{variant}.az")
                txt = self._run_main(["--data", dd, "--out", out_az,
                                      "--io", os.path.join(td, f"out_az_{variant}.io"),
                                      "--device", "cpu", "--layout", layout,
                                      "--variant", variant, "--init-az", az_path,
                                      "--epochs", "0", "--val-mod", "0"])
                self.assertIn("initialized weights", txt)
                with open(az_path, "rb") as f:
                    az_bytes = f.read()
                with open(out_az, "rb") as f:
                    out_bytes = f.read()
                self.assertEqual(out_bytes, az_bytes)
                fresh = az_model.AzNet(L, variant=variant)
                az_train.load_az_weights(fresh, out_az)
                md = max(float((fresh.state_dict()[k].float() - state[k].float()).abs().max())
                         for k in state)
                self.assertEqual(md, 0.0, f"init-az {variant} max diff {md}")

                # --init-ckpt (checkpoint dict and raw state dict)
                for tag, pt in (("ckpt", ckpt_path), ("raw", raw_path)):
                    out_pt = os.path.join(td, f"out_{tag}_{variant}.az")
                    txt = self._run_main(["--data", dd, "--out", out_pt,
                                          "--io", os.path.join(td, f"out_{tag}_{variant}.io"),
                                          "--device", "cpu", "--layout", layout,
                                          "--variant", variant, "--init-ckpt", pt,
                                          "--epochs", "0", "--val-mod", "0"])
                    self.assertIn("initialized weights", txt)
                    fresh2 = az_model.AzNet(L, variant=variant)
                    az_train.load_az_weights(fresh2, out_pt)
                    md2 = max(float((fresh2.state_dict()[k].float() - state[k].float()).abs().max())
                              for k in state)
                    self.assertEqual(md2, 0.0, f"init-ckpt {tag} {variant} max diff {md2}")

                # wrong variant is rejected by load_az_weights
                wrong = "conv1d" if variant == "conv2d" else "conv2d"
                with self.assertRaises(ValueError):
                    az_train.load_az_weights(az_model.AzNet(L, variant=wrong), az_path)

            # mutually exclusive flags
            with self.assertRaises(SystemExit):
                az_train.main(["--data", dd, "--out", os.path.join(td, "x.az"),
                               "--device", "cpu", "--layout", layout,
                               "--init-ckpt", os.path.join(td, "init_conv2d.pt"),
                               "--init-az", os.path.join(td, "init_conv2d.az")])

    # W1-5 ----------------------------------------------------------------
    def test_w1_freeze_v_trains_only_fork_branch(self):
        L = az_model.load_layout()
        with tempfile.TemporaryDirectory() as td:
            dd = os.path.join(td, "data")
            recs = []
            for gid in range(1, 6):
                for r in (3, 9):  # all FLAG_HAS_CAND_WDL fork records
                    recs.append(make_synthetic_record(gid, r))
            self.assertTrue(all(int(x["flags"]) & az_data.FLAG_HAS_CAND_WDL for x in recs))
            _w1_write_full(dd, recs)
            layout = os.path.join(td, "layout.json")
            import json
            with open(layout, "w") as f:
                json.dump(L, f)
            torch.manual_seed(77)
            init_net = az_model.AzNet(L)
            init_az = os.path.join(td, "init_freeze.az")
            init_net.export(init_az)
            base = {k: v.detach().cpu().clone() for k, v in init_net.state_dict().items()}

            args = az_train.build_parser().parse_args([
                "--data", dd, "--out", "x.az", "--device", "cpu", "--layout", layout,
                "--freeze-v", "--q-weight", "1.0", "--pol-weight", "0.5",
                "--val-mod", "5", "--steps", "5", "--batch", "8", "--lr", "0.01",
                "--weight-decay", "0.0", "--prefetch", "0"])
            ds = az_data.open_dataset(dd, valid_only=True)
            try:
                train_idx, _val_idx = az_train.game_split(ds.game_id, 5)
                batch = ds.fetch_batch(train_idx)
            finally:
                ds.close()
            tb = az_train._to_torch_batch(batch, torch.device("cpu"))
            net0 = az_model.AzNet(L)
            az_train.load_az_weights(net0, init_az)
            net0.train()
            with torch.no_grad():
                _, _, _, lq0, lp0 = az_train._batch_losses(net0, tb, args)

            out = os.path.join(td, "freeze.az")
            iop = os.path.join(td, "freeze.io")
            ck = os.path.join(td, "freeze.pt")
            txt = self._run_main(["--data", dd, "--save-ckpt", ck, "--device", "cpu",
                                  "--layout", layout, "--out", out, "--io", iop,
                                  "--init-az", init_az, "--freeze-v",
                                  "--q-weight", "1.0", "--pol-weight", "0.5",
                                  "--val-mod", "5", "--steps", "5", "--batch", "8",
                                  "--lr", "0.01", "--weight-decay", "0.0", "--prefetch", "0"])
            state = torch.load(ck, map_location="cpu", weights_only=False)["state_dict"]
            frozen_prefixes = ("conv1.", "conv2.", "convs.", "state.", "v_wdl.", "v_aux.")
            trainable_prefixes = ("cand.", "joint.", "dq_wdl.", "pol.")
            for k in base:
                diff = float((state[k].float() - base[k].float()).abs().max())
                if k.startswith(frozen_prefixes):
                    self.assertEqual(diff, 0.0, f"frozen parameter changed: {k}")
            for pref in trainable_prefixes:
                keys = [k for k in base if k.startswith(pref)]
                self.assertTrue(keys, pref)
                md = max(float((state[k].float() - base[k].float()).abs().max()) for k in keys)
                self.assertGreater(md, 0.0, f"trainable branch {pref} did not change")

            net1 = az_model.AzNet(L)
            net1.load_state_dict(state)
            net1.train()
            with torch.no_grad():
                _, _, _, lq1, lp1 = az_train._batch_losses(net1, tb, args)
            self.assertLess(float(lq1), float(lq0), "fork Q loss did not decrease")
            self.assertLess(float(lp1), float(lp0), "fork policy loss did not decrease")
            self.assertIn("val_fork_q_ce=", txt)

    # W1-6 ----------------------------------------------------------------
    def test_w1_q_fork_only_and_pol_fork_only(self):
        L = az_model.load_layout()
        with tempfile.TemporaryDirectory() as td:
            dd = os.path.join(td, "data")
            # r=1,4 trajectory records; r=3,9 fork records
            recs = [make_synthetic_record(1, r) for r in (1, 3, 4, 9)]
            path = _w1_write_full(dd, recs)
            ds = az_data.open_dataset(path, valid_only=True)
            try:
                batch = ds.fetch_batch(np.arange(len(ds), dtype=np.int64))
            finally:
                ds.close()
            tb_a = az_train._to_torch_batch(batch, torch.device("cpu"))
            net = az_model.AzNet(L)
            net.train()
            args = az_train.build_parser().parse_args([
                "--data", dd, "--out", "x.az", "--device", "cpu",
                "--q-weight", "1.0", "--pol-weight", "0.5",
                "--q-fork-only", "--pol-fork-only"])

            def clone_tb(tb):
                return {k: (v.clone() if torch.is_tensor(v) else v) for k, v in tb.items()}

            tb_b = clone_tb(tb_a)
            is_fork_pos = (tb_a["flags"].long() & az_data.FLAG_HAS_CAND_WDL) != 0
            traj_pos = torch.nonzero(~is_fork_pos, as_tuple=False).squeeze(1)
            self.assertGreater(int(traj_pos.numel()), 0)
            self.assertGreater(int(is_fork_pos.sum().item()), 0)
            # change result/class and policy of trajectory records only
            tb_b["cls"][traj_pos] = (tb_b["cls"][traj_pos] + 1) % 3
            row_sel = torch.isin(tb_a["owner"].long(), traj_pos)
            tb_b["policy"][row_sel] = torch.where(tb_b["policy"][row_sel] >= 0.0,
                                                  torch.full_like(tb_b["policy"][row_sel], 0.2),
                                                  tb_b["policy"][row_sel])
            tb_b["chosen_row"][traj_pos] = torch.where(
                tb_b["chosen_row"][traj_pos] >= 0,
                tb_b["chosen_row"][traj_pos] - 1,
                tb_b["chosen_row"][traj_pos])
            total_a, lv_a, la_a, lq_a, lp_a = az_train._batch_losses(net, tb_a, args)
            total_b, lv_b, la_b, lq_b, lp_b = az_train._batch_losses(net, tb_b, args)
            self.assertTrue(torch.equal(lq_a, lq_b), "q_fork_only l_q changed with trajectory targets")
            self.assertTrue(torch.equal(lp_a, lp_b), "pol_fork_only l_pol changed with trajectory policy")
            self.assertFalse(torch.equal(lv_a, lv_b))
            # sanity: without the flags these losses ARE affected by trajectory targets
            args_off = az_train.build_parser().parse_args([
                "--data", dd, "--out", "x.az", "--device", "cpu",
                "--q-weight", "1.0", "--pol-weight", "0.5"])
            _, _, _, lq_off_a, lp_off_a = az_train._batch_losses(net, tb_a, args_off)
            _, _, _, lq_off_b, lp_off_b = az_train._batch_losses(net, tb_b, args_off)
            self.assertFalse(torch.equal(lq_off_a, lq_off_b))
            self.assertFalse(torch.equal(lp_off_a, lp_off_b))

            # masked cand_wdl rows get exact zero Q gradient under fork_only
            torch.manual_seed(3)
            owner = torch.tensor([0, 0, 0, 0, 1, 1, 1, 2, 2, 2], dtype=torch.long)
            M = int(owner.numel())
            q = torch.randn(M, 3, requires_grad=True)
            v = torch.randn(3, 3)
            cand_wdl = torch.full((M, 3), -1.0)
            cand_wdl[5] = torch.tensor([0.2, 0.3, 0.5])
            cand_wdl[6] = torch.tensor([0.6, 0.2, 0.2])
            flags = torch.tensor([az_data.FLAG_LABEL_VALID,
                                  az_data.FLAG_LABEL_VALID | az_data.FLAG_HAS_CAND_WDL,
                                  az_data.FLAG_LABEL_VALID | az_data.FLAG_HAS_CAND_WDL],
                                 dtype=torch.long)
            chosen_row = torch.tensor([2, -1, 8], dtype=torch.long)
            cls = torch.tensor([0, 1, 2], dtype=torch.long)
            loss = az_train.q_loss(q, v, owner, cand_wdl, flags, chosen_row, cls,
                                   dq_reg=0.0, fork_only=True)
            loss.backward()
            masked = cand_wdl[:, 0] < 0.0
            self.assertEqual(float(q.grad[masked].abs().max()), 0.0)
            self.assertGreater(float(q.grad[~masked].abs().max()), 0.0)
            # changing trajectory result has exact zero effect on fork-only Q loss
            q2 = q.detach().clone().requires_grad_(True)
            cls2 = cls.clone()
            cls2[0] = (cls2[0] + 1) % 3
            loss2 = az_train.q_loss(q2, v, owner, cand_wdl, flags, chosen_row, cls2,
                                    dq_reg=0.0, fork_only=True)
            loss2.backward()
            self.assertTrue(torch.equal(loss.detach(), loss2.detach()))
            self.assertTrue(torch.equal(q.grad, q2.grad))

            # masked policy rows (including trajectory rows under pol_fork_only) get zero gradient
            pol_owner = torch.tensor([0, 0, 1, 1, 1, 2, 2], dtype=torch.long)
            pol_policy = torch.tensor([0.5, 0.5, 0.4, 0.6, -1.0, 0.3, 0.7],
                                      dtype=torch.float32)
            fork_pos = np.array([False, True, True])  # only positions 1 and 2 are fork
            row_keep = fork_pos[pol_owner.numpy()]
            policy_fork = torch.from_numpy(np.where(row_keep, pol_policy.numpy(), -1.0))
            pol = torch.randn(7, requires_grad=True)
            lpol = az_train.masked_policy_loss(pol, policy_fork, pol_owner, num_positions=3)
            lpol.backward()
            self.assertEqual(float(pol.grad[policy_fork < 0.0].abs().max()), 0.0)
            self.assertGreater(float(pol.grad[policy_fork >= 0.0].abs().max()), 0.0)

    # W1-7 ----------------------------------------------------------------
    def test_w1_fork_batch_frac_and_fork_validation_metrics(self):
        with tempfile.TemporaryDirectory() as td:
            dd = os.path.join(td, "data")
            traj_rs = [1, 2, 4, 5, 7, 8, 10, 11, 13, 14]
            recs = []
            for gid in (1, 2, 3, 4):
                for r in traj_rs:
                    recs.append(make_synthetic_record(gid, r))
            for gid in (1, 2, 3, 4):
                recs.append(make_synthetic_record(gid, 3))
            for gid in (5, 10):
                for r in (3, 9):
                    recs.append(make_synthetic_record(gid, r))
            _w1_write_full(dd, recs)
            out = os.path.join(td, "frac.az")
            iop = os.path.join(td, "frac.io")
            recorded = []
            orig_losses = az_train._batch_losses

            def wrapped(net, tb, args):
                fl = tb["flags"].detach().cpu().numpy()
                recorded.append((int(fl.size),
                                 int(np.sum((fl & az_data.FLAG_HAS_CAND_WDL) != 0))))
                return orig_losses(net, tb, args)

            buf = io.StringIO()
            with mock.patch.object(az_train, "_batch_losses", new=wrapped):
                with contextlib.redirect_stdout(buf):
                    az_train.main(["--data", dd, "--out", out, "--io", iop,
                                   "--device", "cpu", "--variant", "conv2d",
                                   "--epochs", "1", "--batch", "8", "--seed", "0",
                                   "--val-mod", "5", "--fork-batch-frac", "0.5",
                                   "--q-weight", "1.0", "--pol-weight", "0.5"])
            txt = buf.getvalue()
            self.assertIn("fork_train 4 fork_val 4", txt)
            # 40 traj records, 4 traj per batch -> 10 steps/epoch, every batch has fork rows
            self.assertEqual(len(recorded), 10)
            for bsz, nfork in recorded:
                self.assertGreaterEqual(nfork, 1)
                self.assertEqual(bsz, 8)
                self.assertLessEqual(nfork, 4)
            epoch_lines = [l for l in txt.splitlines() if l.startswith("epoch ")]
            self.assertEqual(len(epoch_lines), 1)
            for line in epoch_lines:
                self.assertRegex(line, r"fetch=[0-9.]+s step=[0-9.]+s")
            val_lines = [l for l in txt.splitlines() if l.startswith("val epoch")]
            self.assertEqual(len(val_lines), 1)
            found_fork = False
            for line in val_lines:
                d = {k: float(v) for k, v in re.findall(
                    r"(\w+)=([-+]?[0-9]*\.?[0-9]+(?:[eE][-+]?[0-9]+)?|nan)", line)}
                for key in ("val_fork_q_ce", "val_fork_pol_ce", "val_fork_top1", "val_fork_r"):
                    self.assertIn(key, d, line)
                    self.assertTrue(np.isfinite(d[key]), f"{key} not finite in {line}")
                found_fork = True
            self.assertTrue(found_fork)

    # W1-8 ----------------------------------------------------------------
    def test_w1_cli_selftest_and_check(self):
        with tempfile.TemporaryDirectory() as td:
            path = write_v2_file(os.path.join(td, "tiny.azd"),
                                 [make_synthetic_record(1, r) for r in range(4)],
                                 encode_version=5, state_size=780, cand_size=299, n_aux=3)
            # in-process equivalents of `az_model.py selftest <td>` and `az_data.py --check <path>`
            az_model.selftest(td)
            self.assertTrue(os.path.exists(os.path.join(td, "selftest.az")))
            self.assertTrue(os.path.exists(os.path.join(td, "selftest.io")))
            self.assertTrue(os.path.exists(os.path.join(td, "selftest2d.az")))
            self.assertTrue(os.path.exists(os.path.join(td, "selftest2d.io")))
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = az_data.main(["--check", path])
            out = buf.getvalue()
            self.assertEqual(rc, 0)
            self.assertIn("format_version=2", out)
            self.assertIn("records=4", out)
            self.assertIn("hash=", out)


# ---------------------------------------------------------------------- W6a tests
class TestW6aFeatures(unittest.TestCase):
    def _run_main(self, argv):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            az_train.main(argv)
        return buf.getvalue()

    def _layout_file(self, td):
        import json
        L = az_model.load_layout()
        path = os.path.join(td, "layout.json")
        with open(path, "w") as f:
            json.dump(L, f)
        return L, path

    # W6a-2 ----------------------------------------------------------------
    def test_w6a_val_fold_partition(self):
        gids = np.repeat(np.arange(25, dtype=np.int32), 3)  # 25 games, 75 records
        all_idx = np.arange(gids.size, dtype=np.int64)
        seen = np.zeros(gids.size, dtype=np.int64)
        val_sets = []
        for fold in range(5):
            tr, va = az_train.game_split(gids, 5, fold)
            self.assertEqual(tr.size + va.size, gids.size)
            self.assertEqual(np.intersect1d(tr, va).size, 0)
            self.assertTrue(np.all(gids[va] % 5 == fold))
            self.assertTrue(np.all(gids[tr] % 5 != fold))
            trg = set(int(x) for x in np.unique(gids[tr]))
            vag = set(int(x) for x in np.unique(gids[va]))
            self.assertEqual(len(trg & vag), 0)
            self.assertEqual(vag, set(range(fold, 25, 5)))
            seen[va] += 1
            val_sets.append(va)
        # validation folds partition all records exactly once, zero overlap between any two folds
        self.assertTrue(np.all(seen == 1))
        for i in range(5):
            for j in range(i + 1, 5):
                self.assertEqual(np.intersect1d(val_sets[i], val_sets[j]).size, 0)
        # default val_fold=0 is the old behaviour
        tr_def, va_def = az_train.game_split(gids, 5)
        tr0, va0 = az_train.game_split(gids, 5, 0)
        np.testing.assert_array_equal(tr_def, tr0)
        np.testing.assert_array_equal(va_def, va0)
        # val_mod <= 0 ignores val_fold and gives all-train
        tr_none, va_none = az_train.game_split(gids, 0, 3)
        np.testing.assert_array_equal(tr_none, all_idx)
        self.assertEqual(va_none.size, 0)
        # invalid folds raise in the helper
        with self.assertRaises(ValueError):
            az_train.game_split(gids, 5, 5)
        with self.assertRaises(ValueError):
            az_train.game_split(gids, 5, -1)
        # invalid folds raise SystemExit from the CLI
        for bad in ("5", "-1"):
            with self.assertRaises(SystemExit):
                az_train.main(["--data", "dummy", "--out", "x.az",
                               "--val-mod", "5", "--val-fold", bad])

    # W6a-3 ----------------------------------------------------------------
    def _bn_train_steps(self, net, L, steps=3):
        """3 training steps incl. a B=1 / single-candidate batch to exercise BN safety."""
        torch.manual_seed(123)
        opt = torch.optim.AdamW(net.parameters(), lr=5e-3, weight_decay=0.0)
        net.train()
        for step in range(steps):
            if step == 0:
                # B = 1 and N = 1: BatchNorm1d training path would crash without the fallback
                B, N = 1, 1
                st = torch.randn(B, L["STATE"])
                ca = torch.randn(N, L["CAND"])
                owner = torch.zeros(N, dtype=torch.long)
            else:
                B, N = 4, 6
                st = torch.randn(B, L["STATE"])
                ca = torch.randn(N, L["CAND"])
                owner = torch.tensor([0, 0, 1, 2, 2, 2], dtype=torch.long)
            v_wdl, v_aux, q_wdl, pol = net(st, ca, owner, detach_v=True)
            loss = (v_wdl.pow(2).mean() + v_aux.pow(2).mean() +
                    q_wdl.pow(2).mean() + pol.pow(2).mean())
            opt.zero_grad(set_to_none=True)
            loss.backward()
            opt.step()

    def test_w6a_bn_folding_exact_v3_parity(self):
        L = az_model.load_layout()
        with tempfile.TemporaryDirectory() as td:
            for variant, vid in (("conv2d", 1), ("conv1d", 0)):
                torch.manual_seed(42)
                net = az_model.AzNet(L, variant=variant, bn=True)
                self.assertTrue(net.bn)
                # BN modules exist only when bn=True
                bn_mods = ([net.bn_conv1, net.bn_conv2] if variant == "conv1d"
                           else list(net.conv_bns)) + [net.bn_state, net.bn_cand, net.bn_joint]
                for m in bn_mods:
                    self.assertIsNotNone(m.running_mean)
                self._bn_train_steps(net, L, steps=3)
                # running stats and affine params must be non-trivial after training
                for m in bn_mods:
                    self.assertGreater(float(m.running_mean.abs().max()), 0.0)
                    self.assertGreater(float((m.running_var - 1.0).abs().max()), 0.0)
                    self.assertGreater(float((m.weight.detach() - 1.0).abs().max()), 0.0)
                    self.assertGreater(float(m.bias.detach().abs().max()), 0.0)

                plain = az_model.AzNet(L, variant=variant, bn=False)
                self.assertFalse(plain.bn)
                self.assertFalse(any("bn" in k or k.startswith("conv_bns") for k in plain.state_dict()))
                plain_path = os.path.join(td, f"plain_{variant}.az")
                plain.export(plain_path)
                bn_path = os.path.join(td, f"bn_{variant}.az")
                net.eval()
                net.export(bn_path)
                with open(bn_path, "rb") as f:
                    bdata = f.read()
                self.assertEqual(bdata[:4], b"V3AZ")
                self.assertEqual(struct.unpack_from("<9I", bdata, 4),
                                 (3, 5, 780, 299, 128, 64, 64, 3, vid))
                # exact byte size identical to non-BN export
                self.assertEqual(len(bdata), os.path.getsize(plain_path))

                loaded = az_model.AzNet(L, variant=variant, bn=False)
                az_train.load_az_weights(loaded, bn_path)
                g = torch.Generator().manual_seed(2026)
                st = torch.randn(4, L["STATE"], generator=g)
                ca = torch.randn(7, L["CAND"], generator=g)
                owner = torch.tensor([0, 0, 1, 1, 1, 3, 3], dtype=torch.long)
                net.eval()
                loaded.eval()
                with torch.no_grad():
                    out_bn = net(st, ca, owner, detach_v=False)
                    out_loaded = loaded(st, ca, owner, detach_v=False)
                names = ("v_wdl", "v_aux", "q_wdl", "pol")
                diffs = {}
                for name, a, b in zip(names, out_bn, out_loaded):
                    md = float((a - b).abs().max())
                    diffs[name] = md
                    self.assertLess(md, 1e-5, f"{variant} {name} max abs diff {md}")
                print(f"[w6a] BN fold parity {variant}: " +
                      " ".join(f"{k}={diffs[k]:.6e}" for k in names) +
                      f" max_abs_diff={max(diffs.values()):.6e}")
            # --bn + --init-az must be rejected
            with self.assertRaises(SystemExit):
                az_train.main(["--data", "dummy", "--out", "x.az", "--bn", "--init-az", "x.az"])

    # W6a-4 ----------------------------------------------------------------
    def test_w6a_bn_freeze_v_keeps_running_stats_fixed(self):
        with tempfile.TemporaryDirectory() as td:
            L, layout = self._layout_file(td)
            dd = os.path.join(td, "data")
            recs = []
            for gid in range(1, 6):
                for r in (3, 9):  # all FLAG_HAS_CAND_WDL fork records
                    recs.append(make_synthetic_record(gid, r))
            self.assertTrue(all(int(x["flags"]) & az_data.FLAG_HAS_CAND_WDL for x in recs))
            _w1_write_full(dd, recs)
            out1 = os.path.join(td, "bn1.az")
            ck1 = os.path.join(td, "bn1.pt")
            self._run_main(["--data", dd, "--out", out1, "--io", out1[:-3] + ".io",
                            "--device", "cpu", "--layout", layout, "--bn",
                            "--steps", "2", "--batch", "4", "--seed", "0", "--val-mod", "0",
                            "--q-weight", "1.0", "--pol-weight", "0.5", "--lr", "0.01",
                            "--weight-decay", "0.0", "--prefetch", "0", "--save-ckpt", ck1])
            ckpt1 = torch.load(ck1, map_location="cpu", weights_only=False)
            self.assertTrue(ckpt1.get("bn") is True)
            state1 = ckpt1["state_dict"]
            self.assertIn("bn_state.running_mean", state1)
            self.assertIn("conv_bns.0.running_mean", state1)
            # BN stats are non-trivial after the initial 2 steps
            self.assertGreater(float(state1["bn_state.running_mean"].abs().max()), 0.0)
            self.assertGreater(float((state1["conv_bns.0.running_var"] - 1.0).abs().max()), 0.0)

            out2 = os.path.join(td, "bn2.az")
            ck2 = os.path.join(td, "bn2.pt")
            self._run_main(["--data", dd, "--out", out2, "--io", out2[:-3] + ".io",
                            "--device", "cpu", "--layout", layout, "--init-ckpt", ck1,
                            "--bn", "--freeze-v", "--q-weight", "1.0", "--pol-weight", "0.5",
                            "--steps", "3", "--batch", "4", "--seed", "0", "--val-mod", "0",
                            "--lr", "0.01", "--weight-decay", "0.0", "--prefetch", "0",
                            "--save-ckpt", ck2])
            state2 = torch.load(ck2, map_location="cpu", weights_only=False)["state_dict"]
            frozen_prefixes = ("convs.", "state.", "v_wdl.", "v_aux.", "conv_bns.", "bn_state.")
            trainable_prefixes = ("cand.", "joint.", "dq_wdl.", "pol.")
            checked_frozen = 0
            for k in state1:
                if k.startswith(frozen_prefixes):
                    checked_frozen += 1
                    diff = float((state2[k].float() - state1[k].float()).abs().max())
                    self.assertEqual(diff, 0.0, f"frozen parameter/buffer changed: {k} ({diff})")
            self.assertGreater(checked_frozen, 0)
            for pref in trainable_prefixes:
                keys = [k for k in state1 if k.startswith(pref)]
                self.assertTrue(keys, pref)
                md = max(float((state2[k].float() - state1[k].float()).abs().max()) for k in keys)
                self.assertGreater(md, 0.0, f"trainable branch {pref} did not change")
            cand_bn_keys = [k for k in state1 if k.startswith(("bn_cand.", "bn_joint."))]
            self.assertTrue(cand_bn_keys)
            md_cbn = max(float((state2[k].float() - state1[k].float()).abs().max())
                         for k in cand_bn_keys)
            self.assertGreater(md_cbn, 0.0, "candidate BN branch did not change")

    # W6a-5 ----------------------------------------------------------------
    def test_w6a_ema_updates_and_exports_ema_weights(self):
        with tempfile.TemporaryDirectory() as td:
            L, layout = self._layout_file(td)
            dd = os.path.join(td, "data")
            recs = []
            for gid in range(1, 7):
                for r in range(12):
                    recs.append(make_synthetic_record(gid, r))
            _w1_write_full(dd, recs)
            common = ["--data", dd, "--device", "cpu", "--layout", layout,
                      "--steps", "4", "--batch", "8", "--seed", "0",
                      "--val-mod", "5", "--val-fold", "0",
                      "--q-weight", "1.0", "--pol-weight", "0.5", "--prefetch", "0"]
            out_ema = os.path.join(td, "ema.az")
            io_ema = os.path.join(td, "ema.io")
            ck_ema = os.path.join(td, "ema.pt")
            txt_ema = self._run_main(common + ["--ema-decay", "0.9", "--out", out_ema,
                                               "--io", io_ema, "--save-ckpt", ck_ema])
            out_raw = os.path.join(td, "raw.az")
            io_raw = os.path.join(td, "raw.io")
            ck_raw = os.path.join(td, "raw.pt")
            txt_raw = self._run_main(common + ["--ema-decay", "0.0", "--out", out_raw,
                                               "--io", io_raw, "--save-ckpt", ck_raw])
            self.assertIn("val final:", txt_ema)
            self.assertIn("val final:", txt_raw)
            for key in ("l_d20=", "l_a30=", "l_r60="):
                self.assertIn(key, txt_ema)
            ckpt_ema = torch.load(ck_ema, map_location="cpu", weights_only=False)
            ckpt_raw = torch.load(ck_raw, map_location="cpu", weights_only=False)
            self.assertFalse(bool(ckpt_ema.get("bn")))
            state_ema = ckpt_ema["state_dict"]
            state_raw = ckpt_raw["state_dict"]
            self.assertEqual(set(state_ema), set(state_raw))
            for k, v in state_ema.items():
                self.assertTrue(bool(torch.isfinite(v.float()).all()), f"non-finite EMA {k}")
            md = max(float((state_ema[k].float() - state_raw[k].float()).abs().max())
                     for k in state_ema)
            self.assertGreater(md, 0.0, "EMA weights equal final raw weights")
            # exported .az must contain the EMA weights (not the final raw weights)
            net_ema = az_model.AzNet(L)
            net_ema.load_state_dict(state_ema)
            rebuilt = os.path.join(td, "rebuilt_ema.az")
            net_ema.export(rebuilt)
            with open(out_ema, "rb") as f:
                b_ema = f.read()
            with open(rebuilt, "rb") as f:
                b_rebuilt = f.read()
            with open(out_raw, "rb") as f:
                b_raw = f.read()
            self.assertEqual(b_ema, b_rebuilt)
            self.assertNotEqual(b_ema, b_raw)
            # evaluate() must also use the EMA weights: compare reported metric against net_ema
            net_raw = az_model.AzNet(L)
            net_raw.load_state_dict(state_raw)
            ds = az_data.open_dataset(dd, valid_only=True)
            try:
                _tr, val_idx = az_train.game_split(ds.game_id, 5, 0)
                met_ema = az_train.evaluate(net_ema, ds, val_idx, batch_size=8,
                                            device=torch.device("cpu"))
                met_raw = az_train.evaluate(net_raw, ds, val_idx, batch_size=8,
                                            device=torch.device("cpu"))
            finally:
                ds.close()
            final_line = [l for l in txt_ema.splitlines() if l.startswith("val final:")][-1]
            d = {k: float(v) for k, v in re.findall(
                r"(\w+)=([-+]?[0-9]*\.?[0-9]+(?:[eE][-+]?[0-9]+)?|nan)", final_line)}
            self.assertAlmostEqual(d["val_v_ce"], met_ema["val_v_ce"], places=5)
            self.assertGreater(abs(d["val_v_ce"] - met_raw["val_v_ce"]), 1e-6)
            # invalid --ema-decay values are rejected
            for bad in ("1.0", "-0.1", "1e9"):
                with self.assertRaises(SystemExit):
                    az_train.main(["--data", "dummy", "--out", "x.az", "--ema-decay", bad])

    # W6a-6 ----------------------------------------------------------------
    def test_w6a_aux_subweights(self):
        torch.manual_seed(5)
        va = torch.randn(4, 3, requires_grad=True)
        aux_t = torch.tensor([
            [1.0, 5.0, 4.0],
            [0.0, -3.0, 0.0],
            [1.0, 2.0, -2.0],
            [0.0, 7.0, 10.0],
        ], dtype=torch.float32)
        flags = torch.tensor([
            az_data.FLAG_LABEL_VALID,
            az_data.FLAG_LABEL_VALID | az_data.FLAG_CENSORED_20S,
            az_data.FLAG_LABEL_VALID | az_data.FLAG_CENSORED_30S,
            az_data.FLAG_LABEL_VALID | az_data.FLAG_CENSORED_20S | az_data.FLAG_CENSORED_30S,
        ], dtype=torch.long)
        total, l_d20, l_a30, l_r60 = az_train.aux_loss(
            va, aux_t, flags, d20_weight=3.0, a30_weight=0.0, r60_weight=0.0,
            return_parts=True)
        self.assertTrue(torch.equal(total.detach(), 3.0 * l_d20.detach()))
        total.backward()
        self.assertEqual(float(va.grad[:, 1].abs().max()), 0.0)
        self.assertEqual(float(va.grad[:, 2].abs().max()), 0.0)
        self.assertGreater(float(va.grad[:, 0].abs().max()), 0.0)
        # default return_parts=False is still a scalar matching the unit-weight sum
        va2 = va.detach().clone().requires_grad_(True)
        base = az_train.aux_loss(va2, aux_t, flags)
        self.assertEqual(tuple(base.shape), ())
        m20 = (flags & az_data.FLAG_CENSORED_20S) == 0
        m30 = (flags & az_data.FLAG_CENSORED_30S) == 0
        ref_d20 = F.binary_cross_entropy_with_logits(va2.detach()[m20, 0], aux_t[m20, 0])
        ref_a30 = F.smooth_l1_loss(va2.detach()[m30, 1], aux_t[m30, 1] / 10.0)
        ref_r60 = F.smooth_l1_loss(va2.detach()[:, 2], aux_t[:, 2] / 10.0)
        self.assertLess(abs(float(base.detach()) - float(ref_d20 + ref_a30 + ref_r60)), 1e-6)
        # weighted sum of all three parts
        t2, d2, a2, r2 = az_train.aux_loss(va2, aux_t, flags, d20_weight=2.0, a30_weight=0.5,
                                           r60_weight=1.5, return_parts=True)
        self.assertLess(abs(float(t2.detach()) -
                            float((2.0 * d2 + 0.5 * a2 + 1.5 * r2).detach())), 1e-6)
        # empty batch safe with return_parts=True
        z = torch.zeros((0, 3), requires_grad=True)
        out_empty = az_train.aux_loss(z, torch.zeros((0, 3)), torch.zeros((0,), dtype=torch.long),
                                      return_parts=True)
        self.assertEqual(len(out_empty), 4)
        for part in out_empty:
            self.assertEqual(float(part.detach()), 0.0)
        # negative aux weights are rejected by the CLI
        for flag in ("--d20-weight", "--a30-weight", "--r60-weight"):
            with self.assertRaises(SystemExit):
                az_train.main(["--data", "dummy", "--out", "x.az", flag, "-0.5"])

        # epoch training log lines print l_d20/l_a30/l_r60 after l_aux
        with tempfile.TemporaryDirectory() as td:
            L, layout = self._layout_file(td)
            dd = os.path.join(td, "data")
            _w1_write_full(dd, [make_synthetic_record(1, r) for r in range(4)])
            txt = self._run_main(["--data", dd, "--out", os.path.join(td, "a.az"),
                                  "--io", os.path.join(td, "a.io"),
                                  "--device", "cpu", "--layout", layout,
                                  "--epochs", "1", "--batch", "4", "--seed", "0",
                                  "--val-mod", "0", "--q-weight", "1.0", "--pol-weight", "0.5",
                                  "--prefetch", "0"])
            epoch_lines = [l for l in txt.splitlines() if l.startswith("epoch ")]
            self.assertEqual(len(epoch_lines), 1, msg=txt)
            line = epoch_lines[0]
            i_aux = line.index("l_aux")
            i_d20 = line.index("l_d20=")
            i_a30 = line.index("l_a30=")
            i_r60 = line.index("l_r60=")
            self.assertLess(i_aux, i_d20)
            self.assertLess(i_d20, i_a30)
            self.assertLess(i_a30, i_r60)


# ---------------------------------------------------------------------- W1 synthetic throughput benchmark
def _w1_write_benchmark_azd(path, n_records=4000, n_cands=8, state_size=780, cand_size=299, n_aux=3):
    """Write a ~51 MB synthetic v2 .azd with 8 candidates per record (mixed trajectory/fork)."""
    rng = np.random.default_rng(2026)
    state = rng.standard_normal(state_size).astype(np.float32)
    cands = rng.standard_normal((n_cands, cand_size)).astype(np.float32)
    aux = rng.standard_normal(n_aux).astype(np.float32)
    policy = np.full(n_cands, 1.0 / n_cands, dtype=np.float32)
    cw = rng.random((n_cands, 3)).astype(np.float32)

    def gen():
        for i in range(n_records):
            flags = az_data.FLAG_LABEL_VALID
            rec = dict(n_cands=n_cands, chosen=i % n_cands, flags=flags, t_ms=i * 10,
                       decision=i, game_id=i // 50 + 1,
                       result=(1 if i % 3 == 0 else (-1 if i % 3 == 1 else 0)),
                       aux=aux, state=state, cands=cands, policy=policy)
            if i % 8 == 0:
                rec["flags"] = flags | az_data.FLAG_HAS_CAND_WDL
                rec["cand_wdl"] = cw
            yield rec

    write_v2_file(path, gen(), encode_version=5, state_size=state_size,
                  cand_size=cand_size, n_aux=n_aux)
    return path


def _w1_time_fetch(ds, indices, batch_size, state_only, repeats=3):
    times = []
    for _ in range(repeats):
        t = time.perf_counter()
        for start in range(0, int(indices.size), batch_size):
            ds.fetch_batch(indices[start:start + batch_size], state_only=state_only)
        times.append(time.perf_counter() - t)
    return min(times), statistics.median(times)


def run_throughput_benchmark(out_dir=None, n_records=4000, batch_size=256, repeats=3):
    """Measure 1 synthetic epoch (4000 records, batch 256, CPU); returns a dict of timings."""
    import json
    import torch.nn.functional as F
    owned = out_dir is None
    td = tempfile.mkdtemp(prefix="az_w1_bench_") if owned else out_dir
    os.makedirs(td, exist_ok=True)
    try:
        path = os.path.join(td, "bench_4000.azd")
        t_write = time.perf_counter()
        _w1_write_benchmark_azd(path, n_records=n_records)
        write_s = time.perf_counter() - t_write
        size_mb = os.path.getsize(path) / (1024.0 * 1024.0)

        # fetch_batch full vs state_only, cold cache vs RAM cache
        with az_data.open_dataset(path, valid_only=False, cache_states=False) as ds:
            N = len(ds)
            indices = np.arange(N, dtype=np.int64)
            full_min, full_med = _w1_time_fetch(ds, indices, batch_size, False, repeats)
            so_nocache_min, so_nocache_med = _w1_time_fetch(ds, indices, batch_size, True, repeats)
            t_cache = time.perf_counter()
            ds.enable_state_cache()
            cache_build_s = time.perf_counter() - t_cache
            so_cache_after_enable_min, _ = _w1_time_fetch(ds, indices, batch_size, True, repeats)
        with az_data.open_dataset(path, valid_only=False, cache_states=True) as ds_c:
            so_cache_min, so_cache_med = _w1_time_fetch(ds_c, indices, batch_size, True, repeats)
            full_cache_min, _ = _w1_time_fetch(ds_c, indices, batch_size, False, repeats)

        # network step timing: old full-forward V-only path vs new V-only fast path
        L = az_model.load_layout()
        device = torch.device("cpu")
        args = az_train.build_parser().parse_args([
            "--data", path, "--out", os.path.join(td, "bench_out.az"),
            "--device", "cpu", "--q-weight", "0", "--pol-weight", "0",
            "--batch", str(batch_size)])
        old_num_threads = torch.get_num_threads()
        torch.set_num_threads(1)
        torch.manual_seed(0)
        net_old = az_model.AzNet(L)
        net_new = az_model.AzNet(L)
        net_new.load_state_dict(net_old.state_dict())
        opt_old = torch.optim.AdamW(net_old.parameters(), lr=args.lr,
                                    weight_decay=args.weight_decay)
        opt_new = torch.optim.AdamW(net_new.parameters(), lr=args.lr,
                                    weight_decay=args.weight_decay)
        ds = az_data.open_dataset(path, valid_only=False, cache_states=True)
        try:
            full_tbs, fast_tbs = [], []
            for start in range(0, N, batch_size):
                idx = indices[start:start + batch_size]
                full_tbs.append(az_train._to_torch_batch(ds.fetch_batch(idx, state_only=False), device))
                fast_tbs.append(az_train._to_torch_batch(ds.fetch_batch(idx, state_only=True), device))

            def old_step(net, opt, tb):
                st, ca, owner = tb["st"], tb["ca"], tb["owner"]
                v_wdl, v_aux, _q_wdl, _pol = net(st, ca, owner, detach_v=True)
                l_v = F.cross_entropy(v_wdl, tb["cls"])
                l_aux = az_train.aux_loss(v_aux, tb["aux"], tb["flags"])
                total = args.wdl_weight * l_v + args.aux_weight * l_aux
                opt.zero_grad(set_to_none=True)
                total.backward()
                if args.grad_clip > 0:
                    torch.nn.utils.clip_grad_norm_(net.parameters(), args.grad_clip)
                opt.step()
                return float(total.detach())

            def new_step(net, opt, tb):
                total, l_v, l_aux, l_q, l_pol = az_train._batch_losses(net, tb, args)
                opt.zero_grad(set_to_none=True)
                total.backward()
                if args.grad_clip > 0:
                    torch.nn.utils.clip_grad_norm_(net.parameters(), args.grad_clip)
                opt.step()
                return float(total.detach())

            net_old.train()
            net_new.train()
            t = time.perf_counter()
            loss_old = sum(old_step(net_old, opt_old, tb) for tb in full_tbs)
            step_old_s = time.perf_counter() - t
            t = time.perf_counter()
            loss_new = sum(new_step(net_new, opt_new, tb) for tb in fast_tbs)
            step_new_s = time.perf_counter() - t
            weight_diff = max(float((a.detach() - b.detach()).abs().max())
                              for a, b in zip(net_old.state_dict().values(),
                                              net_new.state_dict().values()))
        finally:
            ds.close()
            torch.set_num_threads(old_num_threads)
        res = dict(
            n_records=N, file_mb=size_mb, write_s=write_s, batch_size=batch_size,
            repeats=repeats, n_batches=int((N + batch_size - 1) // batch_size),
            fetch_full_ms_min=full_min * 1000.0, fetch_full_ms_med=full_med * 1000.0,
            fetch_state_only_nocache_ms_min=so_nocache_min * 1000.0,
            fetch_state_only_cache_ms_min=so_cache_min * 1000.0,
            fetch_state_only_cache_ms_med=so_cache_med * 1000.0,
            fetch_state_only_cache_after_enable_ms=so_cache_after_enable_min * 1000.0,
            fetch_full_with_cache_ms=full_cache_min * 1000.0,
            cache_build_s=cache_build_s,
            state_cache_mb=ds.state_cache_bytes() / (1024.0 * 1024.0),
            fetch_speedup_state_only_cache=full_min / so_cache_min if so_cache_min > 0 else float("inf"),
            fetch_speedup_state_only_nocache=full_min / so_nocache_min if so_nocache_min > 0 else float("inf"),
            fetch_speedup_cache_over_nocache=so_nocache_min / so_cache_min if so_cache_min > 0 else float("inf"),
            v_only_epoch_full_forward_s=step_old_s,
            v_only_epoch_fast_path_s=step_new_s,
            v_only_step_speedup=step_old_s / step_new_s if step_new_s > 0 else float("inf"),
            v_only_final_weight_max_abs_diff=weight_diff,
            v_only_loss_old_last=loss_old / max(1, len(full_tbs)),
            v_only_loss_new_last=loss_new / max(1, len(fast_tbs)),
        )
        print(json.dumps(res, indent=2, sort_keys=True))
        return res
    finally:
        if owned:
            import shutil
            shutil.rmtree(td, ignore_errors=True)


if __name__ == "__main__":
    unittest.main(verbosity=2)
