"""盤面ノイズのミニテスト: main56 の 10 試合だけを切り抜いてつないだ短い動画で、本番と同じ解析を流す（数分）。

usage: py -3.11 mini_bench.py --prepare                      （初回だけ: R:/board-noise-mini に動画と区間ファイルを作る）
       py -3.11 mini_bench.py <label> <exe> [TR_NAME=value ...]
       py -3.11 mini_bench.py --score <truth label> <label...>
出力: scratch/regress/mini-<label>/result/match_001..010（MATCHES の順。main56 の番号は MAIN56_INDEX）
"""
import json, os, re, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / 'scratch' / 'attack-recheck'))
from score_runs import edit, attack_entry  # noqa: E402

# ノイズで崩れた 8 試合（4 つは火力が合わなくなる）と、崩れなかった 2 試合（動画の順）
MATCHES = [1, 2, 3, 9, 14, 20, 30, 32, 41, 49]
SOURCE = ROOT / 'scratch/labsite/media/yD_ZukVrgHY.mkv'
SOURCE_SEGMENTS = ROOT / 'scratch/regress/bn-old-n0/main56/segments.matches.json'
MINI = Path('R:/board-noise-mini')
BOARD = ROOT / 'frozen/models/Tetrace-V1.0-PPT/models/tetris.onnx'
INI = ROOT / 'tools/video-recovery-runtime/config/tetris_recover.ini'
FFMPEG = ROOT / 'tools/video-recovery-runtime/bin/ffmpeg.exe'
TAIL = 6


def shift(node, seconds, frames):
    if isinstance(node, dict):
        out = {}
        for key, value in node.items():
            if isinstance(value, (int, float)) and not isinstance(value, bool):
                if key == 'seconds' or key.endswith('_seconds') and key not in ('duration_seconds', 'go_duration_seconds'):
                    value = round(value - seconds, 9)
                elif key == 'frame' or key.endswith('_frame') or key in ('start_frame_inclusive', 'end_frame_exclusive'):
                    value = value - frames
            out[key] = shift(value, seconds, frames) if isinstance(value, (dict, list)) else value
        return out
    if isinstance(node, list):
        return [shift(item, seconds, frames) for item in node]
    return node


def duration(path):
    text = subprocess.run([str(FFMPEG), '-hide_banner', '-i', str(path)], capture_output=True, text=True,
                          encoding='utf-8', errors='replace').stderr
    h, m, s = re.search(r'Duration: (\d+):(\d+):([\d.]+)', text).groups()
    return int(h) * 3600 + int(m) * 60 + float(s)


def prepare():
    MINI.mkdir(parents=True, exist_ok=True)
    seg = json.loads(SOURCE_SEGMENTS.read_text(encoding='utf-8'))
    fps = float(seg['video']['fps'])
    matches, offset, files = [], 0.0, []
    for number, idx in enumerate(MATCHES, start=1):
        m = next(x for x in seg['matches'] if x['index'] == idx)
        start = max(0.0, m['ready']['seconds'] - 8)
        end = m['end']['seconds'] + 4
        clip = MINI / f'm{idx:03d}.mp4'
        subprocess.run([str(FFMPEG), '-y', '-hide_banner', '-loglevel', 'error', '-ss', f'{start:.3f}', '-i', str(SOURCE),
                        '-t', f'{end - start:.3f}', '-an', '-c:v', 'libx264', '-preset', 'veryfast', '-crf', '14',
                        '-r', f'{fps}', '-pix_fmt', 'yuv420p', str(clip)], check=True)
        d = duration(clip)
        s = shift(m, start - offset, round((start - offset) * fps))
        s['index'] = number
        matches.append(s)
        files.append(clip)
        offset += d
        print(f'match {idx}: {d:.1f}s', flush=True)
    (MINI / 'list.txt').write_text(''.join(f"file '{f.as_posix()}'\n" for f in files), encoding='utf-8')
    video = MINI / 'mini.mp4'
    subprocess.run([str(FFMPEG), '-y', '-hide_banner', '-loglevel', 'error', '-f', 'concat', '-safe', '0',
                    '-i', str(MINI / 'list.txt'), '-c', 'copy', str(video)], check=True)
    total = duration(video)
    out = dict(seg, matches=matches, source=video.as_posix())
    out['video'] = dict(seg['video'], duration_seconds=total, frame_count=round(total * fps))
    (MINI / 'segments.json').write_text(json.dumps(out, ensure_ascii=False), encoding='utf-8')
    print('mini video', round(total, 1), 's (sum of clips', round(offset, 1), ')')


