"""区間読み取りモデル v4: v3（本物に似せたノイズ・積みの持ち上げ合成）に、時間の情報と本番どおりの間引きを足す。

- 入力に各コマの「区間内の位置」（0 = 区間の始め、1 = 使う範囲の終わり）を足す（pos: (N, 6)）。
  v2/v3 は並び順しか知らず、コマどうしの間隔は分からなかった。
- 本番のエンジンは 1 手あたり約 3 コマしか読まず、6 枠を「0,0,1,1,2,2」のように重複で埋める。
  学習でも半分の手は 1〜4 コマに間引き、同じ規則（k*(m-1)/5 を四捨五入）で 6 枠を埋める。位置もそのコマのものになる。
- 評価は v3 と同じ（乱れなし・あり）に加えて、本番どおり 3 コマに間引いた場合。

usage: py -3.11 train_reader_v4.py <out.pt> <train npz...> [--val <npz...>] [--epochs N]
       py -3.11 train_reader_v4.py --eval <model.pt> <npz...>
ONNX: export_reader_v4.py（入力に pos が増える）
"""
import argparse, math, os, random, sys, time
from pathlib import Path
import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

sys.path.insert(0, str(Path(__file__).resolve().parent))
from train_reader import load, batch, K  # noqa: E402
from train_reader_v3 import augment  # noqa: E402

BASE_POS = torch.linspace(0, 1, K)


class PhaseReaderT(nn.Module):
    def __init__(self, width=64):
        super().__init__()
        cin = K * 9 + 9 * 3 + 7 + 7 + 1 + 1 + K
        self.inp = nn.Conv2d(cin, width, 3, padding=1)
        self.blocks = nn.ModuleList()
        for dil in (1, 2, 4, 1, 2, 4, 1):
            self.blocks.append(nn.Sequential(
                nn.Conv2d(width, width, 3, padding=dil, dilation=dil), nn.SiLU(),
                nn.Conv2d(width, width, 3, padding=1)))
        for blk in self.blocks:
            nn.init.zeros_(blk[2].weight); nn.init.zeros_(blk[2].bias)
        self.out = nn.Conv2d(width, 9, 1)
        self.register_buffer('rows', torch.linspace(0, 1, 20).view(1, 1, 20, 1).expand(1, 1, 20, 10).clone())
        # v7: piece_gate=0 ignores the active/HOLD inputs. The engine asks the reader once per
        # HOLD-order hypothesis with that hypothesis' pieces; a reader that uses them returns a
        # different board for each hypothesis, so the evidence judging a hypothesis depended on
        # it (zebCVQwyhdk #16 P2: the true order J, I-tetris got a worse board and lost).
        # TR_READER_NO_PIECES=1 at construction trains such a model; the gate is saved with it.
        self.register_buffer('piece_gate', torch.zeros(1) if os.environ.get('TR_READER_NO_PIECES') == '1' else torch.ones(1))

    def load_state_dict(self, state_dict, strict=True):
        state = dict(state_dict)
        state.setdefault('piece_gate', torch.ones(1))   # models before v7 used the pieces
        return super().load_state_dict(state, strict)

    def forward(self, logits, active, hold, short, pos):
        """logits (N,K,200,9) / active, hold (N,7) / short (N,1) / pos (N,K) 区間内の位置 0..1"""
        n = logits.shape[0]
        lp = F.log_softmax(logits, dim=-1)
        p = lp.exp()
        feats = [lp.permute(0, 1, 3, 2).reshape(n, K * 9, 20, 10),
                 p.mean(1).permute(0, 2, 1).reshape(n, 9, 20, 10),
                 p.max(1).values.permute(0, 2, 1).reshape(n, 9, 20, 10),
                 p.min(1).values.permute(0, 2, 1).reshape(n, 9, 20, 10),
                 (active * self.piece_gate).view(n, 7, 1, 1).expand(n, 7, 20, 10),
                 (hold * self.piece_gate).view(n, 7, 1, 1).expand(n, 7, 20, 10),
                 short.view(n, 1, 1, 1).expand(n, 1, 20, 10),
                 self.rows.expand(n, 1, 20, 10),
                 pos.view(n, K, 1, 1).expand(n, K, 20, 10)]
        x = F.silu(self.inp(torch.cat(feats, 1)))
        for blk in self.blocks:
            x = F.silu(x + blk(x))
        return self.out(x)


def thin(X, gen, p_thin=0.5, fixed=None):
    """本番どおりの間引き。戻り値: X（並べ替え後）, pos (N,K)"""
    n = X.shape[0]
    dev = X.device
    sel = torch.arange(K).repeat(n, 1)
    pos = BASE_POS.repeat(n, 1)
    for i in range(n):
        if fixed is None and float(torch.rand(1, generator=gen)) >= p_thin:
            continue
        m = fixed or int(torch.randint(1, 5, (1,), generator=gen))
        keep = sorted(torch.randperm(K, generator=gen)[:m].tolist()) if fixed is None else [round(j * (K - 1) / max(1, m - 1)) for j in range(m)]
        for k in range(K):
            j = keep[0] if m == 1 else keep[int(round(k * (m - 1) / (K - 1)))]
            sel[i, k] = j
            pos[i, k] = BASE_POS[j]
    sel = sel.to(dev)
    X = torch.gather(X, 1, sel.view(n, K, 1, 1).expand_as(X))
    return X, pos.to(dev)


