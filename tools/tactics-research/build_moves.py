"""PPT Lab の全試合 → 1 手ごとの研究用データ（読むだけ。PPT Lab のデータは書き換えない）。

出力: scratch/research/moves/<video>__<index>.json.gz
  {video, index, winner, p1, p2, sides: {p1: [move...], p2: [...]}, check: {...}}
  move = {t, piece, lines, kind, attack, ren, b2b, pc, spin,
          sent, cancelled, passed,            # 自分の火力のうち相殺に使った分 / 相手へ行った分
          inBefore, oppInBefore,              # この手の直前に自分 / 相手が受ける予定のおじゃま段数
          recv, recvHoles,                    # この手でせり上がった段数と各段の穴の列（下から）
          hold, next, board}                  # board = 置いて消した後の盤面（attack.decode_board の文字列）
除外: 映像不良の試合、ぷよ相手の配信 2 本、ガチ連戦テトリス、健康診断で問題が出た試合（census-*.json）
usage: py -3.11 scratch/research/build_moves.py [workers]
"""
from __future__ import annotations
import gzip, itertools, json, sys, urllib.request
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tools' / 'ppt-lab'))
import attack as A  # noqa: E402

OUT = Path(__file__).resolve().parent / 'moves'
API = 'http://127.0.0.1:8790'
DEFECTS = {('yeiPMErPCjo', 37), ('yeiPMErPCjo', 38), ('dXk_Z8lx0mc', 1), ('toN1cDiaH58', 1), ('roDwsl-ppJo', 137)}
SKIP_STREAMS = {'6P2o1X4iiGg', 'YUMAUsgN66s', 'FqBsASdGhfU'}   # ぷよ相手 2 本、元動画が消えたガチ連戦テトリス


def youtube_id(source: str) -> str:
    for key in ('v=', 'youtu.be/', '/live/'):
        if key in source:
            return source.split(key, 1)[1][:11]
    return ''


def problem_set():
    bad = set()
    for p in (ROOT / 'scratch/attack-recheck/lab-census.json', ROOT / 'scratch/census-1206/census-new3.json'):
        for r in json.loads(p.read_text(encoding='utf-8')):
            if (r.get('failed') or r.get('status') in ('failed', 'needs_correction') or r.get('no_autosave')
                    or r.get('attack_bad') or r.get('order_warnings') or r.get('suspicious') or r.get('check_error')):
                bad.add((r['video'], int(r['index'])))
    return bad


def parse_rows(labels):
    """attack.parse_moves と同じ行を選び、盤面・HOLD・NEXT も持つ。"""
    out = []
    for row in labels:
        if (not isinstance(row, list) or len(row) < 13 or row[3] not in A.PLACED_ACTIONS
                or not isinstance(row[7], list) or row[7][0] not in 'IOTLJSZ' or not row[7][0]):
            continue
        try:
            int(row[7][1]); int(row[7][2]); int(row[7][3]); int(row[7][4])
        except (TypeError, ValueError, IndexError):
            continue
        g = row[6]
        holes = []
        if isinstance(g, list) and len(g) > 1 and isinstance(g[1], list):
            for mask in g[1]:
                holes.append([c for c in range(10) if int(mask) >> c & 1] if isinstance(mask, (int, float)) else [])
        out.append({'hold': row[4] or '', 'next': row[5] or '', 'board': row[11] if row[11] != '' else row[12],
                    'recvHoles': holes})
    return out


def exchange_log(p1, p2):
    """attack.exchange と同じ相殺のたどり方で、1 手ごとの相殺・通過・待ち段数を記録する。"""
    moves = {'p1': p1, 'p2': p2}
    events = sorted([(m['t'], 'p1', n, m) for n, m in enumerate(p1)] +
                    [(m['t'], 'p2', n, m) for n, m in enumerate(p2)], key=lambda e: e[0])
    pending = {'p1': [], 'p2': []}
    fired = set()
    log = {s: [dict(sent=0, cancelled=0, passed=0, inBefore=0, oppInBefore=0, recv=0) for _ in moves[s]] for s in moves}

    def other(s):
        return 'p2' if s == 'p1' else 'p1'

    def fire(side, number, move):
        if (side, number) in fired:
            return
        fired.add((side, number))
        a = move['attack']
        if a:
            cancel = A._take(pending[side], a)
            e = log[side][number]
            e['sent'], e['cancelled'], e['passed'] = a, cancel, a - cancel
            if a > cancel:
                pending[other(side)].append([move['t'], a - cancel])

    def merge(k, t, side):
        for t2, side2, number2, move2 in events[k + 1:]:
            if t2 > t + A.MERGE_MS:
                break
            if side2 == other(side) and move2['attack']:
                fire(side2, number2, move2)

    def fits(side, garbage):
        chunks = pending[side]
        for size in range(1, min(len(chunks), 6) + 1):
            for combo in itertools.combinations(range(len(chunks)), size):
                if sum(chunks[i][1] for i in combo) == garbage:
                    chosen = set(combo)
                    pending[side] = [chunks[i] for i in combo] + [chunks[i] for i in range(len(chunks)) if i not in chosen]
                    return True
        return False

    for k, (t, side, number, move) in enumerate(events):
        log[side][number]['inBefore'] = sum(p for _t, p in pending[side])
        log[side][number]['oppInBefore'] = sum(p for _t, p in pending[other(side)])
        garbage = move['garbage']
        fire(side, number, move)
        if garbage:
            merge(k, t, side)
            fits(side, garbage)
            A._take(pending[side], garbage)
            log[side][number]['recv'] = garbage
    return log


