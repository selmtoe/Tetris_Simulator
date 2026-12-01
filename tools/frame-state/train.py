"""フレーム状態モデル（置く前 / 置いた後 / その他）を学習して ONNX に書き出す。

usage: py -3.11 tools/frame-state/train.py <data.npz> <out-dir> [epochs]
- 試合単位で 1/8 を検証に回す（同じ試合のフレームが学習と検証にまたがらない）。
- 出力: <out-dir>/frame_state.onnx（入力 x [N, F] float、出力 p [N, 3] 確率）と report.json。
"""
from __future__ import annotations

import json
import os
import sys
import zlib
from pathlib import Path

import numpy as np
import torch
from torch import nn


def main():
    data, out = Path(sys.argv[1]), Path(sys.argv[2])
    epochs = int(sys.argv[3]) if len(sys.argv) > 3 else 12
    out.mkdir(parents=True, exist_ok=True)
    d = np.load(data)
    X, Y, G = d['X'], d['Y'], d['G']
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from features import features
    X = features(X)
    val = np.array([zlib.crc32(str(g).encode()) % 8 == 0 for g in G])
    if val.sum() == 0 or val.all():   # 試合が少ないとき（動作確認用）
        val = np.arange(len(Y)) % 8 == 0
    dev = 'cuda' if os.environ.get('FS_GPU') == '1' and torch.cuda.is_available() else 'cpu'   # GPU は解析と同時に使わない
    xt, yt = torch.tensor(X[~val]), torch.tensor(Y[~val])
    xv, yv = torch.tensor(X[val]).to(dev), torch.tensor(Y[val]).to(dev)
    counts = np.bincount(Y[~val], minlength=3).astype(np.float32)
    weight = torch.tensor((counts.sum() / (3 * np.maximum(counts, 1))) ** 0.5).to(dev)
    model = nn.Sequential(nn.Linear(X.shape[1], 128), nn.ReLU(), nn.Dropout(0.1),
                          nn.Linear(128, 64), nn.ReLU(), nn.Linear(64, 3)).to(dev)
    best = (-1.0, None, None)
    opt = torch.optim.AdamW(model.parameters(), lr=2e-3, weight_decay=1e-4)
    loss_fn = nn.CrossEntropyLoss(weight=weight)
    n = len(xt)
    for epoch in range(epochs):
        model.train()
        perm = torch.randperm(n)
        total = 0.0
        for i in range(0, n, 1024):
            idx = perm[i:i + 1024]
            xb, yb = xt[idx].to(dev), yt[idx].to(dev)
            loss = loss_fn(model(xb), yb)
            opt.zero_grad()
            loss.backward()
            opt.step()
            total += float(loss) * len(idx)
        model.eval()
        with torch.no_grad():
            pred = torch.cat([model(xv[i:i + 8192]).argmax(1) for i in range(0, len(xv), 8192)])
        conf = np.zeros((3, 3), int)
        for a, b in zip(yv.cpu().numpy(), pred.cpu().numpy()):
            conf[a, b] += 1
        acc = conf.trace() / max(conf.sum(), 1)
        precision_pre = conf[0, 0] / max(conf[:, 0].sum(), 1)
        print(f'epoch {epoch} loss {total / n:.4f} val acc {acc:.4f} pre-precision {precision_pre:.4f} recall',
              [round(conf[c, c] / max(conf[c].sum(), 1), 3) for c in range(3)], flush=True)
        if acc > best[0]:
            best = (acc, {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}, conf.copy())
    acc, state, conf = best
    model.load_state_dict(state)
    print('best val acc', round(acc, 4))
    model.eval().cpu()
    wrapped = nn.Sequential(model, nn.Softmax(dim=1))
    torch.onnx.export(wrapped, torch.zeros(1, X.shape[1]), str(out / 'frame_state.onnx'),
                      input_names=['x'], output_names=['p'], dynamic_axes={'x': {0: 'n'}, 'p': {0: 'n'}},
                      opset_version=17, dynamo=False)
    # エンジン用の素の重み（magic TRFSTAT1, u32 入力/中間1/中間2/出力, 各層 W(行=出力) と b）
    layers = [m for m in model if isinstance(m, nn.Linear)]
    with open(out / 'frame_state.bin', 'wb') as f:
        f.write(b'TRFSTAT1')
        f.write(np.array([layers[0].in_features, layers[0].out_features, layers[1].out_features,
                          layers[2].out_features], np.uint32).tobytes())
        for layer in layers:
            f.write(layer.weight.detach().numpy().astype(np.float32).tobytes())
            f.write(layer.bias.detach().numpy().astype(np.float32).tobytes())
    (out / 'report.json').write_text(json.dumps({
        'data': str(data), 'samples': int(len(Y)), 'train': int(n), 'val': int(val.sum()),
        'features': int(X.shape[1]), 'classes': ['pre', 'post', 'other'],
        'confusion_val': conf.tolist(), 'val_acc': float(acc)}, indent=1), encoding='utf-8')
    print('saved', out / 'frame_state.onnx')


if __name__ == '__main__':
    main()
