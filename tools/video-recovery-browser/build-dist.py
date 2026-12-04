"""ブラウザ版の解析ページを、静的サーバーに置くだけで動く形に組み立てる。

    py -3.11 tools/video-recovery-browser/build-dist.py               # dist/video-analysis に組み立てる
    py -3.11 tools/video-recovery-browser/build-dist.py --out <フォルダー>

先に tools/video-recovery-source/build-browser.py でエンジン（runtime/・vendor/・models/ など）を作っておく。
- 実際に読み込むファイルだけを入れる（vendor の未使用ファイル・前のビルドは入れない）。
- モデル・wasm・vendor はコピーする。出力先に同じ名前のファイルがあれば上書きしない
  （中身が同じなら何もしない。違えば止める: 中身が変わったファイルは別名にするのがビルドの約束）。
  出力先にある前のビルドのファイルも消さない（古いページを開いたままの人が読めるように）。
- ページのコード（index.html・*.js・style.css・runtime/current.json）は今のものにする。
- 配信には HTTPS が要る（ローカル確認は localhost でよい）。.mjs は JavaScript、.wasm は
  application/wasm として配信されること（GitHub Pages などはそのままでよい）。
"""
import argparse
import hashlib
import json
import re
import shutil
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
PAGE = ('index.html', 'app.js', 'style.css', 'viewer.js', 'worker.js', 'video.js')
VENDOR = ('vendor/mp4box/mp4box.all.js', 'vendor/mp4box/LICENSE', 'vendor/mp4box/version.json',
          'vendor/onnxruntime-web/ort.webgpu.min.mjs',
          'vendor/onnxruntime-web/ort-wasm-simd-threaded.asyncify.mjs',
          'vendor/onnxruntime-web/ort-wasm-simd-threaded.asyncify.wasm',
          'vendor/onnxruntime-web/version.json')


def keep_copy(source: Path, target: Path) -> bool:
    if target.exists():
        if target.read_bytes() != source.read_bytes():
            raise SystemExit(f'{target} が既にあり、中身が違います（上書きしません）。')
        return False
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)
    return True


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--out', type=Path, default=ROOT / 'dist/video-analysis')
    args = parser.parse_args()
    out = args.out.resolve()
    manifest = HERE / 'runtime/current.json'
    if not manifest.is_file():
        print('エンジンがありません。先に py -3.11 tools/video-recovery-source/build-browser.py を実行してください。')
        return 1
    build = json.loads(manifest.read_text(encoding='utf-8'))
    entry = str(build.get('entry') or '')
    if not re.fullmatch(r'recovery-[a-f0-9]{16}\.mjs', entry):
        raise SystemExit(f'不正なビルド情報です: {manifest}')
    assets = [f'runtime/{entry}', f'runtime/{entry[:-4]}.wasm', *VENDOR,
              *[str(item['path']) for item in (build.get('files') or {}).values()]]
    missing = [name for name in [*PAGE, *assets] if not (HERE / name).is_file()]
    if missing:
        raise SystemExit('ファイルが足りません: ' + ', '.join(missing))
    copied = sum(keep_copy(HERE / name, out / name) for name in assets)
    for name in (*PAGE, 'runtime/current.json'):
        (out / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(HERE / name, out / name)
    # app.js・style.css の URL に中身のハッシュを付ける（古いキャッシュを使わせない）
    index = out / 'index.html'
    html = index.read_text(encoding='utf-8')
    for name in ('app.js', 'style.css'):
        digest = hashlib.sha256((out / name).read_bytes()).hexdigest()[:12]
        html = html.replace(f'"{name}"', f'"{name}?v={digest}"', 1)
    index.write_text(html, encoding='utf-8')
    (out / '.nojekyll').write_text('', encoding='utf-8')
    files = [path for path in out.rglob('*') if path.is_file()]
    size = sum(path.stat().st_size for path in files)
    print(f'build {build.get("version")}: {copied} 個のファイルを新しくコピー / '
          f'{len(files)} files, {size / 1024 / 1024:.1f} MB -> {out}')
    return 0


if __name__ == '__main__':
    sys.exit(main())