def one(job):
    video, yt, index, autosave, winner, names = job
    target = OUT / f'{video}__{index:03d}.json.gz'
    if target.is_file():
        return 'skip'
    try:
        labels = json.loads(Path(autosave).read_text(encoding='utf-8-sig'))['labels']
        r = A.resolve_match(labels)
        log = exchange_log(r['p1'], r['p2'])
        sides = {}
        for s in ('p1', 'p2'):
            rows = parse_rows(labels.get(s) or [])
            if len(rows) != len(r[s]):
                return 'mismatch'
            sides[s] = [dict(t=m['t'], piece=m['piece'], lines=m['lines'], kind=m['kind'], attack=m['attack'],
                             ren=m['ren'], b2b=m['b2b'], pc=m['pc'], spin=m['spin'], **log[s][n], **rows[n])
                        for n, m in enumerate(r[s])]
        doc = dict(video=video, yt=yt, index=index, winner=winner, p1=names[0], p2=names[1], sides=sides,
                   check=dict(unexplained=r['check']['unexplained'], left=r['check']['left']))
        with gzip.open(target, 'wt', encoding='utf-8') as fh:
            json.dump(doc, fh, ensure_ascii=False, separators=(',', ':'))
        return 'ok'
    except Exception as e:  # noqa: BLE001
        return 'error ' + str(e)[:80]


def main():
    workers = int(sys.argv[1]) if len(sys.argv) > 1 else 12
    OUT.mkdir(parents=True, exist_ok=True)
    bad = problem_set()
    jobs = []
    excluded = {'defect': 0, 'stream': 0, 'problem': 0, 'nofile': 0, 'nowinner': 0}
    for v in json.load(urllib.request.urlopen(API + '/api/videos'))['videos']:
        yt = youtube_id(v.get('source', ''))
        manifest = Path(v.get('manifest') or '')
        if not manifest.is_file():
            continue
        if yt in SKIP_STREAMS:
            excluded['stream'] += int(v.get('matchCount') or 0); continue
        for m in json.load(urllib.request.urlopen(f"{API}/api/videos/{v['id']}/matches"))['matches']:
            index = int(m['index'])
            if (yt, index) in DEFECTS:
                excluded['defect'] += 1; continue
            if (v['id'], index) in bad or str(m.get('failed')) == 'True':
                excluded['problem'] += 1; continue
            auto = manifest.parent / f'match_{index:03d}' / 'autosave' / 'latest_editing_autosave.v2.json'
            if not auto.is_file():
                excluded['nofile'] += 1; continue
            winner = m.get('winner') if m.get('winnerStatus') == 'ok' else ''
            if winner not in ('p1', 'p2'):
                excluded['nowinner'] += 1
                winner = ''
            p1 = m.get('p1Group') or m.get('p1') or ''
            p2 = m.get('p2Group') or m.get('p2') or ''
            jobs.append((v['id'], yt, index, str(auto), winner, (m.get('p1') or '', m.get('p2') or '')))
    print('jobs', len(jobs), 'excluded', excluded, flush=True)
    from collections import Counter
    c = Counter()
    with ProcessPoolExecutor(workers) as pool:
        for n, res in enumerate(pool.map(one, jobs, chunksize=8), 1):
            c[res.split(' ')[0]] += 1
            if res.startswith('error') and c['error'] <= 10:
                print(res, flush=True)
            if n % 500 == 0:
                print(n, dict(c), flush=True)
    print('done', dict(c), flush=True)
    (OUT.parent / 'build-summary.json').write_text(json.dumps(dict(jobs=len(jobs), excluded=excluded, result=dict(c)), ensure_ascii=False, indent=1), encoding='utf-8')


if __name__ == '__main__':
    main()
