"""PPT Lab 新着巡回 — 登録済みチャンネルの新しい動画・配信を見つけ、解析するか本人に聞き、
「する」と答えたものを PPT Lab に登録して名前確認（needs-names）の手前まで進める。

使い方（python 3.10+、標準ライブラリだけ）:
  python watch.py poll            新着を探して質問を出す（1回）
  python watch.py run             「する」になった動画を PPT Lab に登録・見守る（1回）
  python watch.py loop            poll と run をずっと繰り返す（常駐用）
  python watch.py serve           質問と答えの HTTP 窓口（MUSE などの橋渡し用）
  python watch.py list            質問の一覧
  python watch.py answer ID yes|no   答えを記録する（手動・テスト用）

状態は %LOCALAPPDATA%\\PPTLab\\watch\\ に置く（state.json / outbox\\ / watch.log / token.txt）。
PPT Lab のデータベースは読むだけで、書き込みは PPT Lab の API（POST /api/videos）だけ。
"""
from __future__ import annotations

import argparse
import datetime as dt
import html
import json
import os
import re
import secrets
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
LOCAL = Path(os.environ.get('LOCALAPPDATA') or Path.home())
DATA = LOCAL / 'PPTLab' / 'watch'
STATE_PATH = DATA / 'state.json'
OUTBOX = DATA / 'outbox'
LOG_PATH = DATA / 'watch.log'
TOKEN_PATH = DATA / 'token.txt'
DB_PATH = LOCAL / 'PPTLab' / 'pptlab.sqlite3'

DEFAULT_CONFIG = {
    'pptlab': 'http://localhost:8790',
    'gpuHold': r'C:\Users\hirom\Documents\AI-Agent-Workspace\dsh-tetris\GPU-HOLD',
    'pollMinutes': 60,          # チャンネルを見に行く間隔
    'runSeconds': 60,           # 「する」の動画・解析の進み具合を見る間隔
    'minSeconds': 600,          # これより短い動画（ショート・告知など）は聞かない
    'askAgainHours': 12,        # 答えが無いとき、もう一度知らせるまでの時間
    'expireDays': 7,            # これだけ答えが無ければ「聞かなかった」扱いにする
    'extraChannels': [],        # PPT Lab に無いチャンネルも見る: ["UCxxxx", ...]
    'ignoreChannels': [],       # 見ないチャンネル名
    'notifyCommand': [],        # 知らせるときに実行するコマンド（MUSE 側の取り決めで設定）。
                                # 例: ["python", "C:/.../send_to_muse.py"] — 標準入力に通知 JSON を渡す
    'serveHost': '127.0.0.1',
    'servePort': 8796,
}

UA = {'User-Agent': 'Mozilla/5.0', 'Accept-Language': 'ja'}
LOCK = threading.Lock()


# ---- 基本 -------------------------------------------------------------------
def now() -> float:
    return time.time()


def stamp(t: float | None = None) -> str:
    return dt.datetime.fromtimestamp(t or now()).strftime('%Y-%m-%d %H:%M:%S')


def log(message: str) -> None:
    DATA.mkdir(parents=True, exist_ok=True)
    line = f'[{stamp()}] {message}'
    print(line, flush=True)
    with LOG_PATH.open('a', encoding='utf-8') as f:
        f.write(line + '\n')


def config() -> dict:
    merged = dict(DEFAULT_CONFIG)
    for path in (HERE / 'config.json', DATA / 'config.json'):
        if path.is_file():
            merged.update(json.loads(path.read_text(encoding='utf-8')))
    return merged


def load_state() -> dict:
    if STATE_PATH.is_file():
        state = json.loads(STATE_PATH.read_text(encoding='utf-8'))
    else:
        state = {}
    state.setdefault('channels', {})   # name -> {id, resolvedAt}
    state.setdefault('videos', {})     # youtubeId -> 記録
    state.setdefault('baselined', [])  # 初回の既存動画を「見た」にしたチャンネル ID
    return state


def save_state(state: dict) -> None:
    DATA.mkdir(parents=True, exist_ok=True)
    tmp = STATE_PATH.with_suffix('.tmp')
    tmp.write_text(json.dumps(state, ensure_ascii=False, indent=1), encoding='utf-8')
    tmp.replace(STATE_PATH)


