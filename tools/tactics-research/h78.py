"""H7（REN 開始時の相手の状態 → 連鎖の火力が届いた割合）と H8（中開けの強さ = ほぼ確実な段 + 可能性のある段）。"""
import json, gzip, statistics as S
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import common as C


def well4(rows):
    """4 列の縦穴（中開け）を探す。rows は下から。戻り値 (列, 確実, 可能性) か None。
    上から: 片側だけ高い「余りの段」（窓は空）→ 外 6 マスが埋まった REN の段（ほぼ確実）→
    穴が窓の中のおじゃま（ほぼ確実）→ 穴が窓の外のおじゃま: その列が余りの段で塞がれていなければ可能性あり。"""
    best = None
    top = max((y + 1 for y in range(40) for c in range(10) if rows[y][c] != '_'), default=0)
    for c in range(0, 7):
        win = set(range(c, c + 4))
        side = [x for x in range(10) if x not in win]
        y = top - 1
        partial = []
        while y >= 0 and all(rows[y][x] == '_' for x in win) and not all(rows[y][x] != '_' for x in side):
            partial.append(rows[y]); y -= 1
        ren = 0
        while y >= 0 and all(rows[y][x] == '_' for x in win) and all(rows[y][x] != '_' for x in side):
            ren += 1; y -= 1
        if ren < 3:
            continue
        sure = ren
        while y >= 0 and rows[y].count('_') == 1 and rows[y].index('_') in win:
            sure += 1; y -= 1
        poss = 0
        while y >= 0 and rows[y].count('_') == 1:
            h = rows[y].index('_')
            if h in win or all(p[h] == '_' for p in partial):
                poss += 1; y -= 1
            else:
                break
        cand = (sure + poss, c, sure, poss)
        if best is None or cand > best:
            best = cand
    return None if best is None else best[1:]


def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    sides = d['sides']; winner = d['winner']
    if min(len(sides['p1']), len(sides['p2'])) < 20:
        return [], []
    out7, out8 = [], []
    chunks = C.chunk_fates(d)
    fate = {(c['side'], c['n']): c for c in chunks}
    for s in ('p1', 'p2'):
        o = 'p2' if s == 'p1' else 'p1'
        mv = sides[s]
        n = 0
        while n < len(mv):
            if mv[n]['lines'] == 0:
                n += 1; continue
            k = n
            while k + 1 < len(mv) and mv[k + 1]['lines'] > 0:
                k += 1
            L = k - n + 1
            if L >= 4 and k < C.last_index(mv) and n >= 1:
                rows = C.board_rows(mv[n - 1]['board'])
                passed = sum(mv[i]['passed'] for i in range(n, k + 1))
                landed = sum(fate[(s, i)]['received'] for i in range(n, k + 1) if (s, i) in fate)
                atk = sum(mv[i]['attack'] for i in range(n, k + 1) if not mv[i]['pc'])
                # 相手のすぐ撃てる火力: 4 段の縦穴があり I が HOLD かネクスト 1-2 番目、または T が HOLD かネクスト 1 番目
                j = max(i for i in range(len(sides[o])) if sides[o][i]['t'] <= mv[n]['t']) if sides[o][0]['t'] <= mv[n]['t'] else -1
                ready = None
                if j >= 0:
                    orows = C.board_rows(sides[o][j]['board'])
                    if orows:
                        f = C.features(sides[o][j]['board'])
                        hs = f['heights']
                        deep = max(min(hs[c - 1] if c > 0 else 40, hs[c + 1] if c < 9 else 40) - hs[c] for c in range(10))
                        nx = sides[o][j]['next']; hd = sides[o][j]['hold']
                        iready = deep >= 4 and ('I' in hd or 'I' in nx[:2])
                        tready = 'T' in hd or 'T' in nx[:1]
                        ready = dict(i=iready, t=tready, maxh=f['maxh'], blocks=f['blocks'], b2b=sides[o][j]['b2b'],
                                     pending=sides[o][j]['inBefore'])
                out7.append(dict(L=L, atk=atk, passed=passed, landed=landed, win=None if not winner else winner == s,
                                 ready=ready, myIn=mv[n]['inBefore']))
                if rows:
                    w = well4(rows)
                    if w:
                        out8.append(dict(L=L, col=w[0], sure=w[1], poss=w[2], atk=atk))
            n = k + 1
    return out7, out8


def corr(x, y):
    mx, my = S.fmean(x), S.fmean(y)
    sx = sum((a - mx) ** 2 for a in x) ** .5; sy = sum((b - my) ** 2 for b in y) ** .5
    return sum((a - mx) * (b - my) for a, b in zip(x, y)) / (sx * sy)


