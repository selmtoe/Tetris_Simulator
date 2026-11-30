"""lab_census.py で見つかった問題の試合（火力の矛盾・ミノの順番の警告）を、動画側とエンジン側に分ける。

1) 切り抜きが無ければ YouTube から試合の区間だけ取る（360p、R:/attack-recheck、make_clips.py と同じ形）
2) ゲーム画面（両方の盤面）が 0.5 秒以上止まった区間を探す（boardfreeze.py と同じ判定）
3) 最初の矛盾（説明できないおじゃま・順番の警告）より前に止まりがあれば「動画側」、無ければ「エンジン側」

usage: py -3.11 scratch/attack-recheck/census_classify.py
出力: scratch/attack-recheck/census-classified.json（plan.json は書き換えない）
"""
from __future__ import annotations
import copy, json, math, os, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(ROOT / 'tools' / 'ppt-lab'))
sys.path.insert(0, str(ROOT / 'tools'))
import jobs  # noqa: E402
import server  # noqa: E402
from make_clips import shift, SKIP, BEFORE, AFTER  # noqa: E402
from boardfreeze import freezes  # noqa: E402
import attack as A  # noqa: E402
from playerstats import END_MOVES_IGNORED  # noqa: E402
import replay_validator as V  # noqa: E402

OUT = Path('R:/attack-recheck')
SEGMENTS = HERE / 'segments'
DEFECTS = {('yeiPMErPCjo', 37), ('yeiPMErPCjo', 38), ('dXk_Z8lx0mc', 1), ('toN1cDiaH58', 1), ('roDwsl-ppJo', 137)}


def youtube_id(source: str) -> str:
    for key in ('v=', 'youtu.be/', '/live/'):
        if key in source:
            return source.split(key, 1)[1][:11]
    return ''


def first_error(autosave: Path, winner: str):
    labels = json.loads(autosave.read_text(encoding='utf-8-sig'))['labels']
    r = A.resolve_match(labels)
    loser = 'p2' if winner == 'p1' else 'p1' if winner == 'p2' else ''
    tails = {s: int(r[s][-END_MOVES_IGNORED]['t']) if len(r[s]) >= END_MOVES_IGNORED else 0 for s in ('p1', 'p2')}
    lim = tails[loser] if loser else min(tails.values())
    times = [int(e['t']) / 1000 for e in r['check'].get('unexplainedEvents') or [] if int(e['t']) < lim]
    sim = autosave.parent.parent / 'simulator'
    rec = next(iter(sorted(sim.glob('*_recovered.json'))), None) if sim.is_dir() else None
    if rec:
        data = V.load_json(str(rec))
        for side in ('p1', 'p2'):
            phases = data.get(side) or []
            times += [issue.time for issue in V.queue_consistency(side, phases) if 6 <= issue.phase < len(phases) - 6]
    return min(times) if times else None


