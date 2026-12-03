"""Fine-tune the deployed-generation queue CNN (loop_next2.Net, arch=dual) from its ONNX.

  py -3.11 tools/next-cnn/finetune_from_onnx.py --base <uncalibrated.onnx> \
      --images <u8> --metadata <tsv> --out <dir> [--epochs 8] [--lr 3e-4] [--hold-boost 3]

Why: the deployed model (8bbb2479 = scratch/next360/final-v3 + calibration) was
trained on NEXT crops of one video only and cannot read P2 HOLD I/J.  Training
from scratch (run-v4-hold-20261111) lost NEXT precision, so this starts from the
deployed weights and keeps the original NEXT data in the mix.

The ONNX export folded BatchNorm into the convolutions.  Weights are loaded
back in graph order into Net's convolutions; every BatchNorm is set to the
identity plus the folded bias and kept in eval mode during fine-tuning, so the
network is exactly the exported function at step 0 (verified before training).

Outputs <out>/next_hold.candidate.onnx (uncalibrated) and <out>/result.json.
"""
from __future__ import annotations

import argparse
import csv
import json
import math
import sys
import time
from pathlib import Path

import numpy as np
import onnx
import onnxruntime as ort
import torch
from onnx import numpy_helper
from torch import nn

sys.path.insert(0, str(Path(__file__).resolve().parent))
from loop_next2 import Net, augment  # noqa: E402

SIZE = 48


def conv_modules(model: Net):
    """Convolutions in the order the exported graph executes them."""
    out = [model.stem[0], model.stem[3].conv1, model.stem[3].conv2]
    for block in (model.b2, model.b3, model.b4):
        out += [block.conv1, block.conv2]
        if block.short is not None:
            out.append(block.short[0])
    return out


def bn_after(model: Net):
    """BatchNorm paired with each convolution of conv_modules()."""
    out = [model.stem[1], model.stem[3].bn1, model.stem[3].bn2]
    for block in (model.b2, model.b3, model.b4):
        out += [block.bn1, block.bn2]
        if block.short is not None:
            out.append(block.short[1])
    return out


def load_from_onnx(path: str) -> Net:
    graph = onnx.load(path).graph
    init = {i.name: numpy_helper.to_array(i) for i in graph.initializer}
    convs = [n for n in graph.node if n.op_type == 'Conv']
    model = Net(arch='dual', width=24)
    mods, bns = conv_modules(model), bn_after(model)
    if len(convs) != len(mods):
        raise SystemExit(f'conv count mismatch: onnx {len(convs)} vs net {len(mods)}')
    with torch.no_grad():
        for node, conv, bn in zip(convs, mods, bns):
            w = init[node.input[1]]
            b = init[node.input[2]] if len(node.input) > 2 else np.zeros(w.shape[0], np.float32)
            if tuple(conv.weight.shape) != w.shape:
                raise SystemExit(f'shape mismatch {conv.weight.shape} vs {w.shape} ({node.input[1]})')
            conv.weight.copy_(torch.from_numpy(w))
            bn.weight.fill_(1.0)
            bn.bias.copy_(torch.from_numpy(b))
            bn.running_mean.zero_()
            bn.running_var.fill_(1.0 - bn.eps)
        model.piece.weight.copy_(torch.from_numpy(init['piece.weight']))
        model.piece.bias.copy_(torch.from_numpy(init['piece.bias']))
        model.unclear.weight.copy_(torch.from_numpy(init['unclear.weight']))
        model.unclear.bias.copy_(torch.from_numpy(init['unclear.bias']))
    return model


def freeze_bn(model: Net):
    for m in model.modules():
        if isinstance(m, nn.BatchNorm2d):
            m.eval()
            m.weight.requires_grad_(False)   # folded scale stays 1; bias (folded) remains trainable via conv? keep fixed
            m.bias.requires_grad_(True)


def verify(model: Net, path: str, x: np.ndarray):
    sess = ort.InferenceSession(path, providers=['CPUExecutionProvider'])
    lo, uo = sess.run(None, {'image': x})
    model.eval()
    with torch.no_grad():
        lt, ut = model(torch.from_numpy(x))
    d = max(float(np.abs(lo - lt.numpy()).max()), float(np.abs(uo.reshape(-1) - ut.numpy().reshape(-1)).max()))
    return d



