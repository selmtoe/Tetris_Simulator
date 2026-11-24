"""読み取り単独の答えを機械的な規則で直し、直前の手からの到達可能性で自信を付ける実験。
usage: py -3.11 analyze_reader.py <reader.pt> <e2e dir>"""
import glob, os, sys
from collections import Counter
import numpy as np
import torch
import estimator4 as E
from eval_e2e import board_of, accepted, matches
from train_reader import PhaseReader

G = E.B_INDEX['G']
DEVX = os.environ.get('DEV', 'cuda')


def constrain(o):
    """o: (20,10,9) 対数確率。空の段より上にブロックなし・満杯の段なし、の中で一番確率の高い盤面。"""
    arg = o.argmax(-1)
    best = o.max(-1)
    empty_score = o[..., 0].sum(1)                     # 段を空にしたとき
    rows, filled_score = [], np.zeros(20)
    for r in range(20):
        row = arg[r].copy(); s = best[r].sum()
        if (row == 0).all():                           # 空でない段にする: 一番損の少ないマスを埋める
            alt = o[r, :, 1:].max(-1); loss = best[r] - alt
            c = int(loss.argmin()); row[c] = 1 + int(o[r, c, 1:].argmax()); s -= loss[c]
        elif (row != 0).all():                         # 満杯にしない: 一番損の少ないマスを空ける
            loss = best[r] - o[r, :, 0]
            c = int(loss.argmin()); row[c] = 0; s -= loss[c]
        rows.append(row); filled_score[r] = s
    # cut: cut より上は空、cut から下は空でない
    totals = [empty_score[:c].sum() + filled_score[c:].sum() for c in range(21)]
    c = int(np.argmax(totals))
    out = np.array([np.zeros(10, int) if r < c else rows[r] for r in range(20)])
    return out, totals[c]


def reachable(prev, cur, pieces):
    """prev に候補のミノを1つ置き、消して、せり上がりを入れると cur になるか。"""
    pb = np.vstack([np.zeros((E.HIDDEN, 10), np.int64), prev])
    for p in pieces:
        for nb in E.placements(pb, p):
            cb = E.clear_lines(nb)
            cb = np.where(cb == E.UNKNOWN, 0, cb)
            if cb[:E.HIDDEN].any():
                continue
            vis = cb[E.HIDDEN:]
            for r in range(0, 13):
                if not (vis[r:] == cur[:20 - r]).all() if r else not (vis == cur).all():
                    continue
                if r and not vis[:r].sum() == 0:
                    continue
                if all(((cur[20 - k] == G).sum() == 9 and (cur[20 - k] == 0).sum() == 1) for k in range(1, r + 1)):
                    return True
    return False


LATER = {}


def load_later(batch, n=10):
    """正解のせり上がりは画面より何手も遅れることがあるので、10手先までの正解盤面を引けるようにする。"""
    import json
    from build_phase_data_utils import truth_rows
    for auto in glob.glob(os.path.join(glob.escape(batch), 'match_*', 'autosave', 'latest_editing_autosave.v2.json')):
        dd = json.load(open(auto, encoding='utf-8'))
        st0 = dd['session']['sourceStartSeconds']
        for side, key in ((1, 'p1'), (2, 'p2')):
            rows = dd['labels'][key]
            for i in range(len(rows) - 1):
                LATER[(side, round(st0 + rows[i][0] / 1000, 2))] = ['/'.join(truth_rows(r[12])) for r in rows[i + 1:i + 1 + n]]


def best_reachable(prev, o, pieces):
    cur_arg = o.argmax(-1)
    pb = np.vstack([np.zeros((E.HIDDEN, 10), np.int64), prev])
    best, best_s = None, -1e9
    for p in pieces:
        for nb in E.placements(pb, p):
            cb = E.clear_lines(nb)
            cb = np.where(cb == E.UNKNOWN, 0, cb)
            if cb[:E.HIDDEN].any():
                continue
            vis = cb[E.HIDDEN:]
            for r in range(0, 13):
                if r and vis[:r].any():
                    break
                cand = np.vstack([vis[r:], cur_arg[20 - r:]]) if r else vis
                if r and not all(((cand[20 - k] == G).sum() == 9 and (cand[20 - k] == 0).sum() == 1) for k in range(1, r + 1)):
                    continue
                sc = np.take_along_axis(o, cand[..., None], 2).sum()
                if sc > best_s:
                    best, best_s = cand, sc
    return best, best_s


def read_pix(model, board_logits, qs, wins, pix):
    X, A, Hd, PX = [], [], [], []
    for f0, f1, frames in wins:
        sel = E.pick(frames)
        X.append(board_logits[sel].reshape(E.K, 200, 9)); PX.append(pix[sel])
        prev, here = qs[max(f0 - 1, 0)], qs[f0]
        a = np.zeros(7, np.float32); h = np.zeros(7, np.float32)
        if prev[1] in E.PIECES: a[E.PIECES.index(prev[1])] = 1
        if here[0] in E.PIECES: h[E.PIECES.index(here[0])] = 1
        A.append(a); Hd.append(h)
    with torch.no_grad():
        out = model(torch.from_numpy(np.stack(X)).float().to(DEVX), torch.from_numpy(np.stack(A)).to(DEVX),
                    torch.from_numpy(np.stack(Hd)).to(DEVX), torch.zeros(len(X), 1, device=DEVX),
                    torch.from_numpy(np.stack(PX)).to(DEVX))
        return torch.log_softmax(out, 1).permute(0, 2, 3, 1).cpu().numpy()


