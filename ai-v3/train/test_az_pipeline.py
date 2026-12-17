"""Unit and end-to-end tests for the P2 PyTorch training pipeline (CPU only).

Run with either:
  py -3.11 train/test_az_pipeline.py
  py -3.11 -m unittest train/test_az_pipeline.py -v
"""
import os
import re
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


if __name__ == "__main__":
    unittest.main(verbosity=2)
