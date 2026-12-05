"""PPT Lab の動画単位パイプライン（先読み・再開・二重取得防止）の検証。

ネットワークも解析エンジンも使わない。yt-dlp と解析プロセスの起動だけを
差し替え、ジョブの状態遷移・ロック・再開・メッセージは本体のコードを
そのまま通す。

    python tools/ppt-lab/test_job_pipeline.py

確認する内容:
  1. 2本キューすると、2本目の取得が1本目の解析中に終わる（先読み）
  2. 2本目が走るときは取得をやり直さない（完成済みファイルの再利用）
  3. 完成済みファイルがあれば _download は即座に返る（再開可能性）
  4. .part / .ytdl が残っていれば未完成と見なし、消してから取り直す
  5. 同じ動画を同時に取りに行っても yt-dlp は1回だけ（動画単位のロック）
  6. 先読みが失敗しても本処理は成功する（走るときに取り直す）
  7. RAM ディスクの空きが足りないときは先読みしない（本処理は通常どおり）
  8. 単発ジョブの状態遷移は変更前と同じ（変更前の実測を期待値として固定）
  9. save_video=False なら解析後に取得した動画を消す（従来どおり）
 10. 取得済みの mkv を再解析しても、音声結合で保存済み動画を消さない
"""
from __future__ import annotations

import json
import sys
import tempfile
import threading
import time
from datetime import datetime
from pathlib import Path
from unittest import mock

LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB))

import jobs  # noqa: E402
from store import Store  # noqa: E402

START = time.perf_counter()
LINES: list[str] = []


def note(text: str) -> None:
    """時刻つきで1行残す（実行の証拠）。"""
    elapsed = time.perf_counter() - START
    stamp = datetime.now().strftime('%H:%M:%S.%f')[:-3]
    line = f'[{stamp} +{elapsed:6.2f}s] {text}'
    LINES.append(line)
    print(line, flush=True)


# ---- 偽の yt-dlp / 解析 ---------------------------------------------------
class FakeStdout:
    def __init__(self, lines: list[str], delay: float, on_done) -> None:
        self.lines = lines
        self.delay = delay
        self.on_done = on_done

    def __iter__(self):
        for line in self.lines:
            time.sleep(self.delay)
            yield (line + '\n').encode('utf-8')
        self.on_done()


class FakeProcess:
    def __init__(self, stdout: FakeStdout, code: int) -> None:
        self.stdout = stdout
        self.returncode = code

    def wait(self) -> int:
        return self.returncode


class FakeDownloader:
    """yt-dlp の代わりに進捗行を出し、最後に動画ファイルを置く偽プロセス。"""

    def __init__(self, durations: dict[str, float] | None = None,
                 failures: dict[str, int] | None = None,
                 manifest: Path | None = None) -> None:
        self.durations = durations or {}
        self.failures = failures or {}
        self.manifest = manifest
        self.calls: list[dict] = []
        self.analyze_calls: list[list[str]] = []
        self._guard = threading.Lock()
        self._attempts: dict[str, int] = {}

    def __call__(self, command, **kwargs) -> FakeProcess:
        argv = [str(item) for item in command]
        if 'powershell.exe' in argv[0]:
            return self._analyze(argv)
        url = argv[-1]
        with self._guard:
            self._attempts[url] = self._attempts.get(url, 0) + 1
            attempt = self._attempts[url]
        fail = self.failures.get(url, 0) >= attempt
        duration = self.durations.get(url, 0.2)
        output = Path(argv[argv.index('-o') + 1])
        video = output.parent / 'サンプル動画 [abcdefghijk].mkv'
        record = {'url': url, 'attempt': attempt, 'failed': fail,
                  'start': time.perf_counter(), 'end': None}
        self.calls.append(record)
        note(f'yt-dlp 開始 {url}（試行{attempt}）')

        def on_done() -> None:
            if not fail:
                video.write_bytes(b'x' * 4096)
            record['end'] = time.perf_counter()
            note(f'yt-dlp 終了 {url}（{"失敗" if fail else "完了"}）')

        lines = [f'[download]  {pct:5.1f}% of ~  50.00MiB' for pct in (10.0, 50.0, 90.0)]
        if fail:
            lines.append('ERROR: unable to download video data: HTTP Error 403')
        return FakeProcess(FakeStdout(lines, duration / len(lines), on_done),
                           1 if fail else 0)

    def _analyze(self, argv: list[str]) -> FakeProcess:
        self.analyze_calls.append(argv)
        note(f'解析プロセス起動 {Path(argv[argv.index("-VideoPath") + 1]).name}')
        if self.manifest is None:
            raise AssertionError('解析用の manifest がありません')
        lines = ['study_progress=50 status=シーンを検出しています (50%)',
                 'study_progress=100 status=仕上げています (100%)',
                 f'study_manifest={self.manifest}']
        return FakeProcess(FakeStdout(lines, 0.0, lambda: None), 0)

    def calls_for(self, url: str) -> list[dict]:
        return [call for call in self.calls if call['url'] == url]


