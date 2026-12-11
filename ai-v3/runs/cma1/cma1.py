"""Stage 1 CMA-ES: tune the V3_PLAN forecast / fire parameters on the REN stacking drill against an attacking
opponent (bench/src/bin/drill.rs); stacker weights stay at production (b6 + wellhole).
Score per episode (runs/drill_score.py): R(r) = 0.4 r + 0.35 C(r) (r <= 15), opponent killed -> R(15),
death while stacking or during the REN -> -12. All candidates of a generation play the same seeds (paired).
Every VAL_EVERY generations the CMA mean plays the fixed 300-seed validation set (500000..), compared with b6.
Every generation also plays the current CMA mean (chosen before this generation's seeds) and b6 on the same seeds:
a paired per-generation comparison; stop when the 5-generation average of (mean - b6) has not beaten its best for
PATIENCE generations, or at <generations>.
usage: py -3.11 runs/cma1/cma1.py <generations>     (resumes from state.pkl)"""
import json, math, os, pickle, subprocess, sys, time
import cma
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(ROOT, "runs", "cma1")
sys.path.insert(0, os.path.join(ROOT, "runs"))
from drill_score import load
EXE = os.path.join(ROOT, "run", os.environ.get("DRILL_EXE", "drill.exe"))
ME = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20"
OPP = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20;pc=0"
ENV = dict(V3_REUSE="1", V3_TIMECAP="600000", V3_HOLEFLOOR="1", V3_DEFICIT="150", V3_FLAT="1", V3_MAXH="20",
           V3_WELLS="0,1,2,3,4,5,6", V3_WCHOOSE="1", V3_WELLHOLE="1", V3_TMPOK="0", V3_PLAN="1")
# name: (init, lo, hi)
P = {"fc_scale": (1.0, 0.2, 2.0), "knee": (14, 8, 18), "cap": (18, 12, 24), "w_overcap": (-120, -800, 0),
     "hcx_unk": (-35, -300, 0), "step_risk": (-25, -150, 0), "fire_hcx": (-700, -3000, 0), "fire_unk": (-100, -600, 0),
     "fire_hollow": (-1200, -4000, 0), "fire_danger": (-250, -1500, 0), "vuln_ms": (1800, 800, 3000), "min_hf": (6, 1, 12)}
NAMES = list(P)
LAM, SIG0, VAL_EVERY, VAL_N, VAL_SEED = 12, 0.5, 5, 300, 500000
def logit(u): return math.log(u / (1 - u))
Z0 = [logit((P[k][0] - P[k][1]) / (P[k][2] - P[k][1])) for k in NAMES]
def to_x(z): return {k: P[k][1] + (P[k][2] - P[k][1]) / (1 + math.exp(-(zi + z0))) for k, zi, z0 in zip(NAMES, z, Z0)}
def planw(x): return ";".join(f"{k}={x[k]:.3f}" if k == "fc_scale" else f"{k}={round(x[k])}" for k in NAMES)
def run(x, seed0, n, tag):
    env = dict(os.environ); env.update(ENV)
    if x is None: env["V3_PLAN"] = "0"   # b6 (production stop rule)
    else: env["V3_PLANW"] = planw(x)
    out = os.path.join(OUT, f"tmp-{tag}.csv")
    r = subprocess.run([EXE, ME, OPP, str(n), str(seed0), "12", out], cwd=ROOT, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    if r.returncode != 0: raise RuntimeError(r.stderr[-2000:])
    return load(out)
def mean_score(d): s = [v["sc"] for v in d.values() if v["sc"] is not None]; return sum(s) / max(1, len(s))
def main():
    gens = int(sys.argv[1])
    st = os.path.join(OUT, "state.pkl")
    if os.path.exists(st): es, g0 = pickle.load(open(st, "rb"))
    else: es, g0 = cma.CMAEvolutionStrategy([0.0] * len(NAMES), SIG0, {"popsize": LAM, "seed": 4242, "verbose": -9}), 0
    log = open(os.path.join(OUT, "log.jsonl"), "a")
    base = load(os.path.join(ROOT, "runs", "drill0", "b6-val300.csv"))
    PATIENCE, WIN = 10, 5
    hist = [json.loads(l).get("pair") for l in open(os.path.join(OUT, "log.jsonl"))]
    hist = [h for h in hist if h is not None]
    b6cache = {}
    for g in range(g0, g0 + gens):
        t = time.time()
        m = 64 if g < 15 else 128
        seed0 = 100000 + (g // 2) * 1000
        mean_now = to_x(es.mean)
        zs = es.ask()
        res = [run(to_x(z), seed0, m, f"c{i}") for i, z in enumerate(zs)]
        dm = run(mean_now, seed0, m, "mean")
        if (seed0, m) not in b6cache: b6cache = {(seed0, m): run(None, seed0, m, "b6")}
        db = b6cache[(seed0, m)]
        com = [s for s in dm if s in db and dm[s]["sc"] is not None and db[s]["sc"] is not None]
        pd = [dm[s]["sc"] - db[s]["sc"] for s in com]
        fs = [mean_score(d) for d in res]
        es.tell(zs, [-f for f in fs])
        rec = dict(gen=g, m=m, seed0=seed0, best=max(fs), mean=sum(fs) / len(fs), sigma=es.sigma, secs=round(time.time() - t),
                   xmean=to_x(es.mean), xbest=to_x(zs[fs.index(max(fs))]),
                   pair=dict(diff=sum(pd) / len(pd), n=len(pd), mean_score=mean_score(dm), b6_score=mean_score(db)))
        hist.append(rec["pair"])
        sm = [sum(h["diff"] * h["n"] for h in hist[i - WIN + 1:i + 1]) / sum(h["n"] for h in hist[i - WIN + 1:i + 1]) for i in range(WIN - 1, len(hist))]
        rec["smooth5"] = sm[-1] if sm else None
        if (g + 1) % VAL_EVERY == 0:
            d = run(to_x(es.mean), VAL_SEED, VAL_N, "val")
            com = [s for s in d if s in base and d[s]["sc"] is not None and base[s]["sc"] is not None]
            dd = [d[s]["sc"] - base[s]["sc"] for s in com]
            mu = sum(dd) / len(dd); sd = math.sqrt(sum((v - mu) ** 2 for v in dd) / (len(dd) - 1))
            rec["val"] = dict(score=mean_score(d), vs_b6=mu, se=sd / math.sqrt(len(dd)),
                              die=sum(v["dph"] in (1, 2) for v in d.values()) / len(d), ren=sum(v["ren"] for v in d.values()) / len(d),
                              ren13=sum(v["ren"] >= 13 for v in d.values()) / len(d), kill=sum(v["oph"] in (2, 3) for v in d.values()) / len(d))
            json.dump(dict(planw=planw(to_x(es.mean)), gen=g, val=rec["val"]), open(os.path.join(OUT, f"snap-{g + 1:03d}.json"), "w"), indent=1)
        log.write(json.dumps(rec) + "\n"); log.flush()
        pickle.dump((es, g + 1), open(st, "wb"))
        print(f"gen {g} best {max(fs):.2f} mean {rec['mean']:.2f} sigma {es.sigma:.3f} {rec['secs']}s pair {rec['pair']['diff']:+.2f} smooth5 {rec['smooth5']}" + (f" VAL {rec['val']}" if 'val' in rec else ""), flush=True)
        if len(sm) > PATIENCE and max(sm[-PATIENCE:]) <= max(sm[:-PATIENCE]):
            print(f"STOP plateau: 5-gen average best {max(sm):+.2f} not beaten for {PATIENCE} generations", flush=True); break
main()