def token() -> str:
    DATA.mkdir(parents=True, exist_ok=True)
    if not TOKEN_PATH.is_file():
        TOKEN_PATH.write_text(secrets.token_urlsafe(24), encoding='utf-8')
    return TOKEN_PATH.read_text(encoding='utf-8').strip()


def fetch(url: str, timeout: int = 20) -> str:
    request = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return response.read().decode('utf-8', 'replace')


def youtube_id_of(source: str) -> str:
    found = re.search(r'(?:v=|/live/|youtu\.be/|/shorts/)([A-Za-z0-9_-]{11})', source or '')
    return found.group(1) if found else ''


# ---- PPT Lab ---------------------------------------------------------------
def pptlab_videos() -> list[dict]:
    """PPT Lab に登録済みの動画（読み取り専用でデータベースを開く。サーバーが止まっていても読める）。"""
    import sqlite3
    if not DB_PATH.is_file():
        return []
    db = sqlite3.connect('file:' + str(DB_PATH).replace('\\', '/') + '?mode=ro', uri=True, timeout=15)
    db.row_factory = sqlite3.Row
    try:
        return [dict(row) for row in db.execute('select id, title, status, source, channel from videos')]
    finally:
        db.close()


def pptlab_api(cfg: dict, path: str, body: dict | None = None, timeout: int = 20) -> dict:
    data = None if body is None else json.dumps(body).encode('utf-8')
    request = urllib.request.Request(cfg['pptlab'].rstrip('/') + path, data=data,
                                     headers={'Content-Type': 'application/json'},
                                     method='GET' if body is None else 'POST')
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.loads(response.read().decode('utf-8'))


def pptlab_alive(cfg: dict) -> bool:
    try:
        pptlab_api(cfg, '/api/jobs', timeout=5)
        return True
    except Exception:
        return False


# ---- YouTube（RSS と動画ページだけ。yt-dlp は使わない＝取得制限に当たりにくい） -------------
def resolve_channel_id(youtube_id: str) -> str:
    page = fetch('https://www.youtube.com/watch?v=' + youtube_id)
    found = (re.search(r'"channelId":"(UC[A-Za-z0-9_-]{22})"', page)
             or re.search(r'"externalChannelId":"(UC[A-Za-z0-9_-]{22})"', page))
    return found.group(1) if found else ''


def channel_feed(channel_id: str) -> list[dict]:
    """チャンネルの最新 15 本（動画・配信アーカイブ・予約枠を含む）。"""
    text = fetch('https://www.youtube.com/feeds/videos.xml?channel_id=' + channel_id)
    ns = {'a': 'http://www.w3.org/2005/Atom', 'yt': 'http://www.youtube.com/xml/schemas/2015'}
    root = ET.fromstring(text)
    items = []
    for entry in root.findall('a:entry', ns):
        vid = entry.findtext('yt:videoId', default='', namespaces=ns)
        link = entry.find('a:link', ns)
        items.append({'id': vid,
                      'title': entry.findtext('a:title', default='', namespaces=ns),
                      'published': entry.findtext('a:published', default='', namespaces=ns),
                      'url': link.get('href') if link is not None else 'https://www.youtube.com/watch?v=' + vid,
                      'channel': root.findtext('a:title', default='', namespaces=ns)})
    return [item for item in items if item['id']]


def video_info(youtube_id: str) -> dict:
    """動画ページから 配信中か・予約枠か・長さ を読む。"""
    page = fetch('https://www.youtube.com/watch?v=' + youtube_id)
    length = re.search(r'"lengthSeconds":"(\d+)"', page)
    live_now = bool(re.search(r'"isLiveNow":true', page)) or bool(re.search(r'"isLive":true', page))
    upcoming = bool(re.search(r'"isUpcoming":true', page)) or '"upcomingEventData"' in page
    title = re.search(r'<meta name="title" content="([^"]*)"', page)
    return {'seconds': int(length.group(1)) if length else 0,
            'live': live_now, 'upcoming': upcoming,
            'liveContent': bool(re.search(r'"isLiveContent":true', page)),
            'title': html.unescape(title.group(1)) if title else ''}


