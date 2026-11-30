"""1コマごとの NEXT・HOLD の読み取りから「置いた」「HOLD を押した」を当てるモデルを学習する。

きれいな試合の読み取りに、実際の失敗をまねた乱れを毎回かけてから学習する（同じ試合から毎回ちがう問題になる）。
評価は学習に使っていない動画で、乱れ無し・乱れありの両方について「±50 ms 以内に当てた割合」を出す。

usage: py -3.11 train_events.py <data.npz> <out.pt> [--steps N] [--val-videos K]
"""
from __future__ import annotations
import argparse, math, random, time
import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

UNK = 8            # 不明
NV = 9             # 0=空, 1..7, 8=不明
WIN = 1024         # 1 回に見るコマ数（約 10 秒）


def raw_only(obs, flag):
    """エンジンが筋書きを決めた後で書き換える欄（操作中のミノ・rejected）は使わない。
    残すのはカメラの生の読み取り（HOLD 欄・NEXT 欄・不明の印）だけ。"""
    obs[:, 0] = 0
    flag[:, 6] = 0


# ---------------------------------------------------------------- 乱れ
def corrupt(obs, flag, dt, lock, hold, rng: random.Random, strength=1.0):
    """実際に起きる読み取りの乱れをまねる。obs/flag は書き換えてよいコピー。"""
    n = len(obs)
    p = lambda x: rng.random() < x * strength  # noqa: E731
    # 1) HOLD を使った直後の灰色表示: しばらく「不明」か「空」に読む（実際は 59% しか合わない）
    for i in np.flatnonzero(hold):
        if p(0.5):
            L = rng.randint(10, 200)
            j = min(n, i + L)
            flag[i:j, 0] = 1
            mode = rng.random()
            obs[i:j, 1] = UNK if mode < 0.5 else 0 if mode < 0.8 else obs[i:j, 1]
    # 2) HOLD 欄がまるごと読めない区間（HOLD の入れ替えが見えない）
    for _ in range(rng.randint(0, 3)):
        if p(0.6):
            i = rng.randrange(n); j = min(n, i + rng.randint(30, 250))
            flag[i:j, 0] = 1
            obs[i:j, 1] = obs[max(0, i - 1), 1]          # 直前の値のまま固まる
    # 3) NEXT の一部を短く読み間違える／不明にする
    for _ in range(rng.randint(0, 12)):
        if p(0.8):
            i = rng.randrange(n); j = min(n, i + rng.randint(1, 15)); s = rng.randrange(5)
            if rng.random() < 0.5:
                obs[i:j, 2 + s] = rng.randint(1, 7)
            else:
                obs[i:j, 2 + s] = UNK; flag[i:j, 1 + s] = 1
    # 4) 操作中のミノを読み間違える
    for _ in range(rng.randint(0, 6)):
        if p(0.7):
            i = rng.randrange(n); j = min(n, i + rng.randint(1, 20))
            obs[i:j, 0] = rng.choice([0, UNK, rng.randint(1, 7)])
    # 5) 置いた前後の数コマがまるごと読めない（1 手ぶん見えにくい）
    for i in np.flatnonzero(lock):
        if p(0.04):
            a = max(0, i - rng.randint(5, 25)); b = min(n, i + rng.randint(5, 25))
            obs[a:b] = UNK; flag[a:b] = 1
    # 6) 読み取りの遅れ: NEXT の変化だけ数コマ遅れて見える
    if p(0.5):
        k = rng.randint(1, 4)
        obs[k:, 2:7] = obs[:-k, 2:7].copy()
    # 7) コマ落ち（短い。画面の静止は扱わない）
    keep = np.ones(n, bool)
    for _ in range(rng.randint(0, 8)):
        if p(0.6):
            i = rng.randrange(n); keep[i:i + rng.randint(1, 8)] = False
    if not keep.all():
        # 落としたコマの印は次に残ったコマへ寄せる
        idx = np.flatnonzero(keep)
        if len(idx) < 10:
            return obs, flag, dt, lock, hold
        pos = np.searchsorted(idx, np.arange(n)).clip(0, len(idx) - 1)
        lk = np.zeros(len(idx), np.float32); hd = np.zeros(len(idx), np.float32)
        np.maximum.at(lk, pos, lock); np.maximum.at(hd, pos, hold)
        cdt = np.cumsum(dt.astype(np.int64))
        ndt = np.diff(np.concatenate([[cdt[idx[0]] - dt[idx[0]]], cdt[idx]]))
        return obs[idx], flag[idx], ndt.clip(0, 65535).astype(np.uint16), lk, hd
    return obs, flag, dt, lock.astype(np.float32), hold.astype(np.float32)


