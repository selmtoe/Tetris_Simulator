"""盤面ノイズのベンチマーク（regress の main56 を TR_BOARD_NOISE 付きで流したもの）を採点する。

正解 = 乱れなし・従来版（bn-old-n0）の手順。試合の最後の 6 手は使わない。
usage: py -3.11 score_runs.py <truth label> <label...>
"""
import json, os, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tools' / 'ppt-lab'))
from playerstats import attack_entry  # noqa: E402

TAIL = 6


def moves(label):
    base = ROOT / 'scratch' / 'regress' / label / 'main56'
    out = {}
    for m in sorted(os.listdir(base)):
        a = base / m / 'autosave' / 'latest_editing_autosave.v2.json'
        if not a.is_file():
            continue
        d = json.loads(a.read_text(encoding='utf-8-sig'))
        L = d['labels']
        f = attack_entry(L)
        for side in ('p1', 'p2'):
            rows = [r for r in L.get(side) or [] if isinstance(r, list) and len(r) > 7 and r[3] == 'place']
            out[(m, side)] = [f"{r[2]}{r[4] or '-'}{tuple(r[7][:4]) if isinstance(r[7], list) else ''}" for r in rows]
        out[(m, 'bad')] = bool(f and f['bad'][''])
        out[(m, 'warn')] = bool((d.get('recoveryQuality') or {}).get('suspicious'))
    return out


def edit(a, b):
    prev = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        cur = [i]
        for j, y in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (x != y)))
        prev = cur
    return prev[-1]


def main():
    truth = moves(sys.argv[1])
    print('label            sides  exact   per-move  attack-bad  warnings')
    for label in sys.argv[1:]:
        run = moves(label)
        n = exact = err = tot = 0
        for key, ref in truth.items():
            if key[1] not in ('p1', 'p2'):
                continue
            ref = ref[:-TAIL]
            got = (run.get(key) or [])[:len(ref)]
            e = edit(got, ref)
            n += 1; exact += e == 0; err += e; tot += len(ref)
        bad = sum(v for k, v in run.items() if k[1] == 'bad')
        warn = sum(v for k, v in run.items() if k[1] == 'warn')
        print(f'{label:16} {n:5d}  {exact / n * 100:5.1f}%  {100 - err / tot * 100:7.2f}%  {bad:10d}  {warn:8d}')


if __name__ == '__main__':
    main()
