"""区間読み取りモデル v4（pos 入力つき）を ONNX に書き出す（既存のファイルは上書きしない）。
usage: py -3.11 export_reader_v4.py <reader_v4.pt> <out.onnx>"""
import os, sys
import numpy as np
import torch
from train_reader_v4 import PhaseReaderT

src, out = sys.argv[1], sys.argv[2]
if os.path.exists(out):
    sys.exit(f'already exists: {out}')
net = PhaseReaderT()
net.load_state_dict(torch.load(src, map_location='cpu'))
net.eval()
x = (torch.randn(3, 6, 200, 9), torch.eye(7)[[0, 3, 5]], torch.eye(7)[[1, 2, 6]], torch.zeros(3, 1), torch.rand(3, 6))
names = ['logits', 'active', 'hold', 'short', 'pos']
torch.onnx.export(net, x, out, input_names=names, output_names=['board'],
                  dynamic_axes={k: {0: 'n'} for k in names + ['board']}, opset_version=17, dynamo=False)
import onnxruntime as ort
s = ort.InferenceSession(out, providers=['CPUExecutionProvider'])
got = s.run(None, {k: v.numpy() for k, v in zip(names, x)})[0]
with torch.no_grad():
    ref = net(*x).numpy()
print('saved', out, os.path.getsize(out), 'bytes; max diff', float(np.abs(got - ref).max()))