# ---------------------------------------------------------------- モデル
class EventNet(nn.Module):
    def __init__(self, hid=128):
        super().__init__()
        self.emb = nn.Embedding(NV * 7, 12)
        self.inp = nn.Linear(7 * 12 + 7 + 1, hid)
        self.conv = nn.Sequential(nn.Conv1d(hid, hid, 5, padding=2), nn.GELU(),
                                  nn.Conv1d(hid, hid, 5, padding=4, dilation=2), nn.GELU())
        self.gru = nn.GRU(hid, hid, num_layers=2, batch_first=True, bidirectional=True)
        self.out = nn.Linear(2 * hid, 2)

    def forward(self, obs, flag, dt):
        off = torch.arange(7, device=obs.device) * NV
        e = self.emb(obs.long() + off).flatten(2)
        x = torch.cat([e, flag.float(), (dt.float() / 33.0).clamp(0, 10).unsqueeze(-1)], -1)
        x = F.gelu(self.inp(x))
        x = x + self.conv(x.transpose(1, 2)).transpose(1, 2)
        x, _ = self.gru(x)
        return self.out(x)          # (B, T, 2) logits: lock, hold


def soften(t, width=2):
    """±width コマはほぼ正解として扱う（時刻が少しずれた印を罰しない）。"""
    k = torch.tensor([math.exp(-(d / 1.2) ** 2) for d in range(-width, width + 1)], device=t.device)
    s = F.conv1d(t.unsqueeze(1), k.view(1, 1, -1), padding=width).squeeze(1)
    return s.clamp(0, 1)


