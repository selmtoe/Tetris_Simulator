"""最新の実験版エンジン（v87l）で解析し直して直った試合を、PPT Lab の解析結果に書き込む。

usage: py -3.11 tools/ppt-lab/apply_latest_engine.py            # 試すだけ（何も書き換えない）
       py -3.11 tools/ppt-lab/apply_latest_engine.py --apply    # 書き換える（先にバックアップ）

対象: scratch/attack-recheck/latest-eval-v87lw2.json の result == 'fixed' の試合。
新しい結果: scratch/attack-recheck/out/<名前>-v87lw2/match_001（切り抜きをつないだ動画で解析したもの）。

書き換えるもの（試合フォルダ match_XXX）:
- autosave/latest_editing_autosave.v2.json: 新しい手順。source と playerNames は元のまま。
  session の時刻は元の動画の時刻に直す（新旧の開始時刻のずれは、同じ手の時刻の差の中央値で求める）。
- simulator/*_recovered.json（元のファイル名のまま）: 新しい内容。input・sourceRange・playerNames は元の動画に合わせる。
- simulator/*_links.html と *_report.html: 新しい内容（元のファイル名）。*.url は元のまま。
- batch-results.json のその試合: quality_warning を新しい結果に、p1_phases / p2_phases を新しい手数に。
バックアップ: <解析フォルダ>/backups/latest-engine-<日時>/（試合フォルダ丸ごとと batch-results.json）。
"""
from __future__ import annotations

import json
import shutil
import statistics
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
RECHECK = ROOT / 'scratch' / 'attack-recheck'
TAG = 'v87lw2'


def load(path: Path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def save(path: Path, data) -> None:
    tmp = path.with_suffix(path.suffix + '.tmp')
    tmp.write_text(json.dumps(data, ensure_ascii=False), encoding='utf-8')
    tmp.replace(path)


def places(labels: list) -> list:
    return [r for r in labels if isinstance(r, list) and len(r) > 7 and r[3] == 'place']


def start_shift(old: dict, new: dict) -> float | None:
    """同じ手（ミノ・置き場所が同じ）の時刻の差の中央値（秒）。旧の開始 + 差 = 新の開始。"""
    best = []
    for lag in (-2, -1, 0, 1, 2):          # 新しい結果は開始の空の手が 1 つ多いことがある
        diffs = []
        for side in ('p1', 'p2'):
            a, b = places(old['labels'][side]), places(new['labels'][side])
            for i, x in enumerate(a[:30]):
                j = i + lag
                if 0 <= j < len(b) and isinstance(x[7], list) and x[7] and x[7] == b[j][7]:
                    diffs.append((int(x[1]) - int(b[j][1])) / 1000)
        if len(diffs) > len(best):
            best = diffs
    return statistics.median(best) if len(best) >= 5 else None


def main(apply: bool) -> int:
    fixed = [e['name'] for e in load(RECHECK / f'latest-eval-{TAG}.json') if e['result'] == 'fixed']
    census = {r['name']: r for r in load(RECHECK / 'census-classified.json')['rows']}
    videos = {v['id']: v for v in json.load(urllib.request.urlopen('http://127.0.0.1:8790/api/videos'))['videos']}
    stamp = time.strftime('%Y%m%d-%H%M%S')
    plan, problems = [], []
    for name in fixed:
        row = census.get(name)
        if not row:
            problems.append((name, 'not in census')); continue
        manifest = Path(videos[row['video']]['manifest'])
        folder = manifest.parent / f"match_{int(row['index']):03d}"
        new = RECHECK / 'out' / f'{name}-{TAG}' / 'match_001'
        old_auto, new_auto = folder / 'autosave' / 'latest_editing_autosave.v2.json', new / 'autosave' / 'latest_editing_autosave.v2.json'
        if not old_auto.is_file() or not new_auto.is_file():
            problems.append((name, 'missing autosave')); continue
        old, cur = load(old_auto), load(new_auto)
        short = [s for s in ('p1', 'p2') if len(places(cur['labels'][s])) < 0.9 * len(places(old['labels'][s]))]
        if short:
            problems.append((name, 'new result is much shorter (match ended early): ' + ','.join(short))); continue
        shift = start_shift(old, cur)
        if shift is None or abs(shift) > 1.0:
            problems.append((name, f'start shift unclear: {shift}')); continue
        plan.append((name, row, manifest, folder, new, old, cur, shift))
        print(f'{name}: shift {shift * 1000:+.0f} ms, moves p1 {len(old["labels"]["p1"])}->{len(cur["labels"]["p1"])} '
              f'p2 {len(old["labels"]["p2"])}->{len(cur["labels"]["p2"])}')
    print('ready', len(plan), 'problems', problems)
    if not apply:
        return 0
    backed: set[Path] = set()
    for name, row, manifest, folder, new, old, cur, shift in plan:
        backup = manifest.parent / 'backups' / f'latest-engine-{stamp}'
        backup.mkdir(parents=True, exist_ok=True)
        if manifest not in backed:
            shutil.copy2(manifest, backup / manifest.name)
            backed.add(manifest)
        shutil.copytree(folder, backup / folder.name)
        old_session = old['session']
        new_start = float(old_session['sourceStartSeconds']) - shift
        duration = float(cur['session']['videoDurationSeconds'])
        cur['source'] = old['source']
        cur['playerNames'] = old.get('playerNames', cur.get('playerNames'))
        cur['session'] = dict(cur['session'], sourceStartSeconds=round(new_start, 6),
                              sourceEndSeconds=round(new_start + duration, 6),
                              sourceVideoDurationSeconds=old_session.get('sourceVideoDurationSeconds'))
        save(folder / 'autosave' / 'latest_editing_autosave.v2.json', cur)
        sim_old, sim_new = folder / 'simulator', new / 'simulator'
        old_rec = next(sim_old.glob('*_recovered.json'))
        rec_old, rec_new = load(old_rec), load(next(sim_new.glob('*_recovered.json')))
        rec_new['input'] = rec_old['input']
        rec_new['playerNames'] = rec_old.get('playerNames', rec_new.get('playerNames'))
        span = float(rec_new['sourceRange']['endSeconds']) - float(rec_new['sourceRange']['startSeconds'])
        rec_new['sourceRange'] = dict(rec_old['sourceRange'], startSeconds=round(new_start, 6),
                                      endSeconds=round(new_start + span, 6))
        save(old_rec, rec_new)
        stem = old_rec.name[:-len('_recovered.json')]
        for suffix in ('_recovered_links.html', '_recovered_report.html'):
            src = next(sim_new.glob('*' + suffix), None)
            if src:
                shutil.copy2(src, sim_old / (stem + suffix))
        batch = load(manifest)
        item = next(m for m in batch['matches'] if int(m.get('index') or 0) == int(row['index']))
        item['quality_warning'] = cur.get('recoveryQuality', item.get('quality_warning'))
        item['p1_phases'] = len(cur['labels']['p1'])
        item['p2_phases'] = len(cur['labels']['p2'])
        item['reanalysis'] = {'engine': 'v87l (event model gate 6)', 'date': stamp, 'backup': str(backup)}
        save(manifest, batch)
        print('written', name)
    return 0


if __name__ == '__main__':
    raise SystemExit(main('--apply' in sys.argv))
