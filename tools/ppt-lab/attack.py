"""1手ごとの火力（送ったおじゃまの段数）を解析結果の labels から計算する。

火力の規則はシミュレータ（simulator/app/player-engine.js）と同じ:
- 通常の消し 1〜4 段: 0 / 1 / 2 / 4
- T-spin 1〜3 段: 2 / 4 / 6。T-spin Mini 1 / 2 段: 0 / 1
- Back-to-Back（4 段消し・T-spin・Mini の消しが続く）: +1。それ以外の消しで切れる（置くだけでは切れない）
- REN（最初の消しを 0 REN と数える）: 0,1→0 / 2,3→1 / 4,5→2 / 6,7→3 / 8〜12→4 / 13 以上→5
- パーフェクトクリア: 必ず 10（B2B・REN の加算なし）。B2B は消し方で決まる（4 段消しのパフェなら続き、それ以外は切れる）

T-spin は置き方から厳密に判定する:
- 置く前の盤面で、出現位置から左右・下・回転（SRS のキック）で動かして、置いた位置へ「回転で」入れられるかを探す
- その回転で四隅のうち 3 か所以上が埋まり、向いている側の 2 隅が埋まる（または 5 番目のキックで入った）なら通常の T-spin、
  3 か所以上でも向いている側が 1 隅なら Mini。回転以外（横移動・落下）で入れられれば普通の消しにもなり得る
- 可能な消し方が複数ある手は、その試合で相手が実際に受けたおじゃま（labels に記録）と最もよく合うものに決める

相手が受けたおじゃまは labels の 7 列目（[段数, ...]）。自分の火力は、まず自分が受ける予定のおじゃまを
相殺し、残りが相手へ行く（シミュレータと同じ）。
"""
from __future__ import annotations

import itertools
from collections import deque

WIDTH, HEIGHT = 10, 40

REN_BONUS = [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 4, 4, 5]
NORMAL_ATTACK = [0, 0, 1, 2, 4]
TSPIN_ATTACK = [0, 2, 4, 6]
MINI_ATTACK = [0, 0, 1]          # Mini 1 段 / 2 段
PLACED_ACTIONS = ('place', 'place_skipped', 'spawn_skipped', 'end')
PERFECT_CLEAR_ATTACK = 10

# T ミノ（中心からのずれ、y は下向き）。回転 0=出現向き（上向き）, 1=右, 2=下, 3=左
T_SHAPE = {
    0: ((-1, 0), (0, 0), (1, 0), (0, -1)),
    1: ((0, -1), (0, 0), (0, 1), (1, 0)),
    2: ((-1, 0), (0, 0), (1, 0), (0, 1)),
    3: ((0, -1), (0, 0), (0, 1), (-1, 0)),
}
CORNERS = ((-1, -1), (1, -1), (-1, 1), (1, 1))
FRONT_CORNERS = {0: ((-1, -1), (1, -1)), 1: ((1, -1), (1, 1)), 2: ((-1, 1), (1, 1)), 3: ((-1, -1), (-1, 1))}
# SRS のキック（x 右・y 上向き。シミュレータの runtime-config.js と同じ）
KICKS = {
    (0, 1): ((0, 0), (-1, 0), (-1, 1), (0, -2), (-1, -2)),
    (1, 0): ((0, 0), (1, 0), (1, -1), (0, 2), (1, 2)),
    (1, 2): ((0, 0), (1, 0), (1, -1), (0, 2), (1, 2)),
    (2, 1): ((0, 0), (-1, 0), (-1, 1), (0, -2), (-1, -2)),
    (2, 3): ((0, 0), (1, 0), (1, 1), (0, -2), (1, -2)),
    (3, 2): ((0, 0), (-1, 0), (-1, -1), (0, 2), (-1, 2)),
    (3, 0): ((0, 0), (-1, 0), (-1, -1), (0, 2), (-1, 2)),
    (0, 3): ((0, 0), (1, 0), (1, 1), (0, -2), (1, -2)),
}
SPAWN = (4, 19, 0)      # 40 段の盤面で、見えている 20 段（20〜39 段目）のすぐ上


