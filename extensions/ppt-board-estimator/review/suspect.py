"""v5 の推定（<動画ID>.v5.npz、predict_v5.py が作る）から「正解が間違っている可能性」の点数を手ごとに作る。

    py -3.11 suspect.py [--data <dataset-phase>] [--th 40]     # 全動画の怪しい手の数と割合を表にする

点数 score（高いほど怪しい、TH=40 以上を「怪しい手」）:
  nll   = Σ_マス min(7, -log p_v5(正解の色))      正解に対する v5 の対数尤度の合計（の符号反転、1マス最大 7）
  g     = v5 の下のゴミ段数 - 正解の下のゴミ段数（ゴミ段 = G が 8 マス以上の段、一番下から数える）
  score = nll + 30 * min(max(g,0), 3) - 30 * min(max(-g,0), 3)
- g > 0（v5 のほうがゴミ段が多い = 画面に出ているせり上がりが正解に無い）は 1vn5jQGzTHY で見比べた限り全部正解の誤り → 加点。
- g < 0（v5 のほうがゴミ段が少ない）は消去の光の中で v5 が段を読み違えた手が多い → 減点。
- マスが数個だけ食い違う手（TETRIS の文字・消去の光の下など）は v5 の読み違いも多く、点が低くなるよう nll だけで測る。
同じ点を 2 つの正解で出す: npz の truth（raw）と、学習で実際に使う clean（train_reader.clean_labels: 後の手の
せり上がりを前倒し）。truth では怪しいが clean では怪しくない手は「学習時に自動で直る」、clean でも怪しい手は「要確認」。
同じ試合・同じ側で続けて要確認の手はひとまとまり（run）にする。
"""
import argparse
import os

import numpy as np

TH = 40.0           # これ以上を「怪しい手」とする
CONF = 0.9


def garbage_rows(b):
    """(M,200) → 一番下から続く「G が 8 マス以上の段」の数 (M,)"""
    g = (b.reshape(-1, 20, 10) == 1).sum(2) >= 8          # (M,20)
    rev = g[:, ::-1]
    return np.where(rev.all(1), 20, np.argmin(rev, 1))


def score(truth, pred, conf, ptrue, th=TH):
    """1つの正解（truth か clean）に対する手ごとの点数。戻り値 dict（各 (N,)）:
    score, nll, mis（v5 と違うマス数）, hc（そのうち conf > 0.9）, rise, sink, suspicious"""
    truth = np.asarray(truth)
    mis = pred != truth
    p = np.clip(ptrue.astype(np.float32), 1e-6, 1)
    nll = np.minimum(-np.log(p), 7).sum(1)
    hc = (mis & (conf.astype(np.float32) > CONF)).sum(1)
    g = garbage_rows(pred) - garbage_rows(truth)
    rise, sink = np.maximum(0, g), np.maximum(0, -g)
    sc = nll + 30 * np.minimum(rise, 3) - 30 * np.minimum(sink, 3)
    return dict(score=sc, nll=nll, mis=mis.sum(1), hc=hc, rise=rise, sink=sink, suspicious=sc >= th)


def runs(flag, side, match):
    """同じ試合・同じ側で続けて flag の手をまとめる。run（run の最初の手の番号、flag でない手は -1）, runLen"""
    n = len(flag)
    run = np.full(n, -1)
    for i in range(n):
        if flag[i]:
            same = i > 0 and flag[i - 1] and side[i] == side[i - 1] and match[i] == match[i - 1]
            run[i] = run[i - 1] if same else i
    runlen = np.zeros(n, int)
    starts, counts = np.unique(run[run >= 0], return_counts=True)
    for st, c in zip(starts, counts):
        runlen[run == st] = c
    return run, runlen


def analyze(truth, side, match, v5, th=TH):
    """npz の正解 truth と v5.npz の中身から、手ごとの点数と並び順を作る。
    raw   = truth に対する点数（suspicious = 怪しい手）
    clean = 学習で使う正解（clean_labels 後）に対する点数
    need  = clean でも怪しい手（学習データに誤りとして残る候補）
    auto  = truth では怪しいが clean では怪しくない手（後の手のせり上がりの前倒しで学習時に自動で直る）
    並び順: need の run（run の最大点の高い順、run の中は手の順）→ auto（点の高い順）→ 残り（点の高い順）"""
    pred, conf = v5['pred'], v5['conf']
    raw = score(truth, pred, conf, v5['ptrue'], th)
    cl = score(v5['clean'], pred, conf, v5['ptrue_clean'], th) if 'clean' in v5 else raw
    need = cl['suspicious']
    auto = raw['suspicious'] & ~need
    run, runlen = runs(need, side, match)
    n = len(truth)
    sc = np.where(need, cl['score'], raw['score'])
    runmax = sc.copy()
    for st in np.unique(run[run >= 0]):
        m = run == st
        runmax[m] = sc[m].max()
    tier = np.where(need, 0, np.where(auto, 1, 2))
    key = np.where(run >= 0, run, np.arange(n))
    order = np.lexsort((np.arange(n), key, -runmax, tier))
    return dict(score=raw['score'], scoreClean=cl['score'], mis=raw['mis'], misClean=cl['mis'], hc=raw['hc'],
                rise=raw['rise'], riseClean=cl['rise'], sink=raw['sink'], sinkClean=cl['sink'], suspicious=raw['suspicious'], need=need, auto=auto,
                run=run, runLen=runlen, order=order)


def load_v5(npz_path):
    p = npz_path[:-4] + '.v5.npz'
    if not os.path.exists(p):
        return None
    with np.load(p) as d:
        return {k: d[k] for k in d.files}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--data', default=os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)),
                                                                     '..', '..', '..', 'dataset-phase')))
    ap.add_argument('--th', type=float, default=TH)
    a = ap.parse_args()
    tot = np.zeros(6, int)
    print(f'{"動画":14s} {"手":>6s} {"怪しい":>6s} {"割合":>6s} {"段ずれ":>6s} {"自動で直る":>8s} {"残る":>6s} {"割合":>6s} {"run":>5s}')
    for name in sorted(os.listdir(a.data)):
        if not name.endswith('.npz') or '.' in name[:-4]:
            continue
        path = os.path.join(a.data, name)
        v = load_v5(path)
        if v is None:
            continue
        with np.load(path) as d:
            truth, side, match = d['truth'], d['side'], d['match']
        s = analyze(truth, side, match, v, a.th)
        n, k = len(truth), int(s['suspicious'].sum())
        rz = int((s['suspicious'] & (s['rise'] > 0)).sum())
        au, nd = int(s['auto'].sum()), int(s['need'].sum())
        nr = len(np.unique(s['run'][s['run'] >= 0]))
        tot += [n, k, rz, au, nd, nr]
        print(f'{name[:-4]:14s} {n:6d} {k:6d} {100 * k / n:5.1f}% {rz:6d} {au:8d} {nd:6d} {100 * nd / n:5.1f}% {nr:5d}')
    n, k, rz, au, nd, nr = tot
    print(f'{"合計":14s} {n:6d} {k:6d} {100 * k / max(1, n):5.1f}% {rz:6d} {au:8d} {nd:6d} {100 * nd / max(1, n):5.1f}% {nr:5d}')


if __name__ == '__main__':
    main()
