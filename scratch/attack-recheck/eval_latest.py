"""エンジン側に分類した試合を、最新の実験版（v87l）で解析し直した結果で採点する。

usage: py -3.11 scratch/attack-recheck/eval_latest.py [tag]
今の PPT Lab の結果（lab-census.json）と、out/<名前>-<tag>/ の結果で、火力の矛盾・ミノ順の警告を比べる。
"""
import json, sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from compare import check, find_autosave  # noqa: E402


def main():
    tag = sys.argv[1] if len(sys.argv) > 1 else 'v87lw2'
    census = {(r['video'], r['index']): r for r in json.loads((HERE / 'lab-census.json').read_text(encoding='utf-8'))}
    rows = json.loads((HERE / 'census-classified.json').read_text(encoding='utf-8'))['rows']
    rows += json.loads((HERE / 'census-skipped.json').read_text(encoding='utf-8'))['rows']
    out = []
    for r in rows:
        if r['class'] != 'engine':
            continue
        before = census[(r['video'], r['index'])]
        auto = find_autosave(HERE / 'out' / f"{r['name']}-{tag}")
        if not auto:
            out.append(dict(name=r['name'], result='not run')); continue
        c = check(auto, before.get('winner', ''))
        now_bad, now_order = bool(c['bad']), len(c['queue'])
        was = bool(before.get('attack_bad')) or bool(before.get('order_warnings'))
        fixed = not now_bad and not now_order
        out.append(dict(name=r['name'], before_attack=bool(before.get('attack_bad')), before_order=before.get('order_warnings', 0),
                        after_attack=now_bad, after_order=now_order,
                        result='fixed' if fixed else 'partly' if (now_bad < bool(before.get('attack_bad')) or now_order < before.get('order_warnings', 0)) else 'not fixed'))
    (HERE / f'latest-eval-{tag}.json').write_text(json.dumps(out, ensure_ascii=False, indent=1), encoding='utf-8')
    from collections import Counter
    print(Counter(o['result'] for o in out))
    for o in out:
        if o['result'] != 'fixed':
            print(o)


if __name__ == '__main__':
    main()
