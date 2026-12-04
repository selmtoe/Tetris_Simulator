import {createFile, DataStream} from './vendor/mp4box/mp4box.all.js';

export async function inspectVideo(file) {
  const mp4 = createFile(false);
  let info, failure;
  mp4.onReady = value => { info = value; };
  mp4.onError = value => { failure = new Error(String(value)); };
  let offset = 0;
  while (offset < file.size) {
    const buffer = await file.slice(offset, Math.min(offset + 1024 * 1024, file.size)).arrayBuffer();
    buffer.fileStart = offset;
    const next = mp4.appendBuffer(buffer);
    if (failure) throw failure;
    offset = Number.isFinite(next) && next > offset ? next : offset + buffer.byteLength;
    if (info && !info.isFragmented) break;
  }
  if (!info) throw new Error('動画の見出しを読めません。通常のMP4/MOVファイルを選んでください。');
  // Fragmented recordings carry their frame index in successive moof boxes.
  // Parse all those headers, while MP4Box skips the mdat video payloads.
  if (info.isFragmented) { mp4.flush(); info = mp4.getInfo(); }
  const track = info.videoTracks[0];
  if (!track) throw new Error('映像トラックがありません。');
  const box = mp4.getTrackById(track.id);
  const entry = box.mdia.minf.stbl.stsd.entries[0];
  let description;
  for (const name of ['avcC', 'hvcC', 'vpcC', 'av1C']) {
    if (!entry[name]) continue;
    const stream = new DataStream(undefined, 0, DataStream.BIG_ENDIAN);
    entry[name].write(stream);
    description = new Uint8Array(stream.buffer, 8);
    break;
  }
  const samples = mp4.getTrackSamplesInfo(track.id).map(sample => ({
    offset: sample.offset, size: sample.size, cts: sample.cts, dts: sample.dts,
    duration: sample.duration, key: sample.is_sync,
  }));
  if (!samples.length || samples.some(s => !Number.isSafeInteger(s.offset) || s.offset < 0 || s.offset + s.size > file.size)) {
    throw new Error('動画のフレーム一覧が不正です。');
  }
  const edit = box.edts?.elst?.entries?.find(e => e.media_time >= 0);
  const timeOffset = edit ? edit.media_time : 0;
  const config = {codec: track.codec, codedWidth: track.video.width,
    codedHeight: track.video.height, description, hardwareAcceleration: 'prefer-hardware'};
  if (!(await VideoDecoder.isConfigSupported(config)).supported) {
    throw new Error(`このブラウザは動画形式 ${track.codec} を読み取れません。`);
  }
  const duration = track.samples_duration / track.timescale;
  const timestamps = new Map(samples.map(s => [Math.round((s.cts - timeOffset) * 1e6 / track.timescale),
    Math.round((s.cts - timeOffset) * 1e7 / track.timescale)]));
  return {file, samples, config, timestamps, timescale: track.timescale, timeOffset,
    width: track.video.width, height: track.video.height, duration,
    fps: samples.length / duration, codec: track.codec, frameCount: samples.length};
}

