"""区間読み取りモデル v3: 実際の読み違いをまねたノイズと、積みを高くした合成データで学習する。

v2 との違い（train_reader.py はそのまま）:
- 入力 6 フレームの盤面 CNN 出力に、本物の読み違いに似せた乱れを入れる（tools/board-noise の集計に合わせた種類と割合）。
  1〜4 マスのかたまり（空→ミノ 55%、ミノ→空 25%、色違い 12%、おじゃま→空 8%）、積みの一番上〜3段下に多い。
  2〜3 行の帯（消去の光など）、盤面全体が 1 行ずれる、真っ白（空）のフレーム。どれも数フレームにまたがる。
- 積みを高くした合成: 正解と入力をまとめて 1〜8 行持ち上げ、下におじゃま行（穴 1 つ）を足す（21 段目より上を使う場面を増やす）。
- 評価は「乱れなし」と「乱れあり（固定の乱数）」の両方。

usage: py -3.11 train_reader_v3.py <out.pt> <train npz...> [--val <npz...>] [--epochs N] [--noise P] [--lift P]
       py -3.11 train_reader_v3.py --eval <model.pt> <npz...>    （乱れなし・あり の正解率だけ）
"""
import argparse, math, random, sys, time
from pathlib import Path
import numpy as np
import torch
import torch.nn.functional as F

sys.path.insert(0, str(Path(__file__).resolve().parent))
from train_reader import PhaseReader, load, batch, K  # noqa: E402

E, G = 0, 1                      # クラス順 '_GSZLJOIT'
PIECE_CLASSES = list(range(2, 9))
STRONG = 8.0


def one_hot_logits(cls, shape, dev):
    out = torch.zeros(shape + (9,), device=dev)
    out[..., cls] = STRONG
    return out


def stack_top(y):
    """y (20,10) 正解。3 マス以上埋まった一番上の行（無ければ 20）。"""
    filled = (y != E).sum(1)
    rows = torch.nonzero(filled >= 3)
    return int(rows[0]) if len(rows) else 20


def noise_one(X, y, gen, strength=1.0):
    """X (K,200,9) ロジット・y (200,) 正解 を1件ぶん乱す（X を書き換える）。"""
    dev = X.device
    Xb = X.view(K, 20, 10, 9)
    yb = y.view(20, 10)
    top = stack_top(yb)
    r = lambda: float(torch.rand(1, generator=gen))  # noqa: E731
    ri = lambda lo, hi: int(torch.randint(lo, hi + 1, (1,), generator=gen))  # noqa: E731

    def frames():
        a = ri(0, K - 1); b = ri(a, min(K - 1, a + ri(0, 3)))
        return list(range(a, b + 1))

    # 小さなかたまり（平均 strength*1.2 個）
    for _ in range(int(np.random.poisson(1.2 * strength))):
        k = r()
        kind = 0 if k < .55 else 1 if k < .80 else 2 if k < .92 else 3
        d = r()
        depth = -1 if d < .15 else 0 if d < .35 else 1 if d < .55 else 2 if d < .70 else 3 if d < .80 else ri(4, 10)
        s = r(); size = 1 if s < .33 else 2 if s < .63 else 3 if s < .83 else 4
        x, yy = ri(0, 9), min(19, max(0, top + depth))
        value = PIECE_CLASSES[ri(0, 6)]
        fr = frames()
        for _ in range(size):
            if 0 <= yy < 20:
                now = int(yb[yy, x])
                new = None
                if kind == 0 and now == E: new = value
                elif kind == 1 and now >= 2: new = E
                elif kind == 2 and now >= 2: new = value if value != now else (2 if now != 2 else 3)
                elif kind == 3 and now == G: new = E
                if new is not None:
                    for f in fr:
                        Xb[f, yy, x] = one_hot_logits(new, (), dev)
            if r() < .7: x = min(9, max(0, x + (1 if r() < .5 else -1)))
            else: yy += 1
    # 2〜3 行の帯
    if r() < .04 * strength:
        y0 = min(19, top + ri(0, 3)); rows = ri(2, 3)
        cls = PIECE_CLASSES[ri(0, 6)] if r() < .5 else E
        for f in frames():
            Xb[f, y0:y0 + rows] = one_hot_logits(cls, (min(20, y0 + rows) - y0, 10), dev)
    # 盤面全体が 1 行早くせり上がって見える
    if r() < .03 * strength:
        hole = ri(0, 9)
        for f in frames():
            Xb[f, :-1] = Xb[f, 1:].clone()
            row = one_hot_logits(G, (10,), dev); row[hole] = one_hot_logits(E, (), dev)
            Xb[f, -1] = row
    # 真っ白（空）のフレーム
    if r() < .03 * strength:
        f = ri(0, K - 1)
        Xb[f] = one_hot_logits(E, (20, 10), dev)


