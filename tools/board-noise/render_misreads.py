"""実際に起きた盤面の読み違いの例を画像にする（読み取った盤面 / 正解の盤面、違うマスに赤枠）。

usage: py -3.11 render_misreads.py <batches.txt> <out.png> [per_kind]
種類: 小さなかたまり（空→ミノ / ミノ→空 / 色違い / おじゃま→空）、大きな帯（10 マス以上）、盤面全体のずれ。
操作中のミノ（積みより上の 4 マス）と、一番上の行に顔を出した出現中のミノは読み違いではないので除く。
"""
import json, os, random, re, sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

sys.path.insert(0, str(Path(__file__).resolve().parent))
from measure_misreads import unpack, SKIP, TAIL_MOVES, W, H, VIS, attack_entry  # noqa: E402
from classify_misreads import blobs_of  # noqa: E402

COL = {'_': (24, 24, 28), 'G': (150, 150, 150), 'I': (63, 184, 224), 'J': (42, 95, 214), 'L': (240, 138, 36),
       'O': (242, 196, 24), 'S': (63, 191, 74), 'T': (162, 63, 214), 'Z': (224, 53, 59)}
KINDS = [('E->P', '空なのにミノと読む'), ('P->E', 'ミノを空と読む'), ('P->P', 'ミノの色を取り違える'),
         ('G->E', 'おじゃまを空と読む'), ('band', '大きな帯（10マス以上）'), ('shift', '盤面全体が数行ずれる')]


def classify(obs, sol, piece):
    vis = range(VIS * W, H * W)
    wrong = [i for i in vis if obs[i] != sol[i]]
    if not wrong:
        return None, []
    for k in (-4, -3, -2, -1, 1, 2, 3, 4):
        if sum(obs[i] == (sol[i + k * W] if 0 <= i + k * W < H * W else '_') for i in vis) >= len(vis) - 3:
            return 'shift', wrong
    filled = [i // W for i in vis if sol[i] != '_']
    top = min(filled) if filled else H
    real = []
    for b in blobs_of(wrong):
        above = max(i // W for i in b) < top
        if above and all(sol[i] == '_' for i in b) and (len(b) == 4 or min(i // W for i in b) == VIS):
            continue                                   # 操作中・出現中のミノ
        real.append(b)
    if not real:
        return None, []
    big = max(real, key=len)
    if len(big) >= 10:
        return 'band', wrong
    t = max(('E', 'G', 'P'), key=lambda c: sum((('E' if sol[i] == '_' else 'G' if sol[i] == 'G' else 'P') == c) for i in big))
    o = max(('E', 'G', 'P'), key=lambda c: sum((('E' if obs[i] == '_' else 'G' if obs[i] == 'G' else 'P') == c) for i in big))
    return f'{t}->{o}', wrong


def main():
    roots = [l.strip() for l in open(sys.argv[1], encoding='utf-8') if l.strip()]
    per = int(sys.argv[3]) if len(sys.argv) > 3 else 4
    random.seed(5)
    random.shuffle(roots)
    found = {k: [] for k, _ in KINDS}
    for root in roots:
        if all(len(v) >= per for v in found.values()):
            break
        vid = (re.search(r'\[([^\]]+)\]', root) or [None, os.path.basename(root)])[1]
        for m in sorted(os.listdir(root)):
            if not m.startswith('match_') or (vid, int(m[6:])) in SKIP:
                continue
            a = Path(root) / m / 'autosave' / 'latest_editing_autosave.v2.json'
            if not a.is_file():
                continue
            d = json.loads(a.read_text(encoding='utf-8-sig'))
            if (d.get('recoveryQuality') or {}).get('suspicious'):
                continue
            f = attack_entry(d['labels'])
            if not f or f['bad']['']:
                continue
            for side in ('p1', 'p2'):
                rows = [r for r in d['labels'][side] if isinstance(r, list) and len(r) > 12 and r[3] == 'place']
                for r in rows[5:-TAIL_MOVES]:
                    if random.random() > .02:
                        continue
                    obs, sol = unpack(r[10]), unpack(r[11])
                    kind, wrong = classify(obs, sol, r[2])
                    if kind in found and len(found[kind]) < per:
                        found[kind].append((f'{vid} #{int(m[6:])} {side} {r[0] / 1000:.1f}s', obs, sol, set(wrong)))
    cs, pad = 10, 14
    bw, bh = W * cs, VIS * cs
    cellw = 2 * bw + 3 * pad
    lw = 190
    Wd = lw + per * cellw
    Hd = 30 + len(KINDS) * (bh + 50)
    img = Image.new('RGB', (Wd, Hd), (250, 250, 248))
    dr = ImageDraw.Draw(img)
    font = ImageFont.truetype('C:/Windows/Fonts/meiryo.ttc', 15)
    small = ImageFont.truetype('C:/Windows/Fonts/meiryo.ttc', 11)
    for ki, (k, name) in enumerate(KINDS):
        y0 = 40 + ki * (bh + 50)
        dr.text((8, y0 + bh // 2 - 10), name, fill=(20, 20, 20), font=font)
        for j, (tag, obs, sol, wrong) in enumerate(found[k]):
            x0 = lw + j * cellw
            dr.text((x0, y0 - 18), tag, fill=(90, 90, 90), font=small)
            for b, (board, title) in enumerate(((obs, '読み取り'), (sol, '正解'))):
                bx = x0 + b * (bw + pad)
                dr.text((bx, y0 + bh + 2), title, fill=(90, 90, 90), font=small)
                for y in range(VIS):
                    for x in range(W):
                        i = (VIS + y) * W + x
                        dr.rectangle([bx + x * cs, y0 + y * cs, bx + x * cs + cs - 1, y0 + y * cs + cs - 1], fill=COL.get(board[i], (255, 0, 255)))
                        if i in wrong:
                            dr.rectangle([bx + x * cs, y0 + y * cs, bx + x * cs + cs - 1, y0 + y * cs + cs - 1], outline=(255, 40, 40), width=2)
    img.save(sys.argv[2])
    print({k: len(v) for k, v in found.items()})


if __name__ == '__main__':
    main()
