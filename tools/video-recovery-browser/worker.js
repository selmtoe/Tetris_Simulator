import {inspectVideo, BrowserVideoReader} from './video.js';
import * as ort from './vendor/onnxruntime-web/ort.webgpu.min.mjs';
let module, io, busy = false;
const report = message => postMessage(message);
const milliseconds = () => performance.now();
const counters = () => ({decodedFrames: 0, peakFrames: 0, seeks: 0, pixelReadMs: 0,
  board: {calls: 0, ms: 0}, queue: {calls: 0, ms: 0}, scene: {calls: 0, ms: 0}, ocr: {calls: 0, ms: 0}});

async function initialize(file, requestedProvider) {
  const started = milliseconds();
  const buildResponse = await fetch(new URL('./runtime/current.json', import.meta.url));
  if (!buildResponse.ok) throw new Error('ブラウザ版のビルド情報を読めません。');
  const build = await buildResponse.json();
  if (!/^recovery-[a-f0-9]{16}\.mjs$/.test(build.entry)) throw new Error('不正なビルド情報です。');
  const {default: createRecovery} = await import(new URL(`./runtime/${build.entry}`, import.meta.url).href);
  if (!globalThis.VideoDecoder) throw new Error('このブラウザは動画の直接読み取りに対応していません。');
  const metadata = await inspectVideo(file);
  let adapter = null, provider = requestedProvider, fallbackReason = null;
  if (provider !== 'wasm') {
    adapter = await navigator.gpu?.requestAdapter({powerPreference: 'high-performance'});
    if (!adapter && provider === 'webgpu') throw new Error('この環境ではブラウザのGPU処理を使用できません。');
    provider = adapter ? 'webgpu' : 'wasm';
  }
  ort.env.wasm.wasmPaths = new URL('./vendor/onnxruntime-web/', import.meta.url).href;
  // One CPU thread also works on ordinary static hosts without special
  // cross-origin headers. The engine itself runs in this dedicated worker.
  ort.env.wasm.numThreads = 1;
  // Use the same adapter that was checked, and report the device actually
  // used by ONNX Runtime rather than only a separate capability probe.
  if (adapter) ort.env.webgpu.adapter = adapter;
  // The build manifest maps each virtual path to its content-addressed file.
  const fileUrl = virtual => {
    const entry = build.files?.[virtual];
    if (!entry || !/^(models|config|ocr)\/[\w.-]+$/.test(entry.path)) throw new Error(`ビルド情報にファイルがありません: ${virtual}`);
    return new URL(`./${entry.path}`, import.meta.url).href;
  };
  const paths = ['/models/tetris.onnx', '/models/next_hold.onnx', '/models/scene-classifier.onnx'];
  const sessions = [];
  const createSessions = async () => {
    for (const name of paths) {
      sessions.push(await ort.InferenceSession.create(fileUrl(name),
        {executionProviders: [provider], graphOptimizationLevel: 'all'}));
    }
  };
  try { await createSessions(); }
  catch (error) {
    await Promise.allSettled(sessions.splice(0).map(session => session.release()));
    if (requestedProvider !== 'auto' || provider !== 'webgpu') throw error;
    fallbackReason = String(error.message || error);
    provider = 'wasm'; adapter = null;
    report({type: 'log', text: 'GPUの初期化に失敗したため、CPUで処理します。'});
    await createSessions();
  }
  const adapterInfo = provider === 'webgpu' ? (await ort.env.webgpu.device).adapterInfo || adapter?.info : null;
  module = await createRecovery({print: text => report({type: 'log', text}),
    printErr: text => report({type: 'log', text})});
  for (const directory of ['/config', '/models', '/output']) module.FS.mkdirTree(directory);
  for (const path of ['/config/tetris_recover.ini', '/models/accurate-fallback-ranker.trnn', ...paths]) {
    const response = await fetch(fileUrl(path));
    if (!response.ok) throw new Error(`必要なファイルを読めません: ${path}`);
    module.FS.writeFile(path, new Uint8Array(await response.arrayBuffer()));
  }
  io = {metadata, sessions, readers: new Map(), nextId: 1, stats: counters(),
    async recognizeName(values, width) {
      const started = milliseconds();
      if (!this.ocrSession) {
        const response = await fetch(fileUrl('/ocr/ppocrv6_dict.txt'));
        if (!response.ok) throw new Error('選手名の文字一覧を読めません。');
        const lines = (await response.text()).split('\n');
        if (lines.at(-1) === '') lines.pop();
        this.characters = ['blank', ...lines.map(s => s.endsWith('\r') ? s.slice(0, -1) : s), ' '];
        this.ocrSession = await ort.InferenceSession.create(fileUrl('/ocr/PP-OCRv6_rec_small.onnx'),
          {executionProviders: ['wasm'], graphOptimizationLevel: 'all'});
      }
      const input = new ort.Tensor('float32', values, [1, 3, 48, width]); let output;
      try {
        output = await this.ocrSession.run({[this.ocrSession.inputNames[0]]: input});
        const tensor = output[this.ocrSession.outputNames[0]], [batch, steps, classes] = tensor.dims;
        if (batch !== 1 || steps < 1 || classes !== this.characters.length) throw new Error('選手名の認識結果の形が不正です。');
        let previous = -1, text = '', confidence = 0, emitted = 0;
        for (let step = 0; step < steps; step++) {
          const base = step * classes; let winner = 0;
          for (let c = 1; c < classes; c++) if (tensor.data[base + c] > tensor.data[base + winner]) winner = c;
          const duplicate = winner === previous; previous = winner;
          if (winner === 0 || duplicate) continue;
          text += this.characters[winner]; confidence += tensor.data[base + winner]; emitted++;
        }
        text = text.replace(/^[\t\n\v\f\r ]+|[\t\n\v\f\r ]+$/g, '');
        if (!text || !Number.isFinite(confidence)) throw new Error('選手名を読み取れませんでした。');
        return {text, confidence: emitted ? confidence / emitted : 0};
      } finally {
        input.dispose(); if (output) Object.values(output).forEach(t => t.dispose());
        this.stats.ocr.calls++; this.stats.ocr.ms += milliseconds() - started;
      }
    },
    async open() {
      const id = this.nextId++;
      this.readers.set(id, new BrowserVideoReader(this.metadata, this.stats)); return id;
    },
    async infer(kind, pointer, count, destination) {
      const dimensions = kind === 0 ? [count, 3, 32, 32] : kind === 1 ? [count, 3, 48, 48] : [count, 1, 90, 160];
      const size = dimensions.reduce((a, b) => a * b, 1);
      const input = new ort.Tensor('float32', module.HEAPF32.slice(pointer / 4, pointer / 4 + size), dimensions);
      const session = this.sessions[kind], started = milliseconds();
      let output;
      try {
        output = await session.run({[session.inputNames[0]]: input});
        let offset = destination / 4;
        // Board: logits; queue: piece logits + unclear logit (as the native
        // decoder reads outputs 0 and 1); scene: logits [batch, classes].
        const names = session.outputNames.slice(0, kind === 1 ? 2 : 1);
        if (kind === 2) this.sceneClasses = output[names[0]].dims[1];
        for (const name of names) {
          const values = output[name].data;
          if (values.some(value => !Number.isFinite(value))) throw new Error('認識結果に不正な数値があります。');
          module.HEAPF32.set(values, offset); offset += values.length;
        }
      } finally {
        input.dispose(); if (output) Object.values(output).forEach(tensor => tensor.dispose());
      }
      const stat = this.stats[['board', 'queue', 'scene'][kind]]; stat.calls++; stat.ms += milliseconds() - started;
    }};
  module.browserIO = io;
  const name = file.name.replace(/[\/\\]/g, '_');
  if (!module.ccall('br_init', 'number', ['string'], [name])) throw new Error(module.UTF8ToString(module._br_error()));
  io.regions = module._malloc(32 * 4 * 4);
  io.regionCount = module._br_regions(metadata.width, metadata.height, io.regions, 32);
  if (io.regionCount < 1) throw new Error('画像を読み取る範囲を設定できません。');
  const capabilities = {provider, requestedProvider, fallbackReason, adapter: adapterInfo ? {
    vendor: adapterInfo.vendor, architecture: adapterInfo.architecture, device: adapterInfo.device,
    description: adapterInfo.description} : null, userAgent: navigator.userAgent,
    hardwareConcurrency: navigator.hardwareConcurrency, crossOriginIsolated,
    codec: metadata.codec, width: metadata.width, height: metadata.height,
    duration: metadata.duration, fps: metadata.fps, frameCount: metadata.frameCount,
    bootMs: milliseconds() - started, sourceBytes: file.size, sourceName: file.name,
    buildVersion: build.version, wasmSha256: build.wasm_sha256,
    playerNameRecognition: 'paddleocr-pp-ocrv6-onnx-cpu', openingGuard: 'shared-native-policy'};
  report({type: 'ready', capabilities});
  return {name, capabilities};
}