def lift_one(X, y, gen):
    """積みを 1〜8 行持ち上げ、下におじゃま行を足す（正解も同じに）。上の空き行が足りなければ何もしない。"""
    dev = X.device
    Xb = X.view(K, 20, 10, 9)
    yb = y.view(20, 10)
    free = 0
    for row in range(20):
        if (yb[row] == E).all(): free += 1
        else: break
    if free < 2:
        return
    lift = int(torch.randint(1, min(8, free - 1) + 1, (1,), generator=gen))
    hole = int(torch.randint(0, 10, (1,), generator=gen))
    Xb[:, :-lift] = Xb[:, lift:].clone()
    yb[:-lift] = yb[lift:].clone()
    garbage = one_hot_logits(G, (lift, 10), dev)
    garbage[:, hole] = one_hot_logits(E, (), dev)
    # CNN の出力らしく少し揺らす
    garbage += torch.randn(garbage.shape, generator=gen).to(dev) * 1.0
    Xb[:, -lift:] = garbage.unsqueeze(0).expand(K, lift, 10, 9)
    yb[-lift:] = G
    yb[-lift:, hole] = E


def augment(X, y, gen, noise_p, lift_p, strength=1.0):
    for i in range(X.shape[0]):
        if float(torch.rand(1, generator=gen)) < lift_p:
            lift_one(X[i], y[i], gen)
        if float(torch.rand(1, generator=gen)) < noise_p:
            noise_one(X[i], y[i], gen, strength)


def evaluate2(net, data, dev, idx=None, noisy=False, seed=123):
    net.eval()
    idx = np.arange(len(data['truth'])) if idx is None else idx
    gen = torch.Generator().manual_seed(seed); np.random.seed(seed)
    ok = total = cells = 0
    with torch.no_grad():
        for i in range(0, len(idx), 1024):
            X, y, a, h, s = batch(data, idx[i:i + 1024], dev)
            if noisy:
                augment(X, y, gen, 1.0, 0.0, 1.0)
            pred = net(X, a, h, s).argmax(1).reshape(len(y), 200)
            ok += (pred == y).all(1).sum().item(); cells += (pred == y).sum().item(); total += len(y)
    net.train()
    return ok / total, cells / (total * 200)


def main():
    if sys.argv[1] == '--eval':
        dev = 'cuda'
        net = PhaseReader().to(dev)
        if sys.argv[2].endswith('.onnx'):          # v2 は ONNX しか残っていない: 重みを名前で読み戻す
            import onnx
            from onnx import numpy_helper
            inits = {i.name: torch.from_numpy(numpy_helper.to_array(i).copy()) for i in onnx.load(sys.argv[2]).graph.initializer}
            sd = net.state_dict()
            missing = [k for k in sd if k not in inits and k != 'rows']
            if missing:
                raise SystemExit(f'ONNX has no weights for {missing[:5]}')
            net.load_state_dict({k: inits.get(k, sd[k]).to(dev) for k in sd})
        else:
            net.load_state_dict(torch.load(sys.argv[2], map_location=dev))
        data = load(sys.argv[3:])
        for noisy in (False, True):
            b, c = evaluate2(net, data, dev, noisy=noisy)
            print(f"{'乱れあり' if noisy else '乱れなし'}: 盤面まるごと正解 {b:.4f}  マス {c:.5f}", flush=True)
        return
    ap = argparse.ArgumentParser()
    ap.add_argument('out'); ap.add_argument('train', nargs='+')
    ap.add_argument('--val', nargs='*', default=[])
    ap.add_argument('--epochs', type=int, default=14)
    ap.add_argument('--lr', type=float, default=1e-3)
    ap.add_argument('--noise', type=float, default=0.5)
    ap.add_argument('--lift', type=float, default=0.25)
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
    tr_idx, va_idx = np.where(~is_held)[0], np.where(is_held)[0]
    val = load(args.val) if args.val else None
    net = PhaseReader().to(dev)
    opt = torch.optim.AdamW(net.parameters(), lr=args.lr, weight_decay=1e-4)
    steps = args.epochs * math.ceil(len(tr_idx) / 256)
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=args.lr, total_steps=steps)
    print(f'train {len(tr_idx)} held-out {len(va_idx)} noise {args.noise} lift {args.lift}', flush=True)
    best = -1
    for ep in range(args.epochs):
        started = time.time(); perm = rng.permutation(tr_idx); loss_sum = 0
        for i in range(0, len(perm), 256):
            X, y, a, h, s = batch(data, perm[i:i + 256], dev, augment=True)
            augment(X, y, gen, args.noise, args.lift)
            out = net(X, a, h, s)
            loss = F.cross_entropy(out.reshape(len(y), 9, 200), y)
            opt.zero_grad(); loss.backward()
            torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
            opt.step(); sched.step(); loss_sum += loss.item() * len(y)
        b, c = evaluate2(net, data, dev, va_idx)
        bn, cn = evaluate2(net, data, dev, va_idx, noisy=True)
        msg = f'epoch {ep + 1} loss {loss_sum / len(perm):.4f} held-out board {b:.4f} noisy {bn:.4f}'
        if val:
            vb, _ = evaluate2(net, val, dev); vbn, _ = evaluate2(net, val, dev, noisy=True)
            msg += f' | other video {vb:.4f} noisy {vbn:.4f}'
        score = b + bn          # 乱れなし・ありの両方で良い時点を残す（検証動画は選択に使わない）
        if score > best:
            best = score; torch.save(net.state_dict(), args.out); msg += ' saved'
        print(msg, f'{time.time() - started:.0f}s', flush=True)


if __name__ == '__main__':
    main()
