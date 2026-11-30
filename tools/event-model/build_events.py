"""きれいに解析できた試合から「1コマごとの読み取り」と「正解の操作（置いた・HOLD）」を取り出す。
乱れ（ノイズ）は学習のときに毎回かける（train_events.py）。ここでは手を加えない。

usage: py -3.11 build_events.py <out.npz> <batch dirs or result roots...>
出力: 各プレイヤーの並びを連結し、starts で区切る。
  obs  (N, 7) uint8  active, hold, next0..4  （0=空, 1..7=IJLOSTZ, 8=不明）
  flag (N, 7) uint8  holdUnclear, nextUnclear0..4, rejected
  dt   (N,)  uint16 前のコマからの ms
  lock (N,)  uint8  このコマの直前〜このコマで置いた
  hold (N,)  uint8  このコマの直前〜このコマで HOLD を押した
"""
from __future__ import annotations
import glob, json, os, re, sys
from pathlib import Path
import numpy as np

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tools' / 'ppt-lab'))
from playerstats import attack_entry  # noqa: E402

PIECE = {c: i + 1 for i, c in enumerate('IJLOSTZ')}
TAIL_MS = 800          # 試合の終わり際 0.8 秒は使わない
TAIL_MOVES = 6
# 動画の不具合として扱う試合（調べない・使わない）
SKIP = {('yeiPMErPCjo', 37), ('yeiPMErPCjo', 38), ('dXk_Z8lx0mc', 1), ('toN1cDiaH58', 1), ('roDwsl-ppJo', 137)}


def code(c):
    return PIECE.get(c, 0) if c else 0


def side_rows(rows, labels, tend):
    """labels（1人ぶん）から置いた時刻と HOLD を押した時刻を出す。"""
    places = [r for r in labels if isinstance(r, list) and len(r) > 7 and r[3] == 'place']
    locks = [int(r[0]) for r in places if isinstance(r[7], list) and r[7]]
    holds = []
    for a, b in zip(places, places[1:]):
        if (a[4] or '') != (b[4] or ''):       # HOLD の中身が変わった = a の区間で HOLD を押した
            holds.append((int(a[0]), int(b[0]), b[4] or ''))
    return locks, holds


def one(auto: Path, rec: Path, vid: str, idx: int, out: dict):
    d = json.loads(auto.read_text(encoding='utf-8-sig'))
    if (d.get('recoveryQuality') or {}).get('suspicious'):
        return 'suspicious'
    labels = d['labels']
    fire = attack_entry(labels)
    if not fire or fire['bad']['']:
        return 'attack'
    qo = json.loads(rec.read_text(encoding='utf-8-sig')).get('queueObservations') or {}
    for side in ('p1', 'p2'):
        lab = labels.get(side) or []
        places = [r for r in lab if isinstance(r, list) and len(r) > 7 and r[3] == 'place']
        if len(places) < 20:
            continue
        tend = int(places[-TAIL_MOVES][0]) - TAIL_MS
        locks, holds = side_rows(None, lab, tend)
        obs = [o for o in (qo.get(side) or []) if o['time'] * 1000 < tend]
        if len(obs) < 100:
            continue
        ts = np.array([o['time'] * 1000 for o in obs])
        n = len(obs)
        lk = np.zeros(n, np.uint8); hd = np.zeros(n, np.uint8)
        for t in locks:
            if t < tend:
                lk[min(n - 1, int(np.searchsorted(ts, t)))] = 1
        for a, b, newhold in holds:
            if b >= tend:
                continue
            # 区間 a..b のうち、HOLD の読み取りが新しい中身になった最初のコマ。無ければ区間の終わり
            j = next((k for k in range(int(np.searchsorted(ts, a)), int(np.searchsorted(ts, b)))
                      if obs[k]['hold'] == newhold and not obs[k]['holdUnclear']), None)
            hd[min(n - 1, j if j is not None else int(np.searchsorted(ts, b)))] = 1
        O = np.array([[code(o['active']), code(o['hold'])] + [code(c) for c in (o['next'] + '_____')[:5]] for o in obs], np.uint8)
        F = np.array([[o['holdUnclear']] + list((o['nextUnclear'] + [False] * 5)[:5]) + [o['rejected']] for o in obs], np.uint8)
        dt = np.diff(np.concatenate([[ts[0]], ts])).clip(0, 65535).astype(np.uint16)
        for k, v in (('obs', O), ('flag', F), ('dt', dt), ('lock', lk), ('hold', hd)):
            out[k].append(v)
        out['meta'].append(f'{vid}|{idx}|{side}')
    return 'ok'


def main():
    dst = Path(sys.argv[1])
    out = {k: [] for k in ('obs', 'flag', 'dt', 'lock', 'hold', 'meta')}
    stats = {}
    for root in [r.strip() for r in sys.argv[2:]]:
        # フォルダ名に [ ] が入るので glob は使わない
        autos = [Path(root) / m / 'autosave' / 'latest_editing_autosave.v2.json' for m in sorted(os.listdir(root)) if m.startswith('match_')]
        for auto in [x for x in autos if x.is_file()]:
            vid = (re.search(r'\[([^\]]+)\]', str(root)) or re.search(r'half-(.+)$', Path(root).name) or [None, Path(root).name])[1]
            idx = int(re.search(r'match_(\d+)', str(auto)).group(1))
            if (vid, idx) in SKIP:
                continue
            sim = auto.parent.parent / 'simulator'
            rec = next((sim / f for f in sorted(os.listdir(sim)) if f.endswith('_recovered.json')), None) if sim.is_dir() else None
            if rec is None:
                continue
            try:
                r = one(auto, rec, vid, idx, out)
            except Exception as e:  # noqa: BLE001
                r = 'error'
            stats[r] = stats.get(r, 0) + 1
    starts = np.cumsum([0] + [len(x) for x in out['obs']])
    np.savez_compressed(dst, obs=np.concatenate(out['obs']), flag=np.concatenate(out['flag']),
                        dt=np.concatenate(out['dt']), lock=np.concatenate(out['lock']), hold=np.concatenate(out['hold']),
                        starts=starts, meta=np.array(out['meta']))
    print(stats, 'sequences', len(out['meta']), 'frames', int(starts[-1]), flush=True)


if __name__ == '__main__':
    main()
