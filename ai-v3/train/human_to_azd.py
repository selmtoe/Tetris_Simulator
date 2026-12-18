"""human_to_azd.py: PPT Lab reconstructed human matches -> state-only .azd v2 records (encode v5 layout).

Read-only on the PPT Lab side. Each record is one player's view ("me") at one of its placements, with the opponent's
latest placement at that time. What the reconstruction does not have is left at neutral values:
  - incoming garbage meter (buckets / packets) = 0, bag-left kinds = 0, clear-delay fields = 0
  - Tools (forecast, REN tools, PC, mode/well, wake) = 0 except mode one-hot = Normal and well one-hot = none
Labels: result from winner-detection.json (status ok only); died20 = me lost and the match ends within 20 s;
attack_diff30 unknown (FLAG_CENSORED_30S); max_ren60 from the placements' cleared lines (REN = consecutive clears).

usage: py -3.11 train/human_to_azd.py <batches_dir> <out_dir> [--stride 3] [--max-matches N]
"""
import argparse, glob, json, os, struct, sys
import numpy as np

ROWS, COLS = 24, 10
PLANE, COLSUM = ROWS * COLS, COLS * 3
SIDE_SCALARS = 7 + 8 + 35 + 7 + 1 + 1 + 5 + 6 + 1 + 1 + 1 + 11 + 1 + 1 + 1 + 1
SIDE = PLANE + COLSUM + SIDE_SCALARS
TOOLS, GLOBAL = 62, 2
STATE = 2 * SIDE + TOOLS + GLOBAL
assert SIDE == 358 and STATE == 780
PIECE = {"I": 0, "O": 1, "T": 2, "L": 3, "J": 4, "S": 5, "Z": 6}
FLAG_LABEL_VALID, FLAG_CENSORED_30S = 1, 64
N_AUX = 3


def board_rows(b):
    """40 strings, index 0 = top -> list of 40 bitmasks with y = 0 at the bottom; garbage-row mask."""
    rows, gm = [0] * 40, 0
    for k, s in enumerate(b[:40]):
        y = 39 - k
        m = 0
        for x, c in enumerate(s[:COLS]):
            if c != "_":
                m |= 1 << x
        rows[y] = m
        if "G" in s:
            gm |= 1 << y
    return rows, gm


def heights(rows):
    h = [0] * COLS
    for x in range(COLS):
        for y in range(39, -1, -1):
            if rows[y] >> x & 1:
                h[x] = y + 1
                break
    return h


def side_vec(rows, gm, active, hold, nxt, b2b, ren, piece_ms, now_ms, last_lock_ms):
    out = []
    for y in range(ROWS):
        r = rows[y]
        out.extend(1.0 if r >> x & 1 else 0.0 for x in range(COLS))
    h = heights(rows)
    for x in range(COLS):
        holes = sum(1 for y in range(h[x]) if not rows[y] >> x & 1)
        l = 40 if x == 0 else h[x - 1]
        r = 40 if x == COLS - 1 else h[x + 1]
        well = max(min(l, r) - h[x], 0)
        out += [h[x] / 20.0, holes / 10.0, min(well, 20) / 10.0]
    oh = [0.0] * 7
    if active in PIECE:
        oh[PIECE[active]] = 1.0
    out += oh
    oh = [0.0] * 8
    oh[PIECE.get(hold, 7)] = 1.0
    out += oh
    for i in range(5):
        oh = [0.0] * 7
        if i < len(nxt) and nxt[i] in PIECE:
            oh[PIECE[nxt[i]]] = 1.0
        out += oh
    out += [0.0] * 7                       # bag left kinds: unknown
    out.append(1.0 if b2b else 0.0)
    out.append(min(max(ren + 1, 0), 20) / 10.0)
    out += [0.0] * 5 + [0.0] * 6           # incoming garbage meter: not in the reconstruction
    out.append(piece_ms / 500.0)
    out.append(max(h) / 20.0)
    hol = 0
    for x in range(COLS):
        seen = False
        for y in range(39, -1, -1):
            if rows[y] >> x & 1:
                seen = True
            elif seen:
                hol += 1
    out.append(hol / 10.0)
    hole = 10
    if gm:
        y = gm.bit_length() - 1
        for x in range(COLS):
            if not rows[y] >> x & 1:
                hole = x
                break
    oh = [0.0] * 11
    oh[hole] = 1.0
    out += oh
    out.append(bin(gm & ((1 << 40) - 1)).count("1") / 10.0)
    out += [0.0, 0.0]                      # clear delay fields
    out.append(min(max(now_ms - last_lock_ms, 0), 5000) / 1000.0)
    assert len(out) == SIDE, len(out)
    return out