class FakeAnalyzer:
    """解析の代わりに、指定秒だけ待って manifest を返す。"""

    def __init__(self, lab: 'Lab', seconds: float) -> None:
        self.lab = lab
        self.seconds = seconds
        self.calls: list[Path] = []
        self.starts: dict[str, float] = {}
        self.ends: dict[str, float] = {}
        self._guard = threading.Lock()

    def __call__(self, job_id: str, video: Path, stream=None, video_id: str = '') -> Path:
        started = time.perf_counter()
        with self._guard:
            self.calls.append(Path(video))
        note(f'解析開始 {Path(video).parent.name}')
        time.sleep(self.seconds)
        manifest = self.lab.manifest_for(job_id)
        with self._guard:
            self.starts[Path(video).parent.name] = started
            self.ends[Path(video).parent.name] = time.perf_counter()
        note(f'解析終了 {Path(video).parent.name}')
        return manifest


# ---- 環境 ----------------------------------------------------------------
class Lab:
    """1回のテストぶんの作業ディレクトリ・ストア・JobManager。"""

    def __init__(self, folder: Path, settings: dict | None = None) -> None:
        self.root = folder
        self.data = folder / 'data'
        self.tools = folder / 'tools'
        self.runtime = folder / 'runtime'
        self.tools.mkdir(parents=True, exist_ok=True)
        (self.runtime / 'bin').mkdir(parents=True, exist_ok=True)
        (self.runtime / 'tools' / 'yt-dlp').mkdir(parents=True, exist_ok=True)
        (self.runtime / 'tools' / 'yt-dlp' / 'yt-dlp.exe').write_bytes(b'')
        (self.runtime / 'bin' / 'TetrisVideoRecovery_stream.exe').write_bytes(b'')
        (self.tools / 'run-ppt-stream-analysis.ps1').write_text('# dummy', encoding='utf-8')
        self.store = Store(self.data)
        values = {
            'analysisProfile': 'fast320',
            'downloadQuality': '360',
            'downloadDir': '',
            'useRamDisk': False,
            'downloadVideo': False,
            'analysisOutputDir': '',
            'analysisDevice': 'gpu',
            'detailedLog': False,
        }
        values.update(settings or {})
        for key, value in values.items():
            self.store.set_setting(key, value)
        self.manager = jobs.JobManager(self.store, self.data, self.tools, self.runtime)
        self._manifests = folder / 'manifests'
        self._manifests.mkdir(parents=True, exist_ok=True)

    def manifest_for(self, job_id: str) -> Path:
        folder = self._manifests / job_id
        folder.mkdir(parents=True, exist_ok=True)
        path = folder / 'manifest.json'
        path.write_text(json.dumps({'matches': [{'index': 1}, {'index': 2}]},
                                   ensure_ascii=False), encoding='utf-8')
        return path

    def watch_messages(self) -> None:
        """_update の message 変化をログに残す（実行の証拠）。"""
        original = self.manager._update

        def recorded(job_id, only_if_queued=False, **fields):
            if 'message' in fields:
                note(f'  job {str(job_id)[-4:]} message: {fields["message"]}')
            if only_if_queued:
                return original(job_id, only_if_queued=True, **fields)
            return original(job_id, **fields)

        self.manager._update = recorded
        self._original_update = original

    def unwatch_messages(self) -> None:
        if getattr(self, '_original_update', None) is not None:
            self.manager._update = self._original_update
            self._original_update = None

    def add_video(self, title: str, source: str) -> str:
        return str(self.store.add_video(title, source)['id'])

    def queue(self, video_id: str, source: str, save_video: bool = False) -> str:
        """start() を呼ばずにジョブだけ登録する（_download を直接試すとき用）。"""
        job_id = str(self.store.add_job('video', 'queued',
                                        {'videoId': video_id, 'source': source,
                                         'saveVideo': save_video}))
        with self.manager._lock:
            self.manager._jobs[job_id] = {
                'id': job_id, 'status': 'queued', 'progress': 0, 'message': '待機中',
                'error': '', 'videoId': video_id, 'source': source,
                'saveVideo': save_video, 'updatedAt': time.time()}
        return job_id

    def download_dir(self, video_id: str) -> Path:
        return self.manager._download_dir(video_id)

    def wait(self, job_id: str, seconds: float = 30.0) -> dict:
        deadline = time.time() + seconds
        while time.time() < deadline:
            job = self.manager.get(job_id) or {}
            if job.get('status') in ('done', 'failed'):
                return job
            time.sleep(0.02)
        raise AssertionError(f'ジョブが終わりません: {job_id}')

    def wait_running(self, job_id: str, seconds: float = 10.0) -> None:
        deadline = time.time() + seconds
        while time.time() < deadline:
            job = self.manager.get(job_id) or {}
            if job.get('status') == 'running':
                return
            time.sleep(0.01)
        raise AssertionError(f'ジョブが始まりません: {job_id}')

    def wait_idle(self, seconds: float = 30.0) -> None:
        """先読みスレッドが終わるまで待つ（次のテストに持ち越さない）。"""
        deadline = time.time() + seconds
        while time.time() < deadline:
            if not self.manager._prefetch.locked():
                return
            time.sleep(0.02)
        raise AssertionError('先読みが終わりません')