async function detect() {
  const started = milliseconds(), reader = new BrowserVideoReader(io.metadata, io.stats);
  const batch = 32, values = 160 * 90;
  const maxClasses = 16, input = module._malloc(batch * values * 4), output = module._malloc(batch * maxClasses * 4);
  let source = 0, sourceCapacity = 0, pending = 0, count = 0, nextIndex = 0;
  const indices = [];
  module._br_scene_reset();
  const flush = async () => {
    if (!pending) return;
    await io.infer(2, input, pending, output);
    const classes = io.sceneClasses;
    if (!(classes <= maxClasses)) throw new Error(`場面の認識結果の形が不正です (${classes})。`);
    for (let i = 0; i < pending; i++) {
      if (!module._br_scene_frame(output + i * classes * 4, indices[i], classes)) throw new Error(`場面の認識結果の形が不正です (${classes})。`);
    }
    pending = 0; indices.length = 0;
  };
  try {
    for (let frame; (frame = await reader.next());) {
      // Preserve the decoder's original luma plane, avoiding a colour
      // conversion that would change the native scene model's input.
      if (!['NV12', 'I420', 'I420A'].includes(frame.format)) {
        throw new Error(`明るさをそのまま取得できない形式です (${frame.format})。区間の自動検出を中止しました。`);
      }
      const size = frame.allocationSize();
      if (size > sourceCapacity) { if (source) module._free(source); source = module._malloc(size); sourceCapacity = size; }
      const bytes = new Uint8Array(size), layout = await frame.copyTo(bytes);
      module.HEAPU8.set(bytes, source);
      module._br_luma(source + layout[0].offset, layout[0].stride, io.metadata.width, io.metadata.height,
        frame.colorSpace.fullRange ? 1 : 0, input + pending * values * 4);
      const index = Math.max(nextIndex, Math.round(reader.currentTimestamp100ns * io.metadata.fps / 1e7));
      indices.push(index); nextIndex = index + 1;
      pending++; count++; if (pending === batch) await flush();
      if (count % 256 === 0) report({type: 'progress', stage: '区間を検出', progress: count / io.metadata.frameCount * 100});
    }
    await flush();
    const matches = JSON.parse(module.UTF8ToString(module._br_scene_finish(io.metadata.fps, 0.25)));
    return {matches, classifiedFrames: count, elapsedMs: milliseconds() - started};
  } finally { reader.close(); module._free(input); module._free(output); if (source) module._free(source); }
}

