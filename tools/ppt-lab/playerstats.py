"""プレイヤー1人ぶんの集計（対戦相手ごとの戦績・PPS）。

PPS（1秒あたりに置いたミノ数）は、解析結果の1手ごとの時刻（autosave の labels）から出す。
1手の時間 = そのミノが操作中になってから次のミノに移るまで（NEXT が進んだ時刻の差）。

数える手（2026-11-19 に変更。体感の速さの順番と全員一致した方式）:
- 試合の最初の 30 手は数えない。開幕は決めておいた形を置くので誰でも速く、
  試合数が少ない人・短い試合が多い人ほど PPS が高く出ていた。
- ライン消去した手は数えない（labels の設置情報の消去ライン数で判定）。消去の演出時間は
  消した手そのものの時間に入るので、消去の多い人ほど遅く出ていた。
- 3 秒を超える手（REN の対面で待つ「カサカサ」、解析の切れ目など）は数えない。
- PPS = 数えた手数 ÷ 数えた時間（全試合まとめて）。数えた手が 200 手未満なら参考値。
- 試合の最後の手（勝敗が決まった後の時間を含む）と開始の合図は、もともと labels の
  place に入らないので数えない。

APM（1分あたりに出した火力）は、attack.py で1手ごとの火力（B2B・REN・T-spin・パフェ込み）を出して数える
（2026-11-29 追加）:
- 火力は相殺に使った分も含めた、出した火力の合計。
- 時間は試合開始から、その人の最後の手が終わるまで。
- 火力のつじつまが試合の途中で合わない試合（解析が壊れている）は数えない。
  負けた側の最後の 6 手で起きた食い違いは、終了直前の解析の乱れなので無視する。
- APM = 数えた試合の火力の合計 ÷ 数えた試合の時間の合計（分）。10 分未満なら参考値。

火力の内訳（六角形のグラフ。2026-11-29 追加）: 1手の火力を次の 6 つに分けて、1分あたりで出す（足すと APM）。
- lines: 2・3 段消しの基本火力（1・2） / tetris: 4 段消しの基本火力（4） / tspin: T-spin・Mini の基本火力
- b2b: B2B の +1 / ren: REN の上乗せ / pc: パーフェクトクリアの 10
  例: B2B 中のテトリスを 4REN 目で → tetris 4・b2b 1・ren 2。
- 1試合で覚えるのは割り算する前の数だけ（MoveTimes）。プレイヤーの値は分子どうし・分母どうしを足して割る
  （試合の長さで重み付けした平均）。全員の基準だけは、プレイヤーごとの値を 1 人 1 票で並べる。
- 全員の基準（mix_baseline）: 数えた時間が 10 分以上の人（AI は除く）の、軸ごとの中央値と最高値（とその人）。
  グラフは 0→中心、中央値→半径の半分、最高値→枠なので、中央値は正多角形になり、各軸の一番の人は枠に張り付く。
  中央値は 10 分以上の人、最高値は 20 分以上の人から取る（20 分未満の人は枠を越えたら枠に張り付く）。
"""
from __future__ import annotations

import json
import os
import threading
from pathlib import Path

SKIP_OPENING_MOVES = 30         # 試合の最初のこの手数は数えない
WAIT_SECONDS = 3.0              # これより長い1手は「待ち」として数えない
MIN_RELIABLE_PIECES = 200       # 数えた手がこれより少なければ参考値（画面では括弧付き）
MIN_PIECES_PER_MATCH = 10       # 試合ごとの PPS はこれ以上数えた試合だけ
MIN_RELIABLE_MINUTES = 10.0    # APM を数えた時間がこれより短ければ参考値
TOP_MIN_MINUTES = 20.0         # 火力グラフの枠（各軸の最高値）を取る人の最低時間（2026-11-29 に決定）
END_MOVES_IGNORED = 6           # 負けた側の最後のこの手数の食い違いは無視する
CACHE_VERSION = 5
MIX_AXES = ('lines', 'tetris', 'tspin', 'b2b', 'ren', 'pc')
BASELINE_EXCLUDED = {'AI BY AMZ'}   # 全員の基準に入れないプレイヤー（AI）。大文字・小文字は区別しない


