r"""PPT Lab の内部名（パス長）の検証。

Windows のパスは 260 文字まで。タイトルが長い動画では、解析エンジンが入力名から
作るファイルが

    batches\<タイトル>\match_136\simulator\<タイトル>_tetris_recovered_P1.url

のように深くなり、上限を超えると simulator だけ書けなくなる（実測 266 文字で
`succeeded=0 failed=134`）。ここでは

  1. 内部名の規則（タイトル 40 文字 + 動画ID、`[動画ID].mkv`、250 文字の予算）
  2. 長い入力名の別名（ハードリンク）
  3. 既存バッチ名との関係（短いタイトルは変わらない）
  4. 実エンジンで「同じタイトル」の動画を解析し、全試合の simulator が書けること
  5. 実エンジンで「短いタイトル」の動画を解析し、バッチ名が変わらないこと

4/5 は GPU を使うので scratch\\gpu.lock で排他する。本番 DB は読み取りだけで、
実解析は複製した DB を使う。

    python tools/ppt-lab/test_path_length.py            # 1〜3 だけ（GPU 不使用）
    python tools/ppt-lab/test_path_length.py --real     # 1〜5（GPU を使う）
    python tools/ppt-lab/test_path_length.py --real short   # 5 だけ
"""
from __future__ import annotations

import argparse
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB))

import jobs  # noqa: E402
from store import Store  # noqa: E402

TOOLS = LAB.parent
RUNTIME = TOOLS / 'video-recovery-runtime'
BATCHES = RUNTIME / 'data' / 'batches'

PROD_DB = Path(os.environ.get('LOCALAPPDATA') or Path.home()) / 'PPTLab' / 'pptlab.sqlite3'
GPU_LOCK = Path(os.environ.get('PPT_GPU_LOCK')
                or r'C:\Users\hirom\Documents\AI-Agent-Workspace\scratch\gpu.lock')

# 失敗した実例（136 試合中 134 試合が simulator を書けなかった動画）
LONG_TITLE = ('【VS最上位テトラーぶぶ&いんたい&おはゆれ】テトリス15先'
              '【ぷよぷよテトリス2】【puyopuyotetris2】')
LONG_SOURCE = 'https://www.youtube.com/live/-d7Nj5pvqPA?si=GmF80ljtseyphZdH'
LONG_VIDEO = 'video-bd2fb7c5c86d43e0'
LONG_IDENT = '-d7Nj5pvqPA'

START = time.perf_counter()


def note(text: str) -> None:
    """時刻つきで1行残す（実行の証拠）。"""
    elapsed = time.perf_counter() - START
    print(f'[{elapsed:7.2f}s] {text}', flush=True)


def check(condition: bool, text: str) -> None:
    if not condition:
        raise AssertionError(text)
    note(f'OK: {text}')


def title_lengths() -> None:
    """変更前後の最長パスを並べる（報告用の実測値）。"""
    legacy_folder = f'{LONG_TITLE} [{LONG_IDENT}]'
    legacy = (BATCHES / legacy_folder / 'match_136' / 'simulator'
              / f'{legacy_folder}_tetris_recovered_P1.url')
    name = jobs.batch_folder_name(LONG_TITLE, source=LONG_SOURCE, video_id=LONG_VIDEO,
                                  root=BATCHES)
    new = jobs.longest_output_path(BATCHES, name, f'[{LONG_IDENT}]')
    note(f'batches のルート: {BATCHES}（{len(str(BATCHES))} 文字）')
    note(f'変更前: {len(str(legacy))} 文字  {legacy}')
    note(f'変更後: {len(new)} 文字  {new}')
    note(f'余裕: MAX_PATH({jobs.MAX_PATH_CHARS}) まで {jobs.MAX_PATH_CHARS - len(new)} 文字 / '
         f'予算 {jobs.SAFE_PATH_CHARS} まで {jobs.SAFE_PATH_CHARS - len(new)} 文字')