class Env:
    """偽 yt-dlp と偽解析を差し込むコンテキスト。"""

    def __init__(self, lab: Lab, downloader: FakeDownloader,
                 analyzer=None) -> None:
        self.lab = lab
        self.downloader = downloader
        self.analyzer = analyzer
        self._patches = []

    def __enter__(self) -> 'Env':
        self._patches = [
            mock.patch.object(jobs.subprocess, 'Popen', self.downloader),
            mock.patch.object(jobs, '_fetch_title', lambda *a, **k: ''),
        ]
        for patch in self._patches:
            patch.start()
        if self.analyzer is not None:
            self._patches.append(mock.patch.object(self.lab.manager, '_analyze', self.analyzer))
            self._patches[-1].start()
        return self

    def __exit__(self, *exc) -> None:
        for patch in reversed(self._patches):
            patch.stop()
        return None


def check(condition: bool, text: str) -> None:
    if not condition:
        raise AssertionError(text)
    note(f'OK: {text}')


# ---- 1/2. 先読みが1本目の解析中に終わる ------------------------------------
def test_prefetch_overlaps_analysis(folder: Path) -> None:
    note('=== 1. 先読み: 2本キューして、2本目の取得が1本目の解析中に終わる ===')
    start = len(LINES)
    lab = Lab(folder)
    lab.watch_messages()
    source_a = 'https://example.invalid/watch?v=videoA'
    source_b = 'https://example.invalid/watch?v=videoB'
    video_a = lab.add_video('動画A', source_a)
    video_b = lab.add_video('動画B', source_b)
    downloader = FakeDownloader(durations={source_a: 0.4, source_b: 1.2})
    analyzer = FakeAnalyzer(lab, 2.5)

    with Env(lab, downloader, analyzer):
        job_a = lab.manager.start(video_a, source_a, False)
        lab.wait_running(job_a)
        job_b = lab.manager.start(video_b, source_b, False)
        note('2本目をキューに追加')
        lab.wait(job_a)
        lab.wait(job_b)
        lab.wait_idle()
    lab.unwatch_messages()

    calls_b = downloader.calls_for(source_b)
    calls_a = downloader.calls_for(source_a)
    check(len(calls_a) == 1, '1本目の取得は1回だけ')
    check(len(calls_b) == 1, '2本目の取得も1回だけ（走るときに取り直していない）')

    prefetch = calls_b[0]
    analysis_a_start = analyzer.starts[video_a]
    analysis_a_end = analyzer.ends[video_a]
    analysis_b_start = analyzer.starts[video_b]
    check(analysis_a_start < prefetch['start'] < analysis_a_end,
          '2本目の取得は1本目の解析中に始まった')
    check(prefetch['end'] < analysis_a_end,
          '2本目の取得は1本目の解析が終わる前に終わった')
    serial = prefetch['end'] - prefetch['start']
    overlap = prefetch['end'] - max(prefetch['start'], analysis_a_start)
    check(serial > 1.0, f'先読みした取得そのものは {serial:.2f} 秒かかっている')
    check(overlap > 1.0, f'取得 {serial:.2f} 秒のうち {overlap:.2f} 秒を解析中に隠せた')
    gap = analysis_b_start - analysis_a_end
    check(0 <= gap < 1.0,
          f'1本目の解析終了から2本目の解析開始まで {gap * 1000:.0f} ミリ秒（取得待ちが無い）')

    job_b_state = lab.manager.get(job_b)
    check(job_b_state['status'] == 'done', '2本目は成功')
    check(job_b_state.get('prefetch') == 'done', '2本目のジョブに先読み完了が記録された')
    check(bool([line for line in LINES[start:] if '次の動画を先に取得しています' in line]),
          '待機中ジョブの message に「次の動画を先に取得しています…」が出た')
    note(f'先読みで隠せた取得時間: {overlap:.2f} 秒 / 取得全体 {serial:.2f} 秒'
         f'（2本目の解析は1本目の解析終了の {gap * 1000:.0f} ミリ秒後に開始）')


