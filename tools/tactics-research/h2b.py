"""H2 の交絡チェック: 相手のネクスト/HOLD の I・T と届いた割合を、相手の盤面の高さと相手の待ちおじゃまで層に分けて比べる。"""
import json, gzip, bisect
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import common as C

def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    s_ = d['sides']
    if min(len(s_['p1']), len(s_['p2'])) < 20:
        return []
    ts = {s: [m['t'] for m in s_[s]] for s in s_}
    out = []
    for ch in C.chunk_fates(d):
        s = ch['side']; o = 'p2' if s == 'p1' else 'p1'
        if ch['n'] >= C.last_index(s_[s]):
            continue
        m = s_[s][ch['n']]
        j = bisect.bisect_right(ts[o], m['t']) - 1
        if j < 0:
            continue
        om = s_[o][j]; f = C.features(om['board'])
        if not f:
            continue
        hs = f['heights']
        deep = max(min(hs[c - 1] if c > 0 else 40, hs[c + 1] if c < 9 else 40) - hs[c] for c in range(10))
        nx = om['next'] or ''; hd = om['hold'] or ''
        out.append((ch['passed'], ch['received'], f['maxh'], deep, 'I' in hd, 'T' in hd, nx[:1] in ('I', 'T'),
                    m['oppInBefore'] > 0))
    return out

if __name__ == '__main__':
    rows = []
    with ProcessPoolExecutor(16) as pool:
        for r in pool.map(one, sorted(C.MOVES.glob('*.json.gz')), chunksize=32):
            rows += r
    def fr(sel):
        p = sum(x[0] for x in sel); r = sum(x[1] for x in sel)
        return f"{100*r/p:.1f}% ({p})" if p else '-'
    out = ['## H2（交絡チェック） 相手の盤面の高さ別に、相手が I/T を持っているときの届いた割合\n',
           '| 相手の盤面の高さ | 相手のHOLDがI | HOLDがT | HOLDがどちらでもない | 相手の次のミノがI/T | 次のミノがI/T以外 |', '|---|---|---|---|---|---|']
    for lo, hi in [(0, 6), (6, 9), (9, 12), (12, 15), (15, 41)]:
        b = [x for x in rows if lo <= x[2] < hi]
        out.append(f"| {lo}-{hi-1} | {fr([x for x in b if x[4]])} | {fr([x for x in b if x[5]])} | "
                   f"{fr([x for x in b if not x[4] and not x[5]])} | {fr([x for x in b if x[6]])} | {fr([x for x in b if not x[6]])} |")
    out += ['', '| 相手の縦穴の深さ | 相手のHOLDがI | HOLDがI以外 |', '|---|---|---|']
    for lo, hi in [(0, 2), (2, 4), (4, 6), (6, 41)]:
        b = [x for x in rows if lo <= x[3] < hi]
        out.append(f"| {lo}-{hi-1} | {fr([x for x in b if x[4]])} | {fr([x for x in b if not x[4]])} |")
    out += ['', '| 撃った時点で、自分の前の火力がまだ相手に届いていない | 届いた割合 |', '|---|---|',
            f"| はい（重ねて撃った） | {fr([x for x in rows if x[7]])} |", f"| いいえ | {fr([x for x in rows if not x[7]])} |"]
    (C.HERE / 'results_h2b.md').write_text('\n'.join(out), encoding='utf-8')
    print('\n'.join(out))