def decode_board(text) -> list[str] | None:
    """'11._L___...' → 40 段の行（上から）。'' は空の盤面。形式が違えば None。"""
    if text is None:
        return None
    if text == '':
        return ['_' * WIDTH] * HEIGHT
    try:
        head, body = str(text).split('.', 1)
        empty = int(head, 36)
    except ValueError:
        return None
    rows = [body[i:i + WIDTH] for i in range(0, len(body), WIDTH)]
    if empty + len(rows) != HEIGHT or any(len(r) != WIDTH for r in rows):
        return None
    return ['_' * WIDTH] * empty + rows


def _filled(board: list[str], x: int, y: int) -> bool:
    return x < 0 or x >= WIDTH or y < 0 or y >= HEIGHT or board[y][x] != '_'


def _fits(board: list[str], x: int, y: int, r: int) -> bool:
    return all(not _filled(board, x + dx, y + dy) for dx, dy in T_SHAPE[r])


def t_spin_options(board: list[str], target: tuple[int, int, int]) -> dict:
    """置く前の盤面 board で、T を target=(x, y, 回転) に置く入れ方を全部調べる。

    返り値: {'full': 通常の T-spin で入れられる, 'plain': T-spin でない入れ方がある,
             'mini': Mini にしかならない回転で入れられる, 'reachable': そもそも入れられる}
    """
    result = {'full': False, 'plain': False, 'mini': False, 'reachable': False}
    if not _fits(board, *target):
        return result
    tx, ty, tr = target
    corners = sum(_filled(board, tx + dx, ty + dy) for dx, dy in CORNERS)
    front = sum(_filled(board, tx + dx, ty + dy) for dx, dy in FRONT_CORNERS[tr])
    start = SPAWN
    while not _fits(board, *start) and start[1] > 1:
        start = (start[0], start[1] - 1, start[2])
    if not _fits(board, *start):
        return result
    seen = {start}
    queue = deque([start])
    if start == target:
        result['plain'] = result['reachable'] = True
    while queue:
        x, y, r = queue.popleft()
        for dx, dy in ((-1, 0), (1, 0), (0, 1)):
            nxt = (x + dx, y + dy, r)
            if _fits(board, *nxt):
                if nxt == target:
                    result['plain'] = result['reachable'] = True
                if nxt not in seen:
                    seen.add(nxt)
                    queue.append(nxt)
        for nr in ((r + 1) % 4, (r + 3) % 4):
            for index, (kx, ky) in enumerate(KICKS[(r, nr)]):
                nxt = (x + kx, y - ky, nr)
                if not _fits(board, *nxt):
                    continue
                if nxt == target:
                    result['reachable'] = True
                    if corners >= 3 and (front == 2 or index == 4):
                        result['full'] = True
                    elif corners >= 3:
                        result['mini'] = True
                    else:
                        result['plain'] = True
                if nxt not in seen:
                    seen.add(nxt)
                    queue.append(nxt)
                break   # SRS は最初に入れたキックで決まる
    return result


def _cells(rows: list[str]) -> int:
    return sum(WIDTH - row.count('_') for row in rows)


