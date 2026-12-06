"""戦術論の仮説を PPT Lab の手ごとのデータで確かめる。出力: results.json（数字）と results.md（表）。"""
from __future__ import annotations
import bisect, json, math, statistics as S
from collections import defaultdict, Counter
import common as C

R = {}          # 結果
def pct(a, b): return round(100.0 * a / b, 1) if b else None
def mean(x): return round(S.fmean(x), 3) if x else None


def opp_state_at(moves, t):
    """相手の、時刻 t の直前の手（index）。"""
    ts = [m['t'] for m in moves]
    i = bisect.bisect_right(ts, t) - 1
    return i


def one_file(path):
    import gzip
    with gzip.open(path, 'rt', encoding='utf-8') as fh:
        doc = json.load(fh)
    acc = defaultdict(list)
    cnt = Counter()
    for doc in [doc]:
        winner = doc['winner']
        sides = doc['sides']
        if min(len(sides['p1']), len(sides['p2'])) < 20:
            cnt['short'] += 1; return acc, cnt
        cnt['matches'] += 1
        feats = {s: [C.features(m['board']) for m in sides[s]] for s in sides}
        tend = max(sides['p1'][-1]['t'], sides['p2'][-1]['t'])

        # ---- H1: 両者のブロック数の合計（攻撃性）と決着の近さ
        for s in ('p1', 'p2'):
            o = 'p2' if s == 'p1' else 'p1'
            for n, m in enumerate(sides[s][:C.last_index(sides[s])]):
                f = feats[s][n]; j = opp_state_at(sides[o], m['t'])
                if f is None or j < 0 or feats[o][j] is None:
                    continue
                if s == 'p1':
                    total = f['blocks'] + feats[o][j]['blocks'] + m['inBefore'] * 9 + m['oppInBefore'] * 9
                    left = (tend - m['t']) / 1000
                    acc['h1'].append((total, left, m['t'] / 1000))

        # ---- H2/H3: 送った火力が通ったか（相殺外し）
        chunks = C.chunk_fates(doc)
        for ch in chunks:
            s = ch['side']; o = 'p2' if s == 'p1' else 'p1'
            if ch['n'] >= C.last_index(sides[s]):
                continue
            m = sides[s][ch['n']]
            # 相手が直前（3 秒以内）に火力を撃ったか
            recent = [x for x in sides[o] if m['t'] - 3000 <= x['t'] < m['t'] and x['sent'] > 0]
            j = opp_state_at(sides[o], m['t'])
            onext = (sides[o][j]['next'] if j >= 0 else '') or ''
            ohold = (sides[o][j]['hold'] if j >= 0 else '') or ''
            dist = min([k for k, p in enumerate(onext) if p in 'IT'] or [9])
            hasIT = 'I' in ohold or 'T' in ohold
            res = ch['received'] / ch['passed'] if ch['passed'] else 0
            win = None if not winner else (winner == s)
            acc['h2'].append(dict(passed=ch['passed'], recvFrac=res, recent=bool(recent),
                                  sinceOpp=(m['t'] - recent[-1]['t']) if recent else None,
                                  oppIn=m['oppInBefore'], dist=dist, holdIT=hasIT, win=win))
        # 1 試合の通過率と勝敗
        if winner:
            for s in ('p1', 'p2'):
                ps = sum(c['passed'] for c in chunks if c['side'] == s)
                rs = sum(c['received'] for c in chunks if c['side'] == s)
                sent = sum(m['sent'] for m in sides[s])
                acc['h2match'].append(dict(side=s, win=winner == s, passRate=rs / ps if ps else None,
                                           landed=rs, sent=sent, ratio=rs / sent if sent else None))

        # ---- H4: せり上がりのかたまりと穴の列（直列か穴バラか）
        for s in ('p1', 'p2'):
            for m in sides[s]:
                if m['recv'] and m['recvHoles'] and len(m['recvHoles']) == m['recv']:
                    cols = [h[0] if len(h) == 1 else -1 for h in m['recvHoles']]
                    acc['h4'].append(dict(rows=m['recv'], distinct=len(set(cols)),
                                          changes=sum(1 for a, b in zip(cols, cols[1:]) if a != b)))
        # かたまり単位: 1 回の火力のかたまりがまとめて受けられたとき、その中で穴の列は変わるか
        # （受けた行と、かたまりの対応は fits の並べ替えに依存するので、1 個のかたまりだけを受けた手に限る）
        for ch in chunks:
            o = 'p2' if ch['side'] == 'p1' else 'p1'
            if ch['received'] >= 2 and ch['cancelledBy'] == 0:
                for m in sides[o]:
                    if m['t'] == ch['resolvedAt'] and m['recv'] == ch['received'] and len(m['recvHoles']) == m['recv']:
                        cols = [h[0] if len(h) == 1 else -1 for h in m['recvHoles']]
                        acc['h4chunk'].append(dict(rows=m['recv'], distinct=len(set(cols))))
                        break

        # ---- H5: 穴バラ（盤面のおじゃまの穴の列の変わり目）と、その後 20 手の火力効率
        for s in ('p1', 'p2'):
            mv = sides[s]
            for n in range(0, C.last_index(mv) - 20, 5):
                f = feats[s][n]
                if f is None or f['gbottom'] < 4:
                    continue
                nxt = mv[n + 1:n + 21]
                lines = sum(x['lines'] for x in nxt); atk = sum(x['attack'] for x in nxt if not x['pc'])
                pcs = sum(1 for x in nxt if x['pc'])
                dt = (nxt[-1]['t'] - mv[n]['t']) / 1000
                acc['h5'].append(dict(g=f['gbottom'], ch=f['gchanges'], rate=f['gchanges'] / (f['gbottom'] - 1),
                                      lines=lines, atk=atk, pcs=pcs, dt=dt))

        # ---- H6/H7: REN の連鎖
        for s in ('p1', 'p2'):
            o = 'p2' if s == 'p1' else 'p1'
            mv = sides[s]
            n = 0
            while n < len(mv):
                if mv[n]['lines'] > 0:
                    k = n
                    while k + 1 < len(mv) and mv[k + 1]['lines'] > 0:
                        k += 1
                    length = k - n + 1          # 連続で消した手数（最大 REN = length - 1）
                    if length >= 3 and k < C.last_index(mv):
                        chain = mv[n:k + 1]
                        atk = sum(x['attack'] for x in chain if not x['pc'])
                        renatk = sum(C.A.REN_BONUS[min(x['ren'], 13)] for x in chain if x['ren'] >= 0 and not x['pc'])
                        lines = sum(x['lines'] for x in chain)
                        # 直前の「貯め」: この連鎖の前に、最後に消した手からの時間と置いた手数
                        p = n - 1
                        while p >= 0 and mv[p]['lines'] == 0:
                            p -= 1
                        build_moves = n - p - 1
                        prevt = mv[p]['t'] if p >= 0 else 0
                        fb = feats[s][n - 1] if n >= 1 else None
                        j = opp_state_at(mv and sides[o], mv[n]['t'])
                        of = feats[o][j] if j >= 0 else None
                        onext = (sides[o][j]['next'] + sides[o][j]['hold']) if j >= 0 else ''
                        # 相手のすぐ撃てる火力の目安: ネクスト5+HOLD の I / T の数、相手の B2B
                        oitc = sum(1 for ch in onext if ch in 'IT')
                        ob2b = bool(sides[o][j]['b2b']) if j >= 0 else False
                        # 連鎖の後 15 秒で相手が終わったか（試合の最後の手が 15 秒以内）
                        tk = mv[k]['t']
                        oend = sides[o][-1]['t']
                        finish = (winner == s) and (oend - tk) <= 15000
                        acc['h6'].append(dict(len=length, atk=atk, renatk=renatk, lines=lines,
                                              buildMoves=build_moves, buildSec=(mv[n]['t'] - prevt) / 1000,
                                              fireSec=(tk - mv[n]['t']) / 1000, blocks=fb['blocks'] if fb else None,
                                              maxh=fb['maxh'] if fb else None,
                                              inBefore=mv[n]['inBefore'],
                                              oBlocks=of['blocks'] if of else None, oMaxh=of['maxh'] if of else None,
                                              oIT=oitc, oB2B=ob2b, oIn=mv[n]['oppInBefore'],
                                              win=None if not winner else winner == s, finish=finish,
                                              passed=sum(x['passed'] for x in chain),
                                              board=mv[n - 1]['board'] if n >= 1 else ''))
                    n = k + 1
                else:
                    n += 1

        # ---- 掘り方: 消し方ごとの 1 手の時間（前の手からの間隔）と火力
        for s in ('p1', 'p2'):
            mv = sides[s]
            for n in range(1, C.last_index(mv)):
                m = mv[n]
                dt = (m['t'] - mv[n - 1]['t']) / 1000
                if 0 < dt < 5:
                    acc['kind'].append((m['kind'] or 'none', dt, m['attack'], m['lines']))
        # 試合の長さ・APM
        for s in ('p1', 'p2'):
            mv = sides[s]
            dur = (mv[C.last_index(mv)]['t'] - mv[0]['t']) / 60000 if len(mv) > C.END_IGNORE + 2 else 0
            if dur > 0.3:
                acc['apm'].append(dict(apm=sum(x['attack'] for x in mv[:C.last_index(mv)] if not x['pc']) / dur,
                                       pps=C.last_index(mv) / (dur * 60), win=None if not winner else winner == s))
    return acc, cnt


def main():
    from concurrent.futures import ProcessPoolExecutor
    files = sorted(C.MOVES.glob('*.json.gz'))
    acc = defaultdict(list); cnt = Counter()
    with ProcessPoolExecutor(16) as pool:
        for a, c in pool.map(one_file, files, chunksize=16):
            for k, v in a.items(): acc[k].extend(v)
            cnt.update(c)
    json.dump({k: v for k, v in acc.items()}, open(C.HERE / 'acc.json', 'w', encoding='utf-8'))
    print(dict(cnt), {k: len(v) for k, v in acc.items()})


if __name__ == '__main__':
    main()
