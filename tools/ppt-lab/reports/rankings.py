"""プレイヤーランキング・人気テンプレ・テンプレ相性の集計（読むだけ。何も書き換えない）。

入力: 公開用に書き出したデータ dist/lab/data（PPT Lab の同期で作られる）。
  - videos.json             動画一覧（uploadDate で時系列に並べる）
  - matches/<video>.json    試合ごとの p1 / p2（名前確認済みの表示名）, winner, p1Opening / p2Opening
  - players/<id>-all.json   プレイヤーごとの PPS（playerstats.py の方式）

集計方法:
  1. 対象試合 = winner が p1 / p2 の試合（引き分け・未判定・解析失敗は除く）。
     名前が空、または両者が同名の試合も除く。
  2. Elo: 動画の公開日 → 試合番号の順に、全員 1500 から K=24 で更新。
     試合数が少ない人ほど偏るので、ランキングは MIN_GAMES 試合以上の人だけ載せる。
  3. Bradley-Terry: 全試合をまとめて「強さ」を最尤推定（順番に左右されない）。
     強さは平均 1500 の Elo 換算で表示（差 400 = 勝率 約 91%）。
     対戦相手のつながりが無い人がいても発散しないよう、弱い事前分布（仮想の引き分け1回ずつ）を入れる。
  4. テンプレ: 各試合の各側の開幕名（未登録＝名前が付いていない開幕は除外）。
     使用数・使用者数・勝率に加え、「期待勝率」＝ BT の強さから見た、その試合で勝つ見込みの平均。
     勝率 − 期待勝率 がプラスなら、使い手の強さ以上に勝っている（テンプレ自体の強さの目安）。
  5. 相性: テンプレA 対 テンプレB（A≠B）の勝敗。MIN_PAIR 試合以上の組だけ。
     こちらも期待勝率との差を出す。

使い方:  python tools/ppt-lab/reports/rankings.py [--data dist/lab/data] [--min-games 30]
"""
from __future__ import annotations

import argparse
import json
import math
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]


def load(data: Path):
    videos = json.loads((data / 'videos.json').read_text(encoding='utf-8'))['videos']
    videos.sort(key=lambda v: (v.get('uploadDate') or '9999', v.get('createdAt') or ''))
    games = []
    for video in videos:
        path = data / 'matches' / f"{video['id']}.json"
        if not path.is_file():
            continue
        for row in json.loads(path.read_text(encoding='utf-8')).get('matches') or []:
            p1, p2, winner = (row.get('p1') or '').strip(), (row.get('p2') or '').strip(), row.get('winner')
            if row.get('failed') or winner not in ('p1', 'p2') or not p1 or not p2 or p1 == p2:
                continue
            games.append({'video': video['id'], 'date': video.get('uploadDate') or '', 'p1': p1, 'p2': p2,
                          'winner': winner, 'o1': row.get('p1Opening') or '', 'o2': row.get('p2Opening') or ''})
    pps = {}
    for path in (data / 'players').glob('*-all.json'):
        item = json.loads(path.read_text(encoding='utf-8'))
        pps[item['name']] = item.get('pps') or {}
    return games, pps


def elo(games, k=24.0):
    rating = defaultdict(lambda: 1500.0)
    peak = defaultdict(lambda: 1500.0)
    for g in games:
        a, b = g['p1'], g['p2']
        expect = 1 / (1 + 10 ** ((rating[b] - rating[a]) / 400))
        score = 1.0 if g['winner'] == 'p1' else 0.0
        rating[a] += k * (score - expect)
        rating[b] -= k * (score - expect)
        peak[a] = max(peak[a], rating[a])
        peak[b] = max(peak[b], rating[b])
    return dict(rating), dict(peak)


def bradley_terry(games, iterations=500):
    players = sorted({g['p1'] for g in games} | {g['p2'] for g in games})
    wins = defaultdict(float)
    pair = defaultdict(float)
    for g in games:
        w, l = (g['p1'], g['p2']) if g['winner'] == 'p1' else (g['p2'], g['p1'])
        wins[w] += 1
        pair[frozenset((w, l))] += 1
    # 事前分布: 平均的な仮想プレイヤー「*」と1勝1敗
    for p in players:
        wins[p] += 1
        pair[frozenset((p, '*'))] += 2
    strength = {p: 1.0 for p in players}
    strength['*'] = 1.0
    neighbours = defaultdict(list)
    for key, n in pair.items():
        a, b = tuple(key)
        neighbours[a].append((b, n))
        neighbours[b].append((a, n))
    for _ in range(iterations):
        new = {}
        for p in players:
            denom = sum(n / (strength[p] + strength[q]) for q, n in neighbours[p])
            new[p] = wins[p] / denom if denom else strength[p]
        mean = math.exp(sum(math.log(v) for v in new.values()) / len(new))
        strength = {p: v / mean for p, v in new.items()}
        strength['*'] = 1.0
    return {p: 1500 + 400 * math.log10(strength[p]) for p in players}


