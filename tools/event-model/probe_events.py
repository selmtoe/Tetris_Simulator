"""学習したモデルを 1 試合に当て、エンジンが組み立てた操作（置いた・HOLD）と食い違う場所を出す。

usage: py -3.11 probe_events.py <model.pt> <match folder (match_XXX)> [side]
"""
from __future__ import annotations
import json, os, sys
from pathlib import Path
import numpy as np
import torch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from train_events import EventNet, peaks, raw_only  # noqa: E402
from build_events import code  # noqa: E402


def load_match(folder: Path):
    auto = folder / 'autosave' / 'latest_editing_autosave.v2.json'
    sim = folder / 'simulator'
    rec = sim / next(f for f in sorted(os.listdir(sim)) if f.endswith('_recovered.json'))
    labels = json.loads(auto.read_text(encoding='utf-8-sig'))['labels']
    qo = json.loads(rec.read_text(encoding='utf-8-sig'))['queueObservations']
    return labels, qo


def features(obs):
    O = np.array([[code(o['active']), code(o['hold'])] + [code(c) for c in (o['next'] + '_____')[:5]] for o in obs], np.uint8)
    F = np.array([[o['holdUnclear']] + list((o['nextUnclear'] + [False] * 5)[:5]) + [o['rejected']] for o in obs], np.uint8)
    ts = np.array([o['time'] * 1000 for o in obs])
    dt = np.diff(np.concatenate([[ts[0]], ts])).clip(0, 65535).astype(np.uint16)
    raw_only(O, F)
    return O, F, dt, ts


def engine_events(lab):
    places = [r for r in lab if isinstance(r, list) and len(r) > 7 and r[3] == 'place']
    locks = [int(r[0]) for r in places if isinstance(r[7], list) and r[7]]
    holds = [(int(a[0]), int(b[0])) for a, b in zip(places, places[1:]) if (a[4] or '') != (b[4] or '')]
    return locks, holds


def main():
    ck = torch.load(sys.argv[1], map_location='cuda')
    net = EventNet().cuda(); net.load_state_dict(ck['model']); net.eval()
    folder = Path(sys.argv[2])
    sides = sys.argv[3:] or ['p1', 'p2']
    labels, qo = load_match(folder)
    for side in sides:
        O, F, dt, ts = features(qo[side])
        with torch.no_grad():
            p = torch.sigmoid(net(*(torch.from_numpy(x).unsqueeze(0).cuda() for x in (O, F, dt))))[0].cpu().numpy()
        locks, holds = engine_events(labels[side])
        plock = [(ts[i], p[i, 0]) for i in peaks(p[:, 0], 0.3)]
        phold = [(ts[i], p[i, 1]) for i in peaks(p[:, 1], 0.3)]
        print(f'== {side}: engine locks {len(locks)} holds {len(holds)} | model locks {len(plock)} holds {len(phold)}')
        for t, pr in plock:
            if not any(abs(t - u) <= 80 for u in locks):
                print(f'  model lock not in engine  {t / 1000:7.2f}s p={pr:.2f}')
        for u in locks:
            if not any(abs(t - u) <= 80 for t, _ in plock):
                near = max((p[j, 0] for j in range(len(ts)) if abs(ts[j] - u) <= 80), default=0)
                print(f'  engine lock not in model  {u / 1000:7.2f}s (model max p={near:.2f})')
        for t, pr in phold:
            if not any(a - 80 <= t <= b + 80 for a, b in holds):
                print(f'  model HOLD not in engine  {t / 1000:7.2f}s p={pr:.2f}')
        for a, b in holds:
            if not any(a - 80 <= t <= b + 80 for t, _ in phold):
                print(f'  engine HOLD not in model  {a / 1000:7.2f}-{b / 1000:.2f}s')


if __name__ == '__main__':
    main()