# ---- 1. 名前の規則 ---------------------------------------------------------
def test_name_rules() -> None:
    note('=== 1. 名前の規則（タイトル40文字 + 動画ID / [動画ID].mkv / 250文字） ===')
    name = jobs.batch_folder_name(LONG_TITLE, source=LONG_SOURCE, video_id=LONG_VIDEO,
                                  root=BATCHES)
    note(f'バッチ名: {name}（{len(name)} 文字）')
    check(name.endswith(f' [{LONG_IDENT}]'), '末尾に動画IDが残る')
    check(name.count(jobs.ELLIPSIS) == 1, '切ったことが … で分かる')
    title_part = name[:-len(f' [{LONG_IDENT}]')]
    check(len(title_part) == jobs.BATCH_TITLE_CHARS,
          f'タイトル部分は {jobs.BATCH_TITLE_CHARS} 文字（実際 {len(title_part)}）')
    check(name.startswith(LONG_TITLE[:30]), '先頭は元のタイトルのまま')

    longest = jobs.longest_output_path(BATCHES, name, f'[{LONG_IDENT}]')
    check(len(longest) <= jobs.SAFE_PATH_CHARS,
          f'最長パスは予算 {jobs.SAFE_PATH_CHARS} 文字以内（{len(longest)} 文字）')
    check(len(longest) < jobs.MAX_PATH_CHARS,
          f'最長パスは MAX_PATH {jobs.MAX_PATH_CHARS} 未満（余裕 {jobs.MAX_PATH_CHARS - len(longest)} 文字）')

    check(jobs.download_file_name(LONG_IDENT, '.MKV') == f'[{LONG_IDENT}].mkv',
          '取得する動画の名前は [動画ID].mkv（表示タイトルを使わない）')

    for source, want in [
        ('https://www.youtube.com/watch?v=dQw4w9WgXcQ', 'dQw4w9WgXcQ'),
        ('https://youtu.be/dQw4w9WgXcQ?t=10', 'dQw4w9WgXcQ'),
        ('https://www.youtube.com/live/-d7Nj5pvqPA?si=x', LONG_IDENT),
        ('https://www.youtube.com/shorts/abcdefghijk', 'abcdefghijk'),
        (r'C:\Users\hirom\Videos\2026-11-02 00-29-56.mkv', 'video-64248a9da6fb47ad'),
    ]:
        ident = jobs.analysis_ident(source, 'video-64248a9da6fb47ad')
        check(ident == want, f'動画IDの取り出し: {source[:44]} → {ident}')

    # 深い出力先でも 250 文字に収まる（ID は残る）
    deep = BATCHES / ('d' * 70)
    deep_name = jobs.batch_folder_name(LONG_TITLE, source=LONG_SOURCE,
                                       video_id=LONG_VIDEO, root=deep)
    deep_longest = jobs.longest_output_path(deep, deep_name, f'[{LONG_IDENT}]')
    check(len(deep_longest) <= jobs.SAFE_PATH_CHARS,
          f'深い出力先でも収まる（{len(deep_longest)} 文字、名前 {len(deep_name)} 文字）')
    check(deep_name.endswith(f' [{LONG_IDENT}]'), '深い出力先でも動画IDは残る')

    # 入力名が長い（ローカル動画のファイル名が長い）ときはバッチ名を詰める
    stem = 'あ' * 100
    tight = jobs.batch_folder_name(LONG_TITLE, source='', video_id=LONG_VIDEO,
                                   root=BATCHES, input_stem=stem)
    tight_path = jobs.longest_output_path(BATCHES, tight, stem)
    check(len(tight_path) <= jobs.SAFE_PATH_CHARS,
          f'入力名が長くてもバッチ名を詰めて収まる（{len(tight_path)} 文字）')


