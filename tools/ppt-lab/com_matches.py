"""COM1 vs COM2（CPU 同士）の試合を、解析結果から「無かったこと」にする。

配信の冒頭によく映るデモ（COM1 vs COM2）は対戦の記録ではないので、試合数にも数えない。
残った試合は 1 から番号を振り直す（2 試合目だった試合が 1 試合目になる）。

試合番号は次の場所で使われているので、すべて同じ対応表で付け替える。
- 配信フォルダの batch-results.json / winner-detection.json / quality-warnings.json /
  name-fingerprints.json（試合の一覧。index / match の番号）
- match_NNN フォルダの名前と、その中のファイルが持つ自分のパス、simulator-links.html
- PPT Lab の名前画像キャッシュ（%LOCALAPPDATA%\\PPTLab\\cache\\<動画ID>\\match_NNN_p1.png など）
analysis-cache.v1.json（解析のやり直しを省くための記録）は古い番号を前提にするので外す。

消したもの・書き換える前のファイルは backup に残す（元に戻せるように）。

    py -3.11 com_matches.py            # 全配信を調べて、消す試合を表示するだけ
    py -3.11 com_matches.py --apply    # 実際に消して番号を振り直す
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import shutil
import sqlite3
from pathlib import Path

INDEX_FILES = ('batch-results.json', 'winner-detection.json', 'quality-warnings.json',
               'name-fingerprints.json')
TEXT_FILES = ('simulator-links.html',)
STALE_FILES = ('analysis-cache.v1.json',)
TEXT_SUFFIXES = {'.json', '.html', '.url', '.txt'}
MATCH_DIR = re.compile(r'match_(\d{3})(?=[\\/])')
CACHE_IMAGE = re.compile(r'^match_(\d{3})_(.+)$')


def is_cpu(name) -> bool:
    return bool(re.fullmatch(r'COM\s*[12]', str(name or '').strip().upper()))


def ocr_cpu_matches(manifest: Path) -> list[int]:
    """読み取った名前が両方 COM の試合番号（解析直後に使う。名前確認の前）。"""
    data = json.loads(Path(manifest).read_text(encoding='utf-8-sig'))
    found = []
    for entry in data.get('matches') or []:
        names = entry.get('player_names') or {}
        texts = [((names.get(side) or {}).get('text') if isinstance(names.get(side), dict) else names.get(side))
                 for side in ('p1', 'p2')]
        if all(is_cpu(text) for text in texts):
            found.append(int(entry.get('index') or 0))
    return [index for index in found if index > 0]


def _remap_lists(value, drop: set[int], mapping: dict[int, int]):
    """試合の一覧（index か match を持つ dict の並び）から drop を外し、番号を付け替える。"""
    if isinstance(value, dict):
        return {key: _remap_lists(item, drop, mapping) for key, item in value.items()}
    if isinstance(value, list):
        keyed = value and all(isinstance(item, dict) and (isinstance(item.get('index'), int)
                                                          or isinstance(item.get('match'), int))
                              for item in value)
        if not keyed:
            return [_remap_lists(item, drop, mapping) for item in value]
        result = []
        for item in value:
            key = 'index' if isinstance(item.get('index'), int) else 'match'
            old = item[key]
            if old in drop:
                continue
            item = _remap_lists(item, drop, mapping)
            item[key] = mapping.get(old, old)
            result.append(item)
        return result
    return value


def _rewrite_paths(text: str, mapping: dict[int, int]) -> str:
    return MATCH_DIR.sub(lambda m: 'match_%03d' % mapping.get(int(m.group(1)), int(m.group(1))), text)


def prune(manifest: Path, drop: list[int], backup: Path, cache_dirs: list[Path] = ()) -> dict[int, int]:
    """drop の試合を外して番号を振り直す。戻り値は {古い番号: 新しい番号}。"""
    manifest = Path(manifest)
    base = manifest.parent
    data = json.loads(manifest.read_text(encoding='utf-8-sig'))
    drop = {int(index) for index in drop}
    olds = sorted(int(entry['index']) for entry in data.get('matches') or [])
    if not drop or not drop & set(olds):
        return {}
    kept = [index for index in olds if index not in drop]
    mapping = {old: new for new, old in enumerate(kept, start=1)}
    backup.mkdir(parents=True, exist_ok=True)

    # 1. 書き換える前のファイルを残す
    for name in INDEX_FILES + TEXT_FILES + STALE_FILES:
        if (base / name).is_file():
            shutil.copy2(base / name, backup / name)
    # 2. 一覧ファイルの番号とパスを付け替える
    for name in INDEX_FILES:
        path = base / name
        if not path.is_file():
            continue
        value = _remap_lists(json.loads(path.read_text(encoding='utf-8-sig')), drop, mapping)
        if name == 'batch-results.json':
            matches = value.get('matches') or []
            value['succeeded'] = sum(1 for item in matches if item.get('status') == 'complete')
            value['needs_correction'] = sum(1 for item in matches if item.get('status') == 'needs_correction')
            value['failed'] = sum(1 for item in matches if item.get('status') == 'failed')
        text = _rewrite_paths(json.dumps(value, ensure_ascii=False, indent=2), mapping)
        path.write_text(text, encoding='utf-8')
    for name in TEXT_FILES:
        path = base / name
        if path.is_file():
            path.write_text(_rewrite_paths(path.read_text(encoding='utf-8', errors='surrogateescape'), mapping),
                            encoding='utf-8', errors='surrogateescape')
    for name in STALE_FILES:
        (base / name).unlink(missing_ok=True)
    # 3. 消す試合のフォルダは backup へ移し、残りを番号の小さい順に付け替える
    for index in sorted(drop):
        folder = base / ('match_%03d' % index)
        if folder.is_dir():
            shutil.move(str(folder), str(backup / folder.name))
    for old in kept:
        new = mapping[old]
        folder = base / ('match_%03d' % old)
        if not folder.is_dir():
            continue
        if new != old:
            target = base / ('match_%03d' % new)
            if target.exists():
                raise RuntimeError(f'付け替え先が既にあります: {target}')
            folder.rename(target)
            folder = target
        for file in folder.rglob('*'):
            if file.is_file() and file.suffix.lower() in TEXT_SUFFIXES:
                original = file.read_text(encoding='utf-8', errors='surrogateescape')
                updated = _rewrite_paths(original, mapping)
                if updated != original:
                    file.write_text(updated, encoding='utf-8', errors='surrogateescape')
    # 4. PPT Lab の名前画像キャッシュ
    for cache in cache_dirs:
        if not Path(cache).is_dir():
            continue
        images = sorted((int(m.group(1)), m.group(2), item) for item in Path(cache).iterdir()
                        if (m := CACHE_IMAGE.match(item.name)))
        for old, rest, item in images:
            if old in drop:
                (backup / 'cache').mkdir(exist_ok=True)
                shutil.move(str(item), str(backup / 'cache' / item.name))
        for old, rest, item in images:
            if old in drop or mapping.get(old, old) == old or not item.exists():
                continue
            item.rename(item.with_name('match_%03d_%s' % (mapping[old], rest)))
    (backup / 'mapping.json').write_text(json.dumps({str(k): v for k, v in mapping.items()}, indent=1),
                                         encoding='utf-8')
    return mapping


def remap_store(db_path: Path, data_dir: Path, video: dict, drop: set[int], mapping: dict[int, int]) -> None:
    """PPT Lab の DB（試合数・テト譜の試合番号）と analysis-exceptions.json を付け替える。"""
    with sqlite3.connect(db_path) as db:
        db.execute('UPDATE videos SET match_count=? WHERE id=?', (len(mapping), video['id']))
        for identifier, raw in db.execute('SELECT id, data FROM tetofu').fetchall():
            try:
                extra = json.loads(raw or '{}')
            except ValueError:
                continue
            if not isinstance(extra, dict) or extra.get('videoId') != video['id']:
                continue
            old = int(extra.get('matchIndex') or 0)
            if old in drop:
                extra['matchIndex'] = 0          # CPU 同士の試合から保存したものは、試合との結び付きだけ外す
            elif old in mapping:
                extra['matchIndex'] = mapping[old]
            db.execute('UPDATE tetofu SET data=? WHERE id=?', (json.dumps(extra, ensure_ascii=False), identifier))
    exceptions = data_dir / 'analysis-exceptions.json'
    if exceptions.is_file():
        table = json.loads(exceptions.read_text(encoding='utf-8-sig'))
        youtube = re.search(r'([\w-]{11})$', str(video.get('source') or ''))
        changed = False
        for key, indices in table.items():
            if youtube and youtube.group(1) in key:
                table[key] = [mapping[index] for index in indices if index in mapping]
                changed = True
        if changed:
            exceptions.write_text(json.dumps(table, ensure_ascii=False, indent=1), encoding='utf-8')


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--apply', action='store_true')
    args = parser.parse_args()
    data_dir = Path(os.environ.get('LOCALAPPDATA') or Path.home()) / 'PPTLab'
    db_path = data_dir / 'pptlab.sqlite3'
    stamp = dt.datetime.now().strftime('%Y%m%d-%H%M%S')
    with sqlite3.connect(db_path) as db:
        db.row_factory = sqlite3.Row
        videos = [dict(row) for row in db.execute('SELECT id, title, source, manifest FROM videos')]
    total = 0
    for video in videos:
        manifest = Path(video['manifest'] or '')
        if not manifest.is_file():
            continue
        drop = ocr_cpu_matches(manifest)
        if not drop:
            continue
        total += len(drop)
        print(f"{video['id']} {str(video['source'])[-11:]} 消す試合 {drop}")
        if args.apply:
            backup = data_dir / 'backups' / f'com-matches-{stamp}' / video['id']
            mapping = prune(manifest, drop, backup, [data_dir / 'cache' / video['id']])
            remap_store(db_path, data_dir, video, set(drop), mapping)
            print(f'  → 残り {len(mapping)} 試合（backup: {backup}）')
    print(f'合計 {total} 試合' + ('を消しました' if args.apply else '（--apply で実行）'))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
