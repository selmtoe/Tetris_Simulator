"""積み込み特徴の予測力を測る（AI 設計 第 3 版の実験 1）。

valuefeat.py と同じ局面（3 手ごと・同じ順番）について、設計書の積み込み特徴を計算する:
  プラン（空き列 s, 幅 w）, H_full, Reach, Intrude, Bump_out, Lone, Holes_out, 中央の余裕, ほか。
出力 stackfeat.npz（valuefeat.npz と行がそろう）。scratch/research/ にコピーして実行する。
"""
import gzip, json
import numpy as np
from concurrent.futures import ProcessPoolExecutor
import common as C

FUT = 20
PIECES = 'IOTLJSZ'
DEATH = 20          # 見える高さ。中央の余裕 = DEATH - 中央 4 列の最大の高さ


def heights_of(rows, lo, hi):
    """rows[lo:hi] の中での各列の高さ（lo を 0 とする）。"""
    h = [0] * 10
    for c in range(10):
        for y in range(hi - 1, lo - 1, -1):
            if rows[y][c] != '_':
                h[c] = y - lo + 1
                break
    return h


def garbage_block(rows):
    """下から続くおじゃま行（G が 8 個以上）の数と、それぞれの穴の列（下から順）。"""
    holes = []
    for r in rows:
        if r.count('G') >= 8 and r.count('_') == 1:
            holes.append(r.index('_'))
        else:
            break
    return holes


def plan_features(rows):
    gh = garbage_block(rows)
    g = len(gh)
    top = max((y + 1 for y in range(40) if rows[y] != '_' * 10), default=0)
    best = None
    for w in range(1, 5):
        for s in range(0, 11 - w):
            well = set(range(s, s + w))
            hf = 0
            for y in range(g, top):
                if all(rows[y][c] != '_' for c in range(10) if c not in well):
                    hf += 1
                else:
                    break
            intrude = sum(1 for y in range(g, top) for c in well if rows[y][c] != '_')
            key = (hf, -intrude, -abs(s + w / 2 - 5))
            if best is None or key > best[0]:
                best = (key, s, w, hf, intrude)
    _, s, w, hf, intrude = best
    well = set(range(s, s + w))
    # 消化後に残る部分（H_full の上の行）が、おじゃまの上に落ちてくる
    rest = [rows[y] for y in range(g + hf, top)]
    left = [0] * 10
    for c in range(10):
        for k in range(len(rest) - 1, -1, -1):
            if rest[k][c] != '_':
                left[c] = k + 1
                break
    mn = min(left)

    def lone(c):
        lft = left[c - 1] if c > 0 else 99
        rgt = left[c + 1] if c < 9 else 99
        return left[c] > 0 and left[c] > lft and left[c] > rgt

    reach = 0
    for hole in reversed(gh):           # 上のおじゃまから順に
        if left[hole] - mn <= 1 and not lone(hole):
            reach += 1
        else:
            break
    outside = [c for c in range(10) if c not in well]
    hall = heights_of(rows, 0, 40)
    bump_out = sum(abs(hall[a] - hall[b]) for a, b in zip(outside, outside[1:]) if b == a + 1)
    lone_n = sum(1 for c in range(10) if lone(c))
    holes_out = sum(1 for c in outside for y in range(g, hall[c]) if rows[y][c] == '_')
    centre = DEATH - max(hall[3:7])
    side_gap = 0
    lw = [hall[c] for c in range(0, s)]
    rw = [hall[c] for c in range(s + w, 10)]
    if lw and rw:
        side_gap = abs(max(lw) - max(rw))
    return [hf, w, abs(s + w / 2 - 5), reach, intrude, bump_out, lone_n, holes_out, centre,
            max(hall), g, side_gap, float(hf > 0) * w]


NAMES = ['H_full', 'width', 'well_offcentre', 'Reach', 'Intrude', 'Bump_out', 'Lone', 'Holes_out',
         'centre_margin', 'maxh', 'garbage_rows', 'side_gap', 'hf_x_w']


def opp_state(other, t):
    """相手の、時刻 t 以前の最後の手の盤面の特徴。"""
    last = None
    for m in other:
        if m['t'] <= t:
            last = m
        else:
            break
    if last is None:
        return [DEATH, 0, 0, 0]
    rows = C.board_rows(last['board'])
    if rows is None:
        return [DEATH, 0, 0, 0]
    hall = heights_of(rows, 0, 40)
    pf = plan_features(rows)
    return [DEATH - max(hall[3:7]), max(hall), pf[0], last['inBefore']]


def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    out = []
    for s in ('p1', 'p2'):
        mv = d['sides'][s]
        other = d['sides']['p2' if s == 'p1' else 'p1']
        lost_side = d['winner'] and d['winner'] != s
        last = C.last_index(mv)
        for n in range(2, len(mv) - 1, 3):
            rows = C.board_rows(mv[n]['board'])
            if rows is None:
                continue
            if n + FUT < last:
                pass
            elif lost_side and n + FUT >= len(mv):
                pass
            else:
                continue
            f = plan_features(rows)
            nx = (mv[n]['next'] or '')[:5]
            extra = [mv[n]['inBefore'], max(mv[n]['ren'], 0), float(mv[n]['b2b']),
                     nx.count('I'), nx.count('O'), nx.count('T')]
            out.append(f + extra + opp_state(other, mv[n]['t']))
    return out


if __name__ == '__main__':
    X = []
    with ProcessPoolExecutor(16) as pool:
        for o in pool.map(one, sorted(C.MOVES.glob('*.json.gz')), chunksize=32):
            X += o
    X = np.array(X, np.float32)
    np.savez_compressed(C.HERE / 'stackfeat.npz', X=X,
                        names=np.array(NAMES + ['incoming', 'ren', 'b2b', 'nI', 'nO', 'nT',
                                                'opp_centre', 'opp_maxh', 'opp_hfull', 'opp_incoming']))
    print('samples', len(X))