# ---- 3. 完成済みファイルがあれば取り直さない --------------------------------
def test_resume_skips_download(folder: Path) -> None:
    note('=== 2. 再開: 完成済みの動画があれば _download は即座に返る ===')
    lab = Lab(folder)
    source = 'https://example.invalid/watch?v=videoR'
    video_id = lab.add_video('動画R', source)
    job_id = lab.queue(video_id, source)
    folder_path = lab.download_dir(video_id)
    existing = folder_path / '取得済み [abcdefghijk].mkv'
    existing.write_bytes(b'x' * 8192)
    # 音声だけの後追い保存の残骸は動画とみなさない（サイズが大きくても選ばない）
    (folder_path / 'audio.webm').write_bytes(b'y' * 99999)
    downloader = FakeDownloader()
    with Env(lab, downloader):
        started = time.perf_counter()
        result = lab.manager._download(job_id, video_id, source)
        elapsed = time.perf_counter() - started
    check(result.is_file() and result.stat().st_size == 8192,
          '完成済みファイルをそのまま使った（audio.* は選ばない）')
    check(not downloader.calls, 'yt-dlp を起動していない')
    check(elapsed < 1.0, f'即座に返った（{elapsed:.3f} 秒）')
    check(result.name == '[videoR].mkv',
          '取得済みの動画は内部名（[動画ID].mkv）にそろえた（表示タイトルは使わない）')
    check(not existing.exists(), 'タイトル入りの長い名前は残さない（同じ場所で改名）')


# ---- 4. 中断の残骸は消してから取り直す --------------------------------------
def test_partial_leftover_is_removed(folder: Path) -> None:
    note('=== 3. 未完成: .part / .ytdl があれば消してから取り直す ===')
    lab = Lab(folder)
    source = 'https://example.invalid/watch?v=videoP'
    video_id = lab.add_video('動画P', source)
    job_id = lab.queue(video_id, source)
    folder_path = lab.download_dir(video_id)
    (folder_path / '壊れた [abcdefghijk].mkv').write_bytes(b'x' * 128)
    part = folder_path / '壊れた [abcdefghijk].mkv.part'
    part.write_bytes(b'part')
    ytdl = folder_path / '壊れた [abcdefghijk].mkv.ytdl'
    ytdl.write_text('{}', encoding='utf-8')
    downloader = FakeDownloader(durations={source: 0.1})
    with Env(lab, downloader):
        result = lab.manager._download(job_id, video_id, source)
    check(bool(downloader.calls), '未完成なので yt-dlp を起動した')
    check(not part.exists() and not ytdl.exists(), '.part / .ytdl を消してから取り直した')
    check(result.is_file() and result != folder_path / '壊れた [abcdefghijk].mkv',
          '取り直したファイルを返した')


