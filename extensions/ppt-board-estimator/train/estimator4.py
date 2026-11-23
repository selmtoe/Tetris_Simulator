"""途中の時刻からの盤面推定 v4: 区間読み取りモデル（学習済み）＋ 前後の手の整合性（ビーム探索）。

1. NEXT の変化で手を区切る（先読みで、t を含む手の終わりも分かっている前提）。
2. 各手の区間はエンジンと同じ規則（0.85 秒より長ければ後ろ 0.85 秒、0.90 秒以下なら 0.80 秒を除く）。
   その区間から K フレームを等間隔に取り、区間読み取りモデルで「その手の確定盤面」の確率を出す。
3. 置く → そろった段を消す → せり上がり、だけを許して、各手の確率に一番合う並びを求める。
   盤面の上に画面外の段（中身不明）を持ち、見える範囲に下りてきたらその手の読み取りで確定させる。
4. 答え = t を含む手の盤面。自信 = 2番目に良い別の盤面との点差。読み取り単独の答えと違えば自信を下げる。
"""
from __future__ import annotations

import numpy as np
import torch

QUEUE_LAB = '_IOTLJSZ'
BOARD_LAB = '_GSZLJOIT'
B_INDEX = {c: i for i, c in enumerate(BOARD_LAB)}
PIECES = 'IJLOSTZ'
UNKNOWN = 9
VISIBLE, COLS = 20, 10
HIDDEN = 8
ROWS = VISIBLE + HIDDEN
K = 6
SKIP_PENALTY = 15.0

SHAPES = {
    'I': ['....', 'IIII', '....', '....'], 'O': ['OO', 'OO'], 'T': ['.T.', 'TTT', '...'],
    'S': ['.SS', 'SS.', '...'], 'Z': ['ZZ.', '.ZZ', '...'], 'J': ['J..', 'JJJ', '...'], 'L': ['..L', 'LLL', '...'],
}


def _rotations(piece):
    grid = [list(r) for r in SHAPES[piece]]
    seen, out = set(), []
    for _ in range(4):
        cells = [(r, c) for r, row in enumerate(grid) for c, v in enumerate(row) if v != '.']
        r0 = min(r for r, _ in cells); c0 = min(c for _, c in cells)
        norm = tuple(sorted((r - r0, c - c0) for r, c in cells))
        if norm not in seen:
            seen.add(norm)
            out.append(norm)
        grid = [list(row) for row in zip(*grid[::-1])]
    return out


ROTS = {p: _rotations(p) for p in SHAPES}
TOP_PLACE = HIDDEN - 2


def placements(board, piece):
    code = B_INDEX[piece]
    filled = board != 0
    support = filled & (board != UNKNOWN)
    out = []
    for cells in ROTS[piece]:
        h = max(r for r, _ in cells) + 1
        w = max(c for _, c in cells) + 1
        for x in range(COLS - w + 1):
            for y in range(TOP_PLACE, ROWS - h + 1):
                ok, rest = True, False
                for r, c in cells:
                    rr, cc = y + r, x + c
                    if filled[rr, cc]:
                        ok = False
                        break
                    if rr == ROWS - 1 or support[rr + 1, cc]:
                        rest = True
                if ok and rest:
                    nb = board.copy()
                    for r, c in cells:
                        nb[y + r, x + c] = code
                    out.append(nb)
    return out


def clear_lines(board):
    full = ((board != 0) & (board != UNKNOWN)).all(axis=1)
    if not full.any():
        return board
    n = int(full.sum())
    return np.vstack([np.full((n, COLS), UNKNOWN, board.dtype), board[~full]])


def garbage_rows(visible):
    n = 0
    for r in range(visible.shape[0] - 1, -1, -1):
        if (visible[r] == B_INDEX['G']).sum() >= 8:
            n += 1
        else:
            break
    return n


def rise(board, holes):
    r = len(holes)
    if r == 0:
        return board
    new = np.full((r, COLS), B_INDEX['G'], board.dtype)
    for i, h in enumerate(holes):
        new[i, h] = 0
    return np.vstack([board[r:], new])


def queue_strings(queue):
    idx = queue.argmax(-1)
    return [''.join(QUEUE_LAB[i] for i in row) for row in idx]


def segment(queue):
    qs = queue_strings(queue)
    nexts = [q[1:] for q in qs]
    changes = []
    current = nexts[0]
    for f in range(1, len(nexts) - 1):
        n = nexts[f]
        if n == current or '_' in n or nexts[f + 1] != n:
            continue
        if n[:4] == current[1:] or sum(a != b for a, b in zip(n[:4], current[1:])) >= 3:
            changes.append(f)
            current = n
    return changes, qs


def windows(times, changes):
    """各手（最後の変化より前に終わる手）の区間。エンジンと同じ規則。"""
    out = []
    for k in range(len(changes) - 1):
        f0, f1 = changes[k], changes[k + 1]
        t0 = times[f0]
        dur = round((times[f1] - times[f0]) * 1000) / 1000     # ミリ秒に丸める（0.90 ちょうどの判定を安定させる）
        usable = dur - (0.80 if dur <= 0.90 else 0.85) if dur > 0.85 else dur
        frames = [f for f in range(f0, f1) if times[f] <= t0 + usable + 1e-6]
        out.append((f0, f1, frames or [f0]))
    if changes:
        # 最後の手は終わりが見えていない。終わりは見えた最後の時刻より後なので、そこから 0.85 秒前までは安全
        f0 = changes[-1]
        frames = [f for f in range(f0, len(times)) if times[f] <= times[-1] - 0.85 + 1e-6]
        if frames:
            out.append((f0, len(times), frames))
    return out