def parse_moves(labels: list) -> list[dict]:
    """labels（1人ぶん）→ 置いた手の一覧。T の消しは、置き方から可能な消し方（full / mini / plain）を全部出す。"""
    moves = []
    before = ['_' * WIDTH] * HEIGHT
    for row in labels:
        # 置いた手は 'place' のほかに 'place_skipped'（表示時間 0 の手。おじゃまが入ることもある）・
        # 'spawn_skipped'・'end'（試合の最後の手）がある。設置情報があれば全部手として数える
        if (not isinstance(row, list) or len(row) < 13 or row[3] not in PLACED_ACTIONS
                or not isinstance(row[7], list) or row[7][0] not in 'IOTLJSZ' or not row[7][0]):
            continue
        placement = row[7]
        piece = placement[0]
        try:
            x, y, rot, lines = int(placement[1]), int(placement[2]), int(placement[3]), int(placement[4])
        except (TypeError, ValueError, IndexError):
            continue
        garbage = row[6][0] if isinstance(row[6], list) and row[6] and isinstance(row[6][0], (int, float)) else 0
        placed = decode_board(row[12])
        after = decode_board(row[11])
        move = {'t': int(row[0]), 'piece': piece, 'lines': lines, 'garbage': int(garbage),
                'options': ('plain',), 'pc': False, 'boardOk': placed is not None}
        if placed is not None and lines > 0:
            move['pc'] = _cells(placed) == lines * WIDTH
        if piece == 'T' and lines > 0:
            found = t_spin_options(before, (x, y, rot % 4))
            move['reachable'] = found['reachable']
            options = tuple(kind for kind in ('full', 'mini', 'plain') if found[kind])
            move['options'] = options or ('plain',)
        moves.append(move)
        if after is not None:
            before = after
        elif placed is not None:
            before = placed
    return moves


def score_moves(moves: list[dict], choice: dict[int, str] | None = None, ren_table=REN_BONUS) -> list[dict]:
    """choice: 手の番号 → 'full' / 'mini' / 'plain'（指定が無ければ options の先頭）。
    各手に attack / kind / ren / b2b を付けた写しを返す。"""
    out = []
    ren, b2b = -1, False
    for number, move in enumerate(moves):
        lines = move['lines']
        spin = (choice or {}).get(number) or move['options'][0]
        attack, kind, b2b_bonus = 0, '', False
        if lines > 0:
            ren += 1
            eligible = lines == 4 or spin in ('full', 'mini')
            if move['pc']:
                # パーフェクトクリアは必ず 10。B2B は消し方で決まる（4 段消し・T-spin なら続き、それ以外は切れる）
                attack, kind = PERFECT_CLEAR_ATTACK, 'PC'
            else:
                if spin == 'full':
                    attack, kind = TSPIN_ATTACK[min(lines, 3)], 'TS' + str(lines)
                elif spin == 'mini':
                    attack, kind = MINI_ATTACK[min(lines, 2)], 'TSM' + str(lines)
                else:
                    attack, kind = NORMAL_ATTACK[lines], 'L' + str(lines)
                if eligible and b2b:
                    attack += 1
                    b2b_bonus = True
                attack += ren_table[min(ren, len(ren_table) - 1)]
            b2b = eligible
        else:
            ren = -1
        out.append({**move, 'spin': spin if lines > 0 and move['piece'] == 'T' else '', 'attack': attack,
                    'kind': kind, 'ren': ren, 'b2b': b2b, 'b2bBonus': b2b_bonus})
    return out


MERGE_MS = 350      # せり上がる瞬間から、相手がこの時間以内に撃った火力も一緒にせり上がる（PPT の仕様。T-spin は演出が長く、記録の時刻が 0.33 秒遅れた例あり）


def _take(queue: list, amount: int) -> int:
    """待ち行列（[送った時刻, 段数] の古い順）から amount 段を取り除き、取れた段数を返す。"""
    taken = 0
    while amount and queue:
        part = min(amount, queue[0][1])
        queue[0][1] -= part
        amount -= part
        taken += part
        if queue[0][1] == 0:
            queue.pop(0)
    return taken


