"""PPT Lab の全試合の健康診断: 解析失敗・品質警告・火力の矛盾・ミノの順番の警告を数える。

usage: py -3.11 scratch/attack-recheck/lab_census.py [out.json]
読むだけ（何も書き換えない）。PPT Lab のサーバー（127.0.0.1:8790）から動画と試合の一覧を取る。
"""
from __future__ import annotations
import json, sys, urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from compare import check  # noqa: E402

API = 'http://127.0.0.1:8790'


def get(path):
    return json.load(urllib.request.urlopen(API + path))


def main():
    out_path = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE / 'lab-census.json'
    rows = []
    for v in get('/api/videos')['videos']:
        manifest = Path(v.get('manifest') or '')
        if not manifest.is_file():
            continue
        batch = json.loads(manifest.read_text(encoding='utf-8-sig'))
        status = {int(m.get('index') or 0): m for m in batch.get('matches') or []}
        try:
            api = {int(m['index']): m for m in get(f"/api/videos/{v['id']}/matches")['matches']}
        except Exception:  # noqa: BLE001
            api = {}
        for index, item in sorted(status.items()):
            if not index:
                continue
            a = api.get(index, {})
            row = dict(video=v['id'], source=v.get('source', ''), title=v.get('title', '')[:40], index=index,
                       status=str(item.get('status') or ''), failed=bool(a.get('failed')),
                       suspicious=bool((item.get('quality_warning') or {}).get('suspicious')),
                       winner=str(a.get('winner') or ''))
            auto = manifest.parent / f'match_{index:03d}' / 'autosave' / 'latest_editing_autosave.v2.json'
            if auto.is_file():
                try:
                    c = check(auto, row['winner'])
                    row['attack_bad'] = c['bad']
                    row['order_warnings'] = len(c['queue'])
                    row['order_first'] = c['queue'][:2]
                except Exception as error:  # noqa: BLE001
                    row['check_error'] = str(error)[:120]
            else:
                row['no_autosave'] = True
            rows.append(row)
    out_path.write_text(json.dumps(rows, ensure_ascii=False, indent=0), encoding='utf-8')
    n = len(rows)
    failed = [r for r in rows if r['failed'] or r['status'] in ('failed', 'needs_correction') or r.get('no_autosave')]
    bad = [r for r in rows if r.get('attack_bad')]
    order = [r for r in rows if r.get('order_warnings')]
    susp = [r for r in rows if r['suspicious']]
    anyp = [r for r in rows if r in failed or r.get('attack_bad') or r.get('order_warnings')]
    print('videos', len({r['video'] for r in rows}), 'matches', n)
    print('analysis failed / needs correction / no result', len(failed))
    print('attack inconsistent', len(bad))
    print('piece-order warnings', len(order))
    print('quality warning (suspicious)', len(susp))
    print('any of failed/attack/order', len(anyp))
    print('check errors', sum('check_error' in r for r in rows))


if __name__ == '__main__':
    main()