def attack_mix(moves: list[dict]) -> dict:
    """attack.py の手の一覧（score 済み）→ 6 軸の火力の合計。"""
    import attack as attack_model
    mix = dict.fromkeys(MIX_AXES, 0)
    for move in moves:
        attack = int(move.get('attack') or 0)
        if not attack:
            continue
        kind = str(move.get('kind') or '')
        if kind == 'PC':
            mix['pc'] += attack
            continue
        lines = int(move.get('lines') or 0)
        if kind.startswith('TSM'):
            axis, base = 'tspin', attack_model.MINI_ATTACK[min(lines, 2)]
        elif kind.startswith('TS'):
            axis, base = 'tspin', attack_model.TSPIN_ATTACK[min(lines, 3)]
        elif lines >= 4:
            axis, base = 'tetris', attack_model.NORMAL_ATTACK[4]
        else:
            axis, base = 'lines', attack_model.NORMAL_ATTACK[lines]
        b2b = 1 if move.get('b2bBonus') else 0
        mix[axis] += base
        mix['b2b'] += b2b
        mix['ren'] += attack - base - b2b
    return mix


def attack_entry(labels: dict) -> dict:
    """1試合ぶんの火力の数。{'p1': {'attack', 'ms', 'mix'}, 'p2': {...}, 'bad': {...}}。計算できなければ空。

    ms は試合開始からその人の最後の手が終わるまで。bad は「火力のつじつまが試合の途中で合わない」かどうかで、
    負けた側の最後の END_MOVES_IGNORED 手は見ないため、負けた側ごとに先に決めておく
    （'p1' = 1P が負けた場合、'p2' = 2P が負けた場合、'' = 勝敗が分からない場合）。"""
    try:
        import attack as attack_model
        result = attack_model.resolve_match(labels)
    except Exception:  # noqa: BLE001 - 壊れた解析結果でも PPS などは出したい
        return {}
    check = result['check']
    events = [int(event['t']) for event in check.get('unexplainedEvents') or []]
    out: dict = {}
    tails = {}
    for side in ('p1', 'p2'):
        moves = result[side]
        tails[side] = int(moves[-END_MOVES_IGNORED]['t']) if len(moves) >= END_MOVES_IGNORED else 0
        end = 0
        for row in (labels.get(side) or []):
            if (isinstance(row, list) and len(row) > 7 and row[3] in attack_model.PLACED_ACTIONS
                    and isinstance(row[7], list)):
                try:
                    end = max(end, int(row[1]))
                except (TypeError, ValueError):
                    pass
        out[side] = {'attack': int(check['sent'][side]), 'ms': end, 'mix': attack_mix(moves)}
    out['bad'] = {'p1': any(t < tails['p1'] for t in events),
                  'p2': any(t < tails['p2'] for t in events),
                  '': any(t < min(tails['p1'], tails['p2']) for t in events)}
    return out


def pace_entry(labels: list) -> dict:
    """1人ぶんの手の数と時間。n / ms: 置いた手すべて。cn / cms: PPS に数える手だけ。"""
    moves = [row for row in labels if isinstance(row, list) and len(row) > 3 and row[3] == 'place']
    out = {'n': 0, 'ms': 0, 'cn': 0, 'cms': 0}
    for number, row in enumerate(moves):
        try:
            duration = max(0, int(row[1]) - int(row[0]))
        except (TypeError, ValueError):
            continue
        out['n'] += 1
        out['ms'] += duration
        placement = row[7] if len(row) > 7 and isinstance(row[7], list) else []
        try:
            cleared = int(placement[4]) if len(placement) > 4 else 0
        except (TypeError, ValueError):
            cleared = 0
        if number >= SKIP_OPENING_MOVES and cleared == 0 and duration <= WAIT_SECONDS * 1000:
            out['cn'] += 1
            out['cms'] += duration
    return out


class MoveTimes:
    """試合（autosave）ごとの「数」を覚えておき、解析結果が変わった試合だけ計算し直す。

    1試合で覚えるのは、割り算する前の数だけ（手の数・その時間・火力・軸ごとの火力・試合時間）。
    プレイヤーの PPS / APM は、全試合の分子どうし・分母どうしを足してから割る
    （＝試合の長さで重み付けした平均）。重い計算（T-spin の判定など）は 1 試合 1 回だけ。"""

    def __init__(self, cache_file: Path | None):
        self.cache_file = cache_file
        self._lock = threading.Lock()
        self._data: dict | None = None
        self._dirty = False

    def _load(self) -> dict:
        if self._data is None:
            self._data = {}
            if self.cache_file is not None:
                try:
                    loaded = json.loads(self.cache_file.read_text(encoding='utf-8'))
                    if isinstance(loaded, dict):
                        self._data = {key: value for key, value in loaded.items()
                                      if isinstance(value, dict) and value.get('v') == CACHE_VERSION}
                except (OSError, json.JSONDecodeError):
                    pass
        return self._data

    def get(self, autosave: Path) -> dict | None:
        """{'p1': {'n','ms','cn','cms'}, 'p2': {...}, 'fire': attack_entry(...)}。読めなければ None。"""
        try:
            stamp = autosave.stat().st_mtime_ns
        except OSError:
            return None
        key = str(autosave)
        with self._lock:
            hit = self._load().get(key)
        if hit and hit.get('stamp') == stamp and hit.get('v') == CACHE_VERSION:
            return hit
        try:
            payload = json.loads(autosave.read_text(encoding='utf-8-sig'))
        except (OSError, json.JSONDecodeError):
            return None
        labels = payload.get('labels') or {}
        entry: dict = {'stamp': stamp, 'v': CACHE_VERSION}
        for side in ('p1', 'p2'):
            entry[side] = pace_entry(labels.get(side) or [])
        entry['fire'] = attack_entry(labels)
        with self._lock:
            self._load()[key] = entry
            self._dirty = True
        return entry

    def flush(self) -> None:
        with self._lock:
            if not self._dirty or self.cache_file is None or self._data is None:
                return
            try:
                self.cache_file.parent.mkdir(parents=True, exist_ok=True)
                temp = self.cache_file.with_suffix('.tmp')
                temp.write_text(json.dumps(self._data, separators=(',', ':')), encoding='utf-8')
                os.replace(temp, self.cache_file)
                self._dirty = False
            except OSError:
                pass


