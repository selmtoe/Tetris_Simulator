"""試合ごとの診断（手元の PPT Lab 限定）。解析が「どう」おかしいかを、1 つの「解析失敗」より細かく出す。

試合ごとに見るもの:
- 解析の状態: 途中で止まった（failed / needs_correction）、開始盤面の読み取り誤り、盤面の一致率が低い（品質警告）
- 火力のつじつま: 相手にせり上がったおじゃまのうち、組み立てた手順の攻撃で説明できないもの（負けた側の最後の 6 手は除く）
- ミノの順番のつじつま: リプレイ検証器の順番の警告（試合の最初と最後の 6 手は除く）
- 原因の見立て: 火力・順番がおかしい試合について、最初の矛盾より前にゲーム画面が止まっていれば「動画側」、
  止まっていなければ「エンジン側」（scratch/attack-recheck/census_classify.py の結果。まだ調べていなければ「未確認」）

結果は data/cache/diagnostics.json に、autosave と解析結果の更新時刻ごとに覚える（同じなら計算し直さない）。
公開版（ブラウザ版）には出さない: export_web.py はこの結果を使わず、画面も PPT_STATIC のときは表示しない。
"""
from __future__ import annotations

import json
import os
import stat as stat_module
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]

import sys  # noqa: E402
sys.path.insert(0, str(ROOT / 'tools'))
import attack as A  # noqa: E402
from playerstats import END_MOVES_IGNORED  # noqa: E402

try:
    import replay_validator as V  # noqa: E402
except Exception:  # noqa: BLE001
    V = None

CENSUS_FILES = [ROOT / 'scratch' / 'attack-recheck' / 'census-classified.json']
# 動画そのものの不具合として扱う試合（調べない）と、数えないと決めた試合
KNOWN_VIDEO = {('yeiPMErPCjo', 37), ('yeiPMErPCjo', 38), ('dXk_Z8lx0mc', 1), ('toN1cDiaH58', 1), ('roDwsl-ppJo', 137)}
EXCLUDED = {('O1rC0XcFy64', 72), ('O1rC0XcFy64', 111)}
VERSION = 1


def youtube_id(source: str) -> str:
    for key in ('v=', 'youtu.be/', '/live/'):
        if key in source:
            return source.split(key, 1)[1][:11]
    return ''


def _attack(labels: dict, winner: str) -> dict:
    r = A.resolve_match(labels)
    loser = 'p2' if winner == 'p1' else 'p1' if winner == 'p2' else ''
    tails = {s: int(r[s][-END_MOVES_IGNORED]['t']) if len(r[s]) >= END_MOVES_IGNORED else 0 for s in ('p1', 'p2')}
    limit = tails[loser] if loser else min(tails.values())
    events = [e for e in r['check'].get('unexplainedEvents') or [] if int(e['t']) < limit]
    return {'count': len(events),
            'first': round(int(events[0]['t']) / 1000, 2) if events else None,
            'side': str(events[0].get('side') or '') if events else '',
            'lines': sum(int(e.get('garbage') or 0) for e in events)}


def _order(recovered: Path | None) -> dict:
    if V is None or recovered is None or not recovered.is_file():
        return {'count': 0, 'first': None, 'side': '', 'detail': ''}
    data = V.load_json(str(recovered))
    found = []
    for side in ('p1', 'p2'):
        phases = data.get(side) or []
        for issue in V.queue_consistency(side, phases):
            if 6 <= issue.phase < len(phases) - 6:
                found.append((float(issue.time), side, str(issue.detail)))
    found.sort()
    return {'count': len(found), 'first': round(found[0][0], 2) if found else None,
            'side': found[0][1] if found else '', 'detail': found[0][2][:120] if found else ''}


