"""区間読み取りモデルの学習データの正解を目で直すローカル Web アプリのサーバー。

usage: py -3.11 review_server.py [--port 8830] [--data <dataset-phase のフォルダ>]

元の npz / frames.zip / v5.npz は読むだけ。直した内容は <data>/<動画ID>.fixes.json に1手ごとにすぐ書く。
Python 標準ライブラリ + numpy だけで動く。説明は README.md。
"""
import argparse
import json
import mimetypes
import os
import re
import threading
import time
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse

import numpy as np

import fixes as fx
import reach
import suspect

HERE = os.path.dirname(os.path.abspath(__file__))
STATIC = os.path.join(HERE, 'static')
DEFAULT_DATA = os.path.normpath(os.path.join(HERE, '..', '..', '..', 'dataset-phase'))
PIECES = 'IJLOSTZ'
VID_RE = re.compile(r'^[A-Za-z0-9_-]{6,20}$')

DATA = DEFAULT_DATA
_videos = {}
_videos_lock = threading.Lock()
_counts = {}        # 動画ID → (v5.npz の mtime, v5 で怪しい手の数など)


def v5_counts(vid):
    """動画一覧用: v5 で怪しい手の数（v5.npz が無ければ None）。v5.npz の更新時刻でキャッシュ。"""
    p = os.path.join(DATA, vid + '.v5.npz')
    if not os.path.exists(p):
        return None
    mt = os.path.getmtime(p)
    c = _counts.get(vid)
    if c and c[0] == mt:
        return c[1]
    with np.load(os.path.join(DATA, vid + '.npz')) as d:
        truth, side, match = d['truth'], d['side'], d['match']
    a = suspect.analyze(truth, side, match, suspect.load_v5(os.path.join(DATA, vid + '.npz')))
    res = {'n': len(truth), 'suspicious': int(a['suspicious'].sum()), 'need': int(a['need'].sum()),
           'auto': int(a['auto'].sum())}
    _counts[vid] = (mt, res)
    return res


def ready_videos():
    """npz と frames.zip がそろい、zip が読める（= 書き終わっている）動画だけ。"""
    out = []
    for name in sorted(os.listdir(DATA)):
        if not name.endswith('.npz'):
            continue
        vid = name[:-4]
        z = os.path.join(DATA, vid + '.frames.zip')
        if not VID_RE.match(vid) or not os.path.exists(z):
            continue
        try:
            with zipfile.ZipFile(z) as zz:
                zz.getinfo('frames.json')
        except Exception:
            continue
        out.append(vid)
    return out