def run(label, exe, envs):
    out = ROOT / 'scratch' / 'regress' / f'mini-{label}'
    if out.exists():
        raise SystemExit(f'already exists: {out}')
    out.mkdir(parents=True)
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith('TR_')}
    env['TR_NVDEC_QUEUE_FRAME_STRIDE'] = '1'
    for kv in envs:
        k, v = kv.split('=', 1)
        env[k] = v
    t0 = time.time()
    with open(out / 'engine.log', 'w', encoding='utf-8', errors='replace') as log:
        rc = subprocess.run([str(ROOT / exe), str(MINI / 'mini.mp4'), str(MINI / 'segments.json'), str(out / 'result'),
                             str(BOARD), str(INI)], cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    print(f'mini-{label}: rc {rc} in {time.time() - t0:.0f}s', flush=True)


def moves(path, renumber):
    res = {}
    for m in sorted(os.listdir(path)):
        a = path / m / 'autosave' / 'latest_editing_autosave.v2.json'
        if not m.startswith('match_') or not a.is_file():
            continue
        n = int(m[6:])
        idx = MATCHES[n - 1] if renumber else n
        if idx not in MATCHES:
            continue
        d = json.loads(a.read_text(encoding='utf-8-sig'))
        L = d['labels']
        for side in ('p1', 'p2'):
            rows = [r for r in L.get(side) or [] if isinstance(r, list) and len(r) > 7 and r[3] == 'place']
            res[(idx, side)] = [f"{r[2]}{r[4] or '-'}{tuple(r[7][:4]) if isinstance(r[7], list) else ''}" for r in rows]
        f = attack_entry(L)
        res[(idx, 'bad')] = bool(f and f['bad'][''])
        res[(idx, 'warn')] = bool((d.get('recoveryQuality') or {}).get('suspicious'))
    return res


def load(label):
    p = ROOT / 'scratch' / 'regress' / label
    return moves(p / 'result', True) if (p / 'result').is_dir() else moves(p / 'main56', False)


def score(truth_label, labels):
    truth = load(truth_label)
    keys = [k for k in truth if k[1] in ('p1', 'p2')]
    print('label                     sides  exact   per-move  attack-bad  warnings  seconds')
    for label in labels:
        got_all = load(label)
        n = exact = err = tot = 0
        for k in keys:
            ref = truth[k][:-TAIL]
            got = (got_all.get(k) or [])[:len(ref)]
            e = edit(got, ref)
            n += 1; exact += e == 0; err += e; tot += len(ref)
        bad = sum(v for k, v in got_all.items() if k[1] == 'bad')
        warn = sum(v for k, v in got_all.items() if k[1] == 'warn')
        log = ROOT / 'scratch' / 'regress' / label / 'engine.log'
        secs = ''
        if log.is_file():
            m = re.search(r'batch_done=.*? elapsed=([0-9.]+)', log.read_text(encoding='utf-8', errors='replace'))
            secs = m.group(1) if m else ''
        print(f'{label:25} {n:5d}  {exact / max(1, n) * 100:5.1f}%  {100 - err / max(1, tot) * 100:7.2f}%  {bad:10d}  {warn:8d}  {secs}')


if __name__ == '__main__':
    if sys.argv[1] == '--prepare':
        prepare()
    elif sys.argv[1] == '--score':
        score(sys.argv[2], sys.argv[3:])
    else:
        run(sys.argv[1], sys.argv[2], sys.argv[3:])