def test_long_input_alias() -> None:
    note('=== 2. 長い入力名は短い別名（ハードリンク）で解析する ===')
    with tempfile.TemporaryDirectory(prefix='ppt-lab-alias-') as temp:
        folder = Path(temp)
        video = folder / ('い' * 110 + '.mp4')
        video.write_bytes(b'x' * 2048)
        alias = jobs.JobManager._short_input_alias(object(), video,
                                                   'video-0123456789abcdef')
        check(alias is not None and alias.is_file(), '短い別名を作れた')
        check(alias.stem == '[video-0123456789abcdef]', f'別名は内部名: {alias.name}')
        check(alias.read_bytes() == video.read_bytes(), '中身は同じ（ハードリンク）')
        check(video.is_file(), '元の動画は残っている')
        alias.unlink()
        check(video.is_file(), '後片付けしても元の動画は残る')


# ---- 3. 既存バッチとの関係 ------------------------------------------------
def test_existing_batches() -> None:
    note('=== 3. 既存のバッチ名との関係（短いタイトルは改名しない） ===')
    check(PROD_DB.is_file(), f'本番 DB がある: {PROD_DB}')
    con = sqlite3.connect(f'file:{PROD_DB}?mode=ro', uri=True)
    con.row_factory = sqlite3.Row
    try:
        rows = [dict(row) for row in con.execute(
            'SELECT id, title, source, manifest FROM videos ORDER BY rowid')]
    finally:
        con.close()
    on_disk = sorted(item.name for item in BATCHES.iterdir() if item.is_dir())
    unchanged = 0
    renamed = 0
    for row in rows:
        manifest = str(row.get('manifest') or '').strip()
        if not manifest:
            continue
        folder = Path(manifest).parent
        if not folder.is_dir() or folder.parent != BATCHES:
            continue
        if folder.name.startswith('.'):
            continue            # 作業用の一時フォルダ（.work-...）は対象外
        computed = jobs.batch_folder_name(
            str(row.get('title') or ''), source=str(row.get('source') or ''),
            video_id=str(row.get('id') or ''), root=BATCHES)
        if computed == folder.name:
            unchanged += 1
        else:
            renamed += 1
            note(f'  名前が変わる（既存はそのまま残す）: {folder.name!r} → {computed!r}')
    note(f'既存バッチ {unchanged + renamed} 件のうち、名前が同じ {unchanged} 件 / '
         f'変わる {renamed} 件')
    check(unchanged > 0, '短いタイトルの既存バッチは名前が変わらない')
    after = sorted(item.name for item in BATCHES.iterdir() if item.is_dir())
    check(after == on_disk, '既存のフォルダは改名も削除もしない（名前を計算するだけ）')


# ---- 4. 実エンジンでの確認 ------------------------------------------------
def acquire_gpu_lock() -> Path:
    """GPU を使う検証の排他（既にあれば待たずに諦める）。"""
    GPU_LOCK.parent.mkdir(parents=True, exist_ok=True)
    try:
        handle = os.open(str(GPU_LOCK), os.O_CREAT | os.O_EXCL | os.O_WRONLY)
    except FileExistsError:
        raise SystemExit(f'GPU は他の検証が使用中です（{GPU_LOCK} を消してから再実行）')
    with os.fdopen(handle, 'w', encoding='utf-8') as stream:
        stream.write(f'ppt-lab path length check pid={os.getpid()} '
                     f'{time.strftime("%Y-%m-%dT%H:%M:%S")}\n')
    return GPU_LOCK


def release_gpu_lock(path: Path) -> None:
    try:
        Path(path).unlink()
    except OSError:
        pass


def copy_database(source: Path, target: Path) -> None:
    """本番 DB を**読み取りだけ**で複製する（-wal も含めた一貫したコピー）。"""
    target.parent.mkdir(parents=True, exist_ok=True)
    src = sqlite3.connect(f'file:{source}?mode=ro', uri=True)
    dst = sqlite3.connect(str(target))
    try:
        src.backup(dst)
    finally:
        dst.close()
        src.close()


def file_fingerprint(path: Path) -> tuple:
    """本番 DB を書き換えていないことの確認用（サイズ・更新時刻・sha256）。"""
    import hashlib
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    stat = path.stat()
    return (stat.st_size, int(stat.st_mtime), digest)


