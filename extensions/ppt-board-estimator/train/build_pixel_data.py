"""区間読み取りモデル（画素つき）の学習データ: 各手の区間の K フレームについて、盤面 CNN 出力と
盤面の生画像（1マス 12x12、240x120。360p の元動画とほぼ同じ細かさ）と正解盤面。手は KEEP の割合だけ使う。
画像は <out>_pix.npy（N,K,240,120,3 uint8）にディスク上で直接書く。

usage: py -3.11 build_pixel_data.py <video> <batch dir> <out.npz> [keep]
"""
import glob, json, os, random, re, subprocess, sys
import numpy as np
import torch
import torch.nn.functional as F
import boardcnn

FFMPEG = r'C:/Users/hirom/Documents/tetris ai/tools/video-recovery-runtime/bin/ffmpeg.exe'
VIDEO, BATCH, OUT = sys.argv[1], sys.argv[2], sys.argv[3]
K = 6
KEEP = float(sys.argv[4]) if len(sys.argv) > 4 else 0.3
PH, PW = 240, 120
TAIL = 5
SHORT = 0.35
BOARD = {1: (316, 157, 351, 713), 2: (1253, 157, 354, 713)}
PIECES = 'IJLOSTZ'
B_INDEX = {c: i for i, c in enumerate('_GSZLJOIT')}
random.seed(hash(OUT) & 0xffff)

probe = subprocess.run([FFMPEG, '-hide_banner', '-i', VIDEO], capture_output=True, text=True, errors='replace').stderr
W, H = map(int, re.search(r'Video:.*?(\d{3,4})x(\d{3,4})', probe).groups())
FPS = float(re.search(r'(\d+(?:\.\d+)?) fps', probe).group(1))
cw = W if W / H <= 16 / 9 else H * 16 / 9
ox, oy = (W - cw) / 2, (H - cw * 9 / 16) / 2


def truth_rows(text):
    if '.' in text:
        head, cells = text.split('.', 1)
        empty = int(head, 36)
    else:
        empty, cells = (40, '') if not text else (0, text)
    rows = ['_' * 10] * empty + [cells[i:i + 10] for i in range(0, len(cells), 10)]
    rows = [r for r in rows if '_' in r]
    rows = rows[-40:] if len(rows) >= 40 else ['_' * 10] * (40 - len(rows)) + rows
    return rows[20:]


def encode(rows):
    return np.array([B_INDEX.get(c, 1) for r in rows for c in r], np.uint8)


items = []        # (side, frames[K], active, hold, truth[200], laters[3][200], kind, match)
for auto in sorted(glob.glob(os.path.join(glob.escape(BATCH), 'match_*', 'autosave', 'latest_editing_autosave.v2.json'))):
    d = json.load(open(auto, encoding='utf-8'))
    if d.get('recoveryQuality', {}).get('suspicious'):
        continue
    start = d['session']['sourceStartSeconds']
    match = int(re.search(r'match_(\d+)', auto).group(1))
    for side, key in ((1, 'p1'), (2, 'p2')):
        rows = d['labels'][key]
        for i in range(1, len(rows) - 1 - TAIL):
            r = rows[i]
            a, b = r[0] / 1000, r[1] / 1000
            dur = b - a
            if dur < 0.03:
                continue
            usable = dur - (0.80 if dur <= 0.90 else 0.85) if dur > 0.85 else dur
            truth = encode(truth_rows(r[12]))
            laters = [encode(truth_rows(x[12])) for x in rows[i + 1:i + 4]]
            while len(laters) < 3:
                laters.append(truth)
            active = r[2] if r[2] in PIECES else '_'
            hold = r[4] if r[4] in PIECES else '_'
            # 区間はエンジンと同じ規則だけ（0.85 秒より長ければ後ろ 0.85 秒、0.90 秒以下なら 0.80 秒を除く）
            for kind, end in (('full', a + max(usable, 1 / FPS)),):
                jitter = random.choice([-1, 0, 0, 1, 2]) / FPS
                s0 = start + a + jitter
                s1 = max(start + end + jitter, s0)
                ts = np.linspace(s0, s1, K)
                fr = [max(0, int(round(x * FPS))) for x in ts]
                if random.random() < KEEP:
                    items.append((side, fr, active, hold, truth, laters, kind, match))