def evaluate(net, data, dev, idx=None, noisy=False, frames=None, seed=123):
    net.eval()
    idx = np.arange(len(data['truth'])) if idx is None else idx
    gen = torch.Generator().manual_seed(seed); np.random.seed(seed)
    ok = total = 0
    with torch.no_grad():
        for i in range(0, len(idx), 1024):
            X, y, a, h, s = batch(data, idx[i:i + 1024], dev)
            if noisy:
                augment(X, y, gen, 1.0, 0.0, 1.0)
            if frames:
                X, pos = thin(X, gen, fixed=frames)
            else:
                pos = BASE_POS.to(dev).repeat(len(y), 1)
            pred = net(X, a, h, s, pos).argmax(1).reshape(len(y), 200)
            ok += (pred == y).all(1).sum().item(); total += len(y)
    net.train()
    return ok / total


def main():
    if sys.argv[1] == '--eval':
        dev = 'cuda'
        net = PhaseReaderT().to(dev); net.load_state_dict(torch.load(sys.argv[2], map_location=dev))
        data = load(sys.argv[3:])
        vi = np.where(~data['exclude'])[0]
        for noisy in (False, True):
            for frames in (None, 3, 2):
                print(f"{'乱れあり' if noisy else '乱れなし'} {'6コマ' if not frames else f'{frames}コマに間引き'}: "
                      f'{evaluate(net, data, dev, vi, noisy=noisy, frames=frames):.4f}', flush=True)
        return
    ap = argparse.ArgumentParser()
    ap.add_argument('out'); ap.add_argument('train', nargs='+')
    ap.add_argument('--val', nargs='*', default=[])
    ap.add_argument('--epochs', type=int, default=10)
    ap.add_argument('--lr', type=float, default=1e-3)
    ap.add_argument('--noise', type=float, default=0.5)
    ap.add_argument('--lift', type=float, default=0.25)
    ap.add_argument('--thin', type=float, default=0.5)
    args = ap.parse_args()
    if Path(args.out).exists():
        raise SystemExit(f'already exists (not overwriting): {args.out}')
    dev = 'cuda'
    torch.manual_seed(0); random.seed(0); np.random.seed(0)
    gen = torch.Generator().manual_seed(0)
    data = load(args.train)
    matches = np.unique(data['match'])
    rng = np.random.default_rng(0)
    held = set(rng.choice(matches, max(1, len(matches) // 10), replace=False).tolist())
    is_held = np.array([m in held for m in data['match']])
    keep = ~data['exclude']
    tr_idx, va_idx = np.where(~is_held & keep)[0], np.where(is_held & keep)[0]
    val = load(args.val) if args.val else None
    net = PhaseReaderT().to(dev)
    opt = torch.optim.AdamW(net.parameters(), lr=args.lr, weight_decay=1e-4)
    steps = args.epochs * math.ceil(len(tr_idx) / 256)
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=args.lr, total_steps=steps)
    print(f'train {len(tr_idx)} held-out {len(va_idx)} noise {args.noise} lift {args.lift} thin {args.thin}', flush=True)
    best = -1
    for ep in range(args.epochs):
        started = time.time(); perm = rng.permutation(tr_idx); loss_sum = 0
        for i in range(0, len(perm), 256):
            X, y, a, h, s = batch(data, perm[i:i + 256], dev, augment=True)   # 左右反転など（v2 と同じ）
            augment(X, y, gen, args.noise, args.lift)
            X, pos = thin(X, gen, args.thin)
            out = net(X, a, h, s, pos)
            loss = F.cross_entropy(out.reshape(len(y), 9, 200), y)
            opt.zero_grad(); loss.backward()
            torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
            opt.step(); sched.step(); loss_sum += loss.item() * len(y)
        b = evaluate(net, data, dev, va_idx)
        bn = evaluate(net, data, dev, va_idx, noisy=True)
        b3 = evaluate(net, data, dev, va_idx, frames=3)
        msg = f'epoch {ep + 1} loss {loss_sum / len(perm):.4f} held-out board {b:.4f} noisy {bn:.4f} 3frames {b3:.4f}'
        if val:
            vi = np.where(~val['exclude'])[0]
            msg += (f' | other video {evaluate(net, val, dev, vi):.4f} noisy {evaluate(net, val, dev, vi, noisy=True):.4f}'
                    f' 3frames {evaluate(net, val, dev, vi, frames=3):.4f}')
        score = b + bn + b3
        if score > best:
            best = score; torch.save(net.state_dict(), args.out); msg += ' saved'
        print(msg, f'{time.time() - started:.0f}s', flush=True)


if __name__ == '__main__':
    main()
