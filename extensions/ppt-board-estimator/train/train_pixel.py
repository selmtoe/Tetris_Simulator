"""区間読み取りモデル（画素つき）の学習。

今のモデル（各フレームの盤面 CNN 出力 → 近くのマスも見て確定盤面）に、
「各マスの生画像を K フレーム分」見る枝を足す（エフェクト・ゴースト・浮いているミノを画素から見分ける）。
画素の枝: フレームごとに共通の小さな CNN で 240x120 → 20x10（1マスずつ）の特徴にし、K フレーム分を束ねる。

usage: py -3.11 train_pixel.py <out.pt> <train npz...> --val <npz...> [--epochs N] [--init reader.pt]
（npz の隣に <name>_pix.npy がある前提。build_pixel_data.py が作る）
"""
import argparse, math, queue, random, threading, time
import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F
from train_reader import PhaseReader, K, SWAP, PSWAP, clean_labels


class PixelBranch(nn.Module):
    def __init__(self, width=48, out=64):
        super().__init__()
        self.frame = nn.Sequential(
            nn.Conv2d(3, 16, 3, padding=1), nn.SiLU(),
            nn.Conv2d(16, 32, 3, stride=2, padding=1), nn.SiLU(),          # 120x60
            nn.Conv2d(32, width, 3, stride=2, padding=1), nn.SiLU(),       # 60x30
            nn.Conv2d(width, width, 3, stride=3), nn.SiLU())               # 20x10（1マスずつ）
        self.mix = nn.Sequential(nn.Conv2d(width * (K + 2), out, 1), nn.SiLU())
        self.width = width

    def forward(self, pix):
        """pix: (N,K,240,120,3) uint8"""
        n = pix.shape[0]
        x = pix.permute(0, 1, 4, 2, 3).reshape(n * K, 3, 240, 120).float() / 255.0
        f = self.frame(x).reshape(n, K, self.width, 20, 10)
        feats = torch.cat([f.reshape(n, K * self.width, 20, 10), f.mean(1), f.max(1).values], 1)
        return self.mix(feats)


class PixelPhaseReader(PhaseReader):
    def __init__(self, width=64, pix_out=64):
        super().__init__(width)
        cin = self.inp.in_channels
        self.pixel = PixelBranch(out=pix_out)
        self.inp = nn.Conv2d(cin + pix_out, width, 3, padding=1)

    def forward(self, logits, active, hold, short, pix):
        n = logits.shape[0]
        lp = F.log_softmax(logits, dim=-1)
        p = lp.exp()
        feats = [lp.permute(0, 1, 3, 2).reshape(n, K * 9, 20, 10),
                 p.mean(1).permute(0, 2, 1).reshape(n, 9, 20, 10),
                 p.max(1).values.permute(0, 2, 1).reshape(n, 9, 20, 10),
                 p.min(1).values.permute(0, 2, 1).reshape(n, 9, 20, 10),
                 active.view(n, 7, 1, 1).expand(n, 7, 20, 10),
                 hold.view(n, 7, 1, 1).expand(n, 7, 20, 10),
                 short.view(n, 1, 1, 1).expand(n, 1, 20, 10),
                 self.rows.expand(n, 1, 20, 10),
                 self.pixel(pix)]
        x = F.silu(self.inp(torch.cat(feats, 1)))
        for blk in self.blocks:
            x = F.silu(x + blk(x))
        return self.out(x)


def load(paths):
    parts, pixes = [], []
    for j, path in enumerate(paths):
        d = np.load(path)
        X = d['X']
        truth, changed, naive = clean_labels(X, d['truth'], d['laters'])
        parts.append(dict(X=X, truth=truth, active=d['active'], hold=d['hold'], short=d['short'],
                          match=d['match'].astype(np.int64) + 1000 * j, pix_index=d['pix_index'],
                          file=np.full(len(truth), j)))
        pixes.append(np.load(path.replace('.npz', '_pix.npy'), mmap_mode='r'))
        print(f'{path}: {len(truth)} phases, rise-corrected {changed}, naive {naive / len(truth):.4f}', flush=True)
    cat = lambda k: np.concatenate([p[k] for p in parts])
    onehot = lambda a: np.eye(8, dtype=np.float32)[np.where(a < 0, 7, a)][:, :7]
    return dict(X=torch.from_numpy(cat('X')), truth=torch.from_numpy(cat('truth').astype(np.int64)),
                active=torch.from_numpy(onehot(cat('active'))), hold=torch.from_numpy(onehot(cat('hold'))),
                short=torch.from_numpy(cat('short').astype(np.float32)[:, None]),
                match=cat('match'), pix_index=cat('pix_index'), file=cat('file'), pixes=pixes)


def gather_pix(data, idx):
    out = np.empty((len(idx), K, 240, 120, 3), np.uint8)
    order = np.argsort(data['pix_index'][idx] + data['file'][idx] * 10 ** 7)        # ディスクを順に読む
    for o in order:
        i = idx[o]
        out[o] = data['pixes'][data['file'][i]][data['pix_index'][i]]
    return torch.from_numpy(out)