def _quantile(values: list[float], fraction: float) -> float:
    ordered = sorted(values)
    if not ordered:
        return 0.0
    position = fraction * (len(ordered) - 1)
    low = int(position)
    high = min(low + 1, len(ordered) - 1)
    return ordered[low] + (ordered[high] - ordered[low]) * (position - low)


def pps_summary(matches: list[dict]) -> dict:
    """matches: 試合ごとの pace_entry。PPS = 数えた手の合計 ÷ 数えた時間の合計。"""
    counted = sum(m['cn'] for m in matches)
    counted_ms = sum(m['cms'] for m in matches)
    raw = sum(m['n'] for m in matches)
    raw_ms = sum(m['ms'] for m in matches)
    match_values = [m['cn'] * 1000 / m['cms'] for m in matches
                    if m['cn'] >= MIN_PIECES_PER_MATCH and m['cms'] > 0]
    return {
        'value': round(counted * 1000 / counted_ms, 3) if counted_ms > 0 else None,
        'raw': round(raw * 1000 / raw_ms, 3) if raw_ms > 0 else None,
        'pieces': counted,
        'allPieces': raw,
        'reliable': counted >= MIN_RELIABLE_PIECES,
        'minPieces': MIN_RELIABLE_PIECES,
        'matches': len(match_values),
        'perMatch': {
            'low': round(_quantile(match_values, 0.1), 2),
            'median': round(_quantile(match_values, 0.5), 2),
            'high': round(_quantile(match_values, 0.9), 2),
        } if match_values else None,
    }


def apm_summary(fire: dict) -> dict:
    """fire: {'attack', 'ms', 'matches', 'excluded', 'mix'} の合計。APM = 火力の合計 ÷ 時間の合計（分）。"""
    minutes = fire['ms'] / 60000
    return {
        'value': round(fire['attack'] / minutes, 2) if minutes > 0 else None,
        'attack': fire['attack'],
        'minutes': round(minutes, 1),
        'matches': fire['matches'],
        'excluded': fire['excluded'],
        'reliable': minutes >= MIN_RELIABLE_MINUTES,
        'minMinutes': MIN_RELIABLE_MINUTES,
        # 1分あたりの火力の内訳（足すと APM）
        'mix': {axis: round(fire['mix'][axis] / minutes, 3) for axis in MIX_AXES} if minutes > 0 else None,
    }


def _empty_fire() -> dict:
    return {'attack': 0, 'ms': 0, 'matches': 0, 'excluded': 0, 'mix': dict.fromkeys(MIX_AXES, 0)}