// Only an index, a bounded compressed-byte cache and a small decoder queue
// are retained. The source file is never copied into WebAssembly memory.
export class BrowserVideoReader {
  constructor(metadata, counters) {
    this.m = metadata; this.counters = counters; this.frames = [];
    this.position = 0; this.current = null; this.closed = false;
    this.cacheStart = -1; this.cache = new Uint8Array(); this.generation = 0;
    this.resetDecoder();
  }
  resetDecoder() {
    const generation = ++this.generation;
    this.decoder = new VideoDecoder({output: frame => {
      if (this.closed || generation !== this.generation) { frame.close(); return; }
      this.produced++;
      this.frames.push(frame);
      this.counters.peakFrames = Math.max(this.counters.peakFrames, this.frames.length + 1);
      this.notify();
    }, error: error => { this.failure = error; this.notify(); }});
    this.decoder.configure(this.m.config);
    this.submitted = this.produced = 0; this.finished = false; this.failure = null;
  }
  notify() { this.waiter?.(); this.waiter = null; }
  async bytes(sample) {
    if (sample.offset < this.cacheStart || sample.offset + sample.size > this.cacheStart + this.cache.length) {
      this.cacheStart = sample.offset;
      this.cache = new Uint8Array(await this.m.file.slice(sample.offset,
        Math.min(this.m.file.size, sample.offset + Math.max(4 * 1024 * 1024, sample.size))).arrayBuffer());
    }
    return this.cache.subarray(sample.offset - this.cacheStart, sample.offset - this.cacheStart + sample.size);
  }
  async pump() {
    if (this.pumping || this.finished || this.closed) return;
    this.pumping = true;
    try {
      while (!this.closed && this.position < this.m.samples.length &&
          this.submitted - this.produced + this.frames.length < 24) {
        const s = this.m.samples[this.position++];
        const data = await this.bytes(s);
        if (this.closed) return;
        this.decoder.decode(new EncodedVideoChunk({type: s.key ? 'key' : 'delta', data,
          timestamp: Math.round((s.cts - this.m.timeOffset) * 1e6 / this.m.timescale),
          duration: Math.round(s.duration * 1e6 / this.m.timescale)}));
        this.submitted++;
      }
      if (!this.closed && this.position === this.m.samples.length && !this.flushing) {
        this.flushing = true;
        await this.decoder.flush(); this.finished = true;
      }
    } catch (error) { this.failure = error; }
    finally { this.pumping = false; if (this.failure || this.finished || this.frames.length) this.notify(); }
  }
  async next() {
    this.current?.close(); this.current = null;
    for (;;) {
      if (this.failure) throw this.failure;
      if (this.closed) throw new Error('Decoder closed');
      if (this.frames.length) {
        const frame = this.frames.shift();
        void this.pump();
        // Native seek also returns frames from the preceding keyframe. The
        // shared analyzer selects its requested timestamps and its queue
        // cadence must count these earlier delivered frames.
        this.current = frame;
        this.currentTimestamp100ns = this.m.timestamps.get(frame.timestamp) ?? frame.timestamp * 10;
        this.counters.decodedFrames++; return frame;
      }
      if (this.finished) return null;
      const ready = new Promise(resolve => { this.waiter = resolve; });
      void this.pump(); await ready;
    }
  }
  async seek(time) {
    // C++ calls seek only between reads. Wait for outstanding file I/O before
    // changing decoder generations so stale chunks cannot enter a new reader.
    while (this.pumping) await new Promise(resolve => setTimeout(resolve, 0));
    this.decoder.close(); this.current?.close(); this.current = null;
    this.frames.forEach(frame => frame.close()); this.frames = [];
    let target = 0;
    for (let i = 0; i < this.m.samples.length; i++) {
      const s = this.m.samples[i];
      if ((s.cts - this.m.timeOffset) / this.m.timescale > time) break;
      if (s.key) target = i;
    }
    this.position = target; this.seekTime = time; this.flushing = false;
    this.resetDecoder(); this.counters.seeks++;
  }
  async pixels(pointer, bytes, module) {
    const frame = this.current;
    if (!frame || frame.displayWidth !== this.m.width || frame.displayHeight !== this.m.height) {
      throw new Error('途中で映像サイズが変わりました。解析を中止します。');
    }
    const started = performance.now();
    // Copy into a JS-owned buffer: an asynchronous operation must not retain
    // a view into a WebAssembly heap that could grow.
    if (!['NV12', 'I420', 'I420A'].includes(frame.format)) throw new Error(`未検証の画素形式です: ${frame.format}`);
    const size = frame.allocationSize();
    if (!this.pixelBuffer || this.pixelBuffer.length < size) this.pixelBuffer = new Uint8Array(size);
    const layout = await frame.copyTo(this.pixelBuffer);
    if (!ioPlaneBuffer.has(module) || ioPlaneBuffer.get(module).capacity < size) {
      const old = ioPlaneBuffer.get(module); if (old) module._free(old.pointer);
      ioPlaneBuffer.set(module, {pointer: module._malloc(size), capacity: size});
    }
    const base = ioPlaneBuffer.get(module).pointer;
    module.HEAPU8.set(this.pixelBuffer, base);
    const uv = frame.format === 'NV12';
    module._br_yuv(base + layout[0].offset, base + layout[1].offset,
      uv ? base + layout[1].offset + 1 : base + layout[2].offset,
      layout[0].stride, layout[1].stride, uv ? layout[1].stride : layout[2].stride,
      uv ? 1 : 0, this.m.width, this.m.height, frame.colorSpace.matrix === 'bt709' ? 1 : 0,
      frame.colorSpace.fullRange ? 1 : 0, pointer, module.browserIO.regions, module.browserIO.regionCount,
      this.legacyMfColor && !this.m.codec.startsWith('av01') ? 1 : 0);
    this.counters.pixelReadMs += performance.now() - started;
  }
  close() {
    this.closed = true; this.generation++; this.current?.close(); this.current = null;
    this.frames.forEach(frame => frame.close()); this.frames = [];
    if (this.decoder.state !== 'closed') this.decoder.close(); this.notify();
  }
}
const ioPlaneBuffer = new WeakMap();