class Video:
    def __init__(self, vid):
        self.vid = vid
        self.npz = os.path.join(DATA, vid + '.npz')
        self.lock = threading.Lock()
        t0 = time.time()
        with np.load(self.npz) as d:
            self.orig = d['truth'].copy()
            self.side = d['side'].astype(int)
            self.match = d['match'].astype(int)
            self.active = d['active'].astype(int)
            self.hold = d['hold'].astype(int)
            X = d['X']                                       # (N,K,200,9)
        am = X.argmax(-1)                                    # (N,K,200)
        del X
        counts = np.stack([(am == c).sum(1) for c in range(9)], -1)   # (N,200,9)
        self.vote = counts.argmax(-1).astype(np.uint8)
        self.vote_n = counts.max(-1).astype(np.uint8)        # 6コマのうち何コマがその色か
        self.n = len(self.orig)
        self.zip = zipfile.ZipFile(os.path.join(DATA, vid + '.frames.zip'))
        meta = json.loads(self.zip.read('frames.json'))
        self.frames, self.fps, self.imageK = meta['frames'], meta['fps'], meta['imageK']
        same = np.zeros(self.n, bool)
        same[1:] = (self.side[1:] == self.side[:-1]) & (self.match[1:] == self.match[:-1])
        self.prev = np.where(same, np.arange(self.n) - 1, -1)
        self.next = np.full(self.n, -1)
        self.next[:-1] = np.where(same[1:], np.arange(1, self.n), -1)
        self.fixes = fx.load_fixes(self.npz)
        self.truth, self.exclude = fx.apply_fixes(self.npz, self.orig)
        self.diff = (self.vote != self.truth).sum(1)
        self.reach = [self._reach(i) for i in range(self.n)]
        v5 = suspect.load_v5(self.npz)
        self.v5 = self.v5clean = self.sus = None
        if v5 is not None and len(v5['pred']) == self.n:
            self.v5 = v5['pred']
            self.v5clean = v5.get('clean')
            self.sus = suspect.analyze(self.orig, self.side, self.match, v5)
        print(f'{vid}: {self.n} moves, loaded in {time.time() - t0:.1f}s, '
              f'unreachable {sum(r is False for r in self.reach_ok())}', flush=True)

    def _reach(self, i):
        p = self.prev[i]
        if p < 0:
            return None
        return reach.explain(self.truth[p], self.truth[i]) or False

    def reach_ok(self):
        return [None if r is None else bool(r) for r in self.reach]

    def summary(self):
        """moves の各行: [手, 側, 試合, 届く(-1/0/1), CNN と違うマス, 状態, v5 の点, v5 と違うマス, v5 の種類, run の長さ]
        v5 の種類: 0 怪しくない / 1 要確認（学習で使う正解でも怪しい）/ 2 学習時に自動で直る（truth だけ怪しい）"""
        ok = self.reach_ok()
        s = self.sus
        moves = []
        for i in range(self.n):
            row = [i, int(self.side[i]), int(self.match[i]), -1 if ok[i] is None else int(ok[i]),
                   int(self.diff[i]), (self.fixes.get(i) or {}).get('status')]
            if s is not None:
                kind = 1 if s['need'][i] else 2 if s['auto'][i] else 0
                sc = s['scoreClean'][i] if kind == 1 else s['score'][i]
                row += [round(float(sc), 1), int(s['mis'][i]), kind, int(s['runLen'][i])]
            moves.append(row)
        orders = {'reach': sorted(range(self.n), key=lambda i: (ok[i] is not False, -int(self.diff[i]), i))}
        if s is not None:
            orders['v5'] = [int(i) for i in s['order']]
        out = {'video': self.vid, 'n': self.n, 'moves': moves, 'orders': orders, 'progress': self.progress(),
               'unreachable': sum(x is False for x in ok), 'judged': sum(x is not None for x in ok),
               'hasV5': s is not None}
        if s is not None:
            out['v5'] = {'suspicious': int(s['suspicious'].sum()), 'need': int(s['need'].sum()),
                         'auto': int(s['auto'].sum()), 'th': suspect.TH}
        return out

    def v5_info(self, i):
        s = self.sus
        if s is None:
            return None
        run = int(s['run'][i])
        return {'board': fx.encode(self.v5[i]),
                'clean': fx.encode(self.v5clean[i]) if self.v5clean is not None else None,
                'score': round(float(s['score'][i]), 1), 'scoreClean': round(float(s['scoreClean'][i]), 1),
                'mis': int(s['mis'][i]), 'misClean': int(s['misClean'][i]), 'hc': int(s['hc'][i]),
                'rise': int(s['rise'][i]), 'riseClean': int(s['riseClean'][i]),
                'kind': 1 if s['need'][i] else 2 if s['auto'][i] else 0,
                'run': run, 'runLen': int(s['runLen'][i]), 'runPos': i - run + 1 if run >= 0 else 0}

    def progress(self):
        c = {'ok': 0, 'fixed': 0, 'exclude': 0}
        for v in self.fixes.values():
            if v.get('status') in c:
                c[v['status']] += 1
        return c

    def move(self, i):
        enc = fx.encode
        r = self.reach[i]
        p, q = int(self.prev[i]), int(self.next[i])
        f = self.frames[i]
        return {
            'n': i, 'side': int(self.side[i]), 'match': int(self.match[i]),
            'active': PIECES[self.active[i]] if self.active[i] >= 0 else '_',
            'hold': PIECES[self.hold[i]] if self.hold[i] >= 0 else '_',
            'truth': enc(self.truth[i]), 'orig': enc(self.orig[i]), 'vote': enc(self.vote[i]),
            'voteN': ''.join(str(int(v)) for v in self.vote_n[i]),
            'prev': p, 'next': q,
            'prevTruth': enc(self.truth[p]) if p >= 0 else None,
            'nextTruth': enc(self.truth[q]) if q >= 0 else None,
            'nextReachOk': bool(self.reach[q]) if q >= 0 else None,
            'reach': None if r is None else (r or False),
            'diff': int(self.diff[i]), 'fix': self.fixes.get(i), 'v5': self.v5_info(i),
            'frames': [f[k] for k in self.imageK], 'imageK': self.imageK, 'fps': self.fps,
            'progress': self.progress(),
        }

    def image(self, i, k):
        with self.lock:
            return self.zip.read(f'{i:06d}_{k}.jpg')

    def save(self, i, truth, status):
        with self.lock:
            if truth is not None:
                board = fx.decode(truth)
                if np.array_equal(board, self.orig[i]):
                    truth = None
            if status == 'fixed' and truth is None:
                status = None                                   # 元に戻した
            if status is None:
                self.fixes.pop(i, None)
            else:
                if status not in ('ok', 'fixed', 'exclude'):
                    raise ValueError('bad status')
                self.fixes[i] = {'truth': truth, 'status': status, 'at': time.strftime('%Y-%m-%dT%H:%M:%S')}
            self.truth[i] = fx.decode(truth) if truth else self.orig[i]
            self.exclude[i] = status == 'exclude'
            self.diff[i] = int((self.vote[i] != self.truth[i]).sum())
            self.reach[i] = self._reach(i)
            if self.next[i] >= 0:
                self.reach[self.next[i]] = self._reach(self.next[i])
            path = fx.fixes_path(self.npz)
            if self.fixes:
                tmp = path + '.tmp'
                with open(tmp, 'w', encoding='utf-8') as f:
                    json.dump({str(k): v for k, v in sorted(self.fixes.items())}, f, ensure_ascii=False, indent=0)
                os.replace(tmp, path)
            elif os.path.exists(path):
                os.remove(path)
        return self.move(i)


