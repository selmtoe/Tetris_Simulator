"""Overnight plan 2026-12-11 (after the NEON opinion): screen single changes on fresh seeds, combine the winners,
confirm the best against the current stacker on held-out seeds. Writes runs/night1/REPORT.md as it goes.

Stage 1 (S_dev, 400 seeds 210000-210399): b6ref, pure, cap21, cap22, wellhole, stopall, dig
Stage 2 (S_dev): combo of every single change that beat b6ref on the paired score (better of cap21/cap22 only)
Stage 3 (S_test, 600 seeds 220000-220599): b6ref vs the best of stage 1-2, once.
"""
import csv, json, math, os, random, subprocess, time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(ROOT, "runs", "night1")
EXE = os.path.join(ROOT, "run", "oracle-721fd511f512.exe")
TH = "#theta=runs/tune5/theta_snap_0850.json;ren=20"
ME, OPP = "own30" + TH, "own30" + TH + ";pc=0"
BASE = dict(V3_REUSE="1", V3_TIMECAP="600000", V3_OWIN="30000", V3_REND="0.5", V3_HOLEFLOOR="1", V3_DEFICIT="150",
            V3_FLAT="1", V3_MAXH="20", V3_WELLS="0,1,2,3,4,5,6", V3_WCHOOSE="1", V3_XF="1", V3_RETRIG="1",
            V3_TRIG_GAP="0", V3_CANDTHR="99", V3_CAND_INC="999", V3_CAND_GAP="0", V3_CAND_MIN="0",
            V3_PRED="models/oracle_pred_r1.txt", V3_PRED_THR="2", V3_RENLOG="1")
SINGLE = {
    "pure": ({"V3_PURESTACK": "1", "V3_STREN": "0"}, ""),
    "cap21": ({"V3_MAXH": "21"}, ""),
    "cap22": ({"V3_MAXH": "22"}, ""),
    "wellhole": ({"V3_WELLHOLE": "1"}, ""),
    "stopall": ({"V3_STOPALL": "1"}, ""),
    "dig": ({}, ";height=-55;top_half=-170"),
}
DEV, TEST = (210000, 400), (220000, 600)


def run(name, env_extra, me_extra, seeds):
    s0, n = seeds
    g = os.path.join(OUT, f"{name}-{s0}.csv")
    if os.path.exists(g) and sum(1 for l in open(g) if l[:1].isdigit()) >= n:
        return g
    if os.path.exists(g): os.remove(g)
    env = dict(os.environ); env.update(BASE); env.update(env_extra)
    t = time.time()
    with open(os.path.join(OUT, f"{name}-{s0}.log"), "w") as err:
        subprocess.run([EXE, ME + me_extra, OPP, "600", str(n), str(s0), "12", "22", "0",
                        os.path.join(OUT, f"{name}-{s0}-rows.csv"), g], cwd=ROOT, env=env, stderr=err, stdout=subprocess.DEVNULL)
    log(f"- ran `{name}` on {n} seeds from {s0} in {round((time.time() - t) / 60)} min")
    return g


def load(g):
    return {int(r[0]): (int(r[2]), int(r[3]), int(r[-1])) for r in csv.reader(open(g)) if r and r[0].isdigit()}


def renstats(g):
    lg = g[:-4] + ".log"
    rl = [l for l in open(lg, errors="ignore") if l.startswith("RENLOG")] if os.path.exists(lg) else []
    mr = [int(l.split("maxren ")[1].split()[0]) for l in rl]
    fu = [int(l.split("fuel ")[1].split()[0]) for l in rl]
    m = lambda a: sum(a) / max(1, len(a))
    return len(mr), m(fu), m(mr), sum(1 for x in mr if x >= 13) / max(1, len(mr))


def summary(name, g):
    d = load(g)
    w = sum(v[0] == 1 for v in d.values()); l = sum(v[0] == -1 for v in d.values()); dr = len(d) - w - l
    lo = {k: v for k, v in d.items() if v[2] >= 25000}
    lw = sum(v[0] == 1 for v in lo.values()); ll = sum(v[0] == -1 for v in lo.values())
    pos = sum(1 for v in d.values() if v[0] == -1 and v[1] > 0)
    n, fu, mr, p13 = renstats(g)
    return f"| {name} | {w}-{l}-{dr} | {lw}-{ll}-{len(lo) - lw - ll} | {pos} | {n} | {fu:.1f} | {mr:.1f} | {100 * p13:.0f}% |"