# ---------------------------------------------------------------- データ
class Data:
    def __init__(self, path, val_videos, seed=0):
        d = np.load(path)
        self.obs, self.flag, self.dt, self.lock, self.hold = d['obs'], d['flag'], d['dt'], d['lock'], d['hold']
        raw_only(self.obs, self.flag)
        self.starts = d['starts']; self.meta = [str(m) for m in d['meta']]
        vids = sorted({m.split('|')[0] for m in self.meta})
        rng = random.Random(seed); rng.shuffle(vids)
        self.val_vids = set(vids[:val_videos])
        self.train = [i for i, m in enumerate(self.meta) if m.split('|')[0] not in self.val_vids]
        self.val = [i for i, m in enumerate(self.meta) if m.split('|')[0] in self.val_vids]
        if not self.train:            # 動画が 1 本だけ（試し）のときは試合で分ける
            self.train, self.val = self.val[len(self.val) // 5:], self.val[:len(self.val) // 5]

    def seq(self, i):
        a, b = self.starts[i], self.starts[i + 1]
        return (self.obs[a:b].copy(), self.flag[a:b].copy(), self.dt[a:b].copy(),
                self.lock[a:b].copy(), self.hold[a:b].copy())

    def batch(self, ids, rng, bs, noise):
        O = np.zeros((bs, WIN, 7), np.uint8); Fl = np.zeros((bs, WIN, 7), np.uint8)
        D = np.zeros((bs, WIN), np.uint16); L = np.zeros((bs, WIN), np.float32); H = np.zeros((bs, WIN), np.float32)
        M = np.zeros((bs, WIN), np.float32)
        for b in range(bs):
            o, f, d, l, h = self.seq(rng.choice(ids))
            if len(o) > WIN + 50:
                s = rng.randrange(len(o) - WIN - 50)
                o, f, d, l, h = o[s:s + WIN + 50], f[s:s + WIN + 50], d[s:s + WIN + 50], l[s:s + WIN + 50], h[s:s + WIN + 50]
            if noise:
                o, f, d, l, h = corrupt(o, f, d, l, h, rng, strength=rng.uniform(0.3, 1.5))
            n = min(WIN, len(o))
            O[b, :n], Fl[b, :n], D[b, :n], L[b, :n], H[b, :n], M[b, :n] = o[:n], f[:n], d[:n], l[:n], h[:n], 1
        return [torch.from_numpy(x) for x in (O, Fl, D, L, H, M)]


# ---------------------------------------------------------------- 評価
def peaks(p, thr=0.5, gap=6):
    idx = []
    i = 0
    n = len(p)
    while i < n:
        if p[i] >= thr:
            j = i
            while j + 1 < n and p[j + 1] >= thr:
                j += 1
            idx.append(i + int(np.argmax(p[i:j + 1])))
            i = j + gap
        else:
            i += 1
    return idx


def match_events(pred, true, tol):
    true = list(true); hit = 0
    used = set()
    for t in pred:
        best = None
        for k, u in enumerate(true):
            if k not in used and abs(u - t) <= tol:
                best = k; break
        if best is not None:
            used.add(best); hit += 1
    return hit, len(pred), len(true)


@torch.no_grad()
def evaluate(net, data, dev, noise, seeds=1, tol_ms=50):
    net.eval()
    tot = {'lock': [0, 0, 0], 'hold': [0, 0, 0]}
    for seed in range(seeds):
        rng = random.Random(1000 + seed)
        for i in data.val:
            o, f, d, l, h = data.seq(i)
            if noise:
                o, f, d, l, h = corrupt(o, f, d, l, h, rng)
            x = [torch.from_numpy(v).unsqueeze(0).to(dev) for v in (o, f, d)]
            p = torch.sigmoid(net(*x))[0].cpu().numpy()
            t = np.cumsum(d.astype(np.int64))
            for k, col, truth in (('lock', 0, l), ('hold', 1, h)):
                pr = [t[j] for j in peaks(p[:, col])]
                tr = [t[j] for j in np.flatnonzero(truth > 0.5)]
                a, b, c = match_events(pr, tr, tol_ms)
                tot[k][0] += a; tot[k][1] += b; tot[k][2] += c
    net.train()
    out = {}
    for k, (hit, npred, ntrue) in tot.items():
        prec = hit / max(1, npred); rec = hit / max(1, ntrue)
        out[k] = (round(100 * prec, 2), round(100 * rec, 2), npred - hit, ntrue - hit)
    return out          # (適合率%, 再現率%, 余計な印, 見落とし)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('data'); ap.add_argument('out')
    ap.add_argument('--steps', type=int, default=20000)
    ap.add_argument('--bs', type=int, default=32)
    ap.add_argument('--val-videos', type=int, default=8)
    ap.add_argument('--eval-every', type=int, default=2000)
    a = ap.parse_args()
    dev = 'cuda'
    data = Data(a.data, a.val_videos)
    print('train seq', len(data.train), 'val seq', len(data.val), 'val videos', sorted(data.val_vids), flush=True)
    net = EventNet().to(dev)
    opt = torch.optim.AdamW(net.parameters(), lr=2e-3, weight_decay=1e-4)
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=2e-3, total_steps=a.steps, pct_start=0.05)
    rng = random.Random(0)
    pos_w = torch.tensor([3.0, 6.0], device=dev)
    t0 = time.time(); best = -1
    for step in range(1, a.steps + 1):
        O, Fl, D, L, H, M = [x.to(dev) for x in data.batch(data.train, rng, a.bs, noise=rng.random() < 0.85)]
        logit = net(O, Fl, D)
        tgt = torch.stack([soften(L), soften(H)], -1)
        loss = F.binary_cross_entropy_with_logits(logit, tgt, pos_weight=pos_w, reduction='none')
        loss = (loss * M.unsqueeze(-1)).sum() / M.sum().clamp(min=1)
        opt.zero_grad(); loss.backward(); nn.utils.clip_grad_norm_(net.parameters(), 1.0); opt.step(); sched.step()
        if step % 200 == 0:
            print(f'step {step} loss {loss.item():.4f} {time.time() - t0:.0f}s', flush=True)
        if step % a.eval_every == 0 or step == a.steps:
            clean = evaluate(net, data, dev, noise=False)
            noisy = evaluate(net, data, dev, noise=True)
            print('  eval clean', clean, 'noisy', noisy, flush=True)
            score = noisy['lock'][1] + noisy['hold'][1] + noisy['lock'][0] + noisy['hold'][0]
            if score > best:
                best = score
                torch.save({'model': net.state_dict(), 'val_videos': sorted(data.val_vids), 'step': step,
                            'clean': clean, 'noisy': noisy}, a.out)
                print('  saved', a.out, flush=True)


if __name__ == '__main__':
    main()