async function run(request) {
  const started = milliseconds(); const {name, capabilities} = await initialize(request.file, request.provider || 'auto');
  let detection = null, ranges = request.ranges;
  module._br_diagnostics(request.diagnostics ? 1 : 0);
  if (!ranges) {
    detection = await detect();
    // The start (GO exit / first queue move / empty-opening guard) is chosen
    // in C++ by the Windows batch policy; pass the scene boundaries as found.
    ranges = detection.matches;
    report({type: 'detection', detection});
  }
  if (request.detectOnly) ranges = [];
  const results = [], failures = [];
  for (const [index, range] of ranges.entries()) {
    const start = range.start_seconds, end = range.end_seconds;
    const matchStarted = milliseconds();
    let timer = null;
    try {
      if (!Number.isFinite(start) || !Number.isFinite(end) || start < 0 || end <= start || end > io.metadata.duration + 0.1) {
        throw new Error('解析区間が動画の範囲外です。');
      }
      report({type: 'progress', stage: `試合 ${index + 1}/${ranges.length}`, progress: 0});
      timer = setInterval(() => report({type: 'progress', stage: `試合 ${index + 1}/${ranges.length}`,
        progress: module._br_progress(), detail: module.UTF8ToString(module._br_message())}), 500);
      // Frames of the scene scan, as the Windows batch receives them. A range
      // given by hand (seconds only) has no GO run and starts where given.
      const fps = io.metadata.fps;
      const startFrame = range.start_frame ?? Math.round(start * fps), endFrame = range.end_frame ?? Math.round(end * fps);
      module._br_range_context(fps, startFrame, endFrame, range.go_first_frame ?? -1, range.go_last_frame ?? -1);
      const ok = await module.ccall('br_analyze', 'number', ['string'], [name], {async: true});
      if (!ok) throw new Error(module.UTF8ToString(module._br_error()));
      const autosave = JSON.parse(module.FS.readFile('/output/autosave.json', {encoding: 'utf8'}));
      autosave.source.bytes = request.file.size;
      module.FS.writeFile('/output/autosave.json', JSON.stringify(autosave));
      const files = {};
      for (const file of module.FS.readdir('/output')) {
        if (file === '.' || file === '..' || file.endsWith('.previous')) continue;
        const path = `/output/${file}`;
        // Windows shortcuts refer to the virtual WASM filesystem, which a
        // downloaded file cannot open. Keep only portable result artifacts.
        if (file.endsWith('.url')) { module.FS.unlink(path); continue; }
        if (module.FS.isFile(module.FS.stat(path).mode)) files[file] = module.FS.readFile(path, {encoding: 'utf8'});
      }
      const result = {index: index + 1, range, startDecision: JSON.parse(module.UTF8ToString(module._br_start_decision())), needsCorrection: ok === 2,
        elapsedMs: milliseconds() - matchStarted, autosave, files};
      results.push(result); report({type: 'match', result});
      for (const file of Object.keys(files)) module.FS.unlink(`/output/${file}`);
    } catch (error) {
      // One broken match must not stop the rest of the queue: record it and
      // go on. Close decoders the aborted analysis left open and drop its
      // partial output so the next match cannot pick it up.
      for (const reader of io.readers.values()) { try { reader.close(); } catch {} }
      io.readers.clear();
      try {
        for (const file of module.FS.readdir('/output')) {
          const path = `/output/${file}`;
          if (file !== '.' && file !== '..' && !file.endsWith('.previous') && module.FS.isFile(module.FS.stat(path).mode)) module.FS.unlink(path);
        }
      } catch {}
      const failure = {index: index + 1, range, error: String(error?.stack || error), elapsedMs: milliseconds() - matchStarted};
      failures.push(failure); report({type: 'match-failed', failure});
    } finally { clearInterval(timer); }
  }
  report({type: 'complete', report: {schema: 'tetris-browser-benchmark/v1', capabilities, detection,
    elapsedMs: milliseconds() - started, stats: io.stats, wasmMemoryBytes: module.HEAPU8.length,
    results, failures, qualityValidation: 'requires-user-review'}});
}

onmessage = async ({data}) => {
  if (busy) return; busy = true;
  try { await run(data); }
  catch (error) { report({type: 'error', error: String(error.stack || error)}); }
  finally {
    if (io) {
      for (const reader of io.readers.values()) reader.close(); io.readers.clear();
      for (const session of io.sessions) await session.release();
      if (io.ocrSession) await io.ocrSession.release();
    }
    busy = false;
  }
};
