"""tetris.onnx（盤面のマス分類 CNN）の PyTorch 版。重みは ONNX からそのまま読む（GPU で大量に回すため）。"""
import onnx
import onnx.numpy_helper as nh
import torch
import torch.nn as nn

MODEL = r'C:/Users/hirom/Documents/tetris ai/tools/video-recovery-runtime/models/tetris.onnx'


class BoardCNN(nn.Module):
    def __init__(self):
        super().__init__()
        chans = [(3, 24, 1), (24, 32, 2), (32, 48, 2), (48, 72, 2), (72, 96, 1)]
        self.convs = nn.ModuleList(nn.Conv2d(i, o, 3, s, 1) for i, o, s in chans)
        self.fc = nn.Linear(96, 9)

    def forward(self, x):
        for conv in self.convs:
            x = nn.functional.silu(conv(x))
        return self.fc(x.mean(dim=(2, 3)))


def load(device='cuda'):
    m = onnx.load(MODEL)
    init = {i.name: torch.from_numpy(nh.to_array(i).copy()) for i in m.graph.initializer}
    net = BoardCNN()
    convs = [n for n in m.graph.node if n.op_type == 'Conv']
    for conv, node in zip(net.convs, convs):
        conv.weight.data = init[node.input[1]]
        conv.bias.data = init[node.input[2]]
    net.fc.weight.data = init['classifier.2.weight']
    net.fc.bias.data = init['classifier.2.bias']
    return net.to(device).eval()


if __name__ == '__main__':
    import numpy as np
    import onnxruntime as ort
    x = np.random.rand(16, 3, 32, 32).astype(np.float32)
    ref = ort.InferenceSession(MODEL, providers=['CPUExecutionProvider']).run(None, {'cells': x})[0]
    net = load('cpu')
    out = net(torch.from_numpy(x)).detach().numpy()
    print('max abs diff', np.abs(out - ref).max())
