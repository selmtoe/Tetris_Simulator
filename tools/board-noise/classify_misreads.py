"""measure_misreads.py の続き: 誤りのかたまりを種類に分ける。
  active   : 操作中のミノ（積みより上の、今のミノの色の 4 マス）— 読み違いではない
  shift    : 盤面全体が数行ずれている（せり上がり・ライン消去のタイミング）
  その他   : 本当の読み違い（かたまりの大きさ・場所・色の取り違えで分ける）
usage: py -3.11 classify_misreads.py <batches.txt> <out.json> [max_matches]
"""
from __future__ import annotations
import json, os, re, sys, random
from collections import Counter
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
from measure_misreads import unpack, SKIP, TAIL_MOVES, W, H, VIS, attack_entry  # noqa: E402


def blobs_of(wrong):
    ws = set(wrong); seen = set(); out = []
    for i in wrong:
        if i in seen:
            continue
        st = [i]; seen.add(i); cells = []
        while st:
            c = st.pop(); cells.append(c)
            for nb in ((c - 1) if c % W else None, (c + 1) if c % W != W - 1 else None, c - W, c + W):
                if nb is not None and nb in ws and nb not in seen:
                    seen.add(nb); st.append(nb)
        out.append(sorted(cells))
    return out


def main():
    roots = [l.strip() for l in open(sys.argv[1], encoding='utf-8') if l.strip()]
    limit = int(sys.argv[3]) if len(sys.argv) > 3 else 10 ** 9
    cat = Counter(); moves = 0; moves_real = Counter(); size = Counter(); depth = Counter(); kinds = Counter()
    rowfull = Counter(); samples = []
    n_match = 0
    for root in roots:
        vid = (re.search(r'\[([^\]]+)\]', root) or [None, os.path.basename(root)])[1]
        for m in sorted(os.listdir(root)):
            if not m.startswith('match_') or n_match >= limit:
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
            n_match += 1
            for side in ('p1', 'p2'):
                rows = [r for r in (L.get(side) or []) if isinstance(r, list) and len(r) > 12 and r[3] == 'place']
                for r in rows[:-TAIL_MOVES]:
                    obs, sol = unpack(r[10]), unpack(r[11]); moves += 1
                    vis = range(VIS * W, H * W)
                    wrong = [i for i in vis if obs[i] != sol[i]]
                    if not wrong:
                        moves_real['none'] += 1; continue
                    # 盤面全体のずれ
                    shifted = None
                    for k in (-4, -3, -2, -1, 1, 2, 3, 4):
                        same = sum(obs[i] == (sol[i + k * W] if 0 <= i + k * W < H * W else '_') for i in vis)
                        if same >= len(vis) - 3:
                            shifted = k; break
                    if shifted is not None:
                        cat[f'shift {shifted:+d} rows'] += 1; moves_real['shift'] += 1; continue
                    filled = [i // W for i in vis if sol[i] != '_']
                    top = min(filled) if filled else H
                    real = []
                    for b in blobs_of(wrong):
                        colours = {obs[i] for i in b}
                        above = max(i // W for i in b) < top
                        if len(b) == 4 and above and all(sol[i] == '_' for i in b) and len(colours) == 1:
                            cat['active piece (4 cells above stack)'] += 1
                            continue
                        real.append(b)
                    if not real:
                        moves_real['active only'] += 1; continue
                    moves_real['real misread'] += 1
                    for b in real:
                        size[min(len(b), 30)] += 1
                        depth[max(-5, min(20, min(i // W for i in b) - top))] += 1
                        t = Counter('E' if sol[i] == '_' else 'G' if sol[i] == 'G' else 'P' for i in b).most_common(1)[0][0]
                        o = Counter('E' if obs[i] == '_' else 'G' if obs[i] == 'G' else 'P' for i in b).most_common(1)[0][0]
                        kinds[f'{t}->{o}'] += 1
                        rowsets = Counter(i // W for i in b)
                        rowfull[max(rowsets.values())] += 1
                        if len(samples) < 40 and random.random() < .002:
                            samples.append(dict(id=f'{vid}|{idx}|{side}|t={r[1]}', size=len(b), kind=f'{t}->{o}',
                                                rows=sorted(rowsets), depth=min(i // W for i in b) - top))
    out = dict(matches=n_match, moves=moves, moves_by_class=dict(moves_real), categories=dict(cat),
               real_blob_size=dict(sorted(size.items())), real_blob_depth=dict(sorted(depth.items())),
               real_blob_kind=dict(kinds), real_blob_max_cells_in_a_row=dict(sorted(rowfull.items())), samples=samples)
    Path(sys.argv[2]).write_text(json.dumps(out, ensure_ascii=False, indent=1), encoding='utf-8')
    print(json.dumps({k: v for k, v in out.items() if k != 'samples'}, ensure_ascii=False, indent=0))


if __name__ == '__main__':
    main()
