"""SPSA tuning of the REN stacker's soft weights (the simulator's REN AI setup, max_cands 0 = the switch's own games).

Each iteration: delta = random +-1 per parameter; theta+ / theta- = theta +- c*delta (in units of each parameter's
scale); both play the same fresh seeds (side swapped on odd seeds) against the attack-type opponent;
fitness per game = result (+1/0/-1) + ATT * (lines sent - lines received); theta += a_k * (f+ - f-) / (2c) * delta.
The no-hollow rule is not tuned (V3_SHOLLOW fixed). Training seeds start at 400000, away from the 190000 test seeds.

usage: py -3.11 runs/spsa1/spsa.py <iterations> [seeds_per_iter] [nodes_k]
"""
import json, os, random, subprocess, sys, time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(ROOT, "runs", "spsa1")
EXE = os.path.join(ROOT, "run", "oracle-4bf840d4e1f2.exe")
ITERS = int(sys.argv[1]); N = int(sys.argv[2]) if len(sys.argv) > 2 else 48; NK = int(sys.argv[3]) if len(sys.argv) > 3 else 10
THREADS = 11  # each arm; the two arms run at the same time
ATT = 0.02
C = 1.0       # perturbation, in scale units
A0, A_DECAY = 2.0, 0.602

# name, start, scale, lo, hi, integer
PARAMS = [
    ("V3_SSTEP", 300, 150, 0, 3000, True),
    ("V3_SHCX", 800, 300, 0, 5000, True),
    ("V3_DEFICIT", 150, 75, 0, 1500, True),
    ("V3_BALANCE", 0, 75, 0, 1500, True),
    ("V3_STREN", 300, 150, 0, 3000, True),
    ("V3_TOPDIV", 10, 4, 1, 60, True),
    ("V3_MAXH", 20, 1, 14, 22, True),
    ("V3_PRED_THR", 2.0, 0.75, -2.0, 6.0, False),
]
BASE_ENV = dict(V3_REUSE="1", V3_TIMECAP="600000", V3_OWIN="30000", V3_REND="0.5", V3_HOLEFLOOR="1", V3_FLAT="1",
                V3_WELLS="0,1,2,3,4,5,6", V3_WCHOOSE="1", V3_XF="1", V3_RETRIG="1", V3_TRIG_GAP="0", V3_CANDTHR="99",
                V3_CAND_INC="999", V3_CAND_GAP="0", V3_CAND_MIN="0", V3_PRED="models/oracle_pred_r1.txt",
                V3_SHOLLOW="2000", V3_HOLECOL="0")
SPEC = "own%d#theta=runs/tune5/theta_snap_0850.json;ren=20" % NK


def values(u):
    out = {}
    for (name, s0, sc, lo, hi, isint), x in zip(PARAMS, u):
        v = min(hi, max(lo, s0 + sc * x))
        out[name] = str(int(round(v))) if isint else "%.3f" % v
    return out


def start(vals, seed0, tag):
    env = dict(os.environ); env.update(BASE_ENV); env.update(vals)
    g = os.path.join(OUT, "tmp-%s.csv" % tag)
    if os.path.exists(g): os.remove(g)
    p = subprocess.Popen([EXE, SPEC, SPEC + ";pc=0", "600", str(N), str(seed0), "12", str(THREADS), "0",
                          os.path.join(OUT, "tmp-rows-%s.csv" % tag), g], cwd=ROOT, env=env,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return p, g


def score(g):
    rs = [l.strip().split(",") for l in open(g) if l[:1].isdigit()]
    # columns: seed, side, result, sent diff, ...
    return sum(int(r[2]) + ATT * int(r[3]) for r in rs) / max(1, len(rs)), sum(int(r[2]) == 1 for r in rs), len(rs)


def main():
    st = os.path.join(OUT, "theta.json")
    u = json.load(open(st))["u"] if os.path.exists(st) else [0.0] * len(PARAMS)
    k0 = json.load(open(st))["k"] if os.path.exists(st) else 0
    log = open(os.path.join(OUT, "log.jsonl"), "a")
    rng = random.Random(1234 + k0)
    for k in range(k0, k0 + ITERS):
        t = time.time()
        d = [rng.choice((-1, 1)) for _ in PARAMS]
        up = [x + C * di for x, di in zip(u, d)]; um = [x - C * di for x, di in zip(u, d)]
        seed0 = 400000 + k * N
        (pp, gp), (pm, gm) = start(values(up), seed0, "p"), start(values(um), seed0, "m")
        pp.wait(); pm.wait()
        (fp, wp, np_), (fm, wm, nm) = score(gp), score(gm)
        a = A0 / (k + 1 + 20) ** A_DECAY * (21 ** A_DECAY)  # = A0 at the start, decaying
        g = (fp - fm) / (2 * C)
        u = [x + a * g * di for x, di in zip(u, d)]
        # keep u inside the bounds
        u = [min((hi - s0) / sc, max((lo - s0) / sc, x)) for (n, s0, sc, lo, hi, _), x in zip(PARAMS, u)]
        rec = dict(k=k, fp=round(fp, 3), fm=round(fm, 3), wp=wp, wm=wm, n=np_, a=round(a, 3), sec=round(time.time() - t), theta=values(u))
        log.write(json.dumps(rec) + "\n"); log.flush()
        json.dump(dict(k=k + 1, u=u, theta=values(u)), open(st, "w"), indent=1)
        print(json.dumps(rec), flush=True)


if __name__ == "__main__":
    main()