def player_stats(name: str, sides: list[dict], move_times: MoveTimes) -> dict:
    """sides: その人が出た試合の一覧。

    各要素は {'videoId', 'videoTitle', 'index', 'side', 'opponent', 'winner',
    'autosave'}。winner は 'p1' / 'p2' / 'draw' / ''（未判定）。
    """
    totals = {'matches': 0, 'wins': 0, 'losses': 0, 'draws': 0, 'unknown': 0}
    opponents: dict[str, dict] = {}
    own_pace: list[dict] = []
    pace_by_opponent: dict[str, list[dict]] = {}
    opponent_pace: dict[str, list[dict]] = {}
    fire_total = _empty_fire()
    fire_by_opponent: dict[str, dict] = {}
    for item in sides:
        side = item['side']
        other = 'p2' if side == 'p1' else 'p1'
        winner = str(item.get('winner') or '')
        result = 'unknown'
        if winner == side:
            result = 'wins'
        elif winner == other:
            result = 'losses'
        elif winner == 'draw':
            result = 'draws'
        totals['matches'] += 1
        totals[result] += 1
        opponent = str(item.get('opponent') or '') or '（名前なし）'
        row = opponents.setdefault(opponent, {'name': opponent, 'matches': 0, 'wins': 0,
                                              'losses': 0, 'draws': 0, 'unknown': 0})
        row['matches'] += 1
        row[result] += 1
        autosave = item.get('autosave')
        numbers = move_times.get(Path(autosave)) if autosave else None
        if not numbers:
            continue
        if numbers[side]['n']:
            own_pace.append(numbers[side])
            pace_by_opponent.setdefault(opponent, []).append(numbers[side])
        if numbers[other]['n']:
            opponent_pace.setdefault(opponent, []).append(numbers[other])
        fire = numbers.get('fire') or {}
        if not fire or not fire[side]['ms']:
            continue
        loser = other if winner == side else side if winner == other else ''
        if fire['bad'][loser]:
            fire_total['excluded'] += 1
            continue
        for bucket in (fire_total, fire_by_opponent.setdefault(opponent, _empty_fire())):
            bucket['attack'] += fire[side]['attack']
            bucket['ms'] += fire[side]['ms']
            bucket['matches'] += 1
            for axis in MIX_AXES:
                bucket['mix'][axis] += fire[side]['mix'].get(axis, 0)
    move_times.flush()
    own = pps_summary(own_pace)

    def counted_pps(matches: list[dict]) -> float | None:
        value = pps_summary(matches)['value'] if matches else None
        return round(value, 2) if value else None

    rows = []
    for opponent, row in opponents.items():
        decided = row['wins'] + row['losses']
        row['winRate'] = round(row['wins'] / decided, 3) if decided else None
        row['pps'] = counted_pps(pace_by_opponent.get(opponent) or [])
        row['opponentPps'] = counted_pps(opponent_pace.get(opponent) or [])
        fire = fire_by_opponent.get(opponent)
        row['apm'] = apm_summary(fire)['value'] if fire else None
        rows.append(row)
    rows.sort(key=lambda item: (-item['matches'], item['name']))
    decided = totals['wins'] + totals['losses']
    totals['winRate'] = round(totals['wins'] / decided, 3) if decided else None
    # 開幕（名前を付けた1巡目）。名前の無いものは「未登録」にまとめる
    opening_counts: dict[str, dict] = {}
    for item in sides:
        if 'opening' not in item:
            continue
        label = str(item.get('opening') or '') or '未登録'
        entry = opening_counts.setdefault(label, {'name': label, 'count': 0, 'wins': 0, 'losses': 0})
        entry['count'] += 1
        side = item['side']
        winner = str(item.get('winner') or '')
        if winner == side:
            entry['wins'] += 1
        elif winner in ('p1', 'p2'):
            entry['losses'] += 1
    openings = sorted(opening_counts.values(), key=lambda entry: (entry['name'] == '未登録', -entry['count']))
    return {'name': name, 'totals': totals, 'pps': own, 'apm': apm_summary(fire_total), 'opponents': rows,
            'openings': openings}


def mix_baseline(per_player: dict[str, dict]) -> dict | None:
    """per_player: 名前 → player_stats の apm。全員の基準（軸ごとの中央値と最高値・その人）を返す。"""
    rows = {name: apm['mix'] for name, apm in per_player.items()
            if name.strip().upper() not in BASELINE_EXCLUDED and apm and apm.get('mix')
            and (apm.get('minutes') or 0) >= MIN_RELIABLE_MINUTES}
    if not rows:
        return None
    median = {axis: round(_quantile([mix[axis] for mix in rows.values()], 0.5), 3) for axis in MIX_AXES}
    # 枠（最高値）は、少ない試合でたまたま高く出た値にならないよう、数えた時間が TOP_MIN_MINUTES 以上の人から選ぶ
    eligible = {name: mix for name, mix in rows.items()
                if (per_player[name].get('minutes') or 0) >= TOP_MIN_MINUTES} or rows
    leaders = {axis: max(eligible, key=lambda name: eligible[name][axis]) for axis in MIX_AXES}
    top = {axis: round(eligible[leaders[axis]][axis], 3) for axis in MIX_AXES}
    return {'median': median, 'top': top, 'topPlayers': leaders, 'players': len(rows),
            'topPlayersPool': len(eligible), 'minMinutes': MIN_RELIABLE_MINUTES,
            'topMinMinutes': TOP_MIN_MINUTES, 'excluded': sorted(BASELINE_EXCLUDED)}