def run_real(title: str, source: str, video_id: str, timeout: float) -> int:
    note('=== 4. 実エンジン: 同じタイトルの動画で全試合の simulator を書く ===')
    lock = acquire_gpu_lock()
    temp = Path(tempfile.mkdtemp(prefix='ppt-lab-path-'))
    note(f'GPU ロック: {lock}')
    note(f'作業フォルダ: {temp}')
    prod_before = file_fingerprint(PROD_DB)
    try:
        data = temp / 'data'
        copy_database(PROD_DB, data / 'pptlab.sqlite3')      # 本番 DB は複製だけ
        store = Store(data)
        store.set_setting('useRamDisk', False)               # 検証で UAC を出さない
        if store.video(video_id) is None:
            # 本番 DB から動画の行が消えている（削除済み）ことがある。
            # 複製側にだけ、検証したいタイトルで行を作る。
            with store.connect() as db:
                db.execute('INSERT INTO videos(id,title,status,source,created_at) '
                           'VALUES(?,?,?,?,?)',
                           (video_id, title, 'queued', source, '2026-11-02T00:00:00'))
            note('複製 DB に検証用の動画の行を作った（本番 DB は触らない）')
        before = {row['id']: row['title'] for row in store.videos()}
        manager = jobs.JobManager(store, data, TOOLS, RUNTIME)
        jobs.name_crop_dir = lambda: temp / 'name-crops'     # 本番の名前画像を触らない

        note(f'解析を開始: {video_id} / {source}')
        job_id = manager.start(video_id, source, save_video=False)
        started = time.time()
        last = ''
        while True:
            job = manager.get(job_id) or {}
            message = str(job.get('message') or '')
            if message != last:
                note(f'  {float(job.get("progress") or 0):5.1f}% {message}')
                last = message
            if job.get('status') in ('done', 'failed'):
                break
            if time.time() - started > timeout:
                note('NG: タイムアウト（解析が終わらない）')
                return 1
            time.sleep(2)
        elapsed = time.time() - started
        if job.get('status') != 'done':
            note(f'NG: 解析に失敗: {job.get("error") or job.get("message")}')
            return 1
        note(f'解析が終わった（{elapsed / 60:.1f} 分）')

        manifest = Path(str(job.get('manifest') or ''))
        check(manifest.is_file(), f'manifest がある: {manifest}')
        batch = manifest.parent
        expected = jobs.batch_folder_name(title, source=source, video_id=video_id,
                                          root=BATCHES)
        note(f'バッチ: {batch}')
        check(batch.parent.resolve() == BATCHES.resolve(),
              'バッチは batches 直下にできた')
        check(batch.name == expected, f'バッチ名は短縮した名前（{batch.name}）')
        check(len(str(batch)) < jobs.MAX_PATH_CHARS,
              f'バッチのパスは MAX_PATH 未満（{len(str(batch))} 文字）')

        data_json = json.loads(manifest.read_text(encoding='utf-8-sig'))
        matches = data_json.get('matches') or []
        check(len(matches) > 0, f'試合を検出した（{len(matches)} 試合）')
        # パス長で書けなかった試合（今回の不具合）が 0 であること。
        path_errors = [int(item.get('index') or 0) for item in matches
                       if 'simulator URL' in str(item.get('error') or '')]
        check(not path_errors,
              'パス長が原因で simulator を書けなかった試合は 0'
              + (f'（該当: {path_errors[:10]}）' if path_errors else ''))
        # 解析が通った試合は P1 / P2 / 2P の 3 点そろって書けていること。
        complete = [item for item in matches if item.get('status') == 'complete']
        missing: list[int] = []
        longest = str(batch)
        for item in complete:
            simulator = item.get('simulator') or {}
            paths = [str(simulator.get(key) or '') for key in ('p1', 'p2', 'combined')]
            if any(not path or not Path(path).is_file() for path in paths):
                missing.append(int(item.get('index') or 0))
            for path in paths:
                if path and Path(path).is_file() and len(path) > len(longest):
                    longest = path
        check(not missing,
              f'解析できた {len(complete)} 試合すべてで simulator（P1/P2/2P）が書けた'
              + (f'（書けなかった試合: {missing[:10]}）' if missing else ''))
        note(f'試合の内訳: complete={len(complete)} / needs_correction='
             f'{sum(1 for item in matches if item.get("status") == "needs_correction")}'
             f' / failed={sum(1 for item in matches if item.get("status") == "failed")}'
             f'（needs_correction は要修正で保存された試合。以前も同じ 2 試合）')
        note(f'最長パス: {len(longest)} 文字  {longest}')
        check(len(longest) < jobs.MAX_PATH_CHARS,
              f'最長パスは MAX_PATH 未満（余裕 {jobs.MAX_PATH_CHARS - len(longest)} 文字）')
        check(len(longest) <= jobs.SAFE_PATH_CHARS,
              f'最長パスは予算 {jobs.SAFE_PATH_CHARS} 文字以内'
              f'（余裕 {jobs.SAFE_PATH_CHARS - len(longest)} 文字）')

        # 表示タイトルは元のまま（DB）
        after = {row['id']: row['title'] for row in store.videos()}
        check(after.get(video_id) == before.get(video_id),
              f'DB のタイトルは元のまま: {after.get(video_id)}')
        check(len(str(after.get(video_id) or '')) > jobs.BATCH_TITLE_CHARS,
              f'タイトルは {len(str(after.get(video_id) or ""))} 文字のまま'
              f'（内部名だけ {jobs.BATCH_TITLE_CHARS} 文字に短縮）')

        # 本番 DB は読むだけで、1 バイトも変えていない
        prod_after = file_fingerprint(PROD_DB)
        check(prod_after == prod_before,
              '本番 DB は変更していない（サイズ・更新時刻・sha256 が同じ）')
        note(f'バッチの場所: {batch}')
        return 0
    finally:
        release_gpu_lock(lock)
        note(f'（作業フォルダは残しています: {temp}）')


