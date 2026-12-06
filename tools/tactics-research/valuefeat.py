"""「将来の価値」学習用データ: 盤面（下 24 段）+ 状態 → その後 20 手で出した火力（パフェ除く）と、
その後 20 手以内に負けたか。3 手ごとに 1 局面。出力 valuefeat.npz。"""
import json, gzip
import numpy as np
from concurrent.futures import ProcessPoolExecutor
import common as C

H = 24
PIECES = 'IOTLJSZ'
FUT = 20


def one(path):
    d = json.load(gzip.open(path, 'rt', encoding='utf-8'))
    out_b, out_s, out_y, out_l, out_g, out_h = [], [], [], [], [], []
    for s in ('p1', 'p2'):
        mv = d['sides'][s]
        lost_side = d['winner'] and d['winner'] != s
        last = C.last_index(mv)
        for n in range(2, len(mv) - 1, 3):
            rows = C.board_rows(mv[n]['board'])
            if rows is None:
                continue
            if n + FUT < last:
                fut = mv[n + 1:n + 1 + FUT]
                atk = sum(x['attack'] for x in fut if not x['pc'])
                died = 0.0
            elif lost_side and n + FUT >= len(mv):
                atk = sum(x['attack'] for x in mv[n + 1:] if not x['pc'])
                died = 1.0          # 20 手以内に試合が終わって負けた
            else:
                continue
            b = np.array([[c != '_' for c in rows[y]] for y in range(H)], np.uint8)
            nx = (mv[n]['next'] or '')[:5]; hd = mv[n]['hold'] or ''
            sc = [float(mv[n]['b2b']), max(mv[n]['ren'], 0) / 5, mv[n]['inBefore'] / 10]
            sc += [float(hd == p) for p in PIECES]
            for k in range(5):
                sc += [float(len(nx) > k and nx[k] == p) for p in PIECES]
            f = C.features(mv[n]['board'])
            out_b.append(np.packbits(b.reshape(-1))); out_s.append(sc); out_y.append(atk); out_l.append(died)
            out_g.append(d['video']); out_h.append([f['maxh'], f['holes'], f['bump'], f['blocks'], f['garbage']])
    return out_b, out_s, out_y, out_l, out_g, out_h


if __name__ == '__main__':
    B, S, Y, L, G, Hf = [], [], [], [], [], []
    with ProcessPoolExecutor(16) as pool:
        for b, s, y, l, g, h in pool.map(one, sorted(C.MOVES.glob('*.json.gz')), chunksize=32):
            B += b; S += s; Y += y; L += l; G += g; Hf += h
    np.savez_compressed(C.HERE / 'valuefeat.npz', B=np.array(B), S=np.array(S, np.float32), Y=np.array(Y, np.float32),
                        L=np.array(L, np.float32), G=np.array(G), H=np.array(Hf, np.float32))
    print('samples', len(Y), 'died', int(sum(L)), 'mean future attack', float(np.mean(Y)))
