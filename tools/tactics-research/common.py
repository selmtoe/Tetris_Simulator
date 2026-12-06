"""研究用の共通処理: moves/*.json.gz を読み、盤面の特徴を出す。"""
from __future__ import annotations
import gzip, itertools, json, sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT / 'tools' / 'ppt-lab'))
import attack as A  # noqa: E402

MOVES = HERE / 'moves'
END_IGNORE = 6          # 試合の最後の 6 手は読み取りが弱いので、手ごとの統計からは外す


def load_all(limit=None):
    files = sorted(MOVES.glob('*.json.gz'))
    if limit:
        files = files[:limit]
    for f in files:
        with gzip.open(f, 'rt', encoding='utf-8') as fh:
            yield json.load(fh)


def board_rows(text):
    """下から上へ 40 段（文字列 10 文字）。"""
    rows = A.decode_board(text)
    return None if rows is None else rows[::-1]


def features(text):
    rows = board_rows(text)
    if rows is None:
        return None
    heights = [0] * 10
    for c in range(10):
        for y in range(39, -1, -1):
            if rows[y][c] != '_':
                heights[c] = y + 1
                break
    blocks = sum(10 - r.count('_') for r in rows)
    holes = sum(1 for c in range(10) for y in range(heights[c]) if rows[y][c] == '_')
    garbage = [r for r in rows if 'G' in r]
    gholes = []
    for r in rows:
        if r.count('G') >= 8:
            gholes.append([c for c in range(10) if r[c] == '_'])
        else:
            break
    changes = sum(1 for a, b in zip(gholes, gholes[1:]) if a != b)
    return dict(blocks=blocks, maxh=max(heights), heights=heights, holes=holes, garbage=len(garbage),
                gbottom=len(gholes), gchanges=changes, bump=sum(abs(a - b) for a, b in zip(heights, heights[1:])))


def chunk_fates(doc):
    """送った火力のかたまりごとに、相手に相殺された段数・相手が受けた段数を出す（attack.exchange と同じたどり方）。
    戻り値: list of dict(side, n, t, passed, cancelledBy, received, resolvedAt)"""
    p = {s: doc['sides'][s] for s in ('p1', 'p2')}
    events = sorted([(m['t'], s, n, m) for s in p for n, m in enumerate(p[s])], key=lambda e: e[0])
    pending = {'p1': [], 'p2': []}     # [t, amount, chunk_id]
    chunks = []
    fired = set()
    other = lambda s: 'p2' if s == 'p1' else 'p1'

    def take(side, amount, how, t):
        got = 0
        while amount and pending[side]:
            part = min(amount, pending[side][0][1])
            pending[side][0][1] -= part
            cid = pending[side][0][2]
            chunks[cid][how] += part
            chunks[cid]['resolvedAt'] = t
            amount -= part
            got += part
            if pending[side][0][1] == 0:
                pending[side].pop(0)
        return got

    def fire(side, n, m):
        if (side, n) in fired:
            return
        fired.add((side, n))
        if m['sent'] and m['passed']:
            chunks.append(dict(side=side, n=n, t=m['t'], passed=m['passed'], cancelledBy=0, received=0, resolvedAt=None))
            # 相殺に使った分（cancelled）は、相手のかたまりを減らす
        if m['cancelled']:
            take(side, m['cancelled'], 'cancelledBy', m['t'])
        if m['sent'] and m['passed']:
            pending[other(side)].append([m['t'], m['passed'], len(chunks) - 1])

    def fits(side, garbage):
        ch = pending[side]
        for size in range(1, min(len(ch), 6) + 1):
            for combo in itertools.combinations(range(len(ch)), size):
                if sum(ch[i][1] for i in combo) == garbage:
                    chosen = set(combo)
                    pending[side] = [ch[i] for i in combo] + [ch[i] for i in range(len(ch)) if i not in chosen]
                    return True
        return False

    for k, (t, side, n, m) in enumerate(events):
        fire(side, n, m)
        if m['recv']:
            for t2, side2, n2, m2 in events[k + 1:]:
                if t2 > t + A.MERGE_MS:
                    break
                if side2 == other(side) and m2['attack']:
                    fire(side2, n2, m2)
            fits(side, m['recv'])
            take(side, m['recv'], 'received', t)
    return chunks


def last_index(side_moves):
    return len(side_moves) - END_IGNORE