def batch(data, idx, dev, augment=False, pix=None):
    X = data['X'][idx].to(dev).float()
    y = data['truth'][idx].to(dev)
    a, h, s = data['active'][idx].to(dev), data['hold'][idx].to(dev), data['short'][idx].to(dev)
    pix = (gather_pix(data, idx) if pix is None else pix).to(dev)
    if augment:
        n = X.shape[0]
        flip = torch.rand(n, device=dev) < 0.5
        if flip.any():
            X[flip] = X[flip].reshape(-1, K, 20, 10, 9).flip(3)[..., SWAP].reshape(-1, K, 200, 9)
            yf = y[flip].reshape(-1, 20, 10).flip(2).reshape(-1, 200)
            y[flip] = torch.tensor(SWAP, device=dev)[yf]
            a[flip] = a[flip][:, PSWAP]
            h[flip] = h[flip][:, PSWAP]
            pix[flip] = pix[flip].flip(3)
        # 明るさ・コントラストの揺らぎと、縮小のされ方の違い（ブラウザでは元の解像度がまちまち）
        pf = pix.float()
        gain = 1 + 0.15 * (torch.rand(n, 1, 1, 1, 1, device=dev) - 0.5)
        bias = 12 * (torch.rand(n, 1, 1, 1, 1, device=dev) - 0.5)
        pf = pf * gain + bias
        soft = torch.rand(n, device=dev) < 0.3
        if soft.any():
            q = pf[soft].permute(0, 1, 4, 2, 3).reshape(-1, 3, 240, 120)
            q = F.interpolate(F.interpolate(q, scale_factor=0.75, mode='bilinear', align_corners=False),
                              size=(240, 120), mode='bilinear', align_corners=False)
            pf[soft] = q.reshape(-1, K, 3, 240, 120).permute(0, 1, 3, 4, 2)
        pix = pf.round().clamp(0, 255).to(torch.uint8)
        drop = torch.rand(n, K, device=dev) < 0.1
        src = torch.randint(0, K, (n, K), device=dev)
        sel = torch.where(drop, src, torch.arange(K, device=dev).expand(n, K))
        X = torch.gather(X, 1, sel.view(n, K, 1, 1).expand_as(X))
        pix = torch.gather(pix, 1, sel.view(n, K, 1, 1, 1).expand_as(pix))
    return X, y, a, h, s, pix


def prefetch(data, chunks, dev, augment):
    q = queue.Queue(maxsize=3)

    def work():
        for c in chunks:
            idx = np.asarray(c)
            q.put((idx, gather_pix(data, idx)))
        q.put(None)
    threading.Thread(target=work, daemon=True).start()
    while True:
        item = q.get()
        if item is None:
            return
        yield item


def evaluate(net, data, dev, idx=None, bs=256):
    net.eval()
    idx = np.arange(len(data['truth'])) if idx is None else idx
    cell_ok = board_ok = total = 0
    with torch.no_grad():
        for i in range(0, len(idx), bs):
            X, y, a, h, s, pix = batch(data, idx[i:i + bs], dev)
            pred = net(X, a, h, s, pix).argmax(1).reshape(len(y), 200)
            cell_ok += (pred == y).sum().item()
            board_ok += (pred == y).all(1).sum().item()
            total += len(y)
    net.train()
    return board_ok / total, cell_ok / (total * 200)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('out')
    ap.add_argument('train', nargs='+')
    ap.add_argument('--val', nargs='*', default=[])
    ap.add_argument('--epochs', type=int, default=14)
    ap.add_argument('--lr', type=float, default=1e-3)
    ap.add_argument('--bs', type=int, default=128)
    ap.add_argument('--init', default='')
    args = ap.parse_args()
    dev = 'cuda'
    torch.manual_seed(0); random.seed(0); np.random.seed(0)
    data = load(args.train)
    rng = np.random.default_rng(0)
    matches = np.unique(data['match'])
    held = set(rng.choice(matches, max(1, len(matches) // 10), replace=False).tolist())
    is_held = np.array([m in held for m in data['match']])
    tr_idx, va_idx = np.where(~is_held)[0], np.where(is_held)[0]
    val = load(args.val) if args.val else None
    net = PixelPhaseReader().to(dev)
    if args.init:
        # 画素なしのモデルの重みから始める（入口の層は形が違うので、元の入力の分だけ写す）
        sd = torch.load(args.init)
        own = net.state_dict()
        for k, v in sd.items():
            if k == 'inp.weight':
                own[k][:, :v.shape[1]] = v
                own[k][:, v.shape[1]:] = 0
            elif k in own and own[k].shape == v.shape:
                own[k] = v
        net.load_state_dict(own)
    opt = torch.optim.AdamW(net.parameters(), lr=args.lr, weight_decay=1e-4)
    steps = args.epochs * math.ceil(len(tr_idx) / args.bs)
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=args.lr, total_steps=steps)
    print(f'train {len(tr_idx)} held-out {len(va_idx)}; params {sum(p.numel() for p in net.parameters())}', flush=True)
    best = -1
    for ep in range(args.epochs):
        started = time.time()
        perm = rng.permutation(tr_idx)
        chunks = [perm[i:i + args.bs] for i in range(0, len(perm), args.bs)]
        loss_sum = 0
        for idx, pix_cpu in prefetch(data, chunks, dev, True):
            X, y, a, h, s, pix = batch(data, idx, dev, augment=True, pix=pix_cpu)
            out = net(X, a, h, s, pix)
            loss = F.cross_entropy(out.reshape(len(y), 9, 200), y)
            opt.zero_grad()
            loss.backward()
            torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
            opt.step()
            sched.step()
            loss_sum += loss.item() * len(y)
        b, c = evaluate(net, data, dev, va_idx)
        msg = f'epoch {ep + 1} loss {loss_sum / len(perm):.4f} held-out board {b:.4f} cell {c:.5f}'
        if val:
            vb, vc = evaluate(net, val, dev)
            msg += f' | other video board {vb:.4f} cell {vc:.5f}'
        if b > best:
            best = b
            torch.save(net.state_dict(), args.out)
            msg += ' saved'
        print(msg, f'{time.time() - started:.0f}s', flush=True)


if __name__ == '__main__':
    main()
