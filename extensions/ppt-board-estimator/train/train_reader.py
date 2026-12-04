"""区間読み取りモデル（PhaseReader）の学習。

入力: 区間の K フレームの盤面 CNN 出力（ロジット）、操作中のミノ・HOLD の種類、頭だけの区間か
出力: 各マスの確定盤面（9クラス）
usage: py -3.11 train_reader.py <out.pt> <train npz...> [--val <npz...>] [--epochs N]
"""
import argparse, math, os, random, sys, time
from pathlib import Path
import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

K = 6
SWAP = [0, 1, 3, 2, 5, 4, 6, 7, 8]          # 左右反転: S<->Z, L<->J（盤面クラス順 _GSZLJOIT）
PSWAP = [0, 2, 1, 3, 5, 4, 6]               # 'IJLOSTZ' → I L J O Z T S
G = 1


class PhaseReader(nn.Module):
    def __init__(self, width=64):
        super().__init__()
        cin = K * 9 + 9 * 3 + 7 + 7 + 1 + 1
        self.inp = nn.Conv2d(cin, width, 3, padding=1)
        self.blocks = nn.ModuleList()
        for dil in (1, 2, 4, 1, 2, 4, 1):
            self.blocks.append(nn.Sequential(
                nn.Conv2d(width, width, 3, padding=dil, dilation=dil), nn.SiLU(),
                nn.Conv2d(width, width, 3, padding=1)))
        for blk in self.blocks:                  # 残差の枝を 0 から始めて学習を安定させる
            nn.init.zeros_(blk[2].weight); nn.init.zeros_(blk[2].bias)
        self.out = nn.Conv2d(width, 9, 1)
        self.register_buffer('rows', torch.linspace(0, 1, 20).view(1, 1, 20, 1).expand(1, 1, 20, 10).clone())

    def forward(self, logits, active, hold, short):
        """logits (N,K,200,9) / active, hold (N,7) one-hot / short (N,1)"""
        n = logits.shape[0]
        lp = F.log_softmax(logits, dim=-1)                                 # (N,K,200,9)
        p = lp.exp()
        feats = [lp.permute(0, 1, 3, 2).reshape(n, K * 9, 20, 10),
                 p.mean(1).permute(0, 2, 1).reshape(n, 9, 20, 10),
                 p.max(1).values.permute(0, 2, 1).reshape(n, 9, 20, 10),
                 p.min(1).values.permute(0, 2, 1).reshape(n, 9, 20, 10),
                 active.view(n, 7, 1, 1).expand(n, 7, 20, 10),
                 hold.view(n, 7, 1, 1).expand(n, 7, 20, 10),
                 short.view(n, 1, 1, 1).expand(n, 1, 20, 10),
                 self.rows.expand(n, 1, 20, 10)]
        x = F.silu(self.inp(torch.cat(feats, 1)))
        for blk in self.blocks:
            x = F.silu(x + blk(x))
        return self.out(x)                                                   # (N,9,20,10)


def garbage_rows(b):
    n = 0
    for r in range(19, -1, -1):
        if (b[r] == G).sum() >= 8:
            n += 1
        else:
            break
    return n


def clean_labels(X, truth, laters):
    """正解はせり上がりを後の区切りに入れることがある。画面（フレームの平均）に合うほうを正解にする。"""
    p = np.concatenate([torch.softmax(torch.from_numpy(X[i:i + 4096].astype(np.float32)), -1).mean(1).argmax(-1).numpy()
                        for i in range(0, len(X), 4096)])          # (N,200) 省メモリのため分割
    out = truth.copy()
    changed = 0
    naive = (p == truth).all(1).sum()
    for i in range(len(truth)):
        t = truth[i].reshape(20, 10)
        g0 = garbage_rows(t)
        best = (p[i] == truth[i]).sum()
        for later in laters[i]:
            l = later.reshape(20, 10)
            g1 = garbage_rows(l)
            if g1 > g0:
                r = g1 - g0
                cand = np.vstack([t[r:], l[20 - r:]]).reshape(-1)
                agree = (p[i] == cand).sum()
                if agree > best + 3:
                    best = agree
                    out[i] = cand
        changed += (out[i] != truth[i]).any()
    return out, changed, naive


class XStore:
    """各 npz の X（N,K,200,9 fp16）をディスク上の .X.npy に1度だけ書き出し、必要な行だけ読む（全部はメモリに載らない）。"""
    def __init__(self, paths):
        self.maps, self.offsets = [], [0]
        for p in paths:
            cache = p[:-4] + '.X.npy'
            if not os.path.exists(cache):
                with np.load(p) as d:
                    np.save(cache, d['X'])
            m = np.load(cache, mmap_mode='r')
            self.maps.append(m)
            self.offsets.append(self.offsets[-1] + len(m))
        self.offsets = np.array(self.offsets)

    def __len__(self):
        return int(self.offsets[-1])

    def __getitem__(self, idx):
        idx = np.asarray(idx)
        out = np.empty((len(idx), K, 200, 9), np.float16)
        f = np.searchsorted(self.offsets, idx, side='right') - 1
        order = np.argsort(idx)
        for o in order:
            out[o] = self.maps[f[o]][idx[o] - self.offsets[f[o]]]
        return torch.from_numpy(out)


