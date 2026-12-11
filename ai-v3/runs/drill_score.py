"""Score drill CSVs (bench/src/bin/drill.rs) with the agreed reward.
R(r) = 0.4*r + 0.35*C(r), r = min(ren, 15), C = PPT REN lines sent (REN_BONUS summed over clears 0..r).
opp killed after our REN started -> R(15); we died while stacking or during the REN -> -12;
died after the REN (settle window) -> R(r) (no penalty); opp died while we were still stacking -> censored.
usage: py -3.11 runs/drill_score.py a.csv [b.csv]   (two files = paired comparison on common seeds)"""
import sys, math
BON = [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 4, 4, 5]
def C(r): return sum(BON[min(k, 13)] for k in range(r + 1)) if r >= 0 else 0
def R(r): r = min(r, 15); return 0.4 * r + 0.35 * C(r)
def load(p):
    d = {}
    for l in open(p):
        f = l.strip().split(",")
        if not f[0].isdigit(): continue
        seed, kind, fuel, sp, stop, ren, started, dph, oph = map(int, f[:9])
        if oph == 1 and dph == 0: sc = None
        elif dph in (1, 2): sc = -12.0
        elif oph in (2, 3) and started: sc = R(15)
        else: sc = R(ren)
        d[seed] = dict(kind=kind, fuel=fuel, ren=ren, dph=dph, oph=oph, sc=sc, stop=stop)
    return d
def summ(d, tag):
    for k, name in ((None, "all"), (0, "opening"), (1, "2-row")):
        v = [x for x in d.values() if (k is None or x["kind"] == k)]
        s = [x["sc"] for x in v if x["sc"] is not None]
        n = len(v)
        m = sum(s) / max(1, len(s)); sd = math.sqrt(sum((x - m) ** 2 for x in s) / max(1, len(s) - 1))
        print(f"{tag:6s} {name:8s} n={n:4d} score={m:6.2f} (se {sd / math.sqrt(max(1, len(s))):.2f}) ren={sum(x['ren'] for x in v) / max(1, n):5.2f}"
              f" fuel={sum(x['fuel'] for x in v) / max(1, n):5.2f} die_stack={sum(x['dph'] == 1 for x in v) / max(1, n):5.1%}"
              f" die_ren={sum(x['dph'] == 2 for x in v) / max(1, n):5.1%} die_after={sum(x['dph'] == 3 for x in v) / max(1, n):5.1%}"
              f" kill={sum(x['oph'] in (2, 3) for x in v) / max(1, n):5.1%} ren>=13={sum(x['ren'] >= 13 for x in v) / max(1, n):5.1%}")
def main():
  a = load(sys.argv[1]); summ(a, "A")
  if len(sys.argv) > 2:
    b = load(sys.argv[2]); summ(b, "B")
    com = [s for s in a if s in b and a[s]["sc"] is not None and b[s]["sc"] is not None]
    dd = [b[s]["sc"] - a[s]["sc"] for s in com]
    m = sum(dd) / len(dd); sd = math.sqrt(sum((x - m) ** 2 for x in dd) / (len(dd) - 1))
    print(f"paired B-A: {m:+.2f} (se {sd / math.sqrt(len(dd)):.2f}, z {m / (sd / math.sqrt(len(dd)) + 1e-9):+.2f}) over {len(dd)} seeds")

if __name__ == "__main__": main()
