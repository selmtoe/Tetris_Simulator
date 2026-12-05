"""PPT Lab の小さな不具合修正の検証（ネットワーク・Lab サーバ・本物のデータは使わない）。

    py -3.11 tools/ppt-lab/test_watch_and_caches.py

  1. 新着巡回（watch.py）: 解析が終わって名前確認待ち（needs-names）の動画は、
     PPT Lab で名前を確定（ready）するまで done にしない。通知の kind も needs-names
  2. 名前確認のキャッシュ（NameReview.load / light）は、解析結果（manifest）が
     変わったら作り直す（再解析後に古い試合一覧を返さない）
  3. 再解析の受付（Store.queue_video_if_idle）は、解析待ち・解析中なら受け付けない
  4. 投稿日の取得（server._upload_date_due）は、取れなかった動画を毎回取りに行かない
"""
from __future__ import annotations

import json
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB))
sys.path.insert(0, str(LAB / 'watch'))

import watch  # noqa: E402
import namereview  # noqa: E402
from store import Store  # noqa: E402
import server as lab_server  # noqa: E402


class WatchNamesTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        data = Path(self.temp.name)
        patches = {'DATA': data, 'STATE_PATH': data / 'state.json', 'OUTBOX': data / 'outbox',
                   'LOG_PATH': data / 'watch.log', 'TOKEN_PATH': data / 'token.txt',
                   'DB_PATH': data / 'missing.sqlite3'}
        self.patchers = [mock.patch.object(watch, key, value) for key, value in patches.items()]
        for patcher in self.patchers:
            patcher.start()
        self.lab = {'video-1': 'analyzing'}
        self.patchers.append(mock.patch.object(
            watch, 'pptlab_videos',
            lambda: [{'id': key, 'status': value, 'source': '', 'title': '', 'channel': ''}
                     for key, value in self.lab.items()]))
        self.patchers.append(mock.patch.object(
            watch, 'pptlab_api', lambda cfg, path, body=None, timeout=20: {'jobs': []}))
        for patcher in self.patchers[-2:]:
            patcher.start()
        state = watch.load_state()
        state['videos']['abcdefghijk'] = {
            'id': 'abcdefghijk', 'url': 'https://www.youtube.com/watch?v=abcdefghijk',
            'title': 't', 'status': 'analyzing', 'labVideoId': 'video-1', 'jobId': 'job-1',
            'registeredAt': watch.stamp()}
        watch.save_state(state)
        self.cfg = dict(watch.DEFAULT_CONFIG, gpuHold=str(data / 'no-hold'))

    def tearDown(self):
        for patcher in reversed(self.patchers):
            patcher.stop()
        self.temp.cleanup()

    def status(self) -> str:
        return watch.load_state()['videos']['abcdefghijk']['status']

    def kinds(self) -> list[str]:
        return [json.loads(path.read_text(encoding='utf-8'))['kind']
                for path in sorted(watch.OUTBOX.glob('*.json'))]

    def test_needs_names_kept_until_names_confirmed(self):
        watch.run(self.cfg)
        self.assertEqual(self.status(), 'analyzing')
        self.lab['video-1'] = 'needs-names'
        watch.run(self.cfg)
        self.assertEqual(self.status(), 'needs-names')
        self.assertEqual(self.kinds(), ['needs-names'])
        # 名前を確定するまでは何度見ても needs-names のまま
        for _ in range(3):
            watch.run(self.cfg)
        self.assertEqual(self.status(), 'needs-names')
        # PPT Lab で名前を確定（ready）したら done
        self.lab['video-1'] = 'ready'
        watch.run(self.cfg)
        self.assertEqual(self.status(), 'done')
        self.assertTrue(watch.load_state()['videos']['abcdefghijk'].get('namesConfirmedAt'))

    def test_failed_job_error_read_from_data(self):
        self.lab['video-1'] = 'failed'
        with mock.patch.object(watch, 'pptlab_api', lambda cfg, path, body=None, timeout=20: {
                'jobs': [{'id': 'job-1', 'status': 'failed', 'data': {'message': '動画を取得できませんでした。'}}]}):
            watch.run(self.cfg)
        record = watch.load_state()['videos']['abcdefghijk']
        self.assertEqual(record['status'], 'failed')
        self.assertEqual(record['error'], '動画を取得できませんでした。')