def load(paths):
    store = XStore(paths)
    truth, active, hold, short, match = [], [], [], [], []
    exclude, fixed_total = [], [0]
    changed = naive = 0
    for j, (p, m) in enumerate(zip(paths, store.maps)):
        with np.load(p) as d:
            t, c, nv = clean_labels(m, d['truth'], d['laters'])
            # TR_READER_FIXES=1: <動画>.fixes.json（正解レビューの修正）を学習で使う正解の上に当て、除外の手を覚える
            ex = np.zeros(len(t), bool)
            if os.environ.get('TR_READER_FIXES') == '1':
                sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'review'))
                from fixes import load_fixes, decode
                for n, fx in load_fixes(p).items():
                    if 0 <= n < len(t):
                        if fx.get('truth'):
                            t[n] = decode(fx['truth'])
                        if fx.get('status') == 'exclude':
                            ex[n] = True
                fixed_total[0] += int(sum(1 for fx in load_fixes(p).values() if fx.get('truth')))
            exclude.append(ex)
            truth.append(t); changed += c; naive += nv
            active.append(d['active']); hold.append(d['hold']); short.append(d['short'])
            match.append(d['match'].astype(np.int64) + 1000 * j)
    truth = np.concatenate(truth)
    total = len(truth)
    if os.environ.get('TR_READER_FIXES') == '1':
        print(f'fixes: replaced {fixed_total[0]} truths, excluded {int(np.concatenate(exclude).sum())} phases', flush=True)
    print(f'loaded {total} phases from {len(paths)} files; rise-corrected labels {changed}; '
          f'naive frame-mean board exact {naive / total:.4f}', flush=True)
    onehot = lambda a: np.eye(8, dtype=np.float32)[np.where(a < 0, 7, a)][:, :7]
    return dict(X=store, truth=torch.from_numpy(truth.astype(np.int64)),
                active=torch.from_numpy(onehot(np.concatenate(active))),
                hold=torch.from_numpy(onehot(np.concatenate(hold))),
                short=torch.from_numpy(np.concatenate(short).astype(np.float32)[:, None]),
                match=np.concatenate(match), exclude=np.concatenate(exclude))


def batch(data, idx, dev, augment=False):
    X = data['X'][idx].to(dev).float()
    y = data['truth'][idx].to(dev)
    a, h, s = data['active'][idx].to(dev), data['hold'][idx].to(dev), data['short'][idx].to(dev)
    if augment:
        n = X.shape[0]
        flip = torch.rand(n, device=dev) < 0.5
        if flip.any():
            Xf = X[flip].reshape(-1, K, 20, 10, 9).flip(3)[..., SWAP].reshape(-1, K, 200, 9)
            X[flip] = Xf
            yf = y[flip].reshape(-1, 20, 10).flip(2).reshape(-1, 200)
            y[flip] = torch.tensor(SWAP, device=dev)[yf]
            a[flip] = a[flip][:, PSWAP]
            h[flip] = h[flip][:, PSWAP]
        # フレームの入れ替え・欠け（区間のずれに強く）
        drop = torch.rand(n, K, device=dev) < 0.1
        src = torch.randint(0, K, (n, K), device=dev)
        keep = torch.arange(K, device=dev).expand(n, K)
        sel = torch.where(drop, src, keep)
        X = torch.gather(X, 1, sel.view(n, K, 1, 1).expand_as(X))
    return X, y, a, h, s


def evaluate(net, data, dev, idx=None):
    net.eval()
    idx = np.arange(len(data['truth'])) if idx is None else idx
    cell_ok = board_ok = total = 0
    with torch.no_grad():
        for i in range(0, len(idx), 1024):
            X, y, a, h, s = batch(data, idx[i:i + 1024], dev)
            pred = net(X, a, h, s).argmax(1).reshape(len(y), 200)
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
    args = ap.parse_args()
    dev = 'cuda'
    torch.manual_seed(0); random.seed(0); np.random.seed(0)
    data = load(args.train)
    matches = np.unique(data['match'])
    rng = np.random.default_rng(0)
    held = set(rng.choice(matches, max(1, len(matches) // 10), replace=False).tolist())
    is_held = np.array([m in held for m in data['match']])
    tr_idx, va_idx = np.where(~is_held)[0], np.where(is_held)[0]
    val = load(args.val) if args.val else None
    net = PhaseReader().to(dev)
    opt = torch.optim.AdamW(net.parameters(), lr=args.lr, weight_decay=1e-4)
    steps = args.epochs * math.ceil(len(tr_idx) / 256)
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=args.lr, total_steps=steps)
    print(f'train {len(tr_idx)} held-out matches {len(va_idx)}; params {sum(p.numel() for p in net.parameters())}', flush=True)
    best = -1
    for ep in range(args.epochs):
        started = time.time()
        perm = rng.permutation(tr_idx)
        loss_sum = 0
        for i in range(0, len(perm), 256):
            X, y, a, h, s = batch(data, perm[i:i + 256], dev, augment=True)
            out = net(X, a, h, s)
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
        # 学習データ内の取り分け試合で一番良かった時点を残す（検証動画は選択に使わない）
        if b > best:
            best = b
            torch.save(net.state_dict(), args.out)
            msg += ' saved'
        print(msg, f'{time.time() - started:.0f}s', flush=True)


if __name__ == '__main__':
    main()