def get_video(vid):
    if vid not in ready_videos():
        raise KeyError(vid)
    with _videos_lock:
        if vid not in _videos:
            _videos[vid] = Video(vid)
        return _videos[vid]


class Handler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def _send(self, code, body, ctype='application/json; charset=utf-8', cache=False):
        if not isinstance(body, bytes):
            body = json.dumps(body, ensure_ascii=False).encode('utf-8')
        self.send_response(code)
        self.send_header('Content-Type', ctype)
        self.send_header('Content-Length', str(len(body)))
        self.send_header('Cache-Control', 'max-age=86400' if cache else 'no-store')
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = urlparse(self.path).path
        parts = [p for p in path.split('/') if p]
        try:
            if parts[:2] == ['api', 'videos']:
                return self._send(200, {'videos': ready_videos(), 'loaded': list(_videos)})
            if parts[:2] == ['api', 'v5counts']:          # 初回は全動画の truth を読むので数秒〜十数秒
                return self._send(200, {v: v5_counts(v) for v in ready_videos()})
            if len(parts) >= 3 and parts[:2] == ['api', 'video']:
                v = get_video(parts[2])
                if len(parts) == 3:
                    return self._send(200, v.summary())
                if len(parts) == 5 and parts[3] == 'move':
                    i = int(parts[4])
                    if not 0 <= i < v.n:
                        return self._send(404, {'error': 'no such move'})
                    return self._send(200, v.move(i))
                if len(parts) == 6 and parts[3] == 'img':
                    return self._send(200, v.image(int(parts[4]), int(parts[5])), 'image/jpeg', cache=True)
            rel = 'index.html' if not parts else '/'.join(parts)
            full = os.path.normpath(os.path.join(STATIC, rel))
            if full.startswith(STATIC) and os.path.isfile(full):
                with open(full, 'rb') as f:
                    ctype = mimetypes.guess_type(full)[0] or 'application/octet-stream'
                    if ctype.startswith('text/') or ctype.endswith('javascript'):
                        ctype += '; charset=utf-8'
                    return self._send(200, f.read(), ctype)
            return self._send(404, {'error': 'not found'})
        except KeyError as e:
            return self._send(404, {'error': f'not found: {e}'})
        except Exception as e:
            return self._send(500, {'error': repr(e)})

    def do_POST(self):
        parts = [p for p in urlparse(self.path).path.split('/') if p]
        try:
            if len(parts) == 5 and parts[:2] == ['api', 'video'] and parts[3] == 'move':
                v = get_video(parts[2])
                i = int(parts[4])
                if not 0 <= i < v.n:
                    return self._send(404, {'error': 'no such move'})
                body = json.loads(self.rfile.read(int(self.headers.get('Content-Length', 0))) or b'{}')
                return self._send(200, v.save(i, body.get('truth'), body.get('status')))
            return self._send(404, {'error': 'not found'})
        except (ValueError, KeyError) as e:
            return self._send(400, {'error': repr(e)})
        except Exception as e:
            return self._send(500, {'error': repr(e)})


def main():
    global DATA
    ap = argparse.ArgumentParser()
    ap.add_argument('--port', type=int, default=8830)
    ap.add_argument('--host', default='127.0.0.1')
    ap.add_argument('--data', default=DEFAULT_DATA)
    a = ap.parse_args()
    DATA = os.path.abspath(a.data)
    print(f'data {DATA}  videos {ready_videos()}', flush=True)
    print(f'http://{a.host}:{a.port}/', flush=True)
    ThreadingHTTPServer((a.host, a.port), Handler).serve_forever()


if __name__ == '__main__':
    main()
