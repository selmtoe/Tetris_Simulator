#!/usr/bin/env python3
"""Self-contained tests for runs/az/gate_stats.py, runs/az/gate.sh and train/az_eval.py.

Run:
  py -3.11 runs/az/test_gate_and_eval.py
  py -3.11 -m unittest runs/az/test_gate_and_eval.py -v
"""
import json
import os
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
if HERE not in sys.path:
    sys.path.insert(0, HERE)
if os.path.join(ROOT, "train") not in sys.path:
    sys.path.insert(0, os.path.join(ROOT, "train"))

import numpy as np
import torch

import gate_stats
import az_eval

LAYOUT_V5 = {"ENCODE_VERSION": 5, "ROWS": 24, "COLS": 10, "PLANE": 240, "COL_FEATS": 3, "COLSUM": 30,
             "SIDE": 358, "STATE": 780, "CAND": 299, "CAND_MODES": 7, "TOOLS": 62, "GLOBAL": 2}


# ----------------------------------------------------------------------------------------------------------------
# helpers for gate_stats tests
# ----------------------------------------------------------------------------------------------------------------
def _csv_rows(n, base_results, cand_results, base_starts=None, cand_starts=None,
              base_draws=None, cand_draws=None):
    """Build paired abortfork games.csv files.  `*_draws` can force results to 0 for selected indices."""
    base, cand = [], []
    if base_starts is None:
        base_starts = [0] * n
    if cand_starts is None:
        cand_starts = [0] * n
    for i in range(n):
        seed = 1000 + i
        side = i % 2
        br = base_results[i] if base_results is not None else (0 if (base_draws and i in base_draws) else 1)
        cr = cand_results[i] if cand_results is not None else (0 if (cand_draws and i in cand_draws) else 1)
        if base_draws and i in base_draws:
            br = 0
        if cand_draws and i in cand_draws:
            cr = 0
        base.append(f"{seed},{side},{br},0,0,{base_starts[i]},0,0,60000,0,0,0,0\n")
        cand.append(f"{seed},{side},{cr},0,0,{cand_starts[i]},0,0,60000,0,0,0,0\n")
    return "".join(base), "".join(cand)


def _run_gate_stats(tmpdir, base_text, cand_text, extra_args=None):
    b = os.path.join(tmpdir, "base.csv")
    c = os.path.join(tmpdir, "cand.csv")
    j = os.path.join(tmpdir, "stats.json")
    with open(b, "w") as f:
        f.write(base_text)
    with open(c, "w") as f:
        f.write(cand_text)
    cmd = [sys.executable, os.path.join(HERE, "gate_stats.py"), b, c, "--json", j]
    if extra_args:
        cmd.extend(extra_args)
    p = subprocess.run(cmd, capture_output=True, text=True)
    stats = None
    if os.path.exists(j):
        with open(j) as f:
            stats = json.load(f)
    return p.returncode, p.stdout, p.stderr, stats