# ---- 知らせる -----------------------------------------------------------------
def notify(cfg: dict, kind: str, record: dict, text: str) -> None:
    """outbox に通知 JSON を置き、notifyCommand があれば標準入力に渡して実行する。"""
    OUTBOX.mkdir(parents=True, exist_ok=True)
    message = {'kind': kind, 'id': record['id'], 'text': text,
               'url': record.get('url', ''), 'title': record.get('title', ''),
               'channel': record.get('channel', ''), 'createdAt': stamp(),
               'answers': ['yes', 'no'] if kind == 'ask' else []}
    name = dt.datetime.now().strftime('%Y%m%d-%H%M%S') + f'-{kind}-{record["id"]}.json'
    (OUTBOX / name).write_text(json.dumps(message, ensure_ascii=False, indent=1), encoding='utf-8')
    command = cfg.get('notifyCommand') or []
    if command:
        try:
            done = subprocess.run(command, input=json.dumps(message, ensure_ascii=False).encode('utf-8'),
                                  capture_output=True, timeout=120)
            if done.returncode != 0:
                log(f'notify failed rc={done.returncode} {done.stderr.decode("utf-8", "replace")[:300]}')
        except Exception as error:  # 通知に失敗しても巡回は続ける
            log(f'notify error {error}')
    log(f'notify {kind} {record["id"]}: {text}')


def ask_text(record: dict) -> str:
    minutes = round((record.get('seconds') or 0) / 60)
    return (f'【PPT Lab】{record.get("channel") or "?"} の新しい{"配信" if record.get("wasLive") else "動画"}'
            f'「{record.get("title") or record["id"]}」（{minutes}分）を解析する？'
            f' {record.get("url")}  → する / しない で答えてね（ID: {record["id"]}）')


# ---- 巡回 ---------------------------------------------------------------------
def poll(cfg: dict) -> None:
    videos = pptlab_videos()
    known = {youtube_id_of(v.get('source') or '') for v in videos} - {''}
    with LOCK:
        state = load_state()
    # チャンネル名 -> 代表の動画 ID（チャンネル ID を引くため）
    sample: dict[str, str] = {}
    for video in videos:
        name, vid = str(video.get('channel') or ''), youtube_id_of(video.get('source') or '')
        if name and vid and name not in cfg['ignoreChannels']:
            sample.setdefault(name, vid)
    channel_ids: dict[str, str] = {}
    for name, vid in sample.items():
        entry = state['channels'].get(name)
        if not entry or not entry.get('id'):
            try:
                entry = {'id': resolve_channel_id(vid), 'resolvedAt': stamp()}
            except Exception as error:
                log(f'channel id failed {name}: {error}')
                continue
            state['channels'][name] = entry
            time.sleep(1.0)
        if entry.get('id'):
            channel_ids[entry['id']] = name
    for extra in cfg.get('extraChannels') or []:
        channel_ids.setdefault(extra, extra)

    for channel_id, name in channel_ids.items():
        try:
            feed = channel_feed(channel_id)
        except Exception as error:
            log(f'feed failed {name}: {error}')
            continue
        first_time = channel_id not in state['baselined']
        for item in feed:
            vid = item['id']
            record = state['videos'].get(vid)
            if vid in known:
                if record and record.get('status') in ('asking', 'waiting-live', 'new'):
                    record['status'] = 'registered-elsewhere'
                continue
            if record is None:
                record = {'id': vid, 'url': 'https://www.youtube.com/watch?v=' + vid,
                          'title': item['title'], 'channel': item['channel'] or name,
                          'channelId': channel_id, 'published': item['published'],
                          'foundAt': stamp(), 'status': 'baseline' if first_time else 'new'}
                state['videos'][vid] = record
            if record['status'] not in ('new', 'waiting-live'):
                continue
            try:
                info = video_info(vid)
            except Exception as error:
                log(f'video page failed {vid}: {error}')
                continue
            time.sleep(1.0)
            record['title'] = info['title'] or record['title']
            if info['live'] or info['upcoming']:
                if record['status'] != 'waiting-live':
                    log(f'live/upcoming, wait until it ends: {vid} {record["title"]}')
                record['status'] = 'waiting-live'
                record['wasLive'] = True
                continue
            record['seconds'] = info['seconds']
            record['wasLive'] = bool(record.get('wasLive') or info['liveContent'])
            if info['seconds'] and info['seconds'] < cfg['minSeconds']:
                record['status'] = 'skipped-short'
                continue
            record['status'] = 'asking'
            record['askedAt'] = stamp()
            record['askedTs'] = now()
            notify(cfg, 'ask', record, ask_text(record))
        if first_time:
            state['baselined'].append(channel_id)
            log(f'baseline {name}: {len(feed)} existing videos marked as seen')
        time.sleep(1.0)

    # 答えの無い質問: 思い出させる・期限切れ
    for record in state['videos'].values():
        if record.get('status') != 'asking':
            continue
        age = now() - float(record.get('askedTs') or now())
        if age > cfg['expireDays'] * 86400:
            record['status'] = 'expired'
            log(f'expired {record["id"]}')
        elif now() - float(record.get('remindedTs') or record.get('askedTs') or now()) > cfg['askAgainHours'] * 3600:
            record['remindedTs'] = now()
            notify(cfg, 'ask', record, '（まだ答えが無いので再送）' + ask_text(record))
    with LOCK:
        latest = load_state()
        # 巡回中に届いた答えを消さない
        for vid, record in state['videos'].items():
            old = latest['videos'].get(vid)
            if old and old.get('status') in ('approved', 'declined', 'registering', 'analyzing',
                                              'needs-names', 'failed', 'done'):
                continue
            latest['videos'][vid] = record
        latest['channels'] = state['channels']
        latest['baselined'] = state['baselined']
        save_state(latest)


