"""実験 4: 札の付け方（§3.2）が、人間の連続した手で安定するか。
毎手「空き列以外が埋まった段 ≥ 2、空き列の中のブロック ≤ 2」になる幅 3・4 の空き列を探し、
札を持ち続ける規則（中のブロック ≥ 3 か、埋まった段が 0 で外す）と、毎手いちばん良い空き列を選ぶ規則で、札の変わる回数を比べる。"""
import gzip, json, random
import numpy as np
from concurrent.futures import ProcessPoolExecutor
import common as C, stackfeat as SF

def well_stats(rows, s, w):
    gh = SF.garbage_block(rows); g = len(gh)
    top = max((y + 1 for y in range(40) if rows[y] != '_' * 10), default=0)
    well = set(range(s, s + w)); hf = 0
    for y in range(g, top):
        if all(rows[y][c] != '_' for c in range(10) if c not in well): hf += 1
        else: break
    # 空き列の中のブロックは「底の 2 段まで（REN の残りブロック）」なら許す。それより上にあるものだけ数える
    wh = max([y - g + 1 for y in range(g, top) for c in well if rows[y][c] != '_'] or [0])
    intr = sum(1 for y in range(g + 2, top) for c in well if rows[y][c] != '_')
    return hf, intr

CANDS = [(s, w) for w in (3, 4) for s in range(0, 11 - w)]

def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    out = []
    for side in ('p1', 'p2'):
        mv = d['sides'][side]; last = C.last_index(mv)
        tag = None; greedy_prev = None; ch_tag = ch_greedy = steps = tagged = 0; runs_n = runs_len = 0; cur = 0
        for n in range(last):
            rows = C.board_rows(mv[n]['board'])
            if rows is None: continue
            st = {c: well_stats(rows, *c) for c in CANDS}
            ok = [c for c in CANDS if st[c][0] >= 2 and st[c][1] == 0]
            best = max(ok, key=lambda c: (st[c][0], -st[c][1], -abs(c[0] + c[1] / 2 - 5))) if ok else None
            # 毎手いちばん良い空き列
            if best != greedy_prev: ch_greedy += 1
            greedy_prev = best
            # 持ち続ける札
            new = tag
            if tag is not None:
                hf, intr = st[tag]
                if intr >= 3 or hf == 0: new = None
            if new is None and best is not None: new = best
            if new != tag: ch_tag += 1
            if new is not None and new == tag: cur += 1
            else:
                if cur: runs_n += 1; runs_len += cur
                cur = 1 if new is not None else 0
            tag = new; steps += 1; tagged += tag is not None
        out.append((steps, ch_tag, ch_greedy, tagged, runs_n, runs_len))
    return out

if __name__ == '__main__':
    files = sorted(C.MOVES.glob('*.json.gz')); random.Random(2).shuffle(files)
    O = []
    with ProcessPoolExecutor(16) as pool:
        for o in pool.map(one, files[:800], chunksize=8): O += o
    A = np.array(O, float); steps, ct, cg, tg, rn, rl = A.sum(0)
    L = ['## 実験 4: 札の安定性（人間の連続した手、800 試合）', '',
         f'- 手 {int(steps)}、札が付いている手 {tg / steps * 100:.1f}%',
         f'- 札が変わる回数: 持ち続ける規則 {ct / steps * 100:.1f} 回/100 手、毎手いちばん良い空き列を選ぶ規則 {cg / steps * 100:.1f} 回/100 手', f'- 同じ札が続いた長さの平均 {rl / max(rn, 1):.1f} 手', '']
    open('results_plantag.md', 'w', encoding='utf-8').write('\n'.join(L)); print('\n'.join(L))
