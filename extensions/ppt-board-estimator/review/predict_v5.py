"""区間読み取りモデル v5 で dataset-phase の各手の盤面を推定し、<動画ID>.v5.npz に保存する（CPU だけで動く）。

usage: py -3.11 predict_v5.py [--data <dataset-phase>] [--model <reader_v5.pt>] [--threads 6] [動画ID...]

保存するもの（元の npz は読むだけ）:
  pred  (N,200) uint8    v5 の推定（'_GSZLJOIT' の 0..8）
  conf  (N,200) float16  各マスの確率の最大値
  ptrue (N,200) float16  npz の正解 truth のクラスの確率
  clean (N,200) uint8    学習で実際に使う正解（train_reader.clean_labels: 後の手のせり上がりを前倒しした truth）
  ptrue_clean (N,200) float16  clean のクラスの確率
1本ずつ書き、既に <動画ID>.v5.npz（clean 入り）がある動画は飛ばす（途中で止めても続きから）。
入力は学習と同じ（train_reader.batch と同じ前処理、6コマ全部なので pos は BASE_POS）。
X は train_reader.XStore が作った <動画ID>.X.npy があればそれを mmap で読む（無ければ npz から読む）。
"""
import argparse
import os
import sys
import time
from pathlib import Path

import numpy as np
import torch

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent / 'train'))
from train_reader_v4 import PhaseReaderT, BASE_POS  # noqa: E402
from train_reader import clean_labels  # noqa: E402

BS = 256


def onehot(a):
    return torch.from_numpy(np.eye(8, dtype=np.float32)[np.where(a < 0, 7, a)][:, :7])


def run(net, path, out):
    with np.load(path) as d:
        truth = d['truth']
        laters = d['laters']
        active, hold, short = d['active'], d['hold'], d['short']
        cache = path[:-4] + '.X.npy'
        X = np.load(cache, mmap_mode='r') if os.path.exists(cache) else d['X']
    n = len(truth)
    if X.shape[0] != n:
        raise SystemExit(f'{path}: X.npy has {X.shape[0]} rows, truth {n}')
    clean = clean_labels(X, truth, laters)[0]
    a, h = onehot(active), onehot(hold)
    s = torch.from_numpy(short.astype(np.float32)[:, None])
    pred = np.empty((n, 200), np.uint8)
    conf = np.empty((n, 200), np.float16)
    ptrue = np.empty((n, 200), np.float16)
    pclean = np.empty((n, 200), np.float16)
    t = torch.from_numpy(truth.astype(np.int64))
    tc = torch.from_numpy(clean.astype(np.int64))
    t0 = time.time()
    with torch.inference_mode():
        for i in range(0, n, BS):
            j = min(n, i + BS)
            x = torch.from_numpy(np.array(X[i:j])).float()
            pos = BASE_POS.repeat(j - i, 1)
            p = torch.softmax(net(x, a[i:j], h[i:j], s[i:j], pos), 1).reshape(j - i, 9, 200)
            c, k = p.max(1)
            pred[i:j] = k.numpy()
            conf[i:j] = c.numpy()
            ptrue[i:j] = p.gather(1, t[i:j].unsqueeze(1)).squeeze(1).numpy()
            pclean[i:j] = p.gather(1, tc[i:j].unsqueeze(1)).squeeze(1).numpy()
    tmp = out[:-4] + '.tmp.npz'
    np.savez_compressed(tmp, pred=pred, conf=conf, ptrue=ptrue, clean=clean, ptrue_clean=pclean)
    os.replace(tmp, out)
    exact, exact_c = (pred == truth).all(1).mean(), (pred == clean).all(1).mean()
    print(f'{os.path.basename(path)}: {n} moves {time.time() - t0:.0f}s  board exact vs truth {exact:.4f} '
          f'vs clean {exact_c:.4f}', flush=True)


def has_clean(path):
    with np.load(path) as d:
        return 'clean' in d.files


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('videos', nargs='*')
    ap.add_argument('--data', default=str(ROOT / 'dataset-phase'))
    ap.add_argument('--model', default=str(ROOT / 'models-reader' / 'reader_v5.pt'))
    ap.add_argument('--threads', type=int, default=6)
    a = ap.parse_args()
    torch.set_num_threads(a.threads)
    net = PhaseReaderT()
    net.load_state_dict(torch.load(a.model, map_location='cpu'))
    net.eval()
    vids = a.videos or sorted(f[:-4] for f in os.listdir(a.data)
                              if f.endswith('.npz') and not f.endswith('.v5.npz') and '.' not in f[:-4])
    for v in vids:
        out = os.path.join(a.data, v + '.v5.npz')
        if os.path.exists(out) and has_clean(out):
            print(f'{v}: skip (exists)', flush=True)
            continue
        run(net, os.path.join(a.data, v + '.npz'), out)


if __name__ == '__main__':
    main()