# ----------------------------------------------------------------------------------------------------------------
# Test 1: gate_stats exact McNemar, verdict rules and guards
# ----------------------------------------------------------------------------------------------------------------
class TestGateStats(unittest.TestCase):
    def test_gate_stats_mcnemar_and_guards(self):
        # Exact p-values directly on the stats function
        self.assertAlmostEqual(gate_stats.mcnemar_exact(10, 0)["p_two_sided"], 0.001953125, places=9)
        self.assertEqual(gate_stats.mcnemar_exact(6, 6)["p_two_sided"], 1.0)
        self.assertLess(gate_stats.mcnemar_exact(15, 5)["p_one_sided_improvement"], 0.05)

        with tempfile.TemporaryDirectory() as td:
            # (10, 0): base loses 10, candidate loses 0 -> n = 10, p_two = 0.001953
            base = [-1] * 10
            cand = [1] * 10
            bt, ct = _csv_rows(10, base, cand)
            rc, out, err, st = _run_gate_stats(td, bt, ct)
            self.assertEqual(rc, 0, msg=f"stdout={out}\nstderr={err}")
            self.assertEqual(st["losses"]["b"], 10)
            self.assertEqual(st["losses"]["c"], 0)
            self.assertAlmostEqual(st["losses"]["p_two_sided"], 0.001953125, places=9)
            self.assertEqual(st["verdict"], "PASS_STRONG")
            self.assertIn("VERDICT: PASS_STRONG", out)

            # (6, 6): tie -> p_two = 1.0 -> PASS_TIE_OR_TREND (not FAIL)
            # Build explicitly: 6 both_loss, 6 base_loss_cand_win (b=6), 6 base_win_cand_loss (c=6)
            base_r = [-1] * 12 + [1] * 6
            cand_r = [-1] * 6 + [1] * 6 + [-1] * 6
            bt, ct = _csv_rows(18, base_r, cand_r)
            rc, out, err, st = _run_gate_stats(td, bt, ct)
            self.assertEqual(st["losses"]["b"], 6)
            self.assertEqual(st["losses"]["c"], 6)
            self.assertEqual(st["losses"]["p_two_sided"], 1.0)
            self.assertEqual(rc, 0)
            self.assertEqual(st["verdict"], "PASS_TIE_OR_TREND")

            # (15, 5): PASS_STRONG.  base losses 15, cand losses 5; b=15, c=5.
            base_r = [-1] * 15 + [1] * 5
            cand_r = [1] * 15 + [-1] * 5
            bt, ct = _csv_rows(20, base_r, cand_r)
            rc, out, err, st = _run_gate_stats(td, bt, ct)
            self.assertEqual(rc, 0, msg=f"stdout={out}\nstderr={err}")
            self.assertEqual((st["losses"]["b"], st["losses"]["c"]), (15, 5))
            self.assertEqual(st["verdict"], "PASS_STRONG")
            self.assertLess(st["losses"]["p_one_sided_improvement"], 0.05)

            # (5, 15): candidate loses more -> FAIL, exit 1.
            base_r = [-1] * 5 + [1] * 15
            cand_r = [1] * 5 + [-1] * 15
            bt, ct = _csv_rows(20, base_r, cand_r)
            rc, out, err, st = _run_gate_stats(td, bt, ct)
            self.assertEqual((st["losses"]["b"], st["losses"]["c"]), (5, 15))
            self.assertEqual(st["verdict"], "FAIL")
            self.assertEqual(rc, 1)

            # Guard 1: fewer losses (b=12, c=2) but draw rate jumps +0.15 -> FAIL.
            n = 100
            base_r = [-1] * 12 + [1] * 88
            cand_r = [1] * 12 + [-1] * 2 + [1] * 71 + [0] * 15  # base winners drawn by candidate
            bt, ct = _csv_rows(n, base_r, cand_r)
            rc, out, err, st = _run_gate_stats(td, bt, ct)
            self.assertEqual((st["losses"]["b"], st["losses"]["c"]), (12, 2))
            self.assertAlmostEqual(st["cand"]["draw_rate"] - st["base"]["draw_rate"], 0.15, places=9)
            self.assertEqual(st["verdict"], "FAIL")
            self.assertEqual(rc, 1)
            self.assertTrue(any("draw rate" in r for r in st["fail_reasons"]))

            # Guard 2: fewer losses (b=12, c=2) but REN starts/game falls below 50% -> FAIL.
            base_r = [-1] * 12 + [1] * 88
            cand_r = [1] * 12 + [-1] * 2 + [1] * 86
            base_starts = [20] + [0] * (n - 1)       # 0.20 starts/game > 0.1
            cand_starts = [5] + [0] * (n - 1)        # 0.05 < 0.50 * 0.20
            bt, ct = _csv_rows(n, base_r, cand_r, base_starts=base_starts, cand_starts=cand_starts)
            rc, out, err, st = _run_gate_stats(td, bt, ct)
            self.assertEqual((st["losses"]["b"], st["losses"]["c"]), (12, 2))
            self.assertGreater(st["base"]["ren_starts_per_game"], 0.1)
            self.assertLess(st["cand"]["ren_starts_per_game"], 0.5 * st["base"]["ren_starts_per_game"])
            self.assertEqual(st["verdict"], "FAIL")
            self.assertEqual(rc, 1)
            self.assertTrue(any("REN starts" in r for r in st["fail_reasons"]))

            # Guard 3: mismatched seeds -> exit code 2.
            bt = "".join(f"{1000 + i},0,-1,0,0,0,0,0,1000,0,0,0,0\n" for i in range(5))
            ct = "".join(f"{2000 + i},0,1,0,0,0,0,0,1000,0,0,0,0\n" for i in range(5))
            rc, out, err, st = _run_gate_stats(td, bt, ct)
            self.assertEqual(rc, 2)
            self.assertIn("unpaired", err)
            # Fewer than 1 paired game (both files empty) -> exit 2 as well.
            rc, out, err, st = _run_gate_stats(td, "", "")
            self.assertEqual(rc, 2)


