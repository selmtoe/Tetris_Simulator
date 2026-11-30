"""盤面ノイズのミニテスト: main56 のうち 10 試合だけを本番と同じ解析で流す（数分）。

usage: py -3.11 mini_bench.py <label> <exe> [TR_NAME=value ...]
出力: scratch/regress/mini-<label>/  （match_XXX は main56 と同じ番号）
採点: py -3.11 mini_bench.py --score <truth label> <label...>   （truth は main56 の bn-old-n0 など、または mini-…）
"""
import json, os, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from score_runs import edit, attack_entry  # noqa: E402

# ノイズで崩れた 8 試合（4 つは火力が合わなくなる）と、崩れなかった 2 試合
MATCHES = [3, 9, 14, 20, 30, 32, 41, 49, 1, 2]
VIDEO = ROOT / 'scratch/labsite/media/yD_ZukVrgHY.mkv'
SOURCE_SEGMENTS = ROOT / 'scratch/regress/bn-old-n0/main56/segments.matches.json'
BOARD = ROOT / 'frozen/models/Tetrace-V1.0-PPT/models/tetris.onnx'
INI = ROOT / 'tools/video-recovery-runtime/config/tetris_recover.ini'
TAIL = 6


def run(label, exe, envs):
    out = ROOT / 'scratch' / 'regress' / f'mini-{label}'
    if out.exists():
        raise SystemExit(f'already exists: {out}')
    out.mkdir(parents=True)
    seg = json.loads(SOURCE_SEGMENTS.read_text(encoding='utf-8'))
    seg['matches'] = [m for m in seg['matches'] if m['index'] in MATCHES]
    (out / 'segments.json').write_text(json.dumps(seg), encoding='utf-8')
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith('TR_')}
    env['TR_NVDEC_QUEUE_FRAME_STRIDE'] = '1'
    for kv in envs:
        k, v = kv.split('=', 1)
        env[k] = v
    t0 = time.time()
    with open(out / 'engine.log', 'w', encoding='utf-8', errors='replace') as log:
        rc = subprocess.run([str(ROOT / exe), str(VIDEO), str(out / 'segments.json'), str(out / 'result'),
                             str(BOARD), str(INI)], cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    print(f'mini-{label}: rc {rc} in {time.time() - t0:.0f}s')


def moves(path):
    res = {}
    for m in sorted(os.listdir(path)):
        a = path / m / 'autosave' / 'latest_editing_autosave.v2.json'
        if not m.startswith('match_') or not a.is_file():
            continue
        d = json.loads(a.read_text(encoding='utf-8-sig'))
        L = d['labels']
        for side in ('p1', 'p2'):
            rows = [r for r in L.get(side) or [] if isinstance(r, list) and len(r) > 7 and r[3] == 'place']
            res[(m, side)] = [f"{r[2]}{r[4] or '-'}{tuple(r[7][:4]) if isinstance(r[7], list) else ''}" for r in rows]
        f = attack_entry(L)
        res[(m, 'bad')] = bool(f and f['bad'][''])
        res[(m, 'warn')] = bool((d.get('recoveryQuality') or {}).get('suspicious'))
    return res


def where(label):
    p = ROOT / 'scratch' / 'regress' / label
    return p / 'result' if (p / 'result').is_dir() else p / 'main56'


def score(truth_label, labels):
    truth = moves(where(truth_label))
    keys = [k for k in truth if k[1] in ('p1', 'p2') and int(k[0][6:]) in MATCHES]
    print('label                     sides  exact   per-move  attack-bad  warnings  seconds')
    for label in labels:
        run_ = moves(where(label))
        n = exact = err = tot = 0
        for k in keys:
            ref = truth[k][:-TAIL]
            got = (run_.get(k) or [])[:len(ref)]
            e = edit(got, ref)
            n += 1; exact += e == 0; err += e; tot += len(ref)
        bad = sum(v for k, v in run_.items() if k[1] == 'bad' and int(k[0][6:]) in MATCHES)
        warn = sum(v for k, v in run_.items() if k[1] == 'warn' and int(k[0][6:]) in MATCHES)
        log = ROOT / 'scratch' / 'regress' / label / 'engine.log'
        secs = ''
        if log.is_file():
            import re
            m = re.search(r'batch_done=.*? elapsed=([0-9.]+)', log.read_text(encoding='utf-8', errors='replace'))
            secs = m.group(1) if m else ''
        print(f'{label:25} {n:5d}  {exact / n * 100:5.1f}%  {100 - err / tot * 100:7.2f}%  {bad:10d}  {warn:8d}  {secs}')


if __name__ == '__main__':
    if sys.argv[1] == '--score':
        score(sys.argv[2], sys.argv[3:])
    else:
        run(sys.argv[1], sys.argv[2], sys.argv[3:])
