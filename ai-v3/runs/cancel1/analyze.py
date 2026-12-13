"""Cancel counters from abortfork V3_CANCEL_CSV files.
usage: python analyze.py off_cancel.csv [on_cancel.csv ...]
Per file: totals for me (the switch) and the opponent; with more than one file, paired seeds vs the first file.
landed = my garbage that rose on the opponent's board (sent minus cancelled on the opponent's side minus still waiting).
"""
import csv, sys


def load(p):
    return {int(r["seed"]): {k: int(v) for k, v in r.items() if v not in (None, "")} for r in csv.DictReader(open(p))}


def summ(rows, seeds, pre=""):
    g = len(seeds)
    mins = sum(rows[s]["time_ms"] for s in seeds) / 60000.0
    t = lambda k: sum(rows[s][pre + k] for s in seeds)
    atk, cxp, cxi, sent, landed, ocx, oleft = (t(k) for k in ("atk", "cxp", "cxi", "sent", "landed", "ocx", "oleft"))
    return dict(games=g, minutes=mins, atk=atk, own_cancel=cxp + cxi, own_cancel_confirmed=cxp, own_cancel_unconfirmed=cxi,
                sent=sent, landed=landed, opp_cancel=ocx, waiting_end=oleft,
                landed_per_game=landed / g, landed_per_min=landed / mins, own_cancel_per_game=(cxp + cxi) / g,
                landed_share=landed / max(atk, 1), own_cancel_share=(cxp + cxi) / max(atk, 1), opp_cancel_share=ocx / max(atk, 1))


def res(rows, seeds):
    w = sum(rows[s]["res"] == 1 for s in seeds); l = sum(rows[s]["res"] == -1 for s in seeds)
    return f"W{w} L{l} D{len(seeds) - w - l}"


def show(name, rows, seeds):
    print(f"== {name}: {len(seeds)} games  {res(rows, seeds)}")
    for who, pre in (("me ", ""), ("opp", "o_")):
        s = summ(rows, seeds, pre)
        print(f"  {who} atk {s['atk']:5d} | own-side cancel {s['own_cancel']:5d} ({s['own_cancel_share']:.1%}; confirmed {s['own_cancel_confirmed']}, unconfirmed {s['own_cancel_unconfirmed']})"
              f" | sent {s['sent']:5d} | landed {s['landed']:5d} ({s['landed_share']:.1%}) | cancelled on opp side {s['opp_cancel']:5d} ({s['opp_cancel_share']:.1%})"
              f" | waiting at end {s['waiting_end']}")
        print(f"      landed/game {s['landed_per_game']:.1f}  landed/min {s['landed_per_min']:.2f}  own-cancel/game {s['own_cancel_per_game']:.1f}  minutes {s['minutes']:.1f}")
    if "n_atk" in rows[seeds[0]]:
        parts = []
        for m, nm in (("n", "normal"), ("s", "stack"), ("r", "ren"), ("d", "done")):
            at = sum(rows[x][m + "_atk"] for x in seeds); cx = sum(rows[x][m + "_cx"] for x in seeds); se = sum(rows[x][m + "_sent"] for x in seeds)
            parts.append(f"{nm}: atk {at} own-cancel {cx} ({cx / max(at, 1):.0%}) sent {se}")
        print("  me by mode of the move: " + " | ".join(parts))


files = sys.argv[1:]
data = [load(p) for p in files]
common = sorted(set.intersection(*[set(d) for d in data]))
for p, d in zip(files, data):
    show(p, d, common)
if len(data) > 1:
    base = data[0]
    for p, d in zip(files[1:], data[1:]):
        print(f"== paired {p} - {files[0]} ({len(common)} seeds)")
        dl = [d[s]["landed"] - base[s]["landed"] for s in common]
        dpm = [d[s]["landed"] / (d[s]["time_ms"] / 60000) - base[s]["landed"] / (base[s]["time_ms"] / 60000) for s in common]
        do = [(d[s]["cxp"] + d[s]["cxi"]) - (base[s]["cxp"] + base[s]["cxi"]) for s in common]
        up = sum(x > 0 for x in dl); dn = sum(x < 0 for x in dl)
        print(f"  landed/game diff mean {sum(dl) / len(dl):+.1f} (up {up}, down {dn});  landed/min diff mean {sum(dpm) / len(dpm):+.2f};"
              f"  own-cancel/game diff mean {sum(do) / len(do):+.1f}")
        changed = sum(1 for s in common if d[s]["time_ms"] != base[s]["time_ms"] or d[s]["atk"] != base[s]["atk"])
        print(f"  games that differ from the base: {changed}/{len(common)}")