def player_track(entries):
    """Per placement entry: time ms, board rows/gm, active/hold/next, b2b, ren, avg piece ms, cleared lines."""
    tr = []
    b2b, ren, last_t, gaps = False, -1, None, []
    for e in entries:
        if e.get("action") not in ("place", "end"):
            continue
        t = int(round(float(e["time"]) * 1000))
        pl = e.get("placement") or {}
        cl = int(pl.get("clearedLines") or 0)
        if pl.get("piece"):
            if cl > 0:
                ren += 1
                b2b = cl == 4 or (b2b and False)
            else:
                ren = -1
            if last_t is not None:
                gaps.append(max(t - last_t, 50))
                gaps = gaps[-10:]
            last_t = t
        rows, gm = board_rows(e["board"])
        tr.append(dict(t=t, rows=rows, gm=gm, active=e.get("active", ""), hold=e.get("hold", ""),
                       next=e.get("next", ""), b2b=b2b, ren=ren, cl=cl,
                       piece_ms=(sum(gaps) / len(gaps)) if gaps else 250.0, last_lock=last_t or 0))
    return tr


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("batches")
    ap.add_argument("out")
    ap.add_argument("--stride", type=int, default=3)
    ap.add_argument("--max-matches", type=int, default=0)
    ap.add_argument("--shard-matches", type=int, default=1000)
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    # duplicates (keep only the canonical match of each group)
    dup_skip = set()
    dp = os.path.join(os.environ.get("LOCALAPPDATA", ""), "PPTLab", "duplicate-matches.json")
    if os.path.isfile(dp):
        for g in json.load(open(dp, encoding="utf-8")).get("groups", []):
            for d in g.get("duplicates", []) or []:
                dup_skip.add((str(d.get("videoId")), int(d.get("match", d.get("index", -1)) or -1)))
    stats = dict(matches=0, skipped_nowinner=0, skipped_short=0, skipped_dup=0, records=0)
    game_id, shard, recs = 0, 0, []

    def flush():
        nonlocal shard, recs
        if not recs:
            return
        p = os.path.join(args.out, f"human_{shard:04d}.azd")
        with open(p + ".tmp", "wb") as f:
            f.write(struct.pack("<4s6I", b"V3AD", 2, 5, STATE, 299, N_AUX, 0))
            for r in recs:
                f.write(struct.pack("<6Ii", 0, 0, r[0], r[1], r[2], r[3], r[4]))
                f.write(np.asarray(r[5], dtype="<f4").tobytes())
                f.write(np.asarray(r[6], dtype="<f4").tobytes())
        os.replace(p + ".tmp", p)
        shard += 1
        recs = []

    vdirs = sorted(glob.glob(os.path.join(args.batches, "*")))
    for vd in vdirs:
        wf = os.path.join(vd, "winner-detection.json")
        if not os.path.isfile(wf):
            continue
        vid = os.path.basename(vd).split("[")[-1].rstrip("]") if "[" in vd else os.path.basename(vd)
        W = {}
        for e in json.load(open(wf, encoding="utf-8-sig")).get("matches") or []:
            if str(e.get("status")) == "ok" and e.get("winner") in ("p1", "p2"):
                W[int(e["match"])] = e["winner"]
        for md in sorted(glob.glob(os.path.join(glob.escape(vd), "match_*"))):
            m = int(os.path.basename(md).split("_")[1])
            if m not in W:
                stats["skipped_nowinner"] += 1
                continue
            if (vid, m) in dup_skip:
                stats["skipped_dup"] += 1
                continue
            fs = glob.glob(os.path.join(glob.escape(md), "simulator", "*_recovered.json"))
            if not fs:
                continue
            j = json.load(open(fs[0], encoding="utf-8"))
            tr = {s: player_track(j.get(s, [])) for s in ("p1", "p2")}
            if len(tr["p1"]) < 20 or len(tr["p2"]) < 20:
                stats["skipped_short"] += 1
                continue
            end = max(tr["p1"][-1]["t"], tr["p2"][-1]["t"])
            for me, opp in (("p1", "p2"), ("p2", "p1")):
                A, B = tr[me], tr[opp]
                won = W[m] == me
                bt = [x["t"] for x in B]
                cl_t = [(x["t"], x["ren"]) for x in A]
                for i in range(0, len(A), args.stride):
                    a = A[i]
                    k = int(np.searchsorted(bt, a["t"], "right")) - 1
                    if k < 0:
                        continue
                    b = B[k]
                    st = side_vec(a["rows"], a["gm"], a["active"], a["hold"], a["next"], a["b2b"], a["ren"],
                                  a["piece_ms"], a["t"], a["last_lock"])
                    st += side_vec(b["rows"], b["gm"], b["active"], b["hold"], b["next"], b["b2b"], b["ren"],
                                   b["piece_ms"], a["t"], b["last_lock"])
                    tools = [0.0] * TOOLS
                    tools[29] = 1.0        # mode one-hot: Normal  (T0+29 = 745)
                    tools[33 + 10] = 1.0   # well one-hot: none    (T0+43 = 759)
                    st += tools
                    st.append(a["t"] / 180000.0)
                    st.append(min(max(b["piece_ms"] / max(a["piece_ms"], 1.0), 0.25), 4.0))
                    died20 = 1.0 if (not won and end - a["t"] <= 20000) else 0.0
                    r60 = max([max(rn + 1, 0) for (tt, rn) in cl_t if a["t"] <= tt <= a["t"] + 60000] or [0])
                    recs.append((FLAG_LABEL_VALID | FLAG_CENSORED_30S, a["t"], i, game_id, 1 if won else -1,
                                 [died20, 0.0, float(r60)], st))
                    stats["records"] += 1
            game_id += 1
            stats["matches"] += 1
            if stats["matches"] % args.shard_matches == 0:
                flush()
                print(stats, flush=True)
            if args.max_matches and stats["matches"] >= args.max_matches:
                break
        if args.max_matches and stats["matches"] >= args.max_matches:
            break
    flush()
    print("done", stats)


if __name__ == "__main__":
    main()
