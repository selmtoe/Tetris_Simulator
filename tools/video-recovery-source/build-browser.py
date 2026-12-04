"""Build the current shared C++ analyzer, pinned local web dependencies and models."""
from pathlib import Path
import hashlib, json, os, re, shutil, subprocess, tarfile, urllib.request, io

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'tools/video-recovery-source'
WEB = ROOT / 'tools/video-recovery-browser'
BUILD = WEB / 'runtime'

def vendor(package, version, mappings):
    target = WEB / 'vendor' / package
    if (target / 'version.json').exists():
        manifest = json.loads((target / 'version.json').read_text())
        assert manifest['version'] == version
        required = 'mp4box.all.js' if package == 'mp4box' else 'ort.webgpu.min.js'
        if required in manifest['files'] and all((target / name).is_file() and
            hashlib.sha256((target / name).read_bytes()).hexdigest() == digest
            for name, digest in manifest['files'].items()): return
    url = f'https://registry.npmjs.org/{package}/-/{package}-{version}.tgz'
    data = urllib.request.urlopen(url, timeout=90).read()
    archive = tarfile.open(fileobj=io.BytesIO(data), mode='r:gz')
    target.mkdir(parents=True, exist_ok=True)
    hashes = {}
    for member in archive.getmembers():
        short = member.name.removeprefix('package/')
        if not member.isfile(): continue
        if short in mappings or (package == 'mp4box' and short.startswith('dist/') and short.endswith(('.mjs', '.js'))) or (package == 'onnxruntime-web' and short.startswith('dist/') and
           (short.endswith('.wasm') or short.endswith('.mjs') or short == 'dist/ort.webgpu.min.js')):
            dest = target / Path(short).name
            dest.write_bytes(archive.extractfile(member).read())
            hashes[dest.name] = hashlib.sha256(dest.read_bytes()).hexdigest()
    (target / 'version.json').write_text(json.dumps({'package': package, 'version': version, 'url': url,
        'archive_sha256': hashlib.sha256(data).hexdigest(), 'files': hashes}, indent=2))

