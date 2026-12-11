"""SPSA on the REN stacking drill (bench/src/bin/drill.rs): tune every stacker weight for REN length.

Episodes: solo, stack from the first piece to the height cap, fire, REN. Start = opening (even seeds) or two
garbage rows with holes in different columns (odd seeds). Fitness = mean max REN (death = 0).
Each iteration: delta = +-1 per weight; theta+/- = theta +- c_k*delta (in units of each weight's scale);
both play the same fresh seeds; theta += a_k * (f+ - f-) / (2 c_k) * delta.
st_hf (fuel reward, 600) stays fixed as the scale anchor. Every VAL_EVERY iterations the current weights play a
fixed validation set against the starting weights (paired) and the result is logged.

usage: py -3.11 runs/spsa2/spsa2.py <iterations> [episodes_per_side]
"""
import json, os, random, subprocess, sys, time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(ROOT, "runs", "spsa2")
EXE = os.path.join(ROOT, "run", os.environ.get("DRILL_EXE", "drill.exe"))
ME = "own30#theta=runs/tune5/theta_snap_0850.json;ren=20"
ITERS = int(sys.argv[1]); N = int(sys.argv[2]) if len(sys.argv) > 2 else 64
THREADS = 11
ENV = dict(V3_REUSE="1", V3_TIMECAP="600000", V3_HOLEFLOOR="1", V3_DEFICIT="150", V3_FLAT="1", V3_MAXH="20",
           V3_WELLS="0,1,2,3,4,5,6", V3_WCHOOSE="1", V3_WELLHOLE="1", V3_TMPOK="0")
FIXED = {"st_hf"}
NEW_SCALE = {"st_hollow": 300, "st_step": 150, "st_hcx": 300, "st_balance": 150}
A0, A_OFF, C0 = 0.15, 10, 0.6
VAL_EVERY, VAL_N, VAL_SEED = 20, 220, 2_000_000


def start_weights():
    env = dict(os.environ); env.update(ENV); env["V3_DRILL_PRINTW"] = "1"
    s = subprocess.run([EXE, ME, "1", "1", "1", "x"], cwd=ROOT, env=env, capture_output=True, text=True).stdout.strip()
    return {k: int(v) for k, v in (kv.split("=") for kv in s.split(";"))}


def drill(w, seed0, n, tag):
    env = dict(os.environ); env.update(ENV)
    env["V3_SW"] = ";".join(f"{k}={int(round(v))}" for k, v in w.items())
    out = os.path.join(OUT, f"tmp-{tag}.csv")
    p = subprocess.Popen([EXE, ME, str(n), str(seed0), str(THREADS), out], cwd=ROOT, env=env,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return p, out


def score(out):
    rows = [l.strip().split(",") for l in open(out) if l[:1].isdigit()]
    # seed,kind,fuel,stack_pieces,stop_reason,maxren,ren_attack,dead,pieces
    return {int(r[0]): (int(r[5]), int(r[2]), int(r[7])) for r in rows}


def mean(d, i=0): return sum(v[i] for v in d.values()) / max(1, len(d))


def main():
    os.makedirs(OUT, exist_ok=True)
    st = os.path.join(OUT, "state.json")
    if os.path.exists(st):
        S = json.load(open(st)); w0, scale, u, k0 = S["w0"], S["scale"], S["u"], S["k"]
    else:
        w0 = start_weights(); k0 = 0
        scale = {k: NEW_SCALE.get(k, max(30, round(abs(v) * 0.25))) for k, v in w0.items()}
        u = {k: 0.0 for k in w0 if k not in FIXED}
        json.dump(dict(w0=w0, scale=scale, u=u, k=0), open(st, "w"), indent=1)
    names = sorted(u)
    wof = lambda uu: {k: w0[k] + scale[k] * uu.get(k, 0.0) for k in w0}
    log = open(os.path.join(OUT, "log.jsonl"), "a")
    rng = random.Random(4242 + k0)
    for k in range(k0, k0 + ITERS):
        t = time.time()
        ck = C0 / (k + 1) ** 0.101
        ak = A0 * (A_OFF + 1) ** 0.602 / (k + 1 + A_OFF) ** 0.602
        d = {n: rng.choice((-1, 1)) for n in names}
        up = {n: u[n] + ck * d[n] for n in names}; um = {n: u[n] - ck * d[n] for n in names}
        seed0 = 1_000_000 + k * N
        (pp, op), (pm, om) = drill(wof(up), seed0, N, "p"), drill(wof(um), seed0, N, "m")
        pp.wait(); pm.wait()
        if pp.returncode != 0 or pm.returncode != 0:
            print("drill failed", pp.returncode, pm.returncode, flush=True); time.sleep(5); continue
        sp, sm = score(op), score(om)
        fp, fm = mean(sp), mean(sm)
        g = (fp - fm) / (2 * ck)
        for n in names: u[n] += ak * g * d[n]
        rec = dict(k=k, fp=round(fp, 3), fm=round(fm, 3), fuel_p=round(mean(sp, 1), 2), dead=sum(v[2] for v in sp.values()) + sum(v[2] for v in sm.values()),
                   ak=round(ak, 3), ck=round(ck, 3), sec=round(time.time() - t))
        if (k + 1) % VAL_EVERY == 0:
            (pa, oa), (pb, ob) = drill(w0, VAL_SEED, VAL_N, "v0"), drill(wof(u), VAL_SEED, VAL_N, "v1")
            pa.wait(); pb.wait()
            a, b = score(oa), score(ob)
            ks = sorted(set(a) & set(b))
            diff = [b[s][0] - a[s][0] for s in ks]
            m = sum(diff) / len(diff); sd = (sum((x - m) ** 2 for x in diff) / (len(diff) - 1)) ** 0.5
            rec["val"] = dict(start=round(mean(a), 3), now=round(mean(b), 3), diff=round(m, 3), se=round(sd / len(diff) ** 0.5, 3),
                              now_opening=round(sum(b[s][0] for s in ks if s % 2 == 0) / max(1, sum(1 for s in ks if s % 2 == 0)), 2),
                              now_cheese=round(sum(b[s][0] for s in ks if s % 2 == 1) / max(1, sum(1 for s in ks if s % 2 == 1)), 2))
            json.dump(dict(k=k + 1, weights={n: int(round(v)) for n, v in wof(u).items()}, val=rec["val"]),
                      open(os.path.join(OUT, f"snap-{k + 1:04d}.json"), "w"), indent=1)
        log.write(json.dumps(rec) + "\n"); log.flush()
        json.dump(dict(w0=w0, scale=scale, u=u, k=k + 1), open(st, "w"), indent=1)
        print(json.dumps(rec), flush=True)


if __name__ == "__main__":
    main()