def paired(ga, gb):
    a, b = load(ga), load(gb)
    ks = sorted(set(a) & set(b))
    d = [b[k][0] - a[k][0] for k in ks]
    n10 = sum(1 for k in ks if b[k][0] == 1 and a[k][0] == -1); n01 = sum(1 for k in ks if a[k][0] == 1 and b[k][0] == -1)
    D = n10 + n01
    p = min(1.0, 2 * sum(math.comb(D, i) for i in range(0, min(n10, n01) + 1)) / 2 ** D) if D else 1.0
    rng = random.Random(7); bs = []
    for _ in range(4000):
        s = [d[rng.randrange(len(d))] for _ in d]; bs.append(sum(s) / len(s) / 2)
    bs.sort()
    return sum(d) / len(d) / 2, (bs[100], bs[3899]), n10, n01, p


def log(line):
    with open(os.path.join(OUT, "REPORT.md"), "a", encoding="utf-8") as f: f.write(line + "\n")
    print(line, flush=True)


HDR = "| arm | W-L-D | long W-L-D | losses while ahead | RENs | fuel | max REN | REN≥13 |\n|---|---|---|---|---|---|---|---|"


def main():
    log(f"\n# Overnight run {time.strftime('%Y-%m-%d %H:%M')}\n\nexe `{os.path.basename(EXE)}`\n\n## Stage 1 (S_dev {DEV[0]}+, {DEV[1]} seeds)\n")
    gref = run("b6ref", {}, "", DEV)
    res = {}
    for k, (e, m) in SINGLE.items():
        res[k] = run(k, e, m, DEV)
    log("\n" + HDR); log(summary("b6ref", gref))
    for k, g in res.items(): log(summary(k, g))
    log("\n| arm vs b6ref | Δscore | 95% CI | b wins/a loses | a wins/b loses | McNemar p |\n|---|---|---|---|---|---|")
    sc = {}
    for k, g in res.items():
        ds, ci, n10, n01, p = paired(gref, g); sc[k] = ds
        log(f"| {k} | {100 * ds:+.1f}% | [{100 * ci[0]:+.1f}, {100 * ci[1]:+.1f}] | {n10} | {n01} | {p:.3f} |")
    # Stage 2: combine the single changes that beat b6ref (only the better cap)
    caps = sorted(["cap21", "cap22"], key=lambda k: sc[k], reverse=True)
    pick = [k for k in SINGLE if sc[k] > 0 and not (k in ("cap21", "cap22") and k != caps[0])]
    log(f"\n## Stage 2\n\nsingle changes with Δscore > 0: {pick}\n")
    best, bestg = (max(sc, key=sc.get), res[max(sc, key=sc.get)])
    if len(pick) >= 2:
        e, m = {}, ""
        for k in pick: e.update(SINGLE[k][0]); m += SINGLE[k][1]
        SINGLE["combo"] = (e, m)
        gc = run("combo", e, m, DEV)
        ds, ci, n10, n01, p = paired(gref, gc)
        log(HDR); log(summary("combo", gc))
        log(f"\ncombo vs b6ref: Δscore {100 * ds:+.1f}% CI [{100 * ci[0]:+.1f}, {100 * ci[1]:+.1f}] discordant {n10}/{n01} p {p:.3f}")
        if ds > sc[best]: best = "combo"
    log(f"\n## Stage 3 (S_test {TEST[0]}+, {TEST[1]} seeds): b6ref vs `{best}` ({SINGLE[best]})\n")
    if sc.get(best, 1) <= 0 and best != "combo":
        log("no single change beat b6ref on S_dev; stage 3 skipped")
        return
    ta = run("b6ref", {}, "", TEST); tb = run(best, SINGLE[best][0], SINGLE[best][1], TEST)
    log(HDR); log(summary("b6ref", ta)); log(summary(best, tb))
    ds, ci, n10, n01, p = paired(ta, tb)
    log(f"\n**{best} vs b6ref on held-out seeds: Δscore {100 * ds:+.1f}% CI [{100 * ci[0]:+.1f}, {100 * ci[1]:+.1f}], discordant {n10}/{n01}, McNemar p {p:.3f}**")
    log("\ndone " + time.strftime('%H:%M'))


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    main()