def exchange(p1: list[dict], p2: list[dict]) -> dict:
    """相殺を含めて火力のやり取りをたどり、記録と合わないところを数える。

    - unexplained: 受けた段数が、待っている火力のかたまり（先頭から何個か）の和に一致しない。
      待っている段数より多い（送った火力が足りない）か、1 回の火力が分割されたことになる（あり得ない）
    いつ届くか（届くまでの時間）は見ない。相殺の応酬の演出などで遅れることがあり、段数が合っていれば問題ないため。
    stale / staleEvents は互換のために残してあり、常に 0 / 空。
    """
    events = sorted([(m['t'], 'p1', n, m) for n, m in enumerate(p1)] +
                    [(m['t'], 'p2', n, m) for n, m in enumerate(p2)], key=lambda e: e[0])
    pending = {'p1': [], 'p2': []}
    stat = {'sent': {'p1': 0, 'p2': 0}, 'cancelled': {'p1': 0, 'p2': 0}, 'received': {'p1': 0, 'p2': 0},
            'unexplained': 0, 'unexplainedEvents': [], 'stale': 0, 'staleEvents': [], 'orderFlipped': []}
    fired = set()
    split_open = {'p1': None, 'p2': None}

    def fire(side, number, move):
        if (side, number) in fired:
            return
        fired.add((side, number))
        attack = move['attack']
        if attack:
            other = 'p2' if side == 'p1' else 'p1'
            stat['sent'][side] += attack
            cancel = _take(pending[side], attack)
            stat['cancelled'][side] += cancel
            if attack > cancel:
                pending[other].append([move['t'], attack - cancel])

    def merge(k, t, side):
        # PPT の同時せり上がり: せり上がる瞬間に相手がちょうど撃った火力（直後 MERGE_MS 以内）も一緒にせり上がる
        other = 'p2' if side == 'p1' else 'p1'
        for t2, side2, number2, move2 in events[k + 1:]:
            if t2 > t + MERGE_MS:
                break
            if side2 == other and move2['attack']:
                fire(side2, number2, move2)

    def fits(side, garbage):
        # 1 回の火力（相殺で減った残りも含めて）は、まとめて一度にせり上がる（あとで残りが別にせり上がることはない）。
        # 待っている火力のどれがせり上がるかは、先に送られた順とは限らない（データで確認。順に限ると 12 試合が合わない）。
        # 丸ごとの火力を何個か足して受けた段数になる組み合わせを探し（少ない個数・先に送られた順を優先）、
        # 見つかればそれらを列の先頭に並べ替えておく（このあと先頭から取り除かれる）
        chunks = pending[side]
        count = len(chunks)
        for size in range(1, min(count, 6) + 1):
            for combo in itertools.combinations(range(count), size):
                if sum(chunks[i][1] for i in combo) == garbage:
                    chosen = set(combo)
                    pending[side] = [chunks[i] for i in combo] + [chunks[i] for i in range(count) if i not in chosen]
                    return True
        return False

    def receive(t, side, garbage):
        stat['received'][side] += garbage
        # 一度に撃った火力は分割されない: 受けた段数は、待っている火力のかたまりの先頭からの和に一致するはず
        chunks = [part for _sent, part in pending[side]]
        total = sum(chunks)
        if garbage > total:
            stat['unexplained'] += garbage - total
            stat['unexplainedEvents'].append({'t': t, 'side': side, 'garbage': garbage,
                                              'pending': total, 'chunks': chunks})
            split_open[side] = None
        elif not fits(side, garbage):
            # 解析の記録では、1 回のせり上がりが続く 2 手に分かれて残ることがある（演出の途中を読んだもの）。
            # 残りが次にせり上がる手でちょうど埋まれば 1 回として扱い、埋まらなければ矛盾にする
            if split_open[side] is None:
                split_open[side] = {'t': t, 'side': side, 'garbage': garbage, 'pending': garbage - 1,
                                    'chunks': chunks, 'split': True}
        else:
            split_open[side] = None
        _take(pending[side], garbage)

    for k, (t, side, number, move) in enumerate(events):
        garbage = move['garbage']
        if garbage and move['attack']:
            # 消しとせり上がりが同じ手: ふつうは先にこの手の火力で相殺し、残りがせり上がる（データで確認）。
            # その順で段数が合わず、せり上がりが先なら合うときだけ、そちらと解釈して記録しておく（約 1 万手中 50 手）
            saved = ([list(c) for c in pending['p1']], [list(c) for c in pending['p2']], set(fired),
                     dict(stat['sent']), dict(stat['cancelled']))
            fire(side, number, move)
            merge(k, t, side)
            if not fits(side, garbage):
                cancel_first = ([list(c) for c in pending['p1']], [list(c) for c in pending['p2']], set(fired),
                                dict(stat['sent']), dict(stat['cancelled']))
                pending['p1'], pending['p2'] = saved[0], saved[1]
                fired.clear(); fired.update(saved[2])
                stat['sent'], stat['cancelled'] = saved[3], saved[4]
                merge(k, t, side)
                if fits(side, garbage):
                    receive(t, side, garbage)
                    fire(side, number, move)
                    stat['orderFlipped'].append({'t': t, 'side': side, 'garbage': garbage, 'attack': move['attack']})
                    continue
                pending['p1'], pending['p2'] = cancel_first[0], cancel_first[1]
                fired.clear(); fired.update(cancel_first[2])
                stat['sent'], stat['cancelled'] = cancel_first[3], cancel_first[4]
            receive(t, side, garbage)
            continue
        fire(side, number, move)
        if garbage:
            merge(k, t, side)
            receive(t, side, garbage)
        elif move['lines'] == 0 and split_open[side] is not None:
            # 分かれた残りが、次の（消さずに置いた）手でせり上がっていない
            stat['unexplained'] += 1
            stat['unexplainedEvents'].append(split_open[side])
            split_open[side] = None
    for side in ('p1', 'p2'):
        if split_open[side] is not None:
            stat['unexplained'] += 1
            stat['unexplainedEvents'].append(split_open[side])
    stat['left'] = {side: sum(part for _sent, part in pending[side]) for side in pending}
    return stat


