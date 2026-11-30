"""学習した操作モデルを ONNX にする（エンジンから使う）。既存のファイルは上書きしない。

usage: py -3.11 export_events.py <model.pt> <out.onnx>
入力: obs int64 (1,T,7)、flag float (1,T,7)、dt float (1,T)。出力: prob float (1,T,2) = sigmoid（置いた, HOLD）。
"""
import sys
from pathlib import Path
import numpy as np
import torch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from train_events import EventNet  # noqa: E402


class Wrap(torch.nn.Module):
    def __init__(self, net):
        super().__init__()
        self.net = net

    def forward(self, obs, flag, dt):
        return torch.sigmoid(self.net(obs, flag, dt))


def main():
    src, dst = sys.argv[1], Path(sys.argv[2])
    if dst.exists():
        raise SystemExit(f'already exists (not overwriting): {dst}')
    ck = torch.load(src, map_location='cpu')
    net = EventNet(); net.load_state_dict(ck['model']); net.eval()
    m = Wrap(net).eval()
    T = 300
    obs = torch.randint(0, 8, (1, T, 7), dtype=torch.int64); obs[:, :, 0] = 0
    flag = torch.zeros(1, T, 7); dt = torch.full((1, T), 10.0)
    torch.onnx.export(m, (obs, flag, dt), str(dst), input_names=['obs', 'flag', 'dt'], output_names=['prob'],
                      dynamic_axes={'obs': {1: 'T'}, 'flag': {1: 'T'}, 'dt': {1: 'T'}, 'prob': {1: 'T'}},
                      opset_version=17, dynamo=False)
    import onnxruntime as ort
    s = ort.InferenceSession(str(dst), providers=['CPUExecutionProvider'])
    for T2 in (50, 3000):
        o = torch.randint(0, 8, (1, T2, 7)); o[:, :, 0] = 0
        f = torch.zeros(1, T2, 7); d = torch.full((1, T2), 10.0)
        a = m(o, f, d).detach().numpy(); b = s.run(None, {'obs': o.numpy(), 'flag': f.numpy(), 'dt': d.numpy()})[0]
        print('T', T2, 'max diff', float(np.abs(a - b).max()))
    print('saved', dst)


if __name__ == '__main__':
    main()
