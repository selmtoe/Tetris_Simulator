"""Gate G4 audit (Neon overnight plan 2026-12-18, section 4): the 8 checks on a pilot collection.

usage: py -3.11 train/g4_audit.py <data_dir> <actor_log> [wall_minutes]
Prints one PASS/FAIL line per item and exits 1 if any item fails.
"""
import json
import os
import re
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import az_data  # noqa: E402

FLAG_LABEL_VALID, FLAG_CENSORED_20S, FLAG_OPP_SIDE = 1, 32, 256
# Tools block offsets in the v5 state (STATE 780 = ... + TOOLS 62 + GLOBAL 2)
T0 = 780 - 2 - 62
FC_LINES, OPP_BURST, REN_EXP, MODE, WELL = T0, T0 + 22, (T0 + 25, T0 + 26), (T0 + 29, T0 + 32), (T0 + 33, T0 + 44)


def main(argv):
    d, log = argv[0], argv[1]
    wall_min = float(argv[2]) if len(argv) > 2 else None
    L = json.load(open(os.path.join(os.path.dirname(__file__), "..", "models", "az", "layout.json")))
    ds = az_data.open_dataset([d], valid_only=False)
    N = len(ds)
    b = ds.fetch_batch(np.arange(N))
    hdr = ds.header if isinstance(ds.header, dict) else vars(ds.header)
    ok = {}

    finite = np.isfinite(b.state).all() and np.isfinite(b.cands).all()
    fmt = (hdr.get("format_version"), hdr.get("encode_version"), hdr.get("state_size"), hdr.get("cand_size"), hdr.get("n_aux"))
    ok[1] = (fmt == (2, 5, 780, 299, 3) and finite, f"header {fmt} finite={finite} records={N}")

    vshare = float(np.mean((b.flags & FLAG_LABEL_VALID) != 0))
    ok[2] = (vshare >= 0.80, f"valid share {vshare:.3f}")

    txt = open(log, encoding="utf-8", errors="replace").read()
    m = re.search(r"modes Normal (\d+) StartStack (\d+) Stack (\d+) Fire (\d+) Abort (\d+) Ren (\d+)", txt)
    g = re.search(r"games (\d+) W (\d+) L (\d+) D (\d+)", txt)
    games = int(g.group(1)) if g else 0
    modes = dict(zip(["Normal", "StartStack", "Stack", "Fire", "Abort", "Ren"], map(int, m.groups()))) if m else {}
    cmodes = np.bincount(b.cands[:, : L["CAND_MODES"]].argmax(1), minlength=L["CAND_MODES"])
    starts = modes.get("StartStack", 0) / max(games, 1)
    allm = all(modes.get(k, 0) > 0 for k in ["Normal", "StartStack", "Stack", "Fire", "Ren"]) and cmodes[5] > 0
    ok[3] = (allm and 0.5 <= starts <= 2.5, f"chosen modes {modes} cand modes {cmodes.tolist()} starts/game {starts:.2f}")

    has = ds.n_cands > 0
    cn = int(np.sum(ds.chosen[has] == 0xFFFFFFFF))
    modes_row = b.cands[:, : L["CAND_MODES"]].argmax(1)
    nonN = modes_row != 0
    mask_share = float(np.mean(b.policy[nonN] == -1.0)) if nonN.any() else 1.0
    sums = {}
    for o, p in zip(b.owner, b.policy):
        if p >= 0:
            sums[o] = sums.get(o, 0.0) + float(p)
    sv = np.array(list(sums.values())) if sums else np.array([1.0])
    sum_ok = bool(np.all(np.abs(sv - 1.0) <= 1e-4))
    ok[4] = (cn == 0 and mask_share == 1.0 and sum_ok, f"chosen_none {cn} nonNormal masked {mask_share:.4f} policy sums [{sv.min():.6f},{sv.max():.6f}]")

    rng = np.random.default_rng(0)
    pick = rng.choice(N, size=min(500, N), replace=False)
    s = b.state[pick]
    fc = int(np.sum(s[:, FC_LINES] > 0))
    rexp = int(np.sum((s[:, REN_EXP[0]] > 0) | (s[:, REN_EXP[1]] > 0)))
    burst = int(np.sum(s[:, OPP_BURST] > 0))
    mode = s[:, MODE[0]:MODE[1]].argmax(1)
    well = s[:, WELL[0]:WELL[1]].argmax(1)  # 0..9 = column, 10 = none
    stackwell = int(np.sum((mode >= 1) & (well < 10)))
    ok[5] = (fc > 0 and rexp > 0 and burst > 0 and stackwell > 0, f"of {len(pick)}: fc_lines>0 {fc} ren_exp>0 {rexp} opp_burst>0 {burst} stack/ren with well {stackwell}")

    opp = int(np.sum((b.flags & FLAG_OPP_SIDE) != 0))
    W, Lo, D = (int(g.group(2)), int(g.group(3)), int(g.group(4))) if g else (0, 0, 0)
    lr, dr = Lo / max(games, 1), D / max(games, 1)
    ok[6] = (opp > 0 and lr <= 0.35 and dr <= 0.50, f"opp-side records {opp}; games {games} W {W} L {Lo} D {D} loss {lr:.3f} draw {dr:.3f}")

    cens = (b.flags & FLAG_CENSORED_20S) != 0
    cens_draw = float(np.mean(b.result[cens] == 0)) if cens.any() else 1.0
    ren_raw = b.aux[:, 2]
    ren_big = int(np.sum(ren_raw >= 5))
    ok[7] = (cens_draw >= 0.95 and ren_big > 0, f"censored20 records {int(cens.sum())} of which draw {cens_draw:.3f}; max_ren60>=5 records {ren_big} (aux max {ren_raw.max():.1f})")

    size = sum(os.path.getsize(os.path.join(d, f)) for f in os.listdir(d) if f.endswith(".azd"))
    mb = size / 1e6
    per200 = mb * 200 / max(games, 1)
    wm = wall_min if wall_min is not None else float("nan")
    s_per_game = wm * 60 / max(games, 1)
    ok[8] = (wm <= 12 * games / 200 and per200 <= 120, f"wall {wm:.1f} min ({s_per_game:.2f} s/game) disk {mb:.1f} MB ({per200:.1f} MB/200 games)")

    bad = 0
    for k in range(1, 9):
        p, msg = ok[k]
        bad += 0 if p else 1
        print(f"G4-{k} {'PASS' if p else 'FAIL'}  {msg}")
    print("G4", "PASS" if bad == 0 else f"FAIL ({bad} items)")
    return 0 if bad == 0 else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
