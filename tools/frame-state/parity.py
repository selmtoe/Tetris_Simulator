"""エンジンのフレーム状態の予測（TR_AGG_DUMP の [frame-state] 行）と、Python で同じ計算をした予測を比べる。

usage: py -3.11 tools/frame-state/parity.py <engine.log> <dumpdir> <model-dir>
dumpdir は同じ実行の TR_SAMPLE_DUMP。前の区間の盤面は推論時と同じく、前の区間の前半のフレームの多数決。
"""
import glob
import json
import re
import sys
from pathlib import Path

import numpy as np
import onnxruntime as ort

sys.path.insert(0, str(Path(__file__).resolve().parent))
from features import features  # noqa: E402


def main():
    log, dumpdir, model = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
    sess = ort.InferenceSession(str(model / 'frame_state.onnx'), providers=['CPUExecutionProvider'])
    engine = {}
    for line in log.read_text(encoding='utf-8', errors='replace').splitlines():
        m = re.match(r'\[frame-state\] phase ([\d.]+)-([\d.]+) kept \d+/\d+(.*)', line)
        if not m:
            continue
        for t, a, b, c in re.findall(r' ([\d.]+):([\d.]+)/([\d.]+)/([\d.]+)', m.group(3)):
            engine[(m.group(1), t)] = (float(a), float(b), float(c))
    diffs = []
    for f in glob.glob(str(dumpdir / 'dump_*.json')):
        d = json.loads(Path(f).read_text(encoding='utf-8'))
        samples = sorted(d['samples'], key=lambda s: s[0])
        prev_samples, prev_phase = [], None
        for start, end, active, action in d['phases']:
            cur = [s for s in samples if start - 1e-6 <= s[0] < end - 1e-6]
            prev = np.zeros((20, 10), bool)
            if prev_samples:
                half = prev_phase[0] + 0.5 * max(prev_phase[1] - prev_phase[0], 1e-3)
                early = [s for s in prev_samples if s[0] <= half + 1e-6] or prev_samples
                occ = [np.array(list(s[2])).reshape(20, 10) != '.' for s in early]
                prev = 2 * np.sum(occ, axis=0) >= len(occ)
            for s in cur:
                key = (f'{start:.3f}', f'{s[0]:.3f}')
                if key not in engine:
                    continue
                a = np.array(list(s[2])).reshape(20, 10)
                dur = max(end - start, 1e-3)
                raw = np.concatenate([(a != '.').ravel(), (a == 'G').ravel(), prev.ravel(),
                                      [(s[0] - start) / dur, min(s[0] - start, 2.0), min(dur, 3.0), s[1]]]).astype(np.float32)
                p = sess.run(None, {'x': features(raw[None])})[0][0]
                diffs.append(np.abs(p - np.array(engine[key])).max())
            prev_samples, prev_phase = cur, (start, end)
    diffs = np.array(diffs)
    print('compared', len(diffs), 'max diff', diffs.max() if len(diffs) else None,
          'over 0.02:', int((diffs > 0.02).sum()) if len(diffs) else None)


if __name__ == '__main__':
    main()
