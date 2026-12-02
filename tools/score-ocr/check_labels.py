"""解析結果の各手について、点数の増え方（点数表示）と「消した段数」が合うかを調べる。

usage: py -3.11 tools/score-ocr/check_labels.py <autosave.json> <score_timeline.json> <t0_seconds>
- t0: ラベルの時刻 0 にあたる動画の秒。
- 手 k（行 k の開始時に置かれた手）の点数 = 行 k の開始直後の点数 − 行 k-1 の開始直後の点数
  （開始 +0.05〜0.35 秒の読みの中央値）。ハードドロップの点（1 マス 2 点、最大 ~40）を超えたら「消した」。
"""
from __future__ import annotations

import json
import statistics
import sys
from bisect import bisect_left, bisect_right

CLEAR_POINTS = 90


def score_at(tl, side, t0, start_ms):
    lo, hi = t0 + start_ms / 1000 + 0.05, t0 + start_ms / 1000 + 0.35
    i, j = bisect_left(tl['t'], lo), bisect_right(tl['t'], hi)
    values = [v for v in tl[side][i:j] if v >= 0]
    return statistics.median(values) if values else None


def check(labels, tl, t0, side):
    rows = [r for r in labels[side] if isinstance(r, list) and len(r) > 7 and isinstance(r[7], list) and r[7] and r[7][0]]
    out = []
    for a, b in zip(rows, rows[1:]):
        sa, sb = score_at(tl, side, t0, a[0]), score_at(tl, side, t0, b[0])
        if sa is None or sb is None or sb < sa:
            continue
        delta = sb - sa
        lines = int(b[7][4])
        out.append((b[0], b[7][0], lines, delta, (delta >= CLEAR_POINTS) != (lines > 0)))
    return out


def main():
    labels = json.load(open(sys.argv[1], encoding='utf-8-sig'))['labels']
    tl = json.load(open(sys.argv[2], encoding='utf-8'))
    t0 = float(sys.argv[3])
    for side in ('p1', 'p2'):
        res = check(labels, tl, t0, side)
        bad = [r for r in res if r[4]]
        print(side, 'moves checked', len(res), 'disagree', len(bad), bad[:8])


if __name__ == '__main__':
    main()
