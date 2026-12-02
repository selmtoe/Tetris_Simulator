"""フレームの状態（置く前の盤面 / 置いた後の盤面 / 消去アニメなど）の学習データを作る。

usage: py -3.11 tools/frame-state/build_dataset.py <dumpdir> <labels-root> <out.npz> [--suites a,b]

- <dumpdir>: エンジンの TR_SAMPLE_DUMP の出力（1 ファイル = 1 試合の片側。queue の区間と、各フレームの盤面）。
- <labels-root>: 正解に使う解析結果（例 scratch/regress/labhalf-v85d-go-hold）。火力が合わない側は使わない。
- 正解: 区間 i の「置く前」= ラベル行 i の board、「置いた後」= 行 i+1 の board（ライン消去後）。
  フレームの埋まりマスがどちらかと（落下中のミノ・ゴースト分の余りを除き）一致すればそのクラス、
  どちらとも合わなければ「その他」（消去の光・アニメ・読み違い）。
- 試合の最後 0.8 秒は使わない。
"""
from __future__ import annotations

import glob
import json
import sys
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tools' / 'ppt-lab'))
from playerstats import attack_entry  # noqa: E402

W, H = 10, 20
PRE, POST, OTHER = 0, 1, 2


def decode(s: str) -> np.ndarray:
    """compactBoard（40 行）→ 見える 20 行の埋まり (20, 10) bool。"""
    rows = ['_' * 10] * 40
    if s:
        a, b = s.split('.', 1)
        first = int(a, 36)
        body = [b[i:i + 10] for i in range(0, len(b), 10)]
        rows = ['_' * 10] * first + body
        rows = (rows + ['_' * 10] * 40)[:40]
    vis = rows[20:40]
    return np.array([[c not in '_E' for c in r] for r in vis], dtype=bool)


def frame_grid(board: str) -> tuple[np.ndarray, np.ndarray]:
    a = np.array(list(board)).reshape(H, W)
    return a != '.', a == 'G'


def match_score(occ: np.ndarray, ref: np.ndarray) -> tuple[int, int]:
    missing = int((ref & ~occ).sum())
    extra = int((occ & ~ref).sum())
    return missing, extra


def classify(occ: np.ndarray, pre: np.ndarray, post: np.ndarray, garbage: np.ndarray | None = None) -> int:
    # 揃った行（消去の光）がある盤面は、落ち着いた盤面ではない
    if garbage is not None and ((occ.sum(1) == W) & (garbage.sum(1) >= 7)).any():
        return OTHER
    # m2: 揃った行があれば白くなる前でも消去中（FQi9 #35: 光る直前の揃った行を pre と判定していた）
    if (occ.sum(1) == W).any():
        return OTHER
    best, label = None, OTHER
    for ref, cls in ((pre, PRE), (post, POST)):
        missing, extra = match_score(occ, ref)
        if missing <= 1 and extra <= 8:
            # 落下中のミノ・ゴースト（最大 8 マス）以外が一致。より近い方。
            cost = missing * 4 + extra
            if best is None or cost < best:
                best, label = cost, cls
    if label == PRE and (pre == post).all():
        return OTHER
    return label


def load_labels(root: Path, suites: list[str] | None):
    out = []   # (suite, index, side, rows)
    for auto in glob.glob(str(root / '*' / 'match_*' / 'autosave' / 'latest_editing_autosave.v2.json')):
        p = Path(auto)
        suite, match = p.parents[2].name, p.parents[1].name
        if suites and suite not in suites:
            continue
        labels = json.loads(p.read_text(encoding='utf-8-sig'))['labels']
        entry = attack_entry(labels) or {}
        bad = entry.get('bad', {})
        if bad.get(''):
            continue
        for side in ('p1', 'p2'):
            if bad.get(side):
                continue
            rows = [r for r in labels[side] if isinstance(r, list) and len(r) > 12]
            if len(rows) > 10:
                out.append((suite, int(match.split('_')[1]), side, rows))
    return out


def phase_features(occ, garbage, t, effect, start, end, prev_occ):
    dur = max(end - start, 1e-3)
    extra = np.array([(t - start) / dur, min(t - start, 2.0), min(dur, 3.0), effect], dtype=np.float32)
    return np.concatenate([occ.ravel().astype(np.float32), garbage.ravel().astype(np.float32),
                           prev_occ.ravel().astype(np.float32), extra])


def main():
    dumpdir, root, out = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
    suites = None
    if '--suites' in sys.argv:
        suites = sys.argv[sys.argv.index('--suites') + 1].split(',')
    labels = load_labels(root, suites)
    by_start: dict[int, list[int]] = {}
    for k, (_, _, _, rows) in enumerate(labels):
        for r in rows[:40]:
            by_start.setdefault(int(r[0]), []).append(k)
    X, Y, G = [], [], []
    used, skipped = 0, 0
    counts = np.zeros(3, int)
    for f in sorted(glob.glob(str(dumpdir / 'dump_*.json'))):
        d = json.loads(Path(f).read_text(encoding='utf-8'))
        phases = [p for p in d['phases']]
        votes: dict[int, int] = {}
        for p in phases[:40]:
            ms = round(p[0] * 1000)
            for key in {ms - 1, ms, ms + 1}:
                for k in by_start.get(key, []):
                    votes[k] = votes.get(k, 0) + 1
        if not votes:
            skipped += 1
            continue
        k, v = max(votes.items(), key=lambda kv: kv[1])
        if v < 15:
            skipped += 1
            continue
        suite, index, side, rows = labels[k]
        row_at = {}
        for j, r in enumerate(rows):
            row_at[int(r[0])] = j
        match_end = max(p[1] for p in phases)
        samples = sorted(d['samples'], key=lambda s: s[0])
        # 前の区間の盤面（推論時と同じく、前の区間のフレームの多数決）
        prev_occ = np.zeros((H, W), bool)
        si = 0
        for pi, (start, end, active, action) in enumerate(phases):
            ms = round(start * 1000)
            j = next((row_at[m] for m in (ms, ms - 1, ms + 1) if m in row_at), None)
            in_phase = []
            while si < len(samples) and samples[si][0] < end - 1e-6:
                if samples[si][0] >= start - 1e-6:
                    in_phase.append(samples[si])
                si += 1
            grids = [frame_grid(s[2]) for s in in_phase]
            if j is not None and j + 1 < len(rows) and action == 'place' and rows[j][2] == active \
                    and end < match_end - 0.8:
                pre, post = decode(rows[j][11]), decode(rows[j + 1][11])
                for s, (occ, garbage) in zip(in_phase, grids):
                    y = classify(occ, pre, post, garbage)
                    X.append(phase_features(occ, garbage, s[0], s[1], start, end, prev_occ))
                    Y.append(y)
                    G.append(f'{suite}#{index}{side}')
                    counts[y] += 1
            # 推論時は前の区間の前半のフレームしか無いので、学習でも前半（50% まで）だけで作る
            early = [g[0] for s, g in zip(in_phase, grids) if (s[0] - start) <= 0.5 * max(end - start, 1e-3)]
            if early or grids:
                prev_occ = np.mean(early or [g[0] for g in grids], axis=0) >= 0.5
        used += 1
    X = np.array(X, np.float32)
    Y = np.array(Y, np.int64)
    np.savez_compressed(out, X=X, Y=Y, G=np.array(G))
    print('dumps used', used, 'skipped', skipped, 'samples', len(Y), 'pre/post/other', counts.tolist())


if __name__ == '__main__':
    main()