def answer(video_id: str, reply: str, via: str = 'cli') -> dict:
    yes = reply.strip().lower() in ('yes', 'y', 'する', 'はい', 'ok', '1', 'true', '解析する', 'うん')
    with LOCK:
        state = load_state()
        record = state['videos'].get(video_id)
        if not record:
            raise KeyError('その ID の質問はありません: ' + video_id)
        if record.get('status') not in ('asking', 'expired', 'declined', 'approved'):
            return record
        record['status'] = 'approved' if yes else 'declined'
        record['answeredAt'] = stamp()
        record['answeredVia'] = via
        save_state(state)
    log(f'answer {video_id}: {"yes" if yes else "no"} via {via}')
    return record


# ---- 解析（PPT Lab に登録し、needs-names まで見守る） -----------------------------------
def follow_names(videos: list[dict] | None = None) -> list[str]:
    """needs-names の動画を見守り、PPT Lab で名前が確定して ready になったものだけ done にする。

    needs-names は「解析は終わったが名前の確定待ち」。以前は needs-names にした後は二度と
    見なかったので、名前を確定しても done にならず、状態の意味があいまいだった。
    返り値: done にした YouTube ID。
    """
    with LOCK:
        state = load_state()
    waiting = [r for r in state['videos'].values()
               if r.get('status') == 'needs-names' and r.get('labVideoId')]
    if not waiting:
        return []
    if videos is None:
        try:
            videos = pptlab_videos()
        except Exception as error:
            log(f'pptlab db unreadable while following names: {error}')
            return []
    lab_status = {str(v.get('id')): str(v.get('status') or '') for v in videos}
    confirmed = [r['id'] for r in waiting if lab_status.get(str(r.get('labVideoId'))) == 'ready']
    if not confirmed:
        return []
    with LOCK:
        latest = load_state()
        changed = []
        for vid in confirmed:
            record = latest['videos'].get(vid)
            if record and record.get('status') == 'needs-names':
                record['status'] = 'done'
                record['namesConfirmedAt'] = stamp()
                changed.append(vid)
        if changed:
            save_state(latest)
    for vid in changed:
        log(f'names confirmed {vid}: needs-names -> done')
    return changed


