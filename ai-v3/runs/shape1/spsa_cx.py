"""cx1 (copy of spsa.py): cancel-dodge weights only, theta fixed (theta_snap_0850), cxrise=1; fitness adds landed attack per minute / 31.5.
shape1: SPSA on the Switch bot's NORMAL-play theta, judged only by full-game results with the REN switch on.
Normal play is what builds the terrain the REN start predictor sees, so this lets normal play learn to move toward
strong REN-start terrain early (roadmap step 3) without hand-written terrain rules.
Each iteration: theta+/- = theta * (1 +/- c*delta) (relative), both play the SAME new seeds (paired, deterministic
node budgets) vs the fixed attack opponent; fitness per game = win - loss - REN-related loss (bench.py definition).
Usage: python spsa.py <iters> <seeds_per_iter> [start_theta.json]   (run from anywhere; state in this folder)
"""
import json, os, random, subprocess, sys, csv, time
HERE = os.path.dirname(os.path.abspath(__file__)); ROOT = os.path.abspath(os.path.join(HERE, '..', '..'))
EXE = 'run/abortfork-50e9362f30f7.exe'
ITERS = int(sys.argv[1]); N = int(sys.argv[2])
th0 = json.load(open(sys.argv[3] if len(sys.argv) > 3 else os.path.join(ROOT, 'runs/tune5/theta_snap_0850.json')))
state = os.path.join(HERE, 'cx_state.json')
# extra normal-play shape terms tuned from 0 (spec keys; scale = typical magnitude): centre 4-wide well fuel rows
# (valley, cap 8) and side columns standing above the well window (wcol, width 3, cap 8)
EXTRA = [('cxown', 50.0), ('cxreach', 50.0), ('cxwait', 10.0), ('cxocan', 50.0)]
if os.path.exists(state):
    st = json.load(open(state)); p = st['p']; it0 = st['it'] + 1; scale = st['scale']
else:
    th0 = []; scale = [s for _, s in EXTRA]; p = [0.0] * len(EXTRA); it0 = 0
C, A, MAXSTEP = 0.10, 0.04, 0.04
SEED0 = 11_000_000

def env():
    e = dict(os.environ)
    for line in open(os.path.join(ROOT, 'runs/long1/env.sh')):
        line = line.strip()
        if line.startswith('export '):
            for kv in line[7:].split():
                k, v = kv.split('=', 1); e[k] = v.strip('"')
    e['V3_ABORT'] = 'models/abort_a1.txt'; e['V3_ABORT_THR'] = '0.4'
    return e

def play(theta, seed0, tag):
    nt = len(theta) - len(EXTRA)
    tp = os.path.join(HERE, f'cx_theta_{tag}.json'); json.dump(theta[:nt], open(tp, 'w'))
    rel = os.path.relpath(tp, ROOT).replace('\\', '/')
    ex = ''.join(f';{k}={round(v)}' for (k, _), v in zip(EXTRA, theta[nt:]))
    me = f'own30#theta=runs/tune5/theta_snap_0850.json;ren=20;cxrise=1{ex}'
    opp = 'own30#theta=runs/tune5/theta_snap_0850.json;ren=20;pc=0'
    out = os.path.join(HERE, f'cx_g_{tag}.csv'); cxo = os.path.join(HERE, f'cx_c_{tag}.csv')
    if os.path.exists(cxo): os.remove(cxo)
    if os.path.exists(out): os.remove(out)  # abortfork resumes from seeds already in its output file
    subprocess.run([os.path.join(ROOT, EXE), me, opp, str(N), str(seed0), '0', '22', '2', '0', os.path.join(HERE, 'rows.csv'), out],
                   cwd=ROOT, env={**env(), 'V3_CANCEL_CSV': cxo}, stdout=subprocess.DEVNULL, stderr=open(os.path.join(HERE, f'cx_err_{tag}.log'), 'w'), check=True)
    res = {}
    for r in csv.reader(open(out)):
        if not r or not r[0].isdigit(): continue
        seed, res_, mode, t, le = int(r[0]), int(r[2]), int(r[4]), int(r[8]), int(r[10])
        rr = res_ == -1 and (mode in (1, 2) or (le > 0 and t - le <= 20000))
        res[seed] = (res_, rr, 0.0)
    for r in csv.DictReader(open(cxo)):
        s_ = int(r['seed'])
        if s_ in res and int(r['time_ms']) > 0: res[s_] = res[s_][:2] + (int(r['landed']) * 60000.0 / int(r['time_ms']) / 31.5,)
    return res

def fit(res):
    return {s: (r == 1) - (r == -1) - (1 if rr else 0) + lm for s, (r, rr, lm) in res.items()}

log = open(os.path.join(HERE, 'cx_spsa.log'), 'a')
for it in range(it0, ITERS):
    t0 = time.time()
    rng = random.Random(1000 + it)
    d = [rng.choice((-1, 1)) for _ in p]
    seed0 = SEED0 + it * N
    tp = [(x + C * di) * s for x, di, s in zip(p, d, scale)]
    tm = [(x - C * di) * s for x, di, s in zip(p, d, scale)]
    fp, fm = fit(play(tp, seed0, 'plus')), fit(play(tm, seed0, 'minus'))
    seeds = sorted(set(fp) & set(fm))
    g = sum(fp[s] - fm[s] for s in seeds) / max(len(seeds), 1)
    step = max(-MAXSTEP, min(MAXSTEP, A * g / (2 * C)))
    p = [x + step * di for x, di in zip(p, d)]
    wp = sum(1 for s in seeds if fp[s] >= 1.5); wm = sum(1 for s in seeds if fm[s] >= 1.5)
    lp = sum(1 for s in seeds if fp[s] < 0); lm = sum(1 for s in seeds if fm[s] < 0)
    exs = ' '.join(f'{k}={x*sc:.1f}' for (k, sc), x in zip(EXTRA, p[-len(EXTRA):]))
    log.write(f'it {it} {exs} g {g:+.3f} plus W{wp} L{lp} minus W{wm} L{lm} n {len(seeds)} {time.time()-t0:.0f}s\n'); log.flush()
    json.dump({'it': it, 'p': p, 'scale': scale}, open(state, 'w'))
    if it % 10 == 9:
        full = [x * s for x, s in zip(p, scale)]; nt = len(full) - len(EXTRA)
        json.dump(full[:nt], open(os.path.join(HERE, f'cx_theta_it{it+1:03d}.json'), 'w'))
        open(os.path.join(HERE, f'cx_extra_it{it+1:03d}.txt'), 'w').write(''.join(f';{k}={round(v)}' for (k, _), v in zip(EXTRA, full[nt:])))
log.write('done\n')