if __name__ == '__main__':
    files = sorted(C.MOVES.glob('*.json.gz'))
    A7, A8 = [], []
    with ProcessPoolExecutor(16) as pool:
        for a, b in pool.map(one, files, chunksize=32):
            A7 += a; A8 += b
    json.dump(dict(h7=A7, h8=A8), open(C.HERE / 'acc78.json', 'w', encoding='utf-8'))
    out = []
    P = out.append
    def frac(sel):
        p = sum(x['passed'] for x in sel); l = sum(x['landed'] for x in sel)
        return f"{100*l/p:.1f}%" if p else '-'
    def wr(sel):
        w = [x for x in sel if x['win'] is not None]
        return f"{100*sum(x['win'] for x in w)/len(w):.1f}%" if w else '-'
    P('## H7（改） RENの連鎖（4手以上）の火力が相手に届いた割合と、開始時の相手の状態\n')
    P('| 相手の状態 | 回数 | 届いた割合 | その試合の勝率 | 火力平均 |'); P('|---|---|---|---|---|')
    sel_all = [x for x in A7 if x['ready']]
    for name, f in [('全部', lambda r: True),
                    ('相手がすぐテトリスを撃てる（4段の縦穴＋Iが近い）', lambda r: r['i']),
                    ('相手のTがHOLDかネクスト1番目', lambda r: r['t']),
                    ('相手がどちらも撃てない', lambda r: not r['i'] and not r['t']),
                    ('相手の盤面が12段以上', lambda r: r['maxh'] >= 12), ('相手の盤面が7段以下', lambda r: r['maxh'] <= 7),
                    ('相手に自分の火力が届く前', lambda r: r['pending'] > 0)]:
        sel = [x for x in sel_all if f(x['ready'])]
        P(f"| {name} | {len(sel)} | {frac(sel)} | {wr(sel)} | {S.fmean([x['atk'] for x in sel]):.1f} |" if sel else f"| {name} | 0 | - | - | - |")
    P('')
    P('| 連鎖の長さ（消した手数） | 回数 | 届いた割合 |'); P('|---|---|---|')
    for lo, hi in [(4, 6), (6, 8), (8, 11), (11, 99)]:
        sel = [x for x in A7 if lo <= x['L'] < hi]
        P(f"| {lo}-{hi-1 if hi < 99 else ''} | {len(sel)} | {frac(sel)} |")
    P('')
    P('## H8 中開けの強さ（REN直前の盤面で4列の縦穴が見つかった連鎖）\n')
    P(f"- 見つかった連鎖: {len(A8)}（4手以上の連鎖 {len(A7)} のうち）。窓の位置: " +
      ', '.join(f"{c}-{c+3}列: {sum(1 for x in A8 if x['col']==c)}" for c in range(7)))
    if len(A8) > 30:
        P(f"- 実際に消した手数との相関: ほぼ確実な段 {corr([x['sure'] for x in A8],[x['L'] for x in A8]):.2f}、"
          f"確実+可能性 {corr([x['sure']+x['poss'] for x in A8],[x['L'] for x in A8]):.2f}、可能性だけ {corr([x['poss'] for x in A8],[x['L'] for x in A8]):.2f}")
        P('\n| ほぼ確実な段 | 回数 | 実際に消した手数（平均） | 可能性の段（平均） | 火力（平均） |'); P('|---|---|---|---|---|')
        for lo, hi in [(3, 5), (5, 7), (7, 9), (9, 11), (11, 14), (14, 99)]:
            sel = [x for x in A8 if lo <= x['sure'] < hi]
            if sel:
                P(f"| {lo}-{hi-1 if hi < 99 else ''} | {len(sel)} | {S.fmean([x['L'] for x in sel]):.1f} | {S.fmean([x['poss'] for x in sel]):.1f} | {S.fmean([x['atk'] for x in sel]):.1f} |")
        P('\n| 可能性の段 | 回数 | 実際に消した手数 − ほぼ確実な段（平均） |'); P('|---|---|---|')
        for p in (0, 1, 2, 3, 4):
            sel = [x for x in A8 if (x['poss'] == p if p < 4 else x['poss'] >= 4)]
            if sel:
                P(f"| {p}{'+' if p == 4 else ''} | {len(sel)} | {S.fmean([x['L'] - x['sure'] for x in sel]):+.1f} |")
    (C.HERE / 'results78.md').write_text('\n'.join(out), encoding='utf-8')
    print('\n'.join(out))
