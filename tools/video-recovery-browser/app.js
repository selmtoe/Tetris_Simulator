import {addViewer} from './viewer.js';
const $ = id => document.getElementById(id);
let worker, timer, wakeLock, running = false, startedAt = 0, matchCount = 0, rangeCount = 0, sourceName = '';
const urls = [];
const duration = ms => `${(ms / 1000).toFixed(1)} 秒`;
const clock = ms => {
  const total = Math.max(0, Math.round(ms / 1000));
  return total >= 60 ? `${Math.floor(total / 60)}分${String(total % 60).padStart(2, '0')}秒` : `${total}秒`;
};
const megabytes = bytes => `${(bytes / 1024 / 1024).toFixed(1)} MB`;
const stem = () => sourceName.replace(/\.[^.]+$/, '').replace(/[^\w.-]+/g, '_').slice(0, 60) || 'video';
$('mode').onchange = () => { $('range').hidden = $('mode').value !== 'range'; };
$('file').onchange = () => {
  const file = $('file').files[0];
  $('file-info').hidden = !file;
  if (file) $('file-info').textContent = `${file.name}（${megabytes(file.size)}）`;
  if (file && !running) $('state').textContent = '「解析を始める」を押してください';
};

function download(parent, label, name, content) {
  const type = name.endsWith('.html') ? 'text/html;charset=utf-8' : 'application/json';
  const url = URL.createObjectURL(new Blob([typeof content === 'string' ? content : JSON.stringify(content, null, 2)], {type}));
  urls.push(url); const link = document.createElement('a'); link.textContent = label; link.href = url; link.download = name;
  link.className = 'download'; parent.append(link); return link;
}

// Worker errors arrive as a stack trace. Show the first line, a plain hint
// for the common causes, and keep the full text under "詳しい情報".
function showError(raw) {
  const text = String(raw || '原因が分かりませんでした');
  let first = text.split('\n')[0].replace(/^(Uncaught )?(Error|TypeError|RangeError): /, '');
  let help = '';
  if (/mp4box|inspectVideo/.test(text) && !/[぀-ヿ]/.test(first)) {
    // MP4Box parse failures carry only an internal name such as "ISOFile".
    first = '動画ファイルを読み取れませんでした（MP4 / MOV ではないか、ファイルが壊れています）';
    help = '録画アプリやカメラで保存した MP4 / MOV ファイルを選んでください。';
  } else if (/動画形式|見出し|映像トラック|フレーム一覧|画素形式|映像サイズ/.test(first)) help = '別の形式で保存し直した動画（H.264 の MP4 など）で試してください。';
  else if (/動画の直接読み取り|VideoDecoder/.test(first)) help = 'このブラウザは動画の読み取り機能（WebCodecs）に対応していません。新しい Chrome・Edge・Safari で開いてください。';
  else if (/memory|Memory|allocation|Aborted/.test(text)) help = '端末のメモリが足りなかった可能性があります。ほかのアプリを閉じるか、短い動画で試してください。';
  else if (/fetch|読めません|Failed to load|NetworkError/.test(text)) help = '解析に使うファイルを読み込めませんでした。通信を確かめて、ページを読み込み直してください。';
  else if (/範囲外/.test(first)) help = '開始・終了の秒数を、動画の長さの中に収めてください。';
  else if (!/[぀-ヿ]/.test(first)) help = '解析エンジンの内部で止まりました。「詳しい情報」を添えて知らせてもらえると調べられます。';
  $('error-text').textContent = `解析を中止しました: ${first}`;
  $('error-help').textContent = help;
  $('error-detail').textContent = text;
  $('error').hidden = false;
}