# ---- 5. 回帰（短いタイトルの動画） ----------------------------------------
SHORT_SOURCE = (RUNTIME / 'data' / 'batches' / '.work-20261024-204923' / 'sources'
                / 'てとぼ　レート3000↑【ぷよぷよテトリス２】 [bTL5xEH5OJA].mkv')
SHORT_VIDEO = 'video-2d5b5d2dfb494e7f'
SHORT_CLIP_START = 150.0
SHORT_CLIP_SECONDS = 200.0


def cut_clip(target: Path) -> bool:
    """既存の動画から、試合が入っている区間だけを切り出す（解析を短くするため）。"""
    ffmpeg = RUNTIME / 'bin' / 'ffmpeg.exe'
    if not SHORT_SOURCE.is_file() or not ffmpeg.is_file():
        return False
    target.parent.mkdir(parents=True, exist_ok=True)
    command = [str(ffmpeg), '-y', '-v', 'error', '-ss', str(SHORT_CLIP_START),
               '-t', str(SHORT_CLIP_SECONDS), '-i', str(SHORT_SOURCE),
               '-c', 'copy', str(target)]
    completed = subprocess.run(command, capture_output=True, timeout=600)
    return completed.returncode == 0 and target.is_file() and target.stat().st_size > 0


def run_short_regression(timeout: float) -> int:
    note('=== 5. 回帰: 短いタイトルの動画はバッチ名が変わらない ===')
    lock = acquire_gpu_lock()
    temp = Path(tempfile.mkdtemp(prefix='ppt-lab-short-'))
    note(f'GPU ロック: {lock}')
    note(f'作業フォルダ: {temp}')
    try:
        clip = temp / 'clip.mkv'
        if not cut_clip(clip):
            note(f'（元の動画が無いので省略: {SHORT_SOURCE}）')
            return 0
        note(f'切り出した動画: {clip}（{clip.stat().st_size / 1024 / 1024:.0f} MB）')
        data = temp / 'data'
        copy_database(PROD_DB, data / 'pptlab.sqlite3')
        store = Store(data)
        store.set_setting('useRamDisk', False)
        row = store.video(SHORT_VIDEO)
        if row is None:
            note(f'（本番 DB に動画が無いので省略: {SHORT_VIDEO}）')
            return 0
        title = str(row['title'])
        legacy = title    # 変更前のバッチ名（ダウンロードした動画の名前から作られていた）
        expected = jobs.batch_folder_name(title, source=str(row['source']),
                                          video_id=SHORT_VIDEO, root=BATCHES)
        note(f'タイトル: {title}（{len(title)} 文字）')
        note(f'既存のバッチ名: {legacy}')
        note(f'今回のバッチ名: {expected}')
        check(expected == legacy, '短いタイトルはバッチ名が変わらない（既存フォルダをそのまま使える）')

        manager = jobs.JobManager(store, data, TOOLS, RUNTIME)
        jobs.name_crop_dir = lambda: temp / 'name-crops'
        job_id = manager.start(SHORT_VIDEO, str(clip), save_video=False)
        started = time.time()
        last = ''
        while True:
            job = manager.get(job_id) or {}
            message = str(job.get('message') or '')
            if message != last:
                note(f'  {float(job.get("progress") or 0):5.1f}% {message}')
                last = message
            if job.get('status') in ('done', 'failed'):
                break
            if time.time() - started > timeout:
                note('NG: タイムアウト')
                return 1
            time.sleep(1)
        if job.get('status') != 'done':
            note(f'NG: 解析に失敗: {job.get("error") or job.get("message")}')
            return 1
        manifest = Path(str(job.get('manifest') or ''))
        batch = manifest.parent
        note(f'バッチ: {batch.name}（{len(str(batch))} 文字）')
        check(batch.name == legacy, '実際にできたバッチ名も変更前と同じ')
        data_json = json.loads(manifest.read_text(encoding='utf-8-sig'))
        matches = data_json.get('matches') or []
        check(len(matches) > 0, f'試合を検出した（{len(matches)} 試合）')
        complete = [item for item in matches if item.get('status') == 'complete']
        missing = [int(item.get('index') or 0) for item in complete
                   if not all(Path(str((item.get('simulator') or {}).get(key) or '')).is_file()
                              for key in ('p1', 'p2', 'combined'))]
        check(not missing and len(complete) > 0,
              f'短いタイトルでも simulator が書ける（{len(complete)} 試合）')
        longest = max(len(str(path)) for path in batch.rglob('*'))
        note(f'最長パス: {longest} 文字（上限 {jobs.MAX_PATH_CHARS}）')
        check(longest < jobs.MAX_PATH_CHARS, '短いタイトルでもパス長は上限未満')
        note(f'バッチの場所: {batch}')
        return 0
    finally:
        release_gpu_lock(lock)
        note(f'（作業フォルダは残しています: {temp}）')


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument('--real', nargs='?', const='all', default='',
                        choices=['', 'all', 'short'],
                        help='実エンジンで解析する（GPU）。short は回帰確認だけ')
    parser.add_argument('--skip-short', action='store_true',
                        help='--real のあとの回帰確認（短いタイトル）を省略する')
    parser.add_argument('--title', default=LONG_TITLE)
    parser.add_argument('--source', default=LONG_SOURCE)
    parser.add_argument('--video-id', default=LONG_VIDEO)
    parser.add_argument('--timeout', type=float, default=4 * 3600)
    args = parser.parse_args()

    try:
        test_name_rules()
        test_long_input_alias()
        test_existing_batches()
        title_lengths()
    except AssertionError as error:
        note(f'NG: {error}')
        return 1
    if not args.real:
        note('（実解析は --real を付けたときだけ実行します）')
        return 0
    if not PROD_DB.is_file():
        note(f'NG: 本番 DB が見つかりません: {PROD_DB}')
        return 1
    if args.real == 'short':
        return run_short_regression(args.timeout)
    result = run_real(args.title, args.source, args.video_id, args.timeout)
    if result == 0 and not args.skip_short:
        result = run_short_regression(args.timeout)
    return result


if __name__ == '__main__':
    sys.exit(main())