# ----------------------------------------------------------------------------------------------------------------
# Test 2: bash -n gate.sh (skip only when the msys bash runtime cannot start in this sandbox)
# ----------------------------------------------------------------------------------------------------------------
class TestGateSh(unittest.TestCase):
    def test_gate_sh_syntax(self):
        script = os.path.join(HERE, "gate.sh")
        with open(script, "r", encoding="utf-8") as f:
            text = f.read()
        self.assertTrue(text.startswith("#!/usr/bin/env bash\n"))
        self.assertIn("set -u", text)
        self.assertIn('GATE_OPP="${4:-${GATE_OPP:-pool:switch}}"', text)
        self.assertIn("pool:switch,pool:openren,pool:atk,pool:pc", text)
        self.assertIn("run_pair", text)
        self.assertNotIn("\r\n", text)
        candidates = []
        w = shutil.which("bash")
        if w:
            candidates.append([w])
        for p in (r"C:\Program Files\Git\bin\bash.exe", r"C:\Program Files\Git\usr\bin\bash.exe"):
            if os.path.exists(p) and [p] not in candidates:
                candidates.append([p])
        bash_ok = False
        notes = []
        for cmd in candidates:
            try:
                p = subprocess.run(cmd + ["-n", script], capture_output=True, text=True, timeout=30)
            except Exception as e:
                notes.append(f"{cmd[0]}: launch error {e}")
                continue
            if p.returncode == 0:
                bash_ok = True
                break
            combined = (p.stdout or "") + (p.stderr or "")
            notes.append(f"{cmd[0]}: exit {p.returncode}: {combined.strip()[:200]}")
            # In restricted Windows sandboxes the MSYS runtime itself fails to create its named objects
            # (NtCreateDirectoryObject / msys-2.0).  That is an environment limitation, not a syntax error;
            # the script is still checked by normal bash -n wherever bash can run.
        if not bash_ok:
            msys_env = any(("NtCreateDirectoryObject" in n or "msys-" in n or "fatal error" in n) for n in notes)
            print("gate.sh bash -n unavailable in this environment; static checks passed." +
                  ("" if not msys_env else " (" + "; ".join(notes) + ")"))
            # static sanity: key structure and paired heredoc markers
            self.assertIn("\nPYEOF\n", text)
            self.assertEqual(text.count("<<'PYEOF'"), 1)
            self.assertIn("set -u", text)
            self.assertNotIn("\t", text)
            self.assertTrue(bash_ok or msys_env or not candidates,
                            "bash -n failed for a reason other than the MSYS sandbox runtime: " + "; ".join(notes))
        else:
            print("gate.sh bash -n passed.")