function finish() {
  running = false; clearInterval(timer); $('run').disabled = false; $('stop').hidden = true; $('file').disabled = false;
  document.body.classList.remove('running');
  wakeLock?.release().catch(() => {}); wakeLock = null; $('awake').textContent = '';
  if (window.completedMatches.length && !window.lastReport) {
    // Stopped or failed part-way: the finished matches can still be saved.
    download($('report'), `終わった ${window.completedMatches.length} 試合の結果をまとめて保存`, `${stem()}.partial-results.json`,
      {schema: 'tetris-browser-partial/v1', sourceName, results: window.completedMatches});
  }
}
async function keepAwake() {
  try { wakeLock = await navigator.wakeLock?.request('screen'); } catch { wakeLock = null; }
  $('awake').textContent = !running ? '' : wakeLock ? '画面を点けたままにしています。'
    : 'この端末では画面の消灯を止められません。解析中は画面を時々触ってください。';
}
function tick() {
  const elapsed = performance.now() - startedAt;
  const counts = rangeCount ? ` · ${matchCount} / ${rangeCount} 試合` : '';
  $('elapsed').textContent = `経過 ${clock(elapsed)}${counts}`;
}

async function start(request) {
  if (running) return;
  const file = request?.file || $('file').files[0];
  if (!file) { $('state').textContent = '先に動画ファイルを選んでください'; $('file').focus(); return; }
  running = true; worker?.terminate(); urls.splice(0).forEach(URL.revokeObjectURL);
  sourceName = file.name; matchCount = 0; rangeCount = 0;
  $('log').textContent = ''; $('results').replaceChildren(); $('report').replaceChildren(); $('capabilities').textContent = '';
  $('error').hidden = true; $('results-panel').hidden = true;
  window.lastReport = null; window.lastError = null; window.completedMatches = []; window.failedMatches = [];
  $('run').disabled = true; $('stop').hidden = false; $('file').disabled = true; document.body.classList.add('running');
  $('state').textContent = '動画と解析エンジンを準備しています'; $('progress').value = 0; $('detail').textContent = '';
  $('status-panel').scrollIntoView({behavior: 'smooth', block: 'start'});
  startedAt = performance.now(); tick(); timer = setInterval(tick, 500);
  await keepAwake();
  worker = new Worker(new URL('./worker.js', import.meta.url), {type: 'module'});
  worker.onerror = event => {
    window.lastError = event.message || '解析エンジンを読み込めませんでした';
    $('state').textContent = '解析を中止しました'; showError(window.lastError); finish();
  };
  worker.onmessage = ({data}) => {
    if (data.type === 'ready') {
      const c = data.capabilities;
      $('capabilities').textContent = `${c.provider === 'webgpu' ? 'GPU' : 'CPU'} / ${c.width} × ${c.height} / ${c.fps.toFixed(3)} コマ毎秒\n動画 ${duration(c.duration * 1000)} / 準備 ${duration(c.bootMs)}\n${c.adapter?.description || c.adapter?.architecture || ''}`;
    } else if (data.type === 'progress') {
      $('state').textContent = data.stage === '区間を検出' ? '試合の区間を探しています' : `解析中: ${data.stage}`;
      $('progress').value = Math.max(0, Math.min(100, data.progress)); $('detail').textContent = data.detail || '';
    } else if (data.type === 'log') {
      $('log').textContent = ($('log').textContent + data.text + '\n').slice(-50000);
    } else if (data.type === 'detection') {
      rangeCount = data.detection.matches.length; tick();
      $('results-panel').hidden = false;
      download($('report'), '検出した区間を保存', `${stem()}.detected-matches.json`, data.detection);
    } else if (data.type === 'match') {
      const r = data.result; window.completedMatches.push(r); matchCount++; tick();
      $('results-panel').hidden = false;
      const row = document.createElement('article'); row.className = 'match';
      const title = document.createElement('h3');
      const at = Number(r.autosave.session?.sourceStartSeconds ?? r.range.start_seconds) || 0;
      title.textContent = `試合 ${r.index}`;
      const badge = document.createElement('span'); badge.className = r.needsCorrection ? 'badge warn' : 'badge';
      badge.textContent = r.needsCorrection ? '修正が必要' : '復元できました'; title.append(badge);
      const meta = document.createElement('p'); meta.className = 'detail';
      meta.textContent = `動画 ${clock(at * 1000)}〜 · 解析 ${duration(r.elapsedMs)}`;
      const names = document.createElement('p'); names.className = 'names';
      names.textContent = ['p1', 'p2'].map(side => `${side.toUpperCase()}: ${r.autosave.playerNames?.[side]?.text || '名前を読み取れませんでした'}`).join(' / ');
      row.append(title, meta, names);
      const links = document.createElement('div'); links.className = 'downloads';
      download(links, '確認用の解析結果を保存', `${stem()}.match-${r.index}.autosave.json`, r.autosave);
      const simulator = Object.entries(r.files).find(([name]) => name.endsWith('_links.html'));
      if (simulator) download(links, 'シミュレーター用リンクを保存', `${stem()}.match-${r.index}.simulator.html`, simulator[1]);
      row.append(links);
      addViewer(row, r);
      $('results').append(row);
    } else if (data.type === 'match-failed') {
      // This match failed; the worker goes on with the remaining ones.
      const f = data.failure; window.failedMatches.push(f); matchCount++; tick();
      $('results-panel').hidden = false;
      const row = document.createElement('article'); row.className = 'match';
      const title = document.createElement('h3'); title.textContent = `試合 ${f.index}`;
      const badge = document.createElement('span'); badge.className = 'badge warn'; badge.textContent = '解析できませんでした';
      title.append(badge);
      const meta = document.createElement('p'); meta.className = 'detail';
      const first = String(f.error || '').split('\n')[0].replace(/^(Uncaught )?(Error|TypeError|RangeError): /, '');
      meta.textContent = `動画 ${clock((Number(f.range?.start_seconds) || 0) * 1000)}〜 · ${first || '原因が分かりませんでした'}`;
      const more = document.createElement('details'), summary = document.createElement('summary'), pre = document.createElement('pre');
      summary.textContent = '詳しい情報'; pre.textContent = String(f.error || ''); more.append(summary, pre);
      row.append(title, meta, more); $('results').append(row);
    } else if (data.type === 'complete') {
      window.lastReport = data.report; $('state').textContent = '解析が終わりました'; $('progress').value = 100;
      const failed = data.report.failures?.length || 0;
      $('detail').textContent = data.report.results.length || failed
        ? `${data.report.results.length} 試合${failed ? `（ほかに解析できなかった試合 ${failed}）` : ''} / 合計 ${clock(data.report.elapsedMs)}`
        : '試合が見つかりませんでした。テトリス対戦の画面が映っている動画か確かめてください。';
      $('results-panel').hidden = false;
      download($('report'), '時間・環境・解析結果の記録を保存', `${stem()}.browser-analysis-report.json`, data.report); finish();
    } else if (data.type === 'error') {
      window.lastError = data.error; $('state').textContent = '解析を中止しました'; showError(data.error); finish();
    }
  };
  const ranges = request?.ranges || ($('mode').value === 'range' ? [{start_seconds: Number($('start').value), end_seconds: Number($('end').value)}] : null);
  worker.postMessage({file, provider: request?.provider || $('provider').value, ranges,
    diagnostics: !!request?.diagnostics,
    detectOnly: request?.detectOnly || $('mode').value === 'detect'});
}
$('run').onclick = () => start();
$('stop').onclick = () => {
  if (!running) return;
  worker?.terminate();
  $('state').textContent = window.completedMatches.length ? `中止しました。終わった ${window.completedMatches.length} 試合は下で見られます。` : '中止しました。';
  finish();
};
// Used by repeatable local browser tests; it takes the same File objects as
// the ordinary input and executes the exact same UI/worker path.
window.startAnalysis = start;
window.completedMatches = [];
window.failedMatches = [];
document.addEventListener('visibilitychange', () => {
  // The browser drops the wake lock when the page is hidden; take it again.
  if (running && document.visibilityState === 'visible') keepAwake();
});
window.addEventListener('beforeunload', event => { if (running) { event.preventDefault(); event.returnValue = ''; } });
