"""盤面ノイズの強さごとの見た目を画像にする（エンジンの applyBoardNoise と同じ規則を Python で再現。乱数は別）。

usage: py -3.11 render_noise.py <autosave.v2.json> <side> <out.png> [first_move] [frames]
各手の正解盤面を 1 手 3 コマ（実際の解析は 1 手あたり約 3 コマ）として並べ、強さ 0/1/2/5/10 で乱した結果を描く。
"""
import json, math, random, sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

sys.path.insert(0, str(Path(__file__).resolve().parent))
from measure_misreads import unpack  # noqa: E402

COL = {'_': (24, 24, 28), 'G': (150, 150, 150), 'I': (63, 184, 224), 'J': (42, 95, 214), 'L': (240, 138, 36),
       'O': (242, 196, 24), 'S': (63, 191, 74), 'T': (162, 63, 214), 'Z': (224, 53, 59)}
PIECES = 'ILOZTJS'
FPS_PER_MOVE = 3


def noise(frames, times, strength, rng):
    """frames: list of 20x10 lists (row 0 = top). 戻り値: 乱したコピー。"""
    out = [[row[:] for row in f] for f in frames]
    if strength <= 0:
        return out
    start, end = times[0], times[-1]

    def poisson(rate):
        t, res = start, []
        while True:
            t += -math.log(max(1e-12, rng.random())) / rate
            if t >= end:
                return res
            res.append(t)

    def top(f):
        for y in range(2, 20):
            if sum(c != '_' for c in f[y]) >= 3:
                return y
        return 20
    events = []
    for t in poisson(1.0 * strength):
        k = rng.random(); kind = 0 if k < .55 else 1 if k < .80 else 2 if k < .92 else 3
        d = rng.random()
        depth = -1 if d < .15 else 0 if d < .35 else 1 if d < .55 else 2 if d < .70 else 3 if d < .80 else rng.randint(4, 10)
        s = rng.random(); size = 1 if s < .33 else 2 if s < .63 else 3 if s < .83 else 4
        x, dy, cells = rng.randint(0, 9), 0, []
        for _ in range(size):
            cells.append((dy, x))
            if rng.random() < .7: x = min(9, max(0, x + (1 if rng.random() < .5 else -1)))
            else: dy += 1
        events.append((t, t + (60 + rng.random() * 340) / 1000, kind, cells, rng.choice(PIECES), depth))
    for t in poisson(.03 * strength):
        rows = rng.randint(2, 3)
        events.append((t, t + (100 + rng.random() * 200) / 1000, 4, [(r, x) for r in range(rows) for x in range(10)],
                       rng.choice(PIECES) if rng.random() < .5 else '_', rng.randint(0, 3)))
    for t in poisson(.02 * strength):
        events.append((t, t + (60 + rng.random() * 140) / 1000, 5, [], 'G', rng.randint(0, 9)))
    for t in poisson(.02 * strength):
        events.append((t, t + (30 + rng.random() * 70) / 1000, 6, [], '_', 0))
    for t0, t1, kind, cells, value, depth in events:
        for i, t in enumerate(times):
            if not (t0 <= t <= t1):
                continue
            f = out[i]
            if kind == 6:
                out[i] = [['_'] * 10 for _ in range(20)]; continue
            if kind == 5:
                out[i] = [row[:] for row in f[1:]] + [['_' if x == depth else 'G' for x in range(10)]]; continue
            base = min(19, max(0, top(f) + depth))
            for dy, x in cells:
                y = base + dy
                if not 0 <= y < 20: continue
                now = f[y][x]
                if kind == 4: f[y][x] = value
                elif kind == 0 and now == '_': f[y][x] = value
                elif kind == 1 and now in PIECES: f[y][x] = '_'
                elif kind == 2 and now in PIECES: f[y][x] = value if value != now else ('T' if now == 'I' else 'I')
                elif kind == 3 and now == 'G': f[y][x] = '_'
    return out


def main():
    src, side, dst = sys.argv[1], sys.argv[2], sys.argv[3]
    first = int(sys.argv[4]) if len(sys.argv) > 4 else 30
    nshow = int(sys.argv[5]) if len(sys.argv) > 5 else 10
    d = json.loads(Path(src).read_text(encoding='utf-8-sig'))
    rows = [r for r in d['labels'][side] if isinstance(r, list) and len(r) > 12 and r[3] == 'place']
    frames, times = [], []
    for r in rows:
        b = unpack(r[11])
        grid = [list(b[(20 + y) * 10:(21 + y) * 10]) for y in range(20)]
        for k in range(FPS_PER_MOVE):
            frames.append(grid); times.append((r[0] + (r[1] - r[0]) * (k + .5) / FPS_PER_MOVE) / 1000)
    a = first * FPS_PER_MOVE
    levels = [(0, 'ノイズなし'), (1, '強さ1（弱）'), (2, '強さ2（中）'), (5, '強さ5（強）'), (10, '強さ10（最強）')]
    cs, gap, lw = 6, 5, 120
    W = lw + nshow * (10 * cs + gap)
    H = 40 + len(levels) * (20 * cs + 30)
    img = Image.new('RGB', (W, H), (250, 250, 248))
    dr = ImageDraw.Draw(img)
    try:
        font = ImageFont.truetype('C:/Windows/Fonts/meiryo.ttc', 15)
        small = ImageFont.truetype('C:/Windows/Fonts/meiryo.ttc', 11)
    except OSError:
        font = small = ImageFont.load_default()
    for j in range(nshow):
        dr.text((lw + j * (10 * cs + gap), 10), f'{times[a + j]:.2f}s', fill=(90, 90, 90), font=small)
    for li, (s, name) in enumerate(levels):
        noisy = noise(frames, times, s, random.Random(11 + s))
        y0 = 40 + li * (20 * cs + 30)
        changed_total = 0
        for j in range(nshow):
            x0 = lw + j * (10 * cs + gap)
            f, c = noisy[a + j], frames[a + j]
            for y in range(20):
                for x in range(10):
                    v = f[y][x]
                    dr.rectangle([x0 + x * cs, y0 + y * cs, x0 + x * cs + cs - 1, y0 + y * cs + cs - 1], fill=COL.get(v, (255, 0, 255)))
                    if v != c[y][x]:
                        changed_total += 1
                        dr.rectangle([x0 + x * cs, y0 + y * cs, x0 + x * cs + cs - 1, y0 + y * cs + cs - 1], outline=(255, 40, 40), width=2)
        dr.text((8, y0 + 60), name, fill=(20, 20, 20), font=font)
        dr.text((8, y0 + 84), f'変わったマス {changed_total}', fill=(180, 30, 30), font=small)
    img.save(dst)
    print('saved', dst)


if __name__ == '__main__':
    main()
