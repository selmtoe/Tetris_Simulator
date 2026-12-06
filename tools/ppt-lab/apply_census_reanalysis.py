"""検証セット（test-clips/lab-census-1206 の 70 試合）を今の本番設定で解析し直して直った試合を、PPT Lab の解析結果に書き込む。

usage: py -3.11 tools/ppt-lab/apply_census_reanalysis.py            # 試すだけ（何も書き換えない）
       py -3.11 tools/ppt-lab/apply_census_reanalysis.py --apply    # 書き換える（先にバックアップ）

対象: scratch/census-1206/census-eval-s1-v96b.json で、PPT Lab の今の結果がおかしく（火力の矛盾か順番の警告）、
s1（本番と同じエンジン v92i ＋ tools/engine-settings.json の設定）では正常になった試合。
新しい結果: scratch/census-1206/out/<名前>-s1/match_001。書き換え方とバックアップは apply_latest_engine.py と同じ。
"""
from __future__ import annotations

import json
import shutil
import sys
import time
import urllib.request
from pathlib import Path

from apply_latest_engine import ROOT, load, places, save, start_shift

CENSUS = ROOT / 'scratch' / 'census-1206'
TAG = 's1'
ENGINE = 'v92i + engine-settings s1-v92i-hm9 (census re-analysis)'


def rows() -> dict:
    out = {}
    for path in (ROOT / 'scratch' / 'attack-recheck' / 'census-classified.json', CENSUS / 'census-new3-classified.json'):
        for r in load(path)['rows']:
            out.setdefault(r['name'], r)
    return out


def main(apply: bool) -> int:
    ev = load(CENSUS / 'census-eval-s1-v96b.json')
    fixed = [e['name'] for e in ev
             if (e['now']['bad'] or e['now']['order']) and not e[TAG]['bad'] and not e[TAG]['order']]
    census = rows()
    videos = {v['id']: v for v in json.load(urllib.request.urlopen('http://127.0.0.1:8790/api/videos'))['videos']}
    stamp = time.strftime('%Y%m%d-%H%M%S')
    plan, problems = [], []
    for name in fixed:
        row = census.get(name)
        if not row or row['video'] not in videos:
            problems.append((name, 'video not found')); continue
        manifest = Path(videos[row['video']]['manifest'])
        folder = manifest.parent / f"match_{int(row['index']):03d}"
        new = CENSUS / 'out' / f'{name}-{TAG}' / 'match_001'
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
        print(f'{name}: shift {shift * 1000:+.0f} ms, moves p1 {len(places(old["labels"]["p1"]))}->{len(places(cur["labels"]["p1"]))} '
              f'p2 {len(places(old["labels"]["p2"]))}->{len(places(cur["labels"]["p2"]))}')
    print('ready', len(plan), 'of', len(fixed), 'problems', problems)
    if not apply:
        return 0
    backed: set[Path] = set()
    for name, row, manifest, folder, new, old, cur, shift in plan:
        backup = manifest.parent / 'backups' / f'census-reanalysis-{stamp}'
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
        item['reanalysis'] = {'engine': ENGINE, 'date': stamp, 'backup': str(backup)}
        save(manifest, batch)
        print('written', name)
    return 0


if __name__ == '__main__':
    raise SystemExit(main('--apply' in sys.argv))