def shift_augment(x: torch.Tensor, prob: float, max_px: float, gen: torch.Generator) -> torch.Tensor:
    """Translate the queue box inside its content band (rows 10..37) by up to max_px pixels.

    zFXx #13 (P2, 20.43 s): the whole screen shakes for a few frames when garbage lands; the
    HOLD box moves ~5 source px (~8 px of the 48 crop) right/down, the fixed crop cuts the L
    and both HOLD models read O. The black letterbox rows stay where the engine puts them;
    exposed edges repeat the border (the pink frame). Label unchanged.
    """
    n = x.shape[0]
    if prob <= 0 or max_px <= 0:
        return x
    dev = x.device
    rnd = lambda *shape: torch.rand(*shape, device=dev, generator=gen)
    apply = rnd(n) < prob
    if not apply.any():
        return x
    top, bottom = 10, 38
    band = x[:, :, top:bottom, :]
    hb, wb = band.shape[2], band.shape[3]
    dx = (rnd(n) * 2 - 1) * max_px * apply
    dy = (rnd(n) * 2 - 1) * max_px * apply
    theta = torch.zeros(n, 2, 3, device=dev)
    theta[:, 0, 0] = 1
    theta[:, 1, 1] = 1
    theta[:, 0, 2] = -dx * 2 / wb
    theta[:, 1, 2] = -dy * 2 / hb
    grid = nn.functional.affine_grid(theta, list(band.shape), align_corners=False)
    moved = nn.functional.grid_sample(band, grid, mode='bilinear', padding_mode='border', align_corners=False)
    out = x.clone()
    out[:, :, top:bottom, :] = moved
    return out


