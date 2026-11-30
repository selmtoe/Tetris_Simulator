"""きれいに解析できた試合で、手ごとの盤面の読み取り（observed）と正解の盤面（board）を比べ、
実際の読み違いの種類と頻度を数える。盤面ノイズを本物に似せるための元データ。

usage: py -3.11 measure_misreads.py <batches.txt> <out.json>
"""
from __future__ import annotations
import json, os, re, sys
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tools' / 'ppt-lab'))
from playerstats import attack_entry  # noqa: E402

W, H, VIS = 10, 40, 20
SKIP = {('yeiPMErPCjo', 37), ('yeiPMErPCjo', 38), ('dXk_Z8lx0mc', 1), ('toN1cDiaH58', 1), ('roDwsl-ppJo', 137)}
TAIL_MOVES = 6


def unpack(s):
    if not s:
        return '_' * (W * H)
    if '.' not in s:
        return (s + '_' * (W * H))[:W * H]
    head, body = s.split('.', 1)
    first = 0
    for ch in head.lower():
        d = int(ch, 36)
        first = min(H, first * 36 + d)
    return ('_' * (first * W) + body + '_' * (W * H))[:W * H]


def main():
    roots = [l.strip() for l in open(sys.argv[1], encoding='utf-8') if l.strip()]
    kinds = Counter()            # (truth class, read class)
    by_height = Counter()        # 盤面の一番上からの深さ（0 = 積みの最上段）ごとの誤り
    per_move = Counter()         # 1手あたりの誤りマス数
    blobs = Counter()            # 誤りのかたまりの大きさ
    rows_wrong = Counter()       # 1手で何行に誤りがあるか
    moves = matches = 0
    examples = defaultdict(list)
    for root in roots:
        vid = (re.search(r'\[([^\]]+)\]', root) or [None, os.path.basename(root)])[1]
        for m in sorted(os.listdir(root)):
            if not m.startswith('match_'):
                continue
            idx = int(m[6:])
            if (vid, idx) in SKIP:
                continue
            a = Path(root) / m / 'autosave' / 'latest_editing_autosave.v2.json'
            if not a.is_file():
                continue
            try:
                d = json.loads(a.read_text(encoding='utf-8-sig'))
            except Exception:  # noqa: BLE001
                continue
            if (d.get('recoveryQuality') or {}).get('suspicious'):
                continue
            L = d['labels']; f = attack_entry(L)
            if not f or f['bad']['']:
                continue
            matches += 1
            for side in ('p1', 'p2'):
                rows = [r for r in (L.get(side) or []) if isinstance(r, list) and len(r) > 12 and r[3] == 'place']
                for r in rows[:-TAIL_MOVES]:
                    obs, sol = unpack(r[10]), unpack(r[11])
                    moves += 1
                    wrong = [i for i in range(VIS * W, H * W) if obs[i] != sol[i]]
                    per_move[min(len(wrong), 40)] += 1
                    if not wrong:
                        continue
                    filled = [i // W for i in range(VIS * W, H * W) if sol[i] != '_']
                    top = min(filled) if filled else H
                    rows_wrong[len({i // W for i in wrong})] += 1
                    for i in wrong:
                        t = 'empty' if sol[i] == '_' else 'garbage' if sol[i] == 'G' else 'piece'
                        o = 'empty' if obs[i] == '_' else 'garbage' if obs[i] == 'G' else ('same-colour?' if obs[i] == sol[i] else 'piece')
                        if t == 'piece' and o == 'piece':
                            o = 'other piece colour'
                        kinds[(t, o)] += 1
                        by_height[max(-5, min(25, i // W - top))] += 1
                    # かたまり（4近傍でつながった誤り）
                    seen = set(); ws = set(wrong)
                    for i in wrong:
                        if i in seen:
                            continue
                        stack = [i]; n = 0; seen.add(i)
                        while stack:
                            c = stack.pop(); n += 1
                            for nb in (c - 1 if c % W else -1, c + 1 if c % W != W - 1 else -1, c - W, c + W):
                                if nb in ws and nb not in seen:
                                    seen.add(nb); stack.append(nb)
                        blobs[min(n, 30)] += 1
                    if len(examples[len(wrong) > 8]) < 5:
                        examples[len(wrong) > 8].append(f'{vid}|{idx}|{side}|t={r[1]}')
    out = dict(matches=matches, moves=moves, kinds={f'{a}->{b}': n for (a, b), n in kinds.items()},
               by_height=dict(sorted(by_height.items())), per_move=dict(sorted(per_move.items())),
               blobs=dict(sorted(blobs.items())), rows_wrong=dict(sorted(rows_wrong.items())), examples=examples)
    Path(sys.argv[2]).write_text(json.dumps(out, ensure_ascii=False, indent=1), encoding='utf-8')
    print('matches', matches, 'moves', moves)
    print('moves with any misread', sum(n for k, n in per_move.items() if k) / moves)
    print('kinds', kinds.most_common())
    print('per_move', dict(sorted(per_move.items())))
    print('blobs', dict(sorted(blobs.items())))
    print('depth from stack top', dict(sorted(by_height.items())))


if __name__ == '__main__':
    main()