# ---- 5. 二重取得の防止 ------------------------------------------------------
def test_video_lock_prevents_double_download(folder: Path) -> None:
    note('=== 4. ロック: 同じ動画を同時に取りに行っても yt-dlp は1回だけ ===')
    lab = Lab(folder)
    source = 'https://example.invalid/watch?v=videoL'
    video_id = lab.add_video('動画L', source)
    job_prefetch = lab.queue(video_id, source)
    job_main = lab.queue(video_id, source)
    downloader = FakeDownloader(durations={source: 0.8})
    results: list[Path] = []
    errors: list[BaseException] = []

    def fetch(job_id: str, prefetch: bool) -> None:
        try:
            results.append(lab.manager._download(job_id, video_id, source, prefetch=prefetch))
        except BaseException as error:      # 失敗も拾ってテストで報告する
            errors.append(error)

    with Env(lab, downloader):
        first = threading.Thread(target=fetch, args=(job_prefetch, True), daemon=True)
        first.start()
        time.sleep(0.2)                      # 先に走っている方を確定させる
        second = threading.Thread(target=fetch, args=(job_main, False), daemon=True)
        second.start()
        first.join(10)
        second.join(10)

    check(not errors, f'どちらの取得も失敗していない（{errors}）')
    check(len(downloader.calls) == 1, f'yt-dlp の起動は1回だけ（実際: {len(downloader.calls)}）')
    check(len(results) == 2 and results[0] == results[1],
          '2つの呼び出しが同じファイルを返した')


# ---- 6. 先読み失敗でも本処理は成功 ------------------------------------------
def test_prefetch_failure_falls_back(folder: Path) -> None:
    note('=== 5. 失敗時: 先読みが失敗しても、走るときに取り直して成功する ===')
    lab = Lab(folder)
    source_a = 'https://example.invalid/watch?v=videoA2'
    source_b = 'https://example.invalid/watch?v=videoB2'
    video_a = lab.add_video('動画A2', source_a)
    video_b = lab.add_video('動画B2', source_b)
    downloader = FakeDownloader(durations={source_a: 0.3, source_b: 0.5},
                                failures={source_b: 1})
    analyzer = FakeAnalyzer(lab, 1.5)
    with Env(lab, downloader, analyzer):
        job_a = lab.manager.start(video_a, source_a, False)
        lab.wait_running(job_a)
        job_b = lab.manager.start(video_b, source_b, False)
        result_a = lab.wait(job_a)
        result_b = lab.wait(job_b)
        lab.wait_idle()

    check(result_a['status'] == 'done', '1本目は先読みの失敗に巻き込まれていない')
    check(result_b['status'] == 'done', '2本目は走るときに取り直して成功した')
    states = lab.manager.get(job_b)
    check(states.get('prefetch') == 'failed', '先読みの失敗がジョブに記録された')
    check(bool(states.get('prefetchError')), '失敗理由が残っている')
    check(len(downloader.calls_for(source_b)) == 2,
          f'2本目の取得は2回（先読み失敗＋本処理で成功）: '
          f'{len(downloader.calls_for(source_b))}')


# ---- 7. RAM ディスクの空き不足では先読みしない ------------------------------
def test_ram_disk_low_space_skips_prefetch(folder: Path) -> None:
    note('=== 6. RAM: 空きが足りなければ先読みを諦める（本処理は通常どおり） ===')
    fake_ram = folder / 'ramdisk'
    fake_ram.mkdir(parents=True, exist_ok=True)
    lab = Lab(folder, settings={'useRamDisk': True})
    source_a = 'https://example.invalid/watch?v=videoA3'
    source_b = 'https://example.invalid/watch?v=videoB3'
    video_a = lab.add_video('動画A3', source_a)
    video_b = lab.add_video('動画B3', source_b)
    downloader = FakeDownloader(durations={source_a: 0.3, source_b: 0.4})
    analyzer = FakeAnalyzer(lab, 1.5)
    real_usage = jobs.shutil.disk_usage

    def fake_usage(path):
        if str(path).lower().startswith(str(fake_ram).lower()):
            return type(real_usage(str(lab.data)))(200 * 1024 ** 3, 198 * 1024 ** 3,
                                                   1 * 1024 ** 3)
        return real_usage(path)

    with Env(lab, downloader, analyzer):
        with mock.patch.object(jobs, 'find_ram_disk', lambda: fake_ram), \
                mock.patch.object(jobs.shutil, 'disk_usage', fake_usage):
            job_a = lab.manager.start(video_a, source_a, False)
            lab.wait_running(job_a)
            job_b = lab.manager.start(video_b, source_b, False)
            result_a = lab.wait(job_a)
            result_b = lab.wait(job_b)
            lab.wait_idle()

    state_b = lab.manager.get(job_b)
    check(result_a['status'] == 'done', '1本目は成功')
    check(result_b['status'] == 'done', '2本目も本処理では通常どおり取得して成功')
    check(state_b.get('prefetch') == 'skipped', '先読みは見送られた')
    check('RAM' in str(state_b.get('prefetchNote')), '理由に RAM ディスクの空きが残った')
    check(len(downloader.calls_for(source_b)) == 1, '2本目の取得は本処理の1回だけ')