def sticker_augment(x: torch.Tensor, prob: float, gen: torch.Generator) -> torch.Tensor:
    """Paste a stream overlay over part of the cell (input in [-1,1], label unchanged).

    5qAc #25: an emoji sticker covers the top middle of P1's HOLD box for the whole match and
    the model read the partly hidden T/S as O/J. Shapes: a filled disc (emoji: yellow with
    dark eyes and mouth, or a random colour), an ellipse, or a text-like band. At most ~20% of
    the 48x48 crop is covered, so the piece's colour and most of its cells stay visible.
    """
    n, device = x.shape[0], x.device

    def rnd(*shape):
        return torch.rand(shape, device=device, generator=gen)

    apply = rnd(n) < prob
    if not apply.any():
        return x
    yy, xx = torch.meshgrid(torch.arange(SIZE, device=device, dtype=torch.float32),
                            torch.arange(SIZE, device=device, dtype=torch.float32), indexing='ij')
    cx, cy = rnd(n) * 44 + 2, rnd(n) * 26 + 11            # inside the box band (rows ~10-38; the rest is padding)
    rx = rnd(n) * 7 + 4                                   # 4..11 px
    kind = rnd(n)
    ry = torch.where(kind < 0.55, rx, torch.where(kind < 0.8, rx * (rnd(n) * 0.6 + 0.5), rnd(n) * 2.5 + 2.0))
    rx = torch.where(kind >= 0.8, rnd(n) * 8 + 7, rx)     # band: 7..15 px half width, 2..4.5 px half height
    d = ((xx[None] - cx[:, None, None]) / rx[:, None, None]) ** 2 + ((yy[None] - cy[:, None, None]) / ry[:, None, None]) ** 2
    mask = (d <= 1.0) & apply[:, None, None] & (yy[None] >= 10) & (yy[None] <= 38)
    emoji = rnd(n) < 0.5
    colour = rnd(n, 3)
    yellow = torch.stack([rnd(n) * 0.1 + 0.9, rnd(n) * 0.25 + 0.65, rnd(n) * 0.3], 1)
    colour = torch.where(emoji[:, None], yellow, colour)
    alpha = (rnd(n) * 0.3 + 0.7)[:, None, None, None]
    fill = (colour * 2 - 1)[:, :, None, None].expand(-1, -1, SIZE, SIZE)
    m = mask[:, None].float() * alpha
    out = x * (1 - m) + fill * m
    # emoji face: dark eyes and a mouth inside the disc
    face = emoji & (kind < 0.55)
    if face.any():
        ex = ((xx[None] - cx[:, None, None]).abs() - rx[:, None, None] * 0.35).abs() <= rx[:, None, None] * 0.13
        ey = (yy[None] - (cy[:, None, None] - ry[:, None, None] * 0.25)).abs() <= ry[:, None, None] * 0.15
        mouth = ((yy[None] - (cy[:, None, None] + ry[:, None, None] * 0.4)).abs() <= ry[:, None, None] * 0.12) &                 ((xx[None] - cx[:, None, None]).abs() <= rx[:, None, None] * 0.45)
        dark = ((ex & ey) | mouth) & mask & face[:, None, None]
        out = torch.where(dark[:, None], torch.full_like(out, -0.6), out)
    return out


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument('--base', required=True)
    ap.add_argument('--images', required=True)
    ap.add_argument('--metadata', required=True)
    ap.add_argument('--out', required=True)
    ap.add_argument('--epochs', type=int, default=8)
    ap.add_argument('--lr', type=float, default=3e-4)
    ap.add_argument('--batch-size', type=int, default=512)
    ap.add_argument('--aug', type=int, default=2)
    ap.add_argument('--hold-boost', type=float, default=3.0, help='sampling weight of HOLD-slot rows')
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--shift', type=float, default=0.0, help='probability of translating the box inside its band (screen shake)')
    ap.add_argument('--shift-px', type=float, default=8.0, help='maximum shift in 48-px crop pixels')
    ap.add_argument('--sticker', type=float, default=0.0, help='probability of pasting a stream overlay (emoji/text) on a crop')
    ap.add_argument('--keep-last', action='store_true', help='export the last epoch instead of the best val epoch')
    ap.add_argument('--empty-weight', type=float, default=1.0, help='sampling weight multiplier for --empty-kind rows')
    ap.add_argument('--empty-kind', default='', help="sample_kind prefix of certain-empty rows (label 0 = class '-')")
    args = ap.parse_args()
    torch.manual_seed(args.seed)
    np.random.seed(args.seed)
    device = 'cuda' if torch.cuda.is_available() else 'cpu'
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)

    rows = list(csv.DictReader(open(args.metadata, encoding='utf-8'), delimiter='\t'))
    data = np.memmap(args.images, dtype=np.uint8, mode='r').reshape(-1, 3, SIZE, SIZE)
    model = load_from_onnx(args.base)
    probe = np.asarray(data[:256]).astype(np.float32) / 127.5 - 1.0
    diff = verify(model, args.base, probe)
    print(json.dumps({'init_max_abs_diff_vs_onnx': diff}), flush=True)
    if diff > 1e-3:
        raise SystemExit('weights were not loaded faithfully; refusing to train')

    def take(split):
        sel = [r for r in rows if r['split'] == split]
        idx = np.array([int(r['image_index']) for r in sel])
        lab = np.array([max(0, int(r['label'])) for r in sel])
        # label 0 is normally 'unclear'; rows whose sample_kind starts with --empty-kind are
        # certain empty slots and train class 0 ('-') as a clear reading instead.
        empty = [bool(args.empty_kind) and r.get('sample_kind', '').startswith(args.empty_kind)
                 and int(r['label']) == 0 for r in sel]
        unc = np.array([0.0 if e else (1.0 if int(r['label']) <= 0 else 0.0)
                        for r, e in zip(sel, empty)], np.float32)
        hold = np.array([r.get('slot') == '0' for r in sel])
        return idx, lab, unc, hold, np.array(empty, bool)
    tr, va = take('train'), take('val')
    print(json.dumps({'train': len(tr[0]), 'val': len(va[0]), 'train_hold': int(tr[3].sum())}), flush=True)
    weights = np.where(tr[3], args.hold_boost, 1.0)
    weights = np.where(tr[4], weights * args.empty_weight, weights)
    weights = weights / weights.sum()
    model.to(device)
    gen = torch.Generator(device=device).manual_seed(args.seed)
    params = [p for p in model.parameters() if p.requires_grad]
    opt = torch.optim.AdamW(params, lr=args.lr, weight_decay=1e-4)
    steps = max(1, len(tr[0]) // args.batch_size)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=args.epochs * steps)
    best, best_state, hist = -1.0, None, []

    def evaluate():
        model.eval()
        correct = total = hc = ht = 0
        with torch.no_grad():
            for s in range(0, len(va[0]), 2048):
                idx = va[0][s:s + 2048]
                x = torch.from_numpy(np.asarray(data[idx]).astype(np.float32) / 127.5 - 1.0).to(device)
                pred = model(x)[0].argmax(1).cpu().numpy()
                lab, unc, hold = va[1][s:s + 2048], va[2][s:s + 2048], va[3][s:s + 2048]
                m = unc == 0
                correct += int((pred[m] == lab[m]).sum()); total += int(m.sum())
                hm = m & hold
                hc += int((pred[hm] == lab[hm]).sum()); ht += int(hm.sum())
        return correct / max(1, total), hc / max(1, ht)

    acc0, hold0 = evaluate()
    print(json.dumps({'epoch': 0, 'val_acc': acc0, 'val_hold_acc': hold0}), flush=True)
    for epoch in range(1, args.epochs + 1):
        model.train()
        freeze_bn(model)
        t0 = time.time()
        order = np.random.choice(len(tr[0]), size=steps * args.batch_size, replace=True, p=weights)
        total = 0.0
        for s in range(steps):
            sel = order[s * args.batch_size:(s + 1) * args.batch_size]
            x = torch.from_numpy(np.asarray(data[tr[0][sel]]).astype(np.float32) / 127.5 - 1.0).to(device)
            y = torch.from_numpy(tr[1][sel]).to(device)
            u = torch.from_numpy(tr[2][sel]).to(device)
            if args.shift > 0:
                x = shift_augment(x, args.shift, args.shift_px, gen)
            if args.sticker > 0:
                x = sticker_augment(x, args.sticker, gen)
            if args.aug:
                x = augment(x, args.aug, gen)   # same [-1,1] input as train_simple.py (final-v3)
            logits, ul = model(x)
            clear = u == 0
            loss = (nn.functional.cross_entropy(logits[clear], y[clear], label_smoothing=0.02)
                    if clear.any() else logits.sum() * 0)
            loss = loss + 0.3 * nn.functional.binary_cross_entropy_with_logits(ul, u)
            opt.zero_grad()
            loss.backward()
            opt.step()
            sched.step()
            total += float(loss.detach())
        acc, hacc = evaluate()
        rec = {'epoch': epoch, 'loss': total / steps, 'val_acc': acc, 'val_hold_acc': hacc,
               'seconds': round(time.time() - t0, 1)}
        hist.append(rec)
        print(json.dumps(rec), flush=True)
        score = acc + hacc
        if score > best:
            best = score
            best_state = {k: v.detach().clone() for k, v in model.state_dict().items()}
    if not args.keep_last:
        # best by NEXT/HOLD val accuracy; the val split has no empty-HOLD rows, so use
        # --keep-last when training classes the val split cannot see.
        model.load_state_dict(best_state)
    model.eval().cpu()
    onnx_path = out / 'next_hold.candidate.onnx'
    torch.onnx.export(model, torch.zeros(1, 3, SIZE, SIZE), str(onnx_path), input_names=['image'],
                      output_names=['piece_logits', 'unclear_logit'], opset_version=17,
                      dynamic_axes={'image': {0: 'batch'}, 'piece_logits': {0: 'batch'},
                                    'unclear_logit': {0: 'batch'}}, dynamo=False)
    (out / 'result.json').write_text(json.dumps({
        'base': args.base, 'epochs': args.epochs, 'lr': args.lr, 'hold_boost': args.hold_boost, 'sticker': args.sticker, 'shift': args.shift, 'shift_px': args.shift_px,
        'init_diff': diff, 'epoch0': {'val_acc': acc0, 'val_hold_acc': hold0}, 'history': hist,
        'candidate': str(onnx_path)}, indent=1), encoding='utf-8')
    print(f'wrote {onnx_path}', flush=True)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