print('phases', len(items), 'fps', FPS, flush=True)

need = {}
slots = {}
for idx, it in enumerate(items):
    for k, f in enumerate(it[1]):
        need.setdefault(f, set()).add(it[0])
        slots.setdefault((f, it[0]), []).append((idx, k))
pix = np.lib.format.open_memmap(OUT.replace('.npz', '_pix.npy'), mode='w+', dtype=np.uint8, shape=(len(items), K, PH, PW, 3))
order = sorted(need)
dev = 'cuda'
net = boardcnn.load(dev)
s = cw / 1920
rects = {}
for side, (bx, by, bw, bh) in BOARD.items():
    rects[side] = (round(ox + bx * s), round(oy + by * s), round(ox + (bx + bw) * s), round(oy + (by + bh) * s))

logits = {}
pending = []


def flush():
    if not pending:
        return
    # P1 と P2 で切り出しの大きさが1画素違うことがあるので、1枚ずつ 320x640 にしてから束ねる
    big = torch.cat([F.interpolate(p[2].unsqueeze(0).to(dev), size=(640, 320), mode='bilinear', align_corners=False)
                     for p in pending])
    big = big.round().clamp(0, 255) / 255.0
    n = big.shape[0]
    cells = big.reshape(n, 3, 20, 32, 10, 32).permute(0, 2, 4, 1, 3, 5).reshape(n * 200, 3, 32, 32)
    with torch.no_grad():
        out = net(cells).reshape(n, 200, 9).half().cpu().numpy()
    small = torch.cat([F.interpolate(p[2].unsqueeze(0).to(dev), size=(PH, PW), mode='bilinear', align_corners=False,
                                     antialias=True) for p in pending]).round().clamp(0, 255).to(torch.uint8)
    small = small.permute(0, 2, 3, 1).cpu().numpy()
    for (f, side, _), o, im in zip(pending, out, small):
        logits[(f, side)] = o
        for idx, k in slots[(f, side)]:
            pix[idx, k] = im
    pending.clear()


proc = subprocess.Popen([FFMPEG, '-v', 'error', '-i', VIDEO, '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'],
                        stdout=subprocess.PIPE, bufsize=W * H * 3 * 8)
frame_bytes = W * H * 3
pos = 0
it_need = iter(order)
target = next(it_need, None)
while target is not None:
    buf = proc.stdout.read(frame_bytes)
    if len(buf) < frame_bytes:
        break
    if pos == target:
        img = torch.frombuffer(bytearray(buf), dtype=torch.uint8).reshape(H, W, 3)
        for side in need[pos]:
            x0, y0, x1, y1 = rects[side]
            crop = img[y0:y1, x0:x1].permute(2, 0, 1).float()
            pending.append((pos, side, crop))
        if len(pending) >= 96:
            flush()
        target = next(it_need, None)
    pos += 1
    if pos % 20000 == 0:
        print('frame', pos, 'decoded', len(logits), flush=True)
proc.kill()
flush()

pix.flush()
ok = [i for i, it in enumerate(items) if all((f, it[0]) in logits for f in it[1])]
keep = [items[i] for i in ok]
X = np.stack([np.stack([logits[(f, it[0])] for f in it[1]]) for it in keep])          # (N,K,200,9)
np.savez_compressed(OUT, X=X,
                    active=np.array([PIECES.find(it[2]) for it in keep], np.int8),
                    hold=np.array([PIECES.find(it[3]) for it in keep], np.int8),
                    truth=np.stack([it[4] for it in keep]),
                    laters=np.stack([np.stack(it[5]) for it in keep]),
                    short=np.array([it[6] == 'short' for it in keep]),
                    side=np.array([it[0] for it in keep], np.int8),
                    match=np.array([it[7] for it in keep], np.int16),
                    pix_index=np.array(ok, np.int32))
print('saved', OUT, X.shape, flush=True)
