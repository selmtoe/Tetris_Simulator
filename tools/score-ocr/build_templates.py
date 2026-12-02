"""点数表示（8 桁）の数字テンプレートを作る。scratch/score-ocr/collect.py と split.py のクラスタから。
クラスタ番号 → 数字の対応は、クラスタの画像を目で見て決めた（2026-12-03）。"""
import numpy as np
X = np.load('scratch/score-ocr/digits.npy'); lab = np.load('scratch/score-ocr/kmeans_lab.npy'); s9 = np.load('scratch/score-ocr/split9.npy')
mapping = {0: 0, 3: 0, 14: 0, 4: 3, 5: 1, 6: 4, 10: 9, 11: 2, 12: 7, 15: 8}
digit = np.full(len(X), -1)
for k, d in mapping.items():
    digit[lab == k] = d
idx9 = np.where(lab == 9)[0]
digit[idx9[s9 == 0]] = 6
digit[idx9[s9 == 1]] = 5
T = np.stack([X[digit == d].mean(0) for d in range(10)])
np.save('tools/score-ocr/templates.npy', T.astype(np.float32))
# 数字ごとのテンプレートとの距離の分布（数字でない画像を外す閾値を決める）
flat = X.reshape(len(X), -1); Tf = T.reshape(10, -1)
dist = ((flat[:, None, :] - Tf[None]) ** 2).mean(-1)
best = dist.min(1)
print('digit samples', (digit >= 0).sum(), 'max dist of digits', np.percentile(best[digit >= 0], [50, 99, 100]).round(4),
      'non-digit dist', np.percentile(best[digit < 0], [0, 1, 50]).round(4))
print('agree with labels', (dist.argmin(1)[digit >= 0] == digit[digit >= 0]).mean())