def main():
    BUILD.mkdir(parents=True, exist_ok=True)
    scene = (SOURCE / 'src/scene_detector.cpp').read_text(encoding='utf-8')
    # The boundary rules (Prediction, findCeremonies, assembleMatches) live in
    # the header-only scene_boundaries.hpp shared with the native scanner; only
    # the logits -> Prediction step is still private to scene_detector.cpp.
    constants = scene[scene.index('constexpr std::size_t ClassCount'):scene.index('constexpr std::size_t MinClassCount')]
    rules = scene[scene.index('Prediction classify('):scene.index('std::int64_t fileStamp')]
    (BUILD / 'scene_rules.inc').write_text('using tr::SceneMatchRange;\nusing namespace tr::scene_detail;\n' +
                                           constants + rules, encoding='utf-8')
    ocr = (SOURCE / 'src/player_name_ocr.cpp').read_text(encoding='utf-8')
    geometry = ocr[ocr.index('PixelRegion mapNameRegion'):ocr.index('void trim(std::string& value);')]
    pixels = ocr[ocr.index('            constexpr int InputHeight = 48;'):ocr.index('            const std::array<std::int64_t, 4> dimensions')]
    (BUILD / 'ocr_pixels.inc').write_text(geometry + '\nstd::vector<float> prepareNameInput(const Frame& frame, const PixelRegion& crop, int& width) {\n' + pixels + '\nwidth = inputWidth; return input;\n}\n', encoding='utf-8')
    # Per-match policy of the Windows batch (range_batch_main.cpp::analyzeRange):
    # start choice (GO exit, first queue move, override file), analysis,
    # opening-state check, empty-opening guard and the forced empty opening.
    # Only the monitor thread and the streaming wait are left out.
    batch = (SOURCE / 'range_batch_main.cpp').read_text(encoding='utf-8')
    def cut(text, begin, end, start=0):
        b = text.index(begin, start)
        return text[b:text.index(end, b)]
    types = cut(batch, 'struct DetectedRange {', 'struct CompletedRange {')
    policy = cut(batch, 'enum class MatchStartMode {', 'std::string jsonEscape(')
    body = cut(batch, 'CompletedRange analyzeRange(', '\n    CompletedRange result;')
    before = cut(body, '    if (startMode != MatchStartMode::Current && usableGoExit(range)) {',
                 '    tr::BatchLog() << "worker_match_start="')
    after = cut(body, '    if (success) {\n        decision.initialState = inspectOpeningState(',
                '    {\n        std::lock_guard<std::mutex> lock(monitorMutex);')
    runtime_header = (SOURCE / 'include/batch_runtime.hpp').read_text(encoding='utf-8')
    log = cut(runtime_header, 'class BatchLog : public std::ostringstream {', 'inline int batchSetting(')
    wrapper = ('\nbool browserAnalyzeRange(tr::VideoRangeAnalyzer& analyzer, DetectedRange& range, '
               'StartDecision& decision, const tr::Settings& settings, tr::Status& status, '
               'tr::RecoveryOutput& recovery, std::string& rangeError) {\n'
               '    std::string configuredStartMode;\n'
               '    const MatchStartMode startMode = matchStartMode(configuredStartMode);\n'
               '    const bool useOpeningGuard = openingGuardEnabled();\n'
               '    std::atomic<int> progressGeneration{0};\n'
               '    decision = StartDecision{};\n    decision.mode = configuredStartMode;\n')
    middle = ('    decision.finalRule = decision.initialRule;\n'
              '    decision.initialStartSeconds = range.startSeconds;\n'
              '    decision.finalStartSeconds = range.startSeconds;\n'
              '    bool success = analyzer.analyze(range.startSeconds, range.endSeconds, status, recovery, rangeError);\n')
    assert 'decision.finalRule = decision.initialRule;' in before
    before = before[:before.index('    decision.finalRule = decision.initialRule;')]
    (BUILD / 'batch_log.inc').write_text('namespace tr {\n' + log + '}\n', encoding='utf-8')
    (BUILD / 'opening_guard.inc').write_text(
        types + policy + wrapper + before + middle + after +
        '    return success;\n}\n', encoding='utf-8')
    names = ['recovery.cpp', 'vision.cpp', 'tetris_engine.cpp', 'neural_ranker.cpp',
             'training_import.cpp', 'wasm_sha256.cpp', 'browser_runtime.cpp', 'browser_ocr.cpp']
    inputs = [SOURCE / 'src' / name for name in names] + sorted((SOURCE / 'include').glob('*.hpp'))
    inputs += sorted((SOURCE / 'src').glob('*.inc'))
    inputs += [SOURCE / 'src/scene_detector.cpp', Path(__file__).resolve()]
    inputs += [SOURCE / 'src/player_name_ocr.cpp', SOURCE / 'range_batch_main.cpp']
    hashes = {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in inputs}
    version = hashlib.sha256(json.dumps(hashes, sort_keys=True).encode()).hexdigest()[:16]
    entry = f'recovery-{version}.mjs'
    compiler = Path(os.environ.get('EMSDK', ROOT / '.tmp-emsdk')) / 'upstream/emscripten/em++.exe'
    command = [str(compiler), '-std=c++17', '-O3', '-DNDEBUG', '-DTR_BROWSER_FULL=1', '-DTR_BROWSER_PARITY_DIAGNOSTIC=1',
               '-DTR_GPU_FINAL_STATE_FAST_DEFAULT=1', '-DTR_GPU_ULTRA_DEFAULT=1',
               '-DTR_GPU_MAX_DEFAULT=1', '-DTR_GPU_FRONT_ANCHOR_DEFAULT=1',
               '-DTR_GPU_SAFE_SAMPLING_DEFAULT=1', '-DTR_QUEUE_OPTIMIZED_DEFAULT=1',
               '-DTR_PC_EFFECT_GUARD_DEFAULT=1', '-msimd128', '-fexceptions',
               '-I', str(SOURCE / 'include'), '-I', str(BUILD)]
    command += [str(SOURCE / 'src' / name) for name in names]
    command += ['-sMODULARIZE=1', '-sEXPORT_ES6=1', '-sENVIRONMENT=web,worker,node',
        '-sALLOW_MEMORY_GROWTH=1', '-sSTACK_SIZE=4194304', '-sMAXIMUM_MEMORY=2147483648',
        '-sASYNCIFY=1', '-sASYNCIFY_STACK_SIZE=2097152', '-sDISABLE_EXCEPTION_CATCHING=0',
        '-sEXPORTED_FUNCTIONS=["_malloc","_free"]',
        '-sEXPORTED_RUNTIME_METHODS=["FS","ccall","UTF8ToString","HEAPU8","HEAPF32","HEAPF64"]',
        '-o', str(BUILD / entry)]
    subprocess.run(command, check=True, cwd=ROOT)
    runtime = ROOT / 'tools/video-recovery-runtime'
    # Same model/config files the Windows regression runs hand to the engine
    # (frozen/golden/suites.json "runtime"); the ranker and OCR come from the
    # installed runtime. A file that changed gets a new content-addressed name,
    # so an earlier browser build's files are never overwritten.
    suites = json.loads((ROOT / 'frozen/golden/suites.json').read_text(encoding='utf-8-sig'))['runtime']
    sources = {'/models/tetris.onnx': ROOT / suites['board'],
               '/models/next_hold.onnx': ROOT / suites['next'],
               '/models/scene-classifier.onnx': ROOT / suites['scene'],
               '/models/accurate-fallback-ranker.trnn': runtime / 'models/accurate-fallback-ranker.trnn',
               '/config/tetris_recover.ini': ROOT / suites['ini'],
               '/ocr/PP-OCRv6_rec_small.onnx': runtime / 'ocr/PP-OCRv6_rec_small.onnx',
               '/ocr/ppocrv6_dict.txt': runtime / 'ocr/ppocrv6_dict.txt',
               '/ocr/LICENSE-RAPIDOCR-APACHE-2.0.txt': runtime / 'ocr/LICENSE-RAPIDOCR-APACHE-2.0.txt'}
    files = {}
    for virtual, source in sources.items():
        data = source.read_bytes(); digest = hashlib.sha256(data).hexdigest()
        folder = WEB / virtual.split('/')[1]; folder.mkdir(exist_ok=True)
        target = folder / source.name
        if target.exists() and hashlib.sha256(target.read_bytes()).hexdigest() != digest:
            target = folder / f'{source.stem}-{digest[:12]}{source.suffix}'
        if not target.exists():
            shutil.copy2(source, target)
        files[virtual] = {'path': target.relative_to(WEB).as_posix(), 'sha256': digest,
                          'source': source.relative_to(ROOT).as_posix()}
    vendor('onnxruntime-web', '1.27.0', ['LICENSE', 'ThirdPartyNotices.txt'])
    vendor('mp4box', '2.3.0', ['LICENSE', 'dist/mp4box.all.js'])
    manifest = {'version': version, 'entry': entry, 'source_sha256': hashes, 'files': files,
                'compiler': str(compiler), 'command': command,
                'wasm_sha256': hashlib.sha256((BUILD / entry.replace('.mjs', '.wasm')).read_bytes()).hexdigest()}
    (BUILD / f'build-{version}.json').write_text(json.dumps(manifest, indent=2), encoding='utf-8')
    pending = BUILD / 'current.pending.json'
    pending.write_text(json.dumps(manifest, indent=2), encoding='utf-8')
    os.replace(pending, BUILD / 'current.json')
    print('Browser build ready:', WEB)

if __name__ == '__main__': main()