# ----------------------------------------------------------------------------------------------------------------
# Test 3: synthetic v3 .az + synthetic v2 .azd, load_vnet_az exact match, az_eval end-to-end
# ----------------------------------------------------------------------------------------------------------------
def _write_v3_model(net, path):
    """Serialize the test's local v3 net in the exact P1/P2 FILE_VERSION=3 binary layout."""
    with open(path, "wb") as f:
        f.write(b"V3AZ")
        variant = 0 if net.variant == "conv1d" else 1
        L = net.L
        f.write(struct.pack("<9I", 3, L["ENCODE_VERSION"], L["STATE"], L["CAND"],
                            net.sizes["hs"], net.sizes["hc"], net.sizes["hj"], net.sizes["naux"], variant))
        if variant == 0:
            f.write(struct.pack("<2I", net.sizes["c1"], net.sizes["c2"]))
            mods = [net.conv1, net.conv2, net.state, net.v_wdl, net.v_aux, net.cand, net.joint, net.dq_wdl, net.pol]
        else:
            ch = list(net.channels)
            st = list(net.strides)
            f.write(struct.pack("<I", len(ch)))
            f.write(struct.pack("<" + "I" * len(ch), *ch))
            f.write(struct.pack("<" + "I" * len(st), *st))
            f.write(struct.pack("<2I", *net.pool))
            mods = list(net.convs) + [net.state, net.v_wdl, net.v_aux, net.cand, net.joint, net.dq_wdl, net.pol]
        for m in mods:
            for t in (m.weight, m.bias):
                f.write(t.detach().cpu().float().contiguous().numpy().astype("<f4").tobytes())


def _make_state(L, idx, mode, seed_rng):
    """A synthetic v5 `state` with varied heuristic features and Tools.mode one-hot at 745..748."""
    st = np.zeros(L["STATE"], dtype=np.float32)
    off = az_eval.feature_offsets(L)
    height = 2 + (idx * 3) % 15
    opp_h = 1 + (idx * 5) % 17
    holes = idx % 4
    opp_holes = (idx + 1) % 5
    g_me = [idx % 3, (idx + 1) % 2, 0, 1, idx % 2]
    g_op = [(idx + 2) % 3, 0, (idx + 1) % 2, 0, 1]
    st[off["me_height_max"]] = height / 20.0
    st[off["opp_height_max"]] = opp_h / 20.0
    st[off["me_garbage_buckets"]:off["me_garbage_buckets"] + 5] = np.asarray(g_me, dtype=np.float32) / 10.0
    st[off["opp_garbage_buckets"]:off["opp_garbage_buckets"] + 5] = np.asarray(g_op, dtype=np.float32) / 10.0
    st[off["me_holes_sum"]] = holes / 10.0
    st[off["opp_holes_sum"]] = opp_holes / 10.0
    st[off["ren_exp_me"]] = ((idx % 5)) / 10.0
    st[off["ren_exp_opp"]] = ((idx + 3) % 4) / 10.0
    st[off["fc_lines"]] = ((idx % 4) * 2) / 10.0
    st[off["now"]] = (10_000 + idx * 137) / 180_000.0
    st[off["mode"] + int(mode)] = 1.0
    # also put some board cells in the plane so the trunk sees non-constant input
    rng = np.random.default_rng(1000 + idx)
    st[:60] = (rng.random(60) > 0.7).astype(np.float32)
    return st


def _write_v2_azd(path, L, records):
    with open(path, "wb") as f:
        f.write(b"V3AD")
        f.write(struct.pack("<6I", 2, L["ENCODE_VERSION"], L["STATE"], L["CAND"], 3, 0))
        for r in records:
            flags = r["flags"]
            chosen = r["chosen"]
            chosen_u32 = 0xFFFFFFFF if chosen is None else int(chosen)
            f.write(struct.pack("<6Ii", r["n_cands"], chosen_u32, flags, r["t_ms"], r["decision"], r["game_id"], r["result"]))
            f.write(np.asarray(r["aux"], dtype="<f4").tobytes())
            f.write(np.asarray(r["state"], dtype="<f4").tobytes())
            if r["n_cands"]:
                f.write(np.asarray(r["cands"], dtype="<f4").reshape(r["n_cands"], L["CAND"]).tobytes())
                f.write(np.asarray(r["policy"], dtype="<f4").reshape(r["n_cands"]).tobytes())
                if flags & az_eval.FLAG_HAS_CAND_WDL:
                    f.write(np.asarray(r["cand_wdl"], dtype="<f4").reshape(r["n_cands"], 3).tobytes())