MAX_EXHAUSTIVE = 1024


def resolve_parsed(parsed: dict, ren_table=REN_BONUS) -> dict:
    """消し方が決まらない手を、相手が実際に受けたおじゃまと最もよく合うように決める。"""
    unknown = [(side, n) for side in ('p1', 'p2') for n, m in enumerate(parsed[side]) if len(m['options']) > 1]

    def run(assign: dict):
        choice = {'p1': {}, 'p2': {}}
        for (side, n), value in assign.items():
            choice[side][n] = value
        scored = {side: score_moves(parsed[side], choice[side], ren_table) for side in ('p1', 'p2')}
        stat = exchange(scored['p1'], scored['p2'])
        # 記録と合わない段数（足りない・届かない）が最も少ない組み合わせを選ぶ。最後まで待っていた分は軽く見る。
        # 同点なら options の先に書いた消し方（full → mini → plain）を選ぶ
        order = sum(parsed[key[0]][key[1]]['options'].index(value) for key, value in assign.items())
        cost = stat['unexplained'] * 4 + stat['left']['p1'] + stat['left']['p2']
        return (cost, order), scored, stat

    default = {key: parsed[key[0]][key[1]]['options'][0] for key in unknown}
    best = run(default)
    combos = 1
    for side, n in unknown:
        combos *= len(parsed[side][n]['options'])
    if unknown and combos <= MAX_EXHAUSTIVE:
        for values in itertools.product(*[parsed[s][n]['options'] for s, n in unknown]):
            trial = run(dict(zip(unknown, values)))
            if trial[0] < best[0]:
                best = trial
    elif unknown:
        assign = dict(default)
        improved = True
        while improved:
            improved = False
            for key in unknown:
                for value in parsed[key[0]][key[1]]['options']:
                    if value == assign[key]:
                        continue
                    trial_assign = dict(assign)
                    trial_assign[key] = value
                    trial = run(trial_assign)
                    if trial[0] < best[0]:
                        best, assign, improved = trial, trial_assign, True
    _cost, scored, stat = best
    stat['ambiguous'] = len(unknown)
    stat['exhaustive'] = combos <= MAX_EXHAUSTIVE
    return {'p1': scored['p1'], 'p2': scored['p2'], 'check': stat}


def resolve_match(labels: dict, ren_table=REN_BONUS) -> dict:
    """1試合ぶんの labels から、両者の手（火力・B2B・REN 付き）と照合結果を返す。"""
    parsed = {side: parse_moves((labels or {}).get(side) or []) for side in ('p1', 'p2')}
    return resolve_parsed(parsed, ren_table)