def pick(frames):
    idx = np.linspace(0, len(frames) - 1, K).round().astype(int)
    return [frames[i] for i in idx]


def read_phases(model, board_logits, qs, wins, dev='cuda'):
    """区間読み取りモデル: 各手の (20,10,9) の対数確率。"""
    X, A, Hd = [], [], []
    for f0, f1, frames in wins:
        X.append(board_logits[pick(frames)].reshape(K, 200, 9))
        prev, here = qs[max(f0 - 1, 0)], qs[f0]
        a = np.zeros(7, np.float32); h = np.zeros(7, np.float32)
        if prev[1] in PIECES: a[PIECES.index(prev[1])] = 1
        if here[0] in PIECES: h[PIECES.index(here[0])] = 1
        A.append(a); Hd.append(h)
    with torch.no_grad():
        out = model(torch.from_numpy(np.stack(X)).float().to(dev), torch.from_numpy(np.stack(A)).to(dev),
                    torch.from_numpy(np.stack(Hd)).to(dev), torch.zeros(len(X), 1, device=dev))
        lp = torch.log_softmax(out, 1).permute(0, 2, 3, 1).cpu().numpy()    # (P,20,10,9)
    return lp


def estimate(model, times, queue, board_logits, t, beam=48, dev='cuda'):
    changes, qs = segment(queue)
    wins = windows(times, changes)
    # t を含む手 = 区間の始まりが t 以前で一番遅いもの
    last = max((i for i, (f0, f1, _) in enumerate(wins) if times[f0] <= t + 1e-6), default=None)
    if last is None:
        return None
    wins = wins[:last + 1]
    obs = read_phases(model, board_logits, qs, wins, dev)
    reader_only = obs[-1].argmax(-1)

    def pieces(k):
        f0, f1, _ = wins[k]
        prev, here = qs[max(f0 - 1, 0)], qs[f0]
        c = {prev[1]}
        c.add(here[0] if here[0] != '_' else here[1])
        hold_end = qs[f1 - 1][0]
        if hold_end != '_':
            c.add(hold_end)
        return [p for p in c if p in SHAPES]

    def scores(boards, o):
        arr = np.stack(boards)[:, HIDDEN:]
        arr = np.where(arr == UNKNOWN, 0, arr)
        return np.take_along_axis(o[None], arr[..., None], axis=3)[..., 0].sum(axis=(1, 2))

    def materialize(b, o_arg):
        vis = b[HIDDEN:]
        unk = vis == UNKNOWN
        if not unk.any():
            return b
        nb = b.copy()
        nb[HIDDEN:][unk] = o_arg[unk]
        return nb

    # 最初の手: 読み取りの答えと、自信の無いマスを入れ替えた候補
    o0 = obs[0]
    base = o0.argmax(-1)
    srt = np.sort(o0, -1)
    margin = (srt[..., -1] - srt[..., -2]).reshape(-1)
    weak = np.argsort(margin)[:6]
    hidden = np.full((HIDDEN, COLS), UNKNOWN, np.int64)
    init = [np.vstack([hidden, base])]
    for m in range(1, 64):
        b = base.copy()
        for j, cell in enumerate(weak):
            if m >> j & 1:
                r, c = divmod(int(cell), COLS)
                b[r, c] = np.argsort(o0[r, c])[-2]
        init.append(np.vstack([hidden, b]))
    s0 = scores(init, o0)
    states = sorted(zip(s0.tolist(), init), key=lambda s: -s[0])[:beam]

    for k in range(len(wins) - 1):
        o = obs[k + 1]
        o_arg = o.argmax(-1)
        g_obs = garbage_rows(o_arg)
        holes = [int(np.argmax(o[r, :, 0])) for r in range(VISIBLE)]
        options, parents = [], []
        for si, (sc, b) in enumerate(states):
            for p in pieces(k):
                for nb in placements(b, p):
                    cb = clear_lines(nb)
                    options.append(materialize(cb, o_arg)); parents.append(si)
                    r = g_obs - garbage_rows(cb[HIDDEN:])
                    if 0 < r <= 12:
                        options.append(materialize(rise(cb, holes[VISIBLE - r:]), o_arg)); parents.append(si)
            options.append(materialize(b, o_arg)); parents.append(-si - 1)
        s = scores(options, o)
        nxt = {}
        for i in np.argsort(-s)[:beam * 8]:
            p = parents[i]
            val = states[p if p >= 0 else -p - 1][0] + s[i] - (SKIP_PENALTY if p < 0 else 0.0)
            key = options[i].tobytes()
            if key not in nxt or nxt[key][0] < val:
                nxt[key] = (val, options[i])
        states = sorted(nxt.values(), key=lambda s: -s[0])[:beam]
    best = states[0]
    second = states[1][0] if len(states) > 1 else best[0] - 99
    vis = best[1][HIDDEN:].copy()
    vis[vis == UNKNOWN] = 0
    agree = bool((vis == reader_only).all())
    return {'board': vis, 'reader': reader_only, 'agree': agree, 'confidence': best[0] - second,
            'phases': len(wins), 'phase_start': times[wins[-1][0]]}


def to_text(board):
    return '/'.join(''.join(BOARD_LAB[v] if v < len(BOARD_LAB) else '?' for v in row) for row in board)