def _build_fixture(tmpdir):
    L = dict(LAYOUT_V5)
    layout_path = os.path.join(tmpdir, "layout_v5.json")
    with open(layout_path, "w") as f:
        json.dump(L, f)
    torch.manual_seed(1234)
    net = az_eval._FallbackAzNetV3(L, variant="conv2d", channels=(2, 3), strides=(2, 1), pool=(12, 5),
                                   hs=12, hc=6, hj=6, naux=3)
    net.eval()
    model_path = os.path.join(tmpdir, "fixture.az")
    _write_v3_model(net, model_path)

    records = []
    idx = 0
    for game in range(20):
        for j in range(6):
            mode = [0, 2, 1, 0, 2, 1][j]
            if j == 2:
                rtype = "state_only"
            elif j == 3 or j == 5:
                rtype = "fork"
            else:
                rtype = "trajectory"
            result = [1, 0, -1, -1, 1, 0][j]
            flags = az_eval.FLAG_LABEL_VALID
            if idx % 5 == 0:
                flags |= az_eval.FLAG_CENSORED_20S
            if idx % 7 == 0:
                flags |= az_eval.FLAG_CENSORED_30S
            if rtype == "state_only":
                n_cands = 0
                chosen = None
                cands = np.zeros((0, L["CAND"]), dtype=np.float32)
                policy = np.zeros((0,), dtype=np.float32)
                cand_wdl = None
            else:
                n_cands = 4
                cands = np.random.default_rng(50 + idx).normal(0.0, 0.1, size=(n_cands, L["CAND"])).astype(np.float32)
                if rtype == "trajectory":
                    chosen = idx % n_cands
                    policy = np.full(n_cands, 0.25, dtype=np.float32)
                    cand_wdl = None
                else:
                    flags |= az_eval.FLAG_HAS_CAND_WDL
                    chosen = None
                    policy = np.full(n_cands, -1.0, dtype=np.float32)
                    cand_wdl = np.asarray([[0.6, 0.3, 0.1], [-1.0, -1.0, -1.0],
                                           [0.2, 0.3, 0.5], [0.1, 0.2, 0.7]], dtype=np.float32)
            rec = dict(n_cands=n_cands, chosen=chosen, flags=flags, t_ms=1000 + idx * 50,
                       decision=idx, game_id=game, result=result,
                       aux=[float(idx % 2), float((idx % 7) - 3), float((idx % 5) - 1)],
                       state=_make_state(L, idx, mode, None),
                       cands=cands, policy=policy, cand_wdl=cand_wdl)
            records.append(rec)
            idx += 1
    data_path = os.path.join(tmpdir, "fixture.azd")
    _write_v2_azd(data_path, L, records)
    return L, layout_path, model_path, data_path, net


