import sys, collections, itertools
rows = [l.strip().split(',') for l in open(sys.argv[1]) if l.strip()]
pos = collections.defaultdict(lambda: collections.defaultdict(dict))
for s, side, t, c, r, o, net, end in rows:
    pos[s][int(c)][int(r)] = (int(o), int(net))
full = {s: d for s, d in pos.items() if len(d) >= 2 and all(len(v) == 8 for v in d.values())}
print(f"positions complete: {len(full)} / {len(pos)}")
out = collections.Counter(o for d in full.values() for v in d.values() for (o, _) in v.values())
print("outcomes over all futures: win %d draw %d loss %d" % (out[1], out[0], out[-1]))
def pick(d, rs, mode):
    sc = {}
    for c, v in d.items():
        o = sum(v[r][0] for r in rs); n = sum(v[r][1] for r in rs)
        sc[c] = o if mode == 'wl' else o * 1000 + n
    best = max(sc.values()); top = [c for c, x in sc.items() if x == best]
    return top[0] if len(top) == 1 else None
for K in (1, 2, 4):
    splits = [(list(range(i, i + K)), list(range(i + K, i + 2 * K))) for i in range(0, 8 - 2 * K + 1, 2 * K)]
    for mode in ('wl', 'wl+net'):
        agree = tie = n = 0
        for d in full.values():
            for A, B in splits:
                a, b = pick(d, A, mode), pick(d, B, mode)
                n += 1
                if a is None or b is None: tie += 1
                elif a == b: agree += 1
        dec = n - tie
        print(f"K={K} {mode:7s}: pairs {n}, a tie on either side {tie} ({100*tie/max(n,1):.0f}%), top-1 agree {agree}/{dec} = {100*agree/max(dec,1):.0f}%  (chance about {100/4:.0f}%)")
    # agreement with the 8-redraw pick
    hit = m = 0
    for d in full.values():
        ref = pick(d, list(range(8)), 'wl+net')
        if ref is None: continue
        for A, _ in splits:
            p = pick(d, A, 'wl+net')
            if p is None: continue
            m += 1; hit += p == ref
    print(f"K={K}: same pick as with all 8 redraws {hit}/{m} = {100*hit/max(m,1):.0f}% (wl+net)")