def main():
    rows = json.loads((HERE / 'lab-census.json').read_text(encoding='utf-8'))
    videos = {v['id']: v for v in json.load(__import__('urllib.request').request.urlopen('http://127.0.0.1:8790/api/videos'))['videos']}
    targets, skipped = [], []
    for row in rows:
        if not (row.get('attack_bad') or row.get('order_warnings')):
            continue
        yt = youtube_id(row['source'])
        key = (yt, row['index'])
        if key in DEFECTS:
            continue
        if key in SKIP and not os.environ.get('CENSUS_ONLY_SKIPPED'):
            skipped.append(key); continue
        if os.environ.get('CENSUS_ONLY_SKIPPED') and key not in SKIP:
            continue
        targets.append((row, yt))
    yt_dlp = str(ROOT / 'tools' / 'video-recovery-runtime' / 'tools' / 'yt-dlp' / 'yt-dlp.exe')
    ffmpeg = server.find_ffmpeg()
    from store import Store
    cookies = jobs._cookie_args(Store(server.DEFAULT_DATA))   # PPT Lab の設定の Cookie（中身は表示しない）
    jobs_ = []
    for row, yt in targets:
        video = videos[row['video']]
        manifest = Path(video['manifest'])
        batch = json.loads(manifest.read_text(encoding='utf-8-sig'))
        item = next(m for m in batch['matches'] if int(m.get('index') or 0) == row['index'])
        start = float(item['source_range']['start_seconds'])
        seg = json.loads((manifest.parent / 'segments.matches.json').read_text(encoding='utf-8-sig'))
        match = min(seg['matches'], key=lambda m: abs(float(m['analysis_range']['start_seconds']) - start))
        fps = float(seg['video']['fps'])
        a = math.floor(float(match['ready']['seconds']) - BEFORE)
        b = math.ceil(float(match['end']['seconds']) + AFTER)
        name = f"{yt or row['video']}_{row['index']:03d}"
        auto = manifest.parent / f"match_{row['index']:03d}" / 'autosave' / 'latest_editing_autosave.v2.json'
        jobs_.append(dict(name=name, yt=yt, a=a, b=b, fps=fps, seg=seg, match=match, row=row, auto=auto))

    def download(j):
        clip = OUT / f"{j['name']}.mp4"
        if clip.is_file():
            return True
        if not j['yt']:
            return False
        command = [yt_dlp, *cookies, '--ignore-config', '--no-playlist', '--no-warnings', '--quiet',
                   '-f', jobs._quality_format('360'), '-S', jobs._quality_sort('360'),
                   '--download-sections', f"*{j['a']}-{j['b']}", '--force-keyframes-at-cuts',
                   '--ffmpeg-location', str(ffmpeg), '--merge-output-format', 'mp4',
                   '-o', str(clip), 'https://www.youtube.com/watch?v=' + j['yt']]
        r = subprocess.run(command, capture_output=True, text=True, encoding='utf-8', errors='replace')
        if (r.returncode or not clip.is_file()) and jobs._FORMAT_MISSING.search(r.stderr or ''):
            r = subprocess.run(jobs._without_cookies(command), capture_output=True, text=True, encoding='utf-8', errors='replace')
        ok = clip.is_file()
        print(('取得 ' if ok else '取得に失敗 ') + j['name'], flush=True)
        return ok

    OUT.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(3) as pool:
        got = list(pool.map(download, jobs_))
    result = []
    for ok, j in zip(got, jobs_):
        entry = dict(name=j['name'], video=j['row']['video'], index=j['row']['index'],
                     attack_bad=bool(j['row'].get('attack_bad')), order_warnings=j['row'].get('order_warnings', 0))
        try:
            entry['first_error'] = first_error(j['auto'], j['row'].get('winner', ''))
        except Exception as error:  # noqa: BLE001
            entry['first_error'] = None; entry['error_note'] = str(error)[:100]
        if not ok:
            entry['class'] = 'no-video'
            result.append(entry); continue
        segfile = SEGMENTS / f"{j['name']}.segments.json"
        if not segfile.is_file():
            clipped = copy.deepcopy(j['seg'])
            clipped['matches'] = [shift(j['match'], j['a'], round(j['a'] * j['fps']))]
            clipped['source'] = str(OUT / f"{j['name']}.mp4").replace('\\', '/')
            clipped['video'] = dict(j['seg']['video'], duration_seconds=float(j['b'] - j['a']),
                                    frame_count=round((j['b'] - j['a']) * j['fps']))
            segfile.write_text(json.dumps(clipped, ensure_ascii=False), encoding='utf-8')
        try:
            fz = freezes(j['name'])      # [(start, seconds)] 試合内の秒
        except Exception as error:  # noqa: BLE001
            entry['class'] = 'freeze-check-failed'; entry['error_note'] = str(error)[:100]
            result.append(entry); continue
        entry['freezes'] = [(round(s / 1000, 2), d) for s, d in fz]
        fe = entry['first_error']
        before = [f for f in fz if fe is None or f[0] / 1000 <= fe + 0.5]
        entry['class'] = 'video' if before else 'engine'
        result.append(entry)
        print(entry['class'], j['name'], 'first error', fe, 'freezes', entry['freezes'][:3], flush=True)
    (HERE / ('census-skipped.json' if os.environ.get('CENSUS_ONLY_SKIPPED') else 'census-classified.json')).write_text(json.dumps(dict(skipped=skipped, rows=result), ensure_ascii=False, indent=1), encoding='utf-8')
    from collections import Counter
    print(Counter(e['class'] for e in result), 'skipped (not counted by user)', len(skipped))


if __name__ == '__main__':
    main()