# ---- 8. 単発ジョブの状態遷移は変更前と同じ ----------------------------------
EXPECTED_SINGLE_JOB = [
    ('update', False, ('message', 'status'), ('準備しています…', 'running')),
    ('video-status', 'analyzing', None, ''),
    ('update', False, ('message', 'progress'), ('配信を解析しています…', 30)),
    ('update', False, ('message', 'progress'), ('シーンを検出しています (50%)', 65.0)),
    ('update', False, ('message', 'progress'), ('仕上げています (100%)', 100.0)),
    ('video-status', 'needs-names', 2, 'manifest.json'),
    ('update', False, ('manifest', 'message', 'progress', 'status'),
     ('manifest.json', '2試合を検出しました', 100, 'done')),
]


def test_single_job_events_unchanged(folder: Path) -> None:
    note('=== 7. 単発: 状態遷移と解析の引数が変更前と同じ ===')
    lab = Lab(folder)
    video_file = folder / '入力動画.mp4'
    video_file.write_bytes(b'x' * 1024)
    video_id = lab.add_video('入力動画', str(video_file))
    job_id = lab.queue(video_id, str(video_file))
    manifest = lab.manifest_for(job_id)
    downloader = FakeDownloader(manifest=manifest)
    events: list[tuple] = []
    original_update = lab.manager._update
    original_status = lab.store.set_video_status

    def recorded_update(target, only_if_queued=False, **fields):
        keys = tuple(sorted(fields))
        values = []
        for key in keys:
            value = fields[key]
            if key == 'manifest':
                value = Path(value).name
            values.append(value)
        events.append(('update', only_if_queued, keys, tuple(values)))
        if only_if_queued:
            return original_update(target, only_if_queued=True, **fields)
        return original_update(target, **fields)

    def recorded_status(identifier, status, match_count=None, manifest_path=''):
        events.append(('video-status', status, match_count,
                       Path(manifest_path).name if manifest_path else ''))
        return original_status(identifier, status, match_count, manifest_path)

    with Env(lab, downloader):
        lab.manager._update = recorded_update
        lab.store.set_video_status = recorded_status
        try:
            lab.manager._run(job_id, video_id, str(video_file), False)
        finally:
            lab.manager._update = original_update
            lab.store.set_video_status = original_status

    if events != EXPECTED_SINGLE_JOB:
        for index in range(max(len(events), len(EXPECTED_SINGLE_JOB))):
            got = events[index] if index < len(events) else None
            want = EXPECTED_SINGLE_JOB[index] if index < len(EXPECTED_SINGLE_JOB) else None
            if got != want:
                note(f'  差分 {index}: 実際={got!r} 期待={want!r}')
    check(events == EXPECTED_SINGLE_JOB,
          '単発ジョブの _update / set_video_status が変更前と完全に一致')
    check(len(downloader.analyze_calls) == 1, '解析は1回だけ起動した')
    argv = downloader.analyze_calls[0]
    prefix = ['powershell.exe', '-NoLogo', '-NoProfile', '-STA', '-ExecutionPolicy',
              'Bypass', '-File', str(lab.tools / 'run-ppt-stream-analysis.ps1'),
              '-VideoPath', str(video_file), '-MachineReadable']
    check(argv[:len(prefix)] == prefix, '解析の引数の並びは変更前と同じ')
    profile = jobs.load_profile('fast320') or {}
    # 出力先は必ず明示する（タイトルから作る内部名を短くするため）。
    batches = lab.runtime / 'data' / 'batches'
    batch_folder = jobs.batch_folder_name(
        '入力動画', source=str(video_file), video_id=video_id,
        root=batches, input_stem=video_file.stem)
    tail = ['-OutputDirectory', str(batches / batch_folder)]
    if profile.get('sceneModel'):
        tail += ['-SceneModelPath', str(profile['sceneModel'])]
    if profile.get('boardModel'):
        tail += ['-BoardModelPath', str(profile['boardModel'])]
    check(argv[len(prefix):] == tail, '出力先とモデルの指定が期待どおり（余計な引数が無い）')
    check(not any(arg in ('-UseRamDisk', '-DetailedLog', '-ForceCpu') for arg in argv),
          'RAM/詳細ログ/CPU の指定は既定では付かない（従来どおり）')