def main():
    if os.environ.get('BATCH'):
        load_later(os.environ['BATCH'])
        print('later table', len(LATER))
    if os.environ.get('PIX'):
        from train_pixel import PixelPhaseReader
        model = PixelPhaseReader().cuda()
    else:
        model = PhaseReader().cuda()
    dev = os.environ.get('DEV', 'cuda')
    model = model.to(dev)
    model.load_state_dict(torch.load(sys.argv[1], map_location=dev)); model.eval()
    rows = []
    results_json = []
    for path in sorted(glob.glob(os.path.join(sys.argv[2], '*.npz'))):
        d = np.load(path)
        times, queue, board, t = d['times'], d['queue'].astype(np.float32), d['board'].astype(np.float32), float(d['t'])
        changes, qs = E.segment(queue)
        after = [f for f in changes if times[f] > t + 1e-6]
        if after:
            end = after[0] + 2
            times, queue, board = times[:end], queue[:end], board[:end]
        changes, qs = E.segment(queue)
        wins = E.windows(times, changes)
        last = max((i for i, w in enumerate(wins) if times[w[0]] <= t + 1e-6), default=None)
        if last is None:
            continue
        wins = wins[:last + 1]
        if os.environ.get('PIX'):
            obs = read_pix(model, board, qs, wins[-2:], d['pix'][:len(times)])
        else:
            obs = E.read_phases(model, board, qs, wins[-2:], dev)
        laters = LATER.get((int(d['side']), round(float(d['phase_start']), 2))) or [str(x) for x in d['later']]
        tb0 = board_of(str(d['truth']))
        ok_list = [tb0]
        raw = obs[-1].argmax(-1)
        cons, _ = constrain(obs[-1])
        is_ok = lambda b: matches(b, tb0, laters)
        reach = False
        fixed = None
        if len(obs) == 2:
            prevb, _ = constrain(obs[0])
            f0, f1, _ = wins[-2]
            prev_q, here_q = qs[max(f0 - 1, 0)], qs[f0]
            cand = {prev_q[1], here_q[0] if here_q[0] != '_' else here_q[1], qs[f1 - 1][0]}
            reach = reachable(prevb, cons, [p for p in cand if p in E.SHAPES])
            if not reach:
                fixed, _ = best_reachable(prevb, obs[-1], [p for p in cand if p in E.SHAPES])
        f0b, f1b, _ = wins[-1]
        edge = min(t - times[f0b], (times[f1b] - t) if f1b < len(times) else 9)
        srt = np.sort(obs[-1], -1)
        margin = float((srt[..., -1] - srt[..., -2]).min())
        if reach and not is_ok(cons):
            tb = ok_list[0]
            print(f'--- {os.path.basename(path)} {d["kind"]} t={t:.2f} phase {times[wins[-1][0]]:.2f} vs {float(d["phase_start"]):.2f} '
                  f'margin {float((np.sort(obs[-1], -1)[..., -1] - np.sort(obs[-1], -1)[..., -2]).min()):.1f}')
            for r in range(20):
                a = ''.join(E.BOARD_LAB[v] for v in cons[r]); b = ''.join(E.BOARD_LAB[v] for v in tb[r])
                if a != b: print(f'  {r:2d} est {a}  truth {b}')
        f0b, f1b, _ = wins[-1]
        results_json.append(dict(file=os.path.basename(path), board=''.join(E.BOARD_LAB[v] for v in cons.reshape(-1)),
                                 reach=bool(reach), margin=margin, edge=float(edge), ok=bool(is_ok(cons))))
        rows.append(dict(kind=str(d['kind']), raw=is_ok(raw), cons=is_ok(cons), reach=reach, margin=margin, edge=edge,
                         fixed=None if fixed is None else is_ok(fixed),
                         changed=bool((raw != cons).any()),
                         phase_ok=abs(times[wins[-1][0]] - float(d['phase_start'])) < 0.1))
    if os.environ.get('OUTJSON'):
        import json
        json.dump(results_json, open(os.environ['OUTJSON'], 'w'))
    n = len(rows)
    print('n', n, 'raw ok', sum(r['raw'] for r in rows), 'constrained ok', sum(r['cons'] for r in rows),
          'changed by rules', sum(r['changed'] for r in rows))
    for k in ('random', 'clear-end'):
        s = [r for r in rows if r['kind'] == k]
        print(f'  {k}: raw {sum(r["raw"] for r in s)}/{len(s)} constrained {sum(r["cons"] for r in s)}/{len(s)}')
    sel = [r for r in rows if r['reach']]
    print('reachable from previous move:', len(sel), 'wrong', sum(not r['cons'] for r in sel))
    bad = [r for r in rows if not r['cons']]
    print('wrong: phase-start off', sum(not r['phase_ok'] for r in bad), 'of', len(bad))
    nr = [r for r in rows if not r['reach']]
    print('not reachable:', len(nr), 'reader ok', sum(r['cons'] for r in nr),
          'best-reachable ok', sum(bool(r['fixed']) for r in nr))
    for e in (0.05, 0.1, 0.15):
        a = [r for r in sel if r['edge'] >= e]
        print(f'  reach & >= {e}s from a move boundary: {len(a)} wrong {sum(not r["cons"] for r in a)}')
    for th in (0, 1, 2, 3, 4, 6):
        a = [r for r in sel if r['margin'] >= th]
        print(f'  reach & min-cell-margin>={th}: {len(a)} wrong {sum(not r["cons"] for r in a)}')


if __name__ == '__main__':
    main()
