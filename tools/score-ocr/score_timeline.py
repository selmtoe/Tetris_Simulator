"""動画の点数表示（両プレイヤー）を時刻ごとに読んで JSON に書く。エンジンの点数の証拠（TR_SCORE_TIMELINE）用。

usage: py -3.11 tools/score-ocr/score_timeline.py <video> <out.json> [start_seconds end_seconds] [--step N]
- 動画の秒（絶対時刻）で記録する。読めないフレーム（演出が重なる等）は -1。
- --step: N フレームごとに読む（既定 1 = 全フレーム）。
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import cv2

sys.path.insert(0, str(Path(__file__).resolve().parent))
from reader import read_score  # noqa: E402


def main():
    args = [a for a in sys.argv[1:] if not a.startswith('--')]
    step = 1
    if '--step' in sys.argv:
        step = int(sys.argv[sys.argv.index('--step') + 1])
        args = [a for a in args if a != str(step)]
    video, out = args[0], args[1]
    start = float(args[2]) if len(args) > 2 else 0.0
    end = float(args[3]) if len(args) > 3 else 1e18
    cap = cv2.VideoCapture(video)
    fps = cap.get(cv2.CAP_PROP_FPS) or 30.0
    first = int(start * fps)
    cap.set(cv2.CAP_PROP_POS_FRAMES, first)
    times, p1, p2 = [], [], []
    index = first
    while True:
        ok = cap.grab()
        if not ok:
            break
        t = index / fps
        if t > end:
            break
        if (index - first) % step == 0:
            ok, frame = cap.retrieve()
            if ok:
                a, b = read_score(frame, 'p1'), read_score(frame, 'p2')
                times.append(round(t, 4))
                p1.append(-1 if a is None else a)
                p2.append(-1 if b is None else b)
        index += 1
    Path(out).write_text(json.dumps({'video': str(video), 'fps': fps, 't': times, 'p1': p1, 'p2': p2}), encoding='utf-8')
    read = sum(1 for v in p1 if v >= 0) + sum(1 for v in p2 if v >= 0)
    print(f'frames {len(times)} readable {read}/{2 * len(times)}')


if __name__ == '__main__':
    main()
