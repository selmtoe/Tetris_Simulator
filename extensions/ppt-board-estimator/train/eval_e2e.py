"""通しの評価: 区間読み取りモデル + 整合性チェック（estimator4）を、学習に使っていない動画の時刻で試す。
拡張機能と同じく、t の手の終わり（次の NEXT 変化 + 確定用1フレーム）まで、無ければ t+1.6 秒まで見る。
usage: py -3.11 eval_e2e.py <reader.pt> <e2e dir> [show]"""
import glob, os, sys
from collections import Counter, defaultdict
import numpy as np
import torch
import estimator4 as E
from train_reader import PhaseReader



def board_of(text):
    return np.array([[E.B_INDEX.get(c, 1) for c in r] for r in text.split('/')])


def accepted(truth, laters):
    out = [truth]
    g0 = E.garbage_rows(truth)
    for l in laters:
        nb = board_of(l)
        g1 = E.garbage_rows(nb)
        # 後の盤面では、その後のせり上がりがさらに下に入っている。先に入った分ほど上にあるので、
        # 新しく増えたゴミ段の上から r 段を、この時点で入っていたせり上がりの候補にする
        top = 20 - (g1 - g0)
        for r in range(1, g1 - g0 + 1):
            out.append(E.rise(truth, [int(np.argmax(nb[k] == 0)) for k in range(top, top + r)]))
    return out



def matches(est, truth, laters):
    """est が正解そのもの、または「正解 + 下から r 段のせり上がり」で、その r 段が10手先までの正解に
    同じ順で現れるなら正解とする（正解のせり上がりは画面より遅れ、途中で消されることもある）。"""
    if (est == truth).all():
        return True
    is_g = lambda row: (row == E.B_INDEX['G']).sum() == 9 and (row == 0).sum() == 1
    later_rows = [[''.join(map(str, r)) for r in board_of(l)] for l in laters]
    for r in range(1, 13):
        if not (est[:20 - r] == truth[r:]).all() or not all(is_g(est[k]) for k in range(20 - r, 20)):
            continue
        # 一番上の段が画面の上（見えない段）へ押し出されるのはあり得る（PPT の盤面は見える20段より上にもある）
        block = [''.join(map(str, est[k])) for k in range(20 - r, 20)]
        for lr in later_rows:
            if any(lr[s:s + r] == block for s in range(0, 21 - r)):
                return True
    return False


def main():
    model = PhaseReader().cuda()
    model.load_state_dict(torch.load(sys.argv[1]))
    model.eval()
    DIR = sys.argv[2]
    SHOW = int(sys.argv[3]) if len(sys.argv) > 3 else 0
    stats = defaultdict(Counter)
    rows = []
    shown = 0
    for path in sorted(glob.glob(os.path.join(DIR, '*.npz'))):
        d = np.load(path)
        times, queue, board, t = d['times'], d['queue'].astype(np.float32), d['board'].astype(np.float32), float(d['t'])
        changes, _ = E.segment(queue)
        after = [f for f in changes if times[f] > t + 1e-6]
        if after:
            end = after[0] + 2
            times, queue, board = times[:end], queue[:end], board[:end]
        kind = str(d['kind'])
        ok_list = accepted(board_of(str(d['truth'])), [str(x) for x in d['later']])
        res = E.estimate(model, times, queue, board, t)
        st = stats[kind]
        st['n'] += 1
        if res is None:
            st['none'] += 1
            continue
        ok = any((res['board'] == b).all() for b in ok_list)
        rok = any((res['reader'] == b).all() for b in ok_list)
        wrong = min(int((res['board'] != b).sum()) for b in ok_list)
        st['ok'] += ok; st['reader_ok'] += rok; st['agree'] += res['agree']
        st['phase_ok'] += abs(res['phase_start'] - float(d['phase_start'])) < 0.1
        rows.append((res['confidence'], res['agree'], ok, kind, wrong))
        if not ok and shown < SHOW:
            shown += 1
            print(f'--- {os.path.basename(path)} {kind} t={t:.2f} conf={res["confidence"]:.1f} agree={res["agree"]} '
                  f'phase {res["phase_start"]:.2f} vs {float(d["phase_start"]):.2f} wrong cells {wrong}')
            tb = ok_list[0]
            for r in range(20):
                a = ''.join(E.BOARD_LAB[v] for v in res['board'][r]); b = ''.join(E.BOARD_LAB[v] for v in tb[r])
                if a != b or r >= 16:
                    print(f'  {r:2d} est {a}  truth {b}')
    for kind, st in stats.items():
        n = st['n']
        print(f'{kind:10s} n={n} chain {st["ok"]}/{n} reader-only {st["reader_ok"]}/{n} agree {st["agree"]} '
              f'phase-start ok {st["phase_ok"]} none {st["none"]}')
    print('threshold  (agree & conf>=th): covered / wrong      (conf>=th only): covered / wrong')
    for th in (0, 1, 2, 4, 6, 8, 10, 15, 20, 30):
        a = [r for r in rows if r[1] and r[0] >= th]
        b = [r for r in rows if r[0] >= th]
        print(f'{th:4d}   {len(a):4d} / {sum(not r[2] for r in a):3d}        {len(b):4d} / {sum(not r[2] for r in b):3d}')


if __name__ == '__main__':
    main()