def run(cfg: dict) -> None:
    follow_names()
    with LOCK:
        state = load_state()
    busy = [r for r in state['videos'].values() if r.get('status') in ('registering', 'analyzing')]
    if busy:
        record = busy[0]
        try:
            jobs = pptlab_api(cfg, '/api/jobs').get('jobs', [])
            videos = {str(v.get('id')): v for v in pptlab_videos()}
        except Exception as error:
            log(f'pptlab unreachable while watching {record["id"]}: {error}')
            return
        lab = videos.get(str(record.get('labVideoId')))
        lab_status = str((lab or {}).get('status') or '')
        job = next((j for j in jobs if str(j.get('id')) == str(record.get('jobId'))), None)
        if lab_status in ('needs-names', 'ready'):
            # 解析が終わっても、名前が確定するまでは done にしない（needs-names のまま見守る）。
            # done は PPT Lab 側で名前を確定して ready になったときだけ（follow_names）。
            names_pending = lab_status == 'needs-names'
            record['status'] = 'needs-names' if names_pending else 'done'
            record['finishedAt'] = stamp()
            if not names_pending:
                record['namesConfirmedAt'] = stamp()
            notify(cfg, 'needs-names' if names_pending else 'done', record,
                   f'【PPT Lab】「{record.get("title")}」の解析が終わったよ。'
                   f'{"名前の確認待ち（PPT Lab で名前を確定してね）" if names_pending else "名前も確定済み"}')
        elif lab is None and job is None and record.get('registeredAt') and \
                now() - dt.datetime.strptime(record['registeredAt'], '%Y-%m-%d %H:%M:%S').timestamp() > 1800:
            record['status'] = 'failed'
            record['error'] = 'PPT Lab から動画と解析ジョブが消えた（削除された？）'
            notify(cfg, 'failed', record, f'【PPT Lab】「{record.get("title")}」: {record["error"]}')
        elif lab_status == 'failed' or (job and job.get('status') == 'failed'):
            record['status'] = 'failed'
            # /api/jobs は DB の行を返す。失敗理由は data.message（data.error）に入っている
            detail = (job or {}).get('data') if isinstance((job or {}).get('data'), dict) else {}
            record['error'] = str(detail.get('error') or detail.get('message')
                                  or (job or {}).get('error') or (job or {}).get('message') or '')[:300]
            notify(cfg, 'failed', record, f'【PPT Lab】「{record.get("title")}」の解析に失敗: {record["error"]}')
        else:
            record['status'] = 'analyzing'
        with LOCK:
            latest = load_state()
            latest['videos'][record['id']] = record
            save_state(latest)
        return

    queue = sorted((r for r in state['videos'].values() if r.get('status') == 'approved'),
                   key=lambda r: r.get('answeredAt', ''))
    if not queue:
        return
    record = queue[0]
    if Path(cfg['gpuHold']).exists():
        log(f'GPU-HOLD present, wait before registering {record["id"]}')
        return
    if not pptlab_alive(cfg):
        log(f'PPT Lab is not running, wait before registering {record["id"]}')
        return
    try:
        jobs = pptlab_api(cfg, '/api/jobs').get('jobs', [])
    except Exception:
        return
    if any(j.get('status') in ('queued', 'running', 'analyzing') for j in jobs):
        return  # PPT Lab が別の解析中。終わってから登録する
    if youtube_id_of(record['url']) in {youtube_id_of(v.get('source') or '') for v in pptlab_videos()}:
        record['status'] = 'registered-elsewhere'
    else:
        try:
            result = pptlab_api(cfg, '/api/videos', {'source': record['url']})
        except urllib.error.HTTPError as error:
            record['status'] = 'failed'
            record['error'] = error.read().decode('utf-8', 'replace')[:300]
            notify(cfg, 'failed', record, f'【PPT Lab】「{record.get("title")}」を登録できなかった: {record["error"]}')
        except Exception as error:
            log(f'register error {record["id"]}: {error}')
            return
        else:
            record['status'] = 'analyzing'
            record['labVideoId'] = result.get('id')
            record['jobId'] = result.get('jobId')
            record['registeredAt'] = stamp()
            log(f'registered {record["id"]} -> {result}')
    with LOCK:
        latest = load_state()
        latest['videos'][record['id']] = record
        save_state(latest)


def loop(cfg: dict) -> None:
    log('loop start')
    last_poll = 0.0
    while True:
        cfg = config()
        if now() - last_poll > cfg['pollMinutes'] * 60:
            try:
                poll(cfg)
            except Exception as error:
                log(f'poll error {error!r}')
            last_poll = now()
        try:
            run(cfg)
        except Exception as error:
            log(f'run error {error!r}')
        time.sleep(cfg['runSeconds'])


