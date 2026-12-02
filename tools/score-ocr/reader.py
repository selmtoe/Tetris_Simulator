"""PPT の点数表示（盤面の下の 8 桁）を読む。640x360 にそろえたフレームから。読めなければ None。"""
import cv2
import numpy as np
from pathlib import Path

T = np.load(Path(__file__).with_name('templates.npy')).reshape(10, -1)
X0 = {'p1': 100, 'p2': 415}
MAX_DIST = 0.06


def read_score(frame, side):
    if frame.shape[1] != 640:
        frame = cv2.resize(frame, (640, 360))
    g = cv2.cvtColor(frame[296:316, X0[side]:X0[side] + 132], cv2.COLOR_BGR2GRAY).astype(np.float32) / 255
    value = 0
    for k in range(8):
        cell = g[:, 7 + 14 * k:7 + 14 * k + 14].reshape(-1)
        d = ((T - cell) ** 2).mean(1)
        if d.min() > MAX_DIST:
            return None
        value = value * 10 + int(d.argmin())
    return value
