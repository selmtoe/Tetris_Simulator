"""前の手の正解から今の手の正解へ「ミノ1つ置く→揃った段を消す→下からせり上がり」で届くかを調べる。

盤面は (20,10) の uint8、上の段が 0 行目。値は '_GSZLJOIT' の順で 0..8。
厳密なゲームの再現ではない（落とせる位置か・回転で入るかは見ない）。説明は README.md。
"""
from itertools import combinations
import numpy as np

CELLS = '_GSZLJOIT'
_BASE = {'I': [(0, 0), (0, 1), (0, 2), (0, 3)], 'O': [(0, 0), (0, 1), (1, 0), (1, 1)],
         'T': [(0, 1), (1, 0), (1, 1), (1, 2)], 'S': [(0, 1), (0, 2), (1, 0), (1, 1)],
         'Z': [(0, 0), (0, 1), (1, 1), (1, 2)], 'L': [(0, 2), (1, 0), (1, 1), (1, 2)],
         'J': [(0, 0), (1, 0), (1, 1), (1, 2)]}


def _norm(cells):
    r0 = min(r for r, _ in cells)
    c0 = min(c for _, c in cells)
    return frozenset((r - r0, c - c0) for r, c in cells)


SHAPES = {}
for _k, _v in _BASE.items():
    s, cur = set(), _v
    for _ in range(4):
        s.add(_norm(cur))
        cur = [(c, -r) for r, c in cur]
    SHAPES[CELLS.index(_k)] = s
ANY_SHAPE = set().union(*SHAPES.values())


def _connected(cells):
    cells = set(cells)
    seen, stack = set(), [next(iter(cells))]
    while stack:
        r, c = stack.pop()
        if (r, c) in seen:
            continue
        seen.add((r, c))
        for d in ((1, 0), (-1, 0), (0, 1), (0, -1)):
            q = (r + d[0], c + d[1])
            if q in cells and q not in seen:
                stack.append(q)
    return len(seen) == len(cells)


def _fits(cells, color, limit):
    """見えている新しいマス cells がテトリミノ（色 color、None なら何でも）の一部か。
    4マスに足りない分は、見えない所（limit 段より上 = 画面の外かせり上がりで押し出された段）にあること。"""
    cand = [(k, s) for k, v in SHAPES.items() if color is None or k == color for s in v]
    vis = set(cells)
    v0 = cells[0]
    for k, shape in cand:
        for a in shape:
            placed = {(r + v0[0] - a[0], c + v0[1] - a[1]) for r, c in shape}
            if vis <= placed and all(r < limit for r, _ in placed - vis):
                return CELLS[k]
    return None


def _garbage_rows(C):
    g = 0
    for r in range(19, -1, -1):
        row = C[r]
        if np.all(row <= 1) and (row == 1).any() and (row == 0).any():
            g += 1
        else:
            break
    return g


def _try(P, R, wild):
    """R = 「置いて消した後」の盤面。R の上 wild 段は分からない（せり上がりで押し出された）。"""
    diff = [r for r in range(20) if r >= wild and not np.array_equal(P[r], R[r])]
    if not diff:
        return None
    ld = diff[-1]
    for e in range(ld, min(ld + 4, 20)):
        for h in range(1, 5):
            s = e - h + 1
            if s < 0 or s > ld:
                continue
            span = list(range(s, e + 1))
            for c in range(0, h + 1):
                # 上の段: P[r] は R[r+c] へ下がる（R の上 c 段は見えない所から降りてきた段）
                ok = True
                for r in range(0, s):
                    m = r + c
                    if m >= wild and not np.array_equal(P[r], R[m]):
                        ok = False
                        break
                if not ok:
                    continue
                for full in combinations(span, c):
                    cells, colors, ok = [], set(), True
                    m = s + c
                    for r in span:
                        if r in full:
                            for col in np.nonzero(P[r] == 0)[0]:
                                cells.append((r, int(col)))
                            continue
                        if m < wild:        # せり上がりで押し出されて見えない段
                            m += 1
                            continue
                        pr, rr = P[r], R[m]
                        m += 1
                        kept = pr > 0
                        if not np.array_equal(pr[kept], rr[kept]):
                            ok = False
                            break
                        add = (rr > 0) & ~kept
                        for col in np.nonzero(add)[0]:
                            cells.append((r, int(col)))
                            colors.add(int(rr[col]))
                        if len(cells) > 4:
                            ok = False
                            break
                    if not ok or not cells or len(cells) > 4 or len(colors) > 1:
                        continue
                    col = colors.pop() if colors else None
                    if col is not None and col < 2:
                        continue
                    piece = _fits(cells, col, wild)
                    if piece:
                        return {'piece': piece, 'cleared': c, 'hidden': 4 - len(cells),
                                'cells': [r * 10 + cc for r, cc in cells]}
    return None


def explain(prev, cur):
    """届くなら {'piece','cleared','garbage','cells'}、届かなければ None。prev/cur は 200 要素。"""
    P = np.asarray(prev, np.uint8).reshape(20, 10)
    C = np.asarray(cur, np.uint8).reshape(20, 10)
    for g in range(_garbage_rows(C) + 1):
        R = np.zeros((20, 10), np.uint8)
        R[g:] = C[:20 - g]
        res = _try(P, R, g)
        if res:
            res['garbage'] = g      # cells は prev の座標
            return res
    return None
