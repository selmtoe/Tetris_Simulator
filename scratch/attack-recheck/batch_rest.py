"""まだ解析していない切り抜きを 1 本の動画につなげ、エンジン 1 回で並べて解かせる（GPU の処理は 1 本のまま）。

使い方: py -3.11 batch_rest.py <tag> <exe>     例: v84b scratch/end3/build/v84b-opening-visible.exe
結果は out/<名前>-<tag>/match_001/... に分けて置く（compare.py がそのまま読める形）。
"""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
from make_clips import shift  # noqa: E402

FFMPEG = ROOT / 'tools' / 'video-recovery-runtime' / 'bin' / 'ffmpeg.exe'
CLIPS = Path('R:/attack-recheck')


def duration(path: Path) -> float:
    text = subprocess.run([str(FFMPEG), '-hide_banner', '-i', str(path)], capture_output=True, text=True,
                          encoding='utf-8', errors='replace').stderr
    h, m, s = re.search(r'Duration: (\d+):(\d+):([\d.]+)', text).groups()
    return int(h) * 3600 + int(m) * 60 + float(s)


def main(tag: str, exe: str):
    plan = json.loads((HERE / 'plan.json').read_text(encoding='utf-8'))
    names = [p['name'] for p in plan]
    if os.environ.get('BATCH_NAMES'):          # 別の一覧（1 行 1 名前）で流すとき
        names = [n.strip() for n in Path(os.environ['BATCH_NAMES']).read_text(encoding='utf-8').splitlines() if n.strip()]
    todo = [n for n in names if not (HERE / 'out' / f"{n}-{tag}" / 'batch-results.json').is_file()]
    print(tag, 'todo', len(todo), flush=True)
    if not todo:
        return
    work = HERE / f'batch-{tag}'
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir()
    video = Path(os.environ.get('CONCAT_DIR', str(CLIPS))) / f'concat-{tag}.mp4'   # R: が満杯のときは CONCAT_DIR で別の場所へ
    (work / 'list.txt').write_text(''.join(f"file '{(CLIPS / (n + '.mp4')).as_posix()}'\n" for n in todo), encoding='utf-8')
    subprocess.run([str(FFMPEG), '-y', '-hide_banner', '-loglevel', 'error', '-f', 'concat', '-safe', '0',
                    '-i', str(work / 'list.txt'), '-c', 'copy', str(video)], check=True)
    matches, offset, order = [], 0.0, {}
    base = None
    for number, name in enumerate(todo, start=1):
        seg = json.loads((HERE / 'segments' / f'{name}.segments.json').read_text(encoding='utf-8'))
        base = base or seg
        fps = float(seg['video']['fps'])
        match = shift(seg['matches'][0], -offset, -round(offset * fps))
        match['index'] = number
        matches.append(match)
        order[number] = name
        offset += duration(CLIPS / f'{name}.mp4')
    total = duration(video)
    print('concat seconds', round(offset, 2), 'video', round(total, 2), flush=True)
    segments = dict(base, matches=matches, source=video.as_posix())
    segments['video'] = dict(base['video'], duration_seconds=total, frame_count=round(total * float(base['video']['fps'])))
    (work / 'segments.json').write_text(json.dumps(segments, ensure_ascii=False), encoding='utf-8')
    env = dict(os.environ, TR_BATCH_WORKERS='3', TR_BOARD_WORKERS='2', TR_BATCH_WORKER_RAM_MB='1536',
               TR_BATCH_RAM_RESERVE_MB='512', TR_BATCH_WORKER_VRAM_MB='1400', TR_BATCH_VRAM_RESERVE_MB='512',
               TR_NVDEC_QUEUE_FRAME_STRIDE='1', TR_OPENING_PIECE_FLEXIBLE='1', TR_OPENING_RESOLVE='1',
               TR_END_STATE_MODEL=str(ROOT / 'tools/ppt-lab/models/end3/scene-classifier.onnx'))
    result_dir = work / 'result'
    with open(work / 'engine.log', 'w', encoding='utf-8', errors='replace') as log:
        rc = subprocess.run([str(ROOT / exe), str(video), str(work / 'segments.json'), str(result_dir),
                             str(ROOT / 'tools/ppt-lab/models/fast320/tetris.onnx'),
                             str(ROOT / 'tools/video-recovery-runtime/config/tetris_recover.ini')],
                            stdout=log, stderr=subprocess.STDOUT, env=env, cwd=str(ROOT)).returncode
    print('engine rc', rc, flush=True)
    for number, name in order.items():
        source = result_dir / f'match_{number:03d}'
        if not source.is_dir():
            print('no result', name, flush=True)
            continue
        target = HERE / 'out' / f'{name}-{tag}'
        shutil.rmtree(target, ignore_errors=True)
        target.mkdir(parents=True)
        shutil.copytree(source, target / 'match_001')
        (target / 'batch-results.json').write_text(json.dumps({'fromBatch': str(result_dir), 'match': number}),
                                                   encoding='utf-8')
    print('split done', flush=True)


if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2])
