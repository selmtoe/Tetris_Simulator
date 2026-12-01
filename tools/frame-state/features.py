"""フレーム状態モデルの特徴量（エンジン recovery.cpp の frameStateFeatures と同じ計算）。

入力 X（build_dataset.py）: 埋まり 200, 白 200, 前の区間の盤面 200, 時刻など 4。
出力 164 個:
- 行ごと (20 行 × 5): 埋まり数, 白の数, 前の盤面の数, 新しく増えたマス, 消えたマス（各 /10）
- 行ごと (20 行 × 2): 揃った行か, 揃った白い行（光）か
- 全体 10: 埋まり計/200, 前計/200, 増え計/20, 消え計/20, 揃った行数/4, 光る行数/4,
  一番上の行（埋まり, 前, 増え, 消え。無いときは 20）/20
- 列ごとの高さの差 10（今 − 前, /20）
- 時刻 4: 区間内の位置, 区間の始まりからの秒（最大 2）, 区間の長さ（最大 3）, エフェクト率
"""
import numpy as np

COUNT = 164


def features(X: np.ndarray) -> np.ndarray:
    occ = X[:, :200].reshape(-1, 20, 10)
    g = X[:, 200:400].reshape(-1, 20, 10)
    prev = X[:, 400:600].reshape(-1, 20, 10)
    new = occ * (1 - prev)
    lost = prev * (1 - occ)
    rows = [occ.sum(2) / 10, g.sum(2) / 10, prev.sum(2) / 10, new.sum(2) / 10, lost.sum(2) / 10]
    full = (occ.sum(2) == 10).astype(np.float32)
    flash = full * (g.sum(2) >= 7)

    def top(a):
        any_ = a.sum(2) > 0
        return np.where(any_.any(1), any_.argmax(1), 20) / 20

    glob = np.stack([occ.sum((1, 2)) / 200, prev.sum((1, 2)) / 200, new.sum((1, 2)) / 20, lost.sum((1, 2)) / 20,
                     full.sum(1) / 4, flash.sum(1) / 4, top(occ), top(prev), top(new), top(lost)], 1)

    def heights(a):
        any_ = a > 0
        return (20 - np.where(any_.any(1), any_.argmax(1), 20)) / 20

    hc = heights(occ) - heights(prev)
    out = np.concatenate(rows + [full, flash, glob, hc, X[:, 600:604]], 1).astype(np.float32)
    assert out.shape[1] == COUNT
    return out