class Diagnostics:
    def __init__(self, cache_file: Path):
        self.cache_file = cache_file
        self.lock = threading.Lock()
        self.cache: dict[str, dict] = {}
        try:
            raw = json.loads(cache_file.read_text(encoding='utf-8'))
            if raw.get('version') == VERSION:
                self.cache = raw.get('items') or {}
        except (OSError, json.JSONDecodeError):
            pass
        self.state = {'running': False, 'done': 0, 'total': 0, 'finishedAt': None, 'error': ''}
        self.census: dict[tuple, dict] = {}
        self.census_stamp = None

    # ---- 原因の見立て（動画側 / エンジン側） --------------------------------------
    def _load_census(self) -> None:
        stamps = tuple(f.stat().st_mtime if f.is_file() else 0 for f in CENSUS_FILES)
        if stamps == self.census_stamp:
            return
        self.census_stamp = stamps
        self.census = {}
        for f in CENSUS_FILES:
            if not f.is_file():
                continue
            try:
                rows = json.loads(f.read_text(encoding='utf-8')).get('rows') or []
            except (OSError, json.JSONDecodeError):
                continue
            for row in rows:
                self.census[(str(row.get('video')), int(row.get('index') or 0))] = row

    def _cause(self, video: dict, index: int) -> dict:
        yt = youtube_id(str(video.get('source') or ''))
        if (yt, index) in KNOWN_VIDEO:
            return {'cause': 'video', 'note': '動画の不具合（既知）'}
        if (yt, index) in EXCLUDED:
            return {'cause': 'excluded', 'note': '数えない試合'}
        row = self.census.get((str(video['id']), index))
        if not row:
            return {'cause': 'unchecked', 'note': ''}
        cls = row.get('class')
        if cls == 'video':
            first = (row.get('freezes') or [[None, None]])[0]
            return {'cause': 'video', 'note': f'ゲーム画面が止まっている（{first[0]}秒〜 {first[1]}秒間）' if first[0] is not None else 'ゲーム画面が止まっている'}
        if cls == 'engine':
            return {'cause': 'engine', 'note': '矛盾の前に画面の停止なし'}
        if cls == 'puyo':
            return {'cause': 'puyo', 'note': 'テトリス対ぷよぷよ（相手がぷよぷよで、テトリスとして解析できない）'}
        return {'cause': 'unchecked', 'note': str(cls or '')}

    # ---- 1 試合 ---------------------------------------------------------------
    def _diagnose(self, manifest: Path, index: int, info: dict, winner: str) -> dict:
        folder = os.path.join(os.path.dirname(os.fspath(manifest)), f'match_{index:03d}')
        auto = Path(folder, 'autosave', 'latest_editing_autosave.v2.json')
        # simulator/ は 1 回の走査で済ませる（Windows は走査結果に更新時刻が入るので stat 不要）。
        # 選ぶファイルは以前と同じ「名前順で最初の *_recovered.json」。
        recovered, recovered_stamp = None, 0
        try:
            with os.scandir(os.path.join(folder, 'simulator')) as scan:
                # glob と同じく大文字小文字を区別しない（Windows の Path の並びも同じ）
                found = sorted((entry for entry in scan
                                if entry.name.lower().endswith('_recovered.json')),
                               key=lambda entry: entry.name.lower())
            if found:
                recovered = Path(found[0].path)
                recovered_stamp = found[0].stat().st_mtime
        except OSError:
            recovered, recovered_stamp = None, 0
        status = str(info.get('status') or '')
        quality = info.get('quality') or {}
        out = {'index': index, 'status': status or 'complete',
               'opening': bool(info.get('opening')),
               'quality': bool(quality.get('suspicious')),
               'drift': bool(info.get('drift'))}
        try:
            auto_info = os.stat(auto)
        except OSError:
            auto_info = None
        if auto_info is None or not stat_module.S_ISREG(auto_info.st_mode):
            out['noResult'] = True
            return out
        key = f'{auto}|{winner}'
        stamp = [auto_info.st_mtime, recovered_stamp]
        cached = self.cache.get(key)
        if cached and cached.get('stamp') == stamp:
            out.update(cached['value'])
            return out
        labels = json.loads(auto.read_text(encoding='utf-8-sig'))['labels']
        value = {'attack': _attack(labels, winner), 'order': _order(recovered)}
        with self.lock:
            self.cache[key] = {'stamp': stamp, 'value': value}
        out.update(value)
        return out

    def video(self, video: dict, analysis_info: dict, winners: dict) -> list[dict]:
        """1 本の動画の全試合の診断。analysis_info は server.match_analysis_info(manifest)。"""
        self._load_census()
        manifest = Path(video.get('manifest') or '')
        rows = []
        for index in sorted(analysis_info):
            d = self._diagnose(manifest, index, analysis_info[index], str(winners.get(index) or ''))
            flags = []
            if d['status'] != 'complete' or d.get('noResult'):
                flags.append('failed')
            if d['opening']:
                flags.append('opening')
            if d['quality'] or d['drift']:
                flags.append('quality')
            if (d.get('attack') or {}).get('count'):
                flags.append('attack')
            if (d.get('order') or {}).get('count'):
                flags.append('order')
            d['flags'] = flags
            if 'attack' in flags or 'order' in flags or 'failed' in flags:
                d.update(self._cause(video, index))
            else:
                d['cause'] = '' if not flags else 'unchecked'
            if d.get('cause') == 'puyo':
                # 相手がぷよぷよの試合はエラー扱いしない（テトリスとして解析できないのは当然なので）
                d['flags'], d['puyo'] = [], True
            rows.append(d)
        return rows

    def save(self) -> None:
        # 写しを取ってから書き出す。cache をそのまま渡すと、ロックの外の json.dumps の最中に
        # 診断中の別スレッド（全体の診断・動画ごとの診断）が追加して
        # 「dictionary changed size during iteration」で保存が落ちる
        with self.lock:
            payload = {'version': VERSION, 'items': dict(self.cache)}
        try:
            self.cache_file.parent.mkdir(parents=True, exist_ok=True)
            tmp = self.cache_file.with_suffix('.tmp')
            tmp.write_text(json.dumps(payload, ensure_ascii=False), encoding='utf-8')
            tmp.replace(self.cache_file)
        except OSError:
            pass


def summarize(per_video: list[tuple[dict, list[dict]]]) -> dict:
    """全動画の集計と、問題のある試合の一覧。"""
    total = 0
    counts = {'failed': 0, 'opening': 0, 'quality': 0, 'attack': 0, 'order': 0, 'attackOrOrder': 0}
    causes = {'video': 0, 'engine': 0, 'puyo': 0, 'unchecked': 0, 'excluded': 0}
    rows = []
    puyo = 0
    for video, diags in per_video:
        for d in diags:
            total += 1
            puyo += bool(d.get('puyo'))
            for flag in d['flags']:
                counts[flag] += 1
            if 'attack' in d['flags'] or 'order' in d['flags']:
                counts['attackOrOrder'] += 1
                causes[d.get('cause') or 'unchecked'] = causes.get(d.get('cause') or 'unchecked', 0) + 1
            if d['flags']:
                rows.append(dict(d, videoId=video['id'], title=str(video.get('title') or ''),
                                 youtube=youtube_id(str(video.get('source') or ''))))
    causes['puyo'] = puyo
    return {'total': total, 'counts': counts, 'causes': causes, 'rows': rows, 'at': time.time()}