class NameReviewCacheTest(unittest.TestCase):
    def test_rebuilds_when_manifest_changes(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            manifest = root / 'batch-results.json'
            manifest.write_text('{"matches": [1]}', encoding='utf-8')
            review = namereview.NameReview(root / 'cache', None, crop_dir=root / 'crops')
            calls = []

            def build(video_id, path):
                calls.append(path.read_text(encoding='utf-8'))
                return {'matches': [], 'n': len(calls)}

            with mock.patch.object(review, '_build', build), \
                    mock.patch.object(namereview, 'save_crop_pixels', lambda **_: None):
                self.assertEqual(review.load('v', manifest)['n'], 1)
                self.assertEqual(review.load('v', manifest)['n'], 1)     # 同じ版はキャッシュ
                manifest.write_text('{"matches": [1, 2, 3]}', encoding='utf-8')   # 再解析
                self.assertEqual(review.load('v', manifest)['n'], 2)
                review.forget('v')
                self.assertEqual(review.load('v', manifest)['n'], 3)


class RetryQueueTest(unittest.TestCase):
    def test_queue_only_when_idle(self):
        with tempfile.TemporaryDirectory() as temp:
            store = Store(Path(temp))
            video = store.add_video('t', 'https://www.youtube.com/watch?v=abcdefghijk',
                                    status='needs-names')
            self.assertTrue(store.queue_video_if_idle(video['id']))
            self.assertEqual(store.video(video['id'])['status'], 'queued')
            self.assertFalse(store.queue_video_if_idle(video['id']))     # 連打の2回目
            store.set_video_status(video['id'], 'analyzing')
            self.assertFalse(store.queue_video_if_idle(video['id']))
            self.assertFalse(store.queue_video_if_idle('video-missing'))


class DeletedWhileQueuedTest(unittest.TestCase):
    def test_job_skips_deleted_video(self):
        import jobs
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            store = Store(root / 'data')
            video = store.add_video('t', str(root / 'missing.mkv'))
            store.delete_video(video['id'])
            manager = jobs.JobManager(store, root / 'data', root / 'tools', root / 'runtime')
            with mock.patch.object(manager, '_resolve_source',
                                   side_effect=AssertionError('削除済みの動画を処理した')):
                job_id = manager.start(video['id'], str(root / 'missing.mkv'), save_video=False)
                deadline = time.time() + 10
                while time.time() < deadline and (manager.get(job_id) or {}).get('status') == 'queued':
                    time.sleep(0.02)
                while time.time() < deadline and (manager.get(job_id) or {}).get('status') not in ('done', 'failed'):
                    time.sleep(0.02)
            job = manager.get(job_id)
            self.assertEqual(job['status'], 'failed')
            self.assertIn('削除', job['error'])


class UploadDateRetryTest(unittest.TestCase):
    def test_failed_fetch_not_repeated_every_poll(self):
        video = {'id': 'v', 'status': 'needs-names', 'uploadDate': '', 'channel': '',
                 'source': 'https://www.youtube.com/watch?v=abcdefghijk'}
        local = {'id': 'w', 'status': 'ready', 'uploadDate': '', 'channel': '',
                 'source': r'C:\videos\録画 1.mkv'}
        with mock.patch.dict(lab_server._UPLOAD_DATE_TRIED, clear=True):
            self.assertTrue(lab_server.upload_dates_wanted([video]))
            self.assertFalse(lab_server.upload_dates_wanted([local]))    # 手元の録画は取りに行かない
            lab_server._UPLOAD_DATE_TRIED['abcdefghijk'] = time.time()
            self.assertFalse(lab_server.upload_dates_wanted([video]))
            lab_server._UPLOAD_DATE_TRIED['abcdefghijk'] = time.time() - lab_server.UPLOAD_DATE_RETRY_SECONDS - 1
            self.assertTrue(lab_server.upload_dates_wanted([video]))


if __name__ == '__main__':
    unittest.main(verbosity=2)
