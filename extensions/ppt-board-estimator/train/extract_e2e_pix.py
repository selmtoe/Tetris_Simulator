"""検証用: 各時刻 t について [t-6, t+1.6] の全フレームの盤面 CNN ロジット（GPU）と HOLD/NEXT 確率を保存する。
（盤面の生画像 240x120 も保存）
usage: py -3.11 extract_e2e_pix.py <video> <truth.json> <out dir>"""
import json, os, re, subprocess, sys
import numpy as np
import onnxruntime as ort
import torch
import torch.nn.functional as F
import boardcnn

FFMPEG = r'C:/Users/hirom/Documents/tetris ai/tools/video-recovery-runtime/bin/ffmpeg.exe'
QMODEL = r'C:/Users/hirom/Documents/tetris ai/tools/video-recovery-runtime/models/next_hold.onnx'
VIDEO, TRUTH, OUT = sys.argv[1:4]
BEFORE, AFTER = 6.0, 1.6
os.makedirs(OUT, exist_ok=True)
probe = subprocess.run([FFMPEG, '-hide_banner', '-i', VIDEO], capture_output=True, text=True, errors='replace').stderr
W, H = map(int, re.search(r'Video:.*?(\d{3,4})x(\d{3,4})', probe).groups())
FPS = float(re.search(r'(\d+(?:\.\d+)?) fps', probe).group(1))
cw = W if W / H <= 16 / 9 else H * 16 / 9
ch = cw * 9 / 16
ox, oy = (W - cw) / 2, (H - ch) / 2
QUEUE = {1: [(87, 89, 41, 22)] + [(309, y, 46, 27) for y in (72, 105, 138, 171, 204)],
         2: [(507, 88, 38, 22)] + [(727, y, 46, 27) for y in (72, 105, 138, 171, 204)]}
BOARD = {1: (316, 157, 351, 713), 2: (1253, 157, 354, 713)}
dev = 'cuda'
net = boardcnn.load(dev)
qs = ort.InferenceSession(QMODEL, providers=['CPUExecutionProvider'])


def qcrop(img, rect):
    rx, ry, rw, rh = rect
    x0 = round(ox + rx * cw / 850); y0 = round(oy + ry * ch / 478)
    x1 = round(ox + (rx + rw) * cw / 850); y1 = round(oy + (ry + rh) * ch / 478)
    sw, sh = x1 - x0, y1 - y0
    if sw > sh: ow, oh = 48, round(sh / sw * 48)
    else: ow, oh = round(sw / sh * 48), 48
    t = torch.from_numpy(img[y0:y1, x0:x1].copy()).permute(2, 0, 1).float().unsqueeze(0)
    r = F.interpolate(t, size=(oh, ow), mode='bilinear', align_corners=False)[0]
    out = torch.zeros(3, 48, 48)
    px, py = round((48 - ow) / 2), round((48 - oh) / 2)
    out[:, py:py + oh, px:px + ow] = r
    return (out / 127.5 - 1).numpy()


samples = json.load(open(TRUTH, encoding='utf-8'))
for n, smp in enumerate(samples):
    t = smp['t']; side = smp['side']
    t0 = max(0, t - BEFORE)
    raw = subprocess.run([FFMPEG, '-v', 'error', '-ss', f'{t0:.3f}', '-i', VIDEO, '-t', f'{BEFORE + AFTER:.3f}',
                          '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'], capture_output=True).stdout
    nf = len(raw) // (W * H * 3)
    imgs = np.frombuffer(raw[:nf * W * H * 3], np.uint8).reshape(nf, H, W, 3)
    times = t0 + np.arange(nf) / FPS
    q = np.stack([qcrop(img, r) for img in imgs for r in QUEUE[side]]).astype(np.float32)
    ql = qs.run(None, {'image': q})[0]
    qp = np.exp(ql - ql.max(-1, keepdims=True)); qp /= qp.sum(-1, keepdims=True)
    bx, by, bw, bh = BOARD[side]
    s = cw / 1920
    x0, y0 = round(ox + bx * s), round(oy + by * s)
    x1, y1 = round(ox + (bx + bw) * s), round(oy + (by + bh) * s)
    crops = torch.from_numpy(imgs[:, y0:y1, x0:x1].copy()).permute(0, 3, 1, 2).float().to(dev)
    big = F.interpolate(crops, size=(640, 320), mode='bilinear', align_corners=False).round().clamp(0, 255) / 255
    pix = F.interpolate(crops, size=(240, 120), mode='bilinear', align_corners=False, antialias=True)
    pix = pix.round().clamp(0, 255).to(torch.uint8).permute(0, 2, 3, 1).cpu().numpy()
    cells = big.reshape(nf, 3, 20, 32, 10, 32).permute(0, 2, 4, 1, 3, 5).reshape(nf * 200, 3, 32, 32)
    with torch.no_grad():
        bl = torch.cat([net(cells[i:i + 8000]) for i in range(0, len(cells), 8000)]).reshape(nf, 20, 10, 9).cpu().numpy()
    np.savez_compressed(os.path.join(OUT, f'{n:04d}.npz'), times=times, queue=qp.reshape(nf, 6, 8).astype(np.float16),
                        board=bl.astype(np.float16), t=t, side=side, kind=smp['kind'],
                        truth='/'.join(smp['truth']), later=np.array(['/'.join(x) for x in smp['later']]),
                        phase_start=smp['phaseStart'], pix=pix)
    print(n, smp['kind'], side, f'{t:.2f}', nf, flush=True)