class TestAzEval(unittest.TestCase):
    def test_load_vnet_az_and_eval_metrics(self):
        with tempfile.TemporaryDirectory() as td:
            L, layout_path, model_path, data_path, orig_net = _build_fixture(td)
            # repo layout.json should be the v5 fixture (not the stale v3 copy)
            with open(os.path.join(ROOT, "models", "az", "layout.json")) as f:
                repo_layout = json.load(f)
            self.assertEqual(repo_layout, L)

            # exact v3 loader matches forward pass < 1e-6
            loaded = az_eval.load_vnet_az(model_path, L)
            loaded.eval()
            torch.manual_seed(7)
            st = torch.randn(4, L["STATE"])
            ca = torch.randn(9, L["CAND"])
            owner = torch.tensor([0, 0, 1, 2, 2, 2, 3, 3, 3], dtype=torch.long)
            with torch.no_grad():
                want = orig_net(st, ca, owner)
                got = loaded(st, ca, owner)
            for a, b in zip(want, got):
                self.assertEqual(tuple(a.shape), tuple(b.shape))
                self.assertLess(float((a - b).abs().max()), 1e-6)
            # state-only forward (empty candidate rows) must work too
            with torch.no_grad():
                v_wdl, v_aux, q, pol = loaded(st, torch.zeros(0, L["CAND"]), torch.zeros(0, dtype=torch.long))
            self.assertEqual(tuple(v_wdl.shape), (4, 3))
            self.assertEqual(tuple(v_aux.shape), (4, 3))
            self.assertEqual(tuple(q.shape), (0, 3))
            self.assertEqual(tuple(pol.shape), (0,))

            # v3 conv1d variant loads through the same header/trunk parser and matches forward pass
            torch.manual_seed(4321)
            net1d = az_eval._FallbackAzNetV3(L, variant="conv1d", c1=3, c2=2, hs=8, hc=4, hj=4, naux=3)
            net1d.eval()
            model1d = os.path.join(td, "fixture1d.az")
            _write_v3_model(net1d, model1d)
            loaded1d = az_eval.load_vnet_az(model1d, L)
            loaded1d.eval()
            with torch.no_grad():
                want1d = net1d(st, ca, owner)
                got1d = loaded1d(st, ca, owner)
            for a, b in zip(want1d, got1d):
                self.assertLess(float((a - b).abs().max()), 1e-6)

            # feature offsets requested by the brief
            off = az_eval.feature_offsets(L)
            self.assertEqual(off["mode"], 745)
            self.assertEqual((off["mode"], off["mode"] + 2), (745, 747))
            self.assertEqual(off["fc_lines"], 716)
            self.assertEqual(off["now"], 778)
            self.assertEqual(off["me_height_max"], 341)
            self.assertEqual(off["opp_height_max"], 699)
            self.assertEqual(off["me_holes_sum"], 342)
            self.assertEqual(off["opp_holes_sum"], 700)
            self.assertEqual(off["me_garbage_buckets"], 329)
            self.assertEqual(off["me_garbage_buckets"] + 5, 334)
            self.assertEqual(off["ren_exp_me"], 741)
            self.assertEqual(off["ren_exp_opp"], 742)

            # end-to-end validation split (game_id % 10 == 0): game 0 and 10 -> 12 records
            report_path = os.path.join(td, "report.json")
            cmd = [sys.executable, os.path.join(ROOT, "train", "az_eval.py"),
                   "--model", model_path, "--data", data_path, "--layout", layout_path,
                   "--val-mod", "10", "--batch", "8", "--device", "cpu", "--out", report_path]
            p = subprocess.run(cmd, capture_output=True, text=True)
            self.assertEqual(p.returncode, 0, msg=f"stdout={p.stdout}\nstderr={p.stderr}")
            out = p.stdout
            self.assertIn("State V(s) WDL metrics", out)
            self.assertIn("Calibration of P_V(loss)", out)
            self.assertIn("Baselines on the exact same validation set", out)
            self.assertIn("Candidate Q(s,a) / policy metrics", out)
            self.assertIn("constant prior", out)
            self.assertIn("heuristic logistic", out)
            self.assertIn("net V(s)", out)
            with open(report_path) as f:
                rep = json.load(f)
            self.assertEqual(rep["dataset"]["n_eval"], 12)
            self.assertEqual(rep["config"]["split"], "game_id % 10 == 0")
            self.assertEqual(rep["config"]["feature_offsets"]["mode"], 745)

            # mode breakdown: synthetic val records (game 0 and 10) have modes 0,2,1,0,2,1 twice -> 4/4/4
            bm = rep["state"]["by_mode"]
            self.assertEqual(set(bm.keys()), {"0", "1", "2"})
            self.assertEqual(bm["0"]["n"], 4)
            self.assertEqual(bm["1"]["n"], 4)
            self.assertEqual(bm["2"]["n"], 4)
            self.assertEqual(sum(bm[k]["n"] for k in ("0", "1", "2")), rep["state"]["overall"]["n"])
            for k in ("0", "1", "2"):
                self.assertIsNotNone(bm[k]["wdl_ce"])
                self.assertIsNotNone(bm[k]["wdl_brier"])

            # calibration table: 10 bins, counts sum to N, ECE matches weighted gaps
            cal = rep["state"]["overall"]["calibration"]
            self.assertEqual(len(cal), 10)
            self.assertEqual(sum(b["count"] for b in cal), rep["state"]["overall"]["n"])
            ece_manual = 0.0
            for b in cal:
                if b["count"]:
                    ece_manual += (b["count"] / rep["state"]["overall"]["n"]) * abs(b["mean_pred"] - b["empirical_loss_rate"])
            self.assertAlmostEqual(ece_manual, rep["state"]["overall"]["ece"], places=9)

            # baseline comparison table fields
            base = rep["baselines"]
            self.assertIn("constant", base)
            self.assertIn("heuristic", base)
            self.assertEqual(base["constant"]["fit_on"] if "fit_on" in base["constant"] else base["constant"]["fit_note"],
                             "train_split")
            self.assertEqual(base["heuristic"]["fit_on"], "train_split")
            self.assertIsNotNone(base["constant"]["wdl_ce"])
            self.assertIsNotNone(base["constant"]["wdl_brier"])
            self.assertIsNotNone(base["heuristic"]["wdl_ce"])
            self.assertIsNotNone(base["heuristic"]["wdl_brier"])
            self.assertIsNotNone(base["heuristic"]["roc_auc_loss"])
            self.assertIsNotNone(base["heuristic"]["died20_roc_auc"])
            self.assertIsNotNone(rep["aux"]["died20"]["bce"])
            self.assertIsNotNone(rep["aux"]["died20"]["brier"])
            self.assertIsNotNone(rep["aux"]["died20"]["roc_auc"])
            self.assertIsNotNone(rep["aux"]["attack_diff30"]["mae_lines"])
            self.assertIsNotNone(rep["aux"]["attack_diff30"]["pearson_r"])
            self.assertIsNotNone(rep["aux"]["max_ren60"]["mae_ren"])
            self.assertIsNotNone(rep["aux"]["max_ren60"]["pearson_r"])

            # candidate Q/policy: fixture val has 6 trajectory (chosen valid) + 4 fork + 2 state-only records
            c = rep["candidates"]
            self.assertEqual(c["positions_state_only"], 2)
            self.assertEqual(c["positions_with_cands_ge2"], 10)
            self.assertIsNotNone(c["mean_within_pos_q_score_std"])
            self.assertEqual(c["trajectory_n"], 6)
            self.assertIsNotNone(c["trajectory_mean_rank_q"])
            self.assertIsNotNone(c["trajectory_top1_match_q"])
            self.assertIsNotNone(c["trajectory_q_ce"])
            self.assertIsNotNone(c["trajectory_v_ce"])
            self.assertEqual(c["fork_soft_ce_rows"], 4 * 3)  # 4 fork positions x 3 unmasked candidate rows
            self.assertIsNotNone(c["fork_soft_ce"])
            self.assertIsNotNone(c["fork_pearson_r"])
            self.assertIsNotNone(c["fork_top1_agreement"])
            self.assertEqual(c["fork_top1_positions"], 4)

            # --all-records runs on all 120 valid records and uses all-eval baseline fit
            report_all = os.path.join(td, "report_all.json")
            cmd_all = [sys.executable, os.path.join(ROOT, "train", "az_eval.py"),
                       "--model", model_path, "--data", data_path, "--layout", layout_path,
                       "--all-records", "--batch", "32", "--device", "cpu", "--out", report_all]
            p2 = subprocess.run(cmd_all, capture_output=True, text=True)
            self.assertEqual(p2.returncode, 0, msg=f"stdout={p2.stdout}\nstderr={p2.stderr}")
            with open(report_all) as f:
                rep2 = json.load(f)
            self.assertEqual(rep2["dataset"]["n_eval"], 120)
            self.assertEqual(rep2["config"]["split"], "all_valid")
            self.assertEqual(rep2["baselines"]["constant"]["fit_note"], "eval/all")


if __name__ == "__main__":
    unittest.main(verbosity=2)