def expect(bt, a, b):
    return 1 / (1 + 10 ** ((bt[b] - bt[a]) / 400))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--data', type=Path, default=ROOT / 'dist' / 'lab' / 'data')
    parser.add_argument('--min-games', type=int, default=30)
    parser.add_argument('--min-opening', type=int, default=30)
    parser.add_argument('--min-pair', type=int, default=15)
    parser.add_argument('--json', type=Path, help='結果を JSON でも保存する')
    args = parser.parse_args()

    games, pps = load(args.data)
    rating, peak = elo(games)
    bt = bradley_terry(games)

    record = defaultdict(lambda: {'games': 0, 'wins': 0, 'opponents': set(), 'last': ''})
    for g in games:
        for side, other in (('p1', 'p2'), ('p2', 'p1')):
            r = record[g[side]]
            r['games'] += 1
            r['wins'] += g['winner'] == side
            r['opponents'].add(g[other])
            r['last'] = max(r['last'], g['date'])
    players = []
    for name, r in record.items():
        if r['games'] < args.min_games:
            continue
        p = pps.get(name) or {}
        players.append({'name': name, 'bt': round(bt[name]), 'elo': round(rating[name]), 'peak': round(peak[name]),
                        'games': r['games'], 'winRate': round(r['wins'] / r['games'], 3),
                        'opponents': len(r['opponents']), 'pps': p.get('value'), 'ppsReliable': p.get('reliable'),
                        'last': r['last']})
    players.sort(key=lambda x: -x['bt'])

    usage = defaultdict(lambda: {'uses': 0, 'wins': 0, 'expected': 0.0, 'users': defaultdict(int)})
    pairs = defaultdict(lambda: {'games': 0, 'wins': 0, 'expected': 0.0})
    sides_with_opening = 0
    for g in games:
        for side, other, mine, theirs in (('p1', 'p2', 'o1', 'o2'), ('p2', 'p1', 'o2', 'o1')):
            if not g[mine]:
                continue
            sides_with_opening += 1
            u = usage[g[mine]]
            u['uses'] += 1
            u['wins'] += g['winner'] == side
            u['expected'] += expect(bt, g[side], g[other])
            u['users'][g[side]] += 1
            if g[theirs] and g[theirs] != g[mine]:
                pr = pairs[(g[mine], g[theirs])]
                pr['games'] += 1
                pr['wins'] += g['winner'] == side
                pr['expected'] += expect(bt, g[side], g[other])
    openings = []
    for name, u in usage.items():
        if u['uses'] < args.min_opening:
            continue
        top = sorted(u['users'].items(), key=lambda kv: -kv[1])[:3]
        openings.append({'name': name, 'uses': u['uses'], 'share': round(u['uses'] / (2 * len(games)), 3),
                         'users': len(u['users']), 'winRate': round(u['wins'] / u['uses'], 3),
                         'expected': round(u['expected'] / u['uses'], 3),
                         'topUsers': [f'{n}({c})' for n, c in top]})
    openings.sort(key=lambda x: -x['uses'])
    matchups = []
    for (a, b), pr in pairs.items():
        if pr['games'] < args.min_pair or a > b:
            continue
        matchups.append({'a': a, 'b': b, 'games': pr['games'], 'aWins': pr['wins'],
                         'aWinRate': round(pr['wins'] / pr['games'], 3),
                         'aExpected': round(pr['expected'] / pr['games'], 3)})
    matchups.sort(key=lambda x: -x['games'])

    result = {'games': len(games), 'sidesWithOpening': sides_with_opening,
              'players': players, 'openings': openings, 'matchups': matchups}
    if args.json:
        args.json.write_text(json.dumps(result, ensure_ascii=False, indent=1), encoding='utf-8')
    print(json.dumps(result, ensure_ascii=False, indent=1))


if __name__ == '__main__':
    main()
