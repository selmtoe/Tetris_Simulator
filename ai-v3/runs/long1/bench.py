"""Paired full-match comparison of abortfork games.csv files (same seeds).
usage: py -3.11 runs/long1/bench.py base.csv new.csv [more.csv ...]
Per file: W-L-D, REN-related deaths (stack/REN, or normal mode <=20 s after a REN end), win rate, deaths while stacking / in REN (lost with mode_end 1/2), starts and aborts per game.
Paired vs the first file: win-rate difference with its standard error, death-rate difference, discordant counts."""
import csv, math, sys

def load(p):
    d = {}
    for r in csv.reader(open(p)):
        if not r or not r[0].isdigit() or len(r) < 10: continue
        seed, side, res, sd, mode, starts, aborts, mr, t, dv = (int(x) for x in r[:10])
        le = int(r[10]) if len(r) > 10 and r[10].lstrip('-').isdigit() else 0
        # REN-related death: lost while stacking / in REN, or in normal mode within 20 s after a REN ended
        rr = int(res == -1 and (mode in (1, 2) or (le > 0 and t - le <= 20000)))
        d[seed] = dict(res=res, win=1.0 if res == 1 else 0.5 if res == 0 else 0.0, die=int(res == -1 and mode in (1, 2)), rr=rr,
                       dstack=int(res == -1 and mode == 1), dren=int(res == -1 and mode == 2), starts=starts, aborts=aborts, mr=mr, t=t)
    return d

def summ(name, d):
    n = len(d); w = sum(v["res"] == 1 for v in d.values()); l = sum(v["res"] == -1 for v in d.values())
    m = lambda k: sum(v[k] for v in d.values()) / max(1, n)
    return (f"{name}: n {n}  W-L-D {w}-{l}-{n - w - l}  win {m('win'):.1%}  die(stack/REN) {m('die'):.1%} "
            f"(stack {m('dstack'):.1%}, REN {m('dren'):.1%})  REN-related deaths {m('rr'):.1%}  starts/game {m('starts'):.2f}  aborts/game {m('aborts'):.2f}  maxren {m('mr'):.1f}")

def paired(a, b):
    s = sorted(set(a) & set(b)); n = len(s)
    dw = [b[x]["win"] - a[x]["win"] for x in s]; dd = [b[x]["die"] - a[x]["die"] for x in s]
    mw = sum(dw) / n; md = sum(dd) / n
    se = lambda v, m: math.sqrt(sum((x - m) ** 2 for x in v) / max(1, n - 1) / n)
    bw = sum(1 for x in s if b[x]["res"] > a[x]["res"]); aw = sum(1 for x in s if a[x]["res"] > b[x]["res"])
    return dict(n=n, dwin=mw, dwin_se=se(dw, mw), ddie=md, ddie_se=se(dd, md), better=bw, worse=aw)

if __name__ == "__main__":
    fs = sys.argv[1:]
    ds = [load(f) for f in fs]
    for f, d in zip(fs, ds): print(summ(f, d))
    for f, d in zip(fs[1:], ds[1:]):
        p = paired(ds[0], d)
        print(f"{f} vs {fs[0]}: n {p['n']}  dwin {100 * p['dwin']:+.1f} pt (se {100 * p['dwin_se']:.1f})  "
              f"ddie {100 * p['ddie']:+.1f} pt (se {100 * p['ddie_se']:.1f})  better/worse games {p['better']}/{p['worse']}")