# ---- 9. save_video=False の後片付け ----------------------------------------
def test_unsaved_video_is_deleted(folder: Path) -> None:
    note('=== 8. 後片付け: save_video=False なら解析後に取得した動画を消す ===')
    lab = Lab(folder)
    source_a = 'https://example.invalid/watch?v=videoA4'
    source_b = 'https://example.invalid/watch?v=videoB4'
    video_a = lab.add_video('動画A4', source_a)
    video_b = lab.add_video('動画B4', source_b)
    downloader = FakeDownloader(durations={source_a: 0.2, source_b: 0.3})
    analyzer = FakeAnalyzer(lab, 0.8)
    with Env(lab, downloader, analyzer):
        job_a = lab.manager.start(video_a, source_a, False)
        lab.wait_running(job_a)
        job_b = lab.manager.start(video_b, source_b, False)
        lab.wait(job_a)
        lab.wait(job_b)
        lab.wait_idle()
    check(lab.manager.get(job_a)['status'] == 'done', '1本目は成功')
    check(lab.manager.get(job_b)['status'] == 'done', '2本目は成功')
    check(not lab.download_dir(video_b).exists() or not any(
        path.suffix.lower() in ('.mkv', '.mp4', '.webm')
        for path in lab.download_dir(video_b).iterdir()),
        '先読みした動画は解析後に消えている（save_video=False の従来動作）')


# ---- 10. 取得済み mkv の再解析で保存済み動画を消さない ----------------------
def test_audio_attach_keeps_existing_file(folder: Path) -> None:
    note('=== 9. 保存: 取得済みの mkv は音声結合で消さずに残す ===')
    lab = Lab(folder)
    (lab.runtime / 'bin' / 'ffmpeg.exe').write_bytes(b'')
    source = 'https://www.youtube.com/watch?v=abcdefghijk'
    video_id = lab.add_video('テスト動画', source)
    job_id = lab.queue(video_id, source, save_video=True)
    saved = lab.download_dir(video_id) / '[abcdefghijk].mkv'
    saved.write_bytes(b'x' * 4096)
    downloader = FakeDownloader()
    with Env(lab, downloader):
        with mock.patch.object(lab.manager, '_download_audio',
                               side_effect=AssertionError('音声を取りに行ってはいけない')):
            warning = lab.manager._attach_audio(saved, video_id, source, job_id)
    check(warning == '', '警告なしで終わった')
    check(saved.is_file() and saved.stat().st_size == 4096,
          '保存済みの動画がそのまま残っている（自分自身へ結合しない）')


# ---- 実行 ----------------------------------------------------------------
TESTS = [
    ('1. 先読みの重なり', test_prefetch_overlaps_analysis),
    ('2. 再開（完成済み）', test_resume_skips_download),
    ('3. 中断の残骸', test_partial_leftover_is_removed),
    ('4. 二重取得の防止', test_video_lock_prevents_double_download),
    ('5. 先読み失敗のフォールバック', test_prefetch_failure_falls_back),
    ('6. RAM の空き不足', test_ram_disk_low_space_skips_prefetch),
    ('7. 単発ジョブの不変', test_single_job_events_unchanged),
    ('8. save_video=False の後片付け', test_unsaved_video_is_deleted),
    ('9. 保存済み mkv の再解析', test_audio_attach_keeps_existing_file),
]


def main() -> int:
    failures = []
    for name, function in TESTS:
        with tempfile.TemporaryDirectory(prefix='ppt-lab-pipeline-') as temp:
            try:
                function(Path(temp))
            except Exception as error:          # 1つ失敗しても残りは続ける
                failures.append((name, error))
                note(f'NG: {name}: {error}')
                import traceback
                traceback.print_exc()
    print('')
    if failures:
        print(f'{len(failures)} 件失敗しました: ' + ', '.join(name for name, _ in failures))
        return 1
    print(f'{len(TESTS)} 件すべて成功しました。')
    return 0


if __name__ == '__main__':
    sys.exit(main())
