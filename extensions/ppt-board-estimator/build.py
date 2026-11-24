"""拡張機能に必要な大きいファイル（ONNX Runtime とモデル）をこのフォルダへコピーする。
どちらも git には入れない（.gitignore）。Chrome / Brave の「パッケージ化されていない拡張機能を読み込む」で
このフォルダを選ぶ前に一度実行する。"""
import shutil
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
ORT = ROOT / 'tools' / 'video-recovery-browser' / 'vendor' / 'onnxruntime-web'
MODELS = ROOT / 'tools' / 'video-recovery-runtime' / 'models'

copies = {
    ORT / 'ort.webgpu.bundle.min.mjs': HERE / 'vendor' / 'ort.webgpu.bundle.min.mjs',
    ORT / 'ort-wasm-simd-threaded.asyncify.wasm': HERE / 'vendor' / 'ort-wasm-simd-threaded.asyncify.wasm',
    ORT / 'ort-wasm-simd-threaded.asyncify.mjs': HERE / 'vendor' / 'ort-wasm-simd-threaded.asyncify.mjs',
    MODELS / 'next_hold.onnx': HERE / 'models' / 'next_hold.onnx',
    MODELS / 'tetris.onnx': HERE / 'models' / 'tetris.onnx',
    MODELS / 'phase_reader_v2.onnx': HERE / 'models' / 'phase_reader_v2.onnx',
}
for src, dst in copies.items():
    dst.parent.mkdir(exist_ok=True)
    shutil.copyfile(src, dst)
    print(f'{dst.relative_to(HERE)}  {dst.stat().st_size:,} bytes')
