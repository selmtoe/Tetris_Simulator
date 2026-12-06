"""強いプレイヤーは何が違うか: 30 試合以上あるプレイヤーごとの指標と勝率の相関。"""
import json, gzip, statistics as S
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import common as C

def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    out = []
    if d['winner'] not in ('p1', 'p2') or min(len(d['sides']['p1']), len(d['sides']['p2'])) < 20:
        return out
    chunks = C.chunk_fates(d)
    for s in ('p1', 'p2'):
        name = d[s]
        if not name or '?' in name:
            continue
        mv = d['sides'][s][:C.last_index(d['sides'][s])]
        dur = (mv[-1]['t'] - mv[0]['t']) / 60000
        if dur < 0.3:
            continue
        mine = [c for c in chunks if c['side'] == s]
        passed = sum(c['passed'] for c in mine); recv = sum(c['received'] for c in mine)
        kinds = defaultdict(int)
        for m in mv:
            kinds[m['kind']] += 1
        chains = 0; n = 0
        while n < len(mv):
            if mv[n]['lines']:
                k = n
                while k + 1 < len(mv) and mv[k + 1]['lines']:
                    k += 1
                if k - n + 1 >= 5:
                    chains += 1
                n = k + 1
            else:
                n += 1
        clears = sum(1 for m in mv if m['lines'])
        out.append(dict(name=name, win=d['winner'] == s, dur=dur, pieces=len(mv),
                        atk=sum(m['attack'] for m in mv if not m['pc']), passed=passed, landed=recv,
                        chunks=len(mine), chunkSize=(passed / len(mine)) if mine else 0,
                        cancelled=sum(m['cancelled'] for m in mv), recvd=sum(m['recv'] for m in mv),
                        tetris=kinds['L4'], tsd=kinds['TS2'] + kinds['TS3'], singles=kinds['L1'], clears=clears,
                        ren5=chains, pc=sum(1 for m in mv if m['pc'])))
    return out

if __name__ == '__main__':
    rows = []
    with ProcessPoolExecutor(16) as pool:
        for r in pool.map(one, sorted(C.MOVES.glob('*.json.gz')), chunksize=32):
            rows += r
    by = defaultdict(list)
    for r in rows:
        by[r['name']].append(r)
    P = []
    for name, rs in by.items():
        if len(rs) < 30:
            continue
        T = sum(r['dur'] for r in rs)
        tot = lambda k: sum(r[k] for r in rs)
        P.append(dict(name=name, n=len(rs), win=sum(r['win'] for r in rs) / len(rs),
                      apm=tot('atk') / T, pps=tot('pieces') / (T * 60), landPM=tot('landed') / T,
                      passRate=tot('landed') / max(1, tot('passed')), chunk=tot('passed') / max(1, tot('chunks')),
                      cancelPM=tot('cancelled') / T, recvPM=tot('recvd') / T,
                      tetrisShare=tot('tetris') / max(1, tot('clears')), tsdShare=tot('tsd') / max(1, tot('clears')),
                      singleShare=tot('singles') / max(1, tot('clears')), renPM=tot('ren5') / T, pcPM=tot('pc') / T))
    def corr(x, y):
        mx, my = S.fmean(x), S.fmean(y)
        sx = sum((a - mx) ** 2 for a in x) ** .5; sy = sum((b - my) ** 2 for b in y) ** .5
        return sum((a - mx) * (b - my) for a, b in zip(x, y)) / (sx * sy) if sx and sy else 0
    keys = [('apm', 'APM（火力/分）'), ('pps', '1秒に置く数'), ('landPM', '相手に届いた火力/分'), ('passRate', '届いた割合'),
            ('chunk', '1回に送る段数'), ('cancelPM', '相殺した段/分'), ('recvPM', '受けた段/分'),
            ('tetrisShare', '消しのうちテトリス'), ('tsdShare', '消しのうちTSD/TST'), ('singleShare', '消しのうち1段消し'),
            ('renPM', '5手以上のREN/分'), ('pcPM', 'パフェ/分')]
    P.sort(key=lambda p: -p['win'])
    top = P[:max(5, len(P) // 4)]; bot = P[-max(5, len(P) // 4):]
    out = [f'## 強いプレイヤーは何が違うか（30試合以上のプレイヤー {len(P)} 人）\n',
           '| 指標 | 勝率との相関 | 勝率上位25%の平均 | 勝率下位25%の平均 |', '|---|---|---|---|']
    for k, label in keys:
        out.append(f"| {label} | {corr([p[k] for p in P], [p['win'] for p in P]):+.2f} | {S.fmean([p[k] for p in top]):.3f} | {S.fmean([p[k] for p in bot]):.3f} |")
    out.append(f"\n- 勝率の範囲: {P[-1]['win']*100:.0f}%〜{P[0]['win']*100:.0f}%（勝率は対戦相手の強さに左右される点に注意）")
    (C.HERE / 'results_players.md').write_text('\n'.join(out), encoding='utf-8')
    json.dump(P, open(C.HERE / 'players.json', 'w', encoding='utf-8'), ensure_ascii=False, indent=0)