# ---- HTTP 窓口 ----------------------------------------------------------------
PUBLIC_FIELDS = ('id', 'status', 'title', 'channel', 'url', 'seconds', 'askedAt', 'answeredAt',
                 'finishedAt', 'error')


class Handler(BaseHTTPRequestHandler):
    def _auth(self) -> bool:
        query = urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query)
        given = self.headers.get('Authorization', '').removeprefix('Bearer ').strip() \
            or (query.get('token') or [''])[0]
        if secrets.compare_digest(given, token()):
            return True
        self._send({'error': 'unauthorized'}, 401)
        return False

    def _send(self, value, status: int = 200) -> None:
        data = json.dumps(value, ensure_ascii=False).encode('utf-8')
        self.send_response(status)
        self.send_header('Content-Type', 'application/json; charset=utf-8')
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args) -> None:
        pass

    def do_GET(self) -> None:
        path = urllib.parse.urlparse(self.path).path
        if path == '/health':
            return self._send({'ok': True})
        if not self._auth():
            return
        query = urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query)
        if path == '/questions':
            wanted = (query.get('status') or ['asking'])[0]
            with LOCK:
                state = load_state()
            items = [{k: r.get(k) for k in PUBLIC_FIELDS} for r in state['videos'].values()
                     if wanted == 'all' or r.get('status') == wanted]
            return self._send({'questions': items})
        if path == '/outbox':
            # since=YYYYmmdd-HHMMSS より新しい通知（取りに来る方式の橋渡し用）
            since = (query.get('since') or [''])[0]
            items = []
            for file in sorted(OUTBOX.glob('*.json')) if OUTBOX.is_dir() else []:
                if file.name[:15] > since:
                    item = json.loads(file.read_text(encoding='utf-8'))
                    item['cursor'] = file.name[:15]
                    items.append(item)
            return self._send({'messages': items[-50:]})
        return self._send({'error': 'not found'}, 404)

    def do_POST(self) -> None:
        if not self._auth():
            return
        path = urllib.parse.urlparse(self.path).path
        length = int(self.headers.get('Content-Length') or 0)
        try:
            raw = self.rfile.read(length) or b'{}'
            try:
                body = json.loads(raw.decode('utf-8'))
            except UnicodeDecodeError:
                body = json.loads(raw.decode('cp932'))
        except ValueError:
            return self._send({'error': 'bad json'}, 400)
        if path == '/answer':
            try:
                record = answer(str(body.get('id', '')), str(body.get('answer', '')),
                                via=str(body.get('via') or 'http'))
            except KeyError as error:
                return self._send({'error': str(error)}, 404)
            return self._send({k: record.get(k) for k in PUBLIC_FIELDS})
        return self._send({'error': 'not found'}, 404)


def serve(cfg: dict) -> None:
    token()
    server = ThreadingHTTPServer((cfg['serveHost'], int(cfg['servePort'])), Handler)
    log(f'serve on {cfg["serveHost"]}:{cfg["servePort"]}')
    server.serve_forever()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument('command', choices=['poll', 'run', 'loop', 'serve', 'list', 'answer', 'all'])
    parser.add_argument('args', nargs='*')
    ns = parser.parse_args()
    cfg = config()
    if ns.command == 'poll':
        poll(cfg)
    elif ns.command == 'run':
        run(cfg)
    elif ns.command == 'loop':
        loop(cfg)
    elif ns.command == 'serve':
        serve(cfg)
    elif ns.command == 'all':
        # 常駐用: 窓口と巡回を1プロセスで
        threading.Thread(target=serve, args=(cfg,), daemon=True).start()
        loop(cfg)
    elif ns.command == 'list':
        state = load_state()
        for record in sorted(state['videos'].values(), key=lambda r: r.get('foundAt', '')):
            if record.get('status') != 'baseline':
                print(record['id'], record.get('status'), record.get('channel'), record.get('title'))
    elif ns.command == 'answer':
        if len(ns.args) != 2:
            sys.exit('usage: watch.py answer ID yes|no')
        print(answer(ns.args[0], ns.args[1]))


if __name__ == '__main__':
    main()
