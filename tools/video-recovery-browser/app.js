import {addViewer} from './viewer.js';
const $ = id => document.getElementById(id);
let worker, timer, wakeLock, running = false;
const urls = [];
const duration = ms => `${(ms / 1000).toFixed(1)} 秒`;
$('mode').onchange = () => { $('range').hidden = $('mode').value !== 'range'; };

function download(parent, label, name, content) {
  const type = name.endsWith('.html') ? 'text/html;charset=utf-8' : 'application/json';
  const url = URL.createObjectURL(new Blob([typeof content === 'string' ? content : JSON.stringify(content, null, 2)], {type}));
  urls.push(url); const link = document.createElement('a'); link.textContent = label; link.href = url; link.download = name; parent.append(link);
}
function finish() {
  running = false; clearInterval(timer); $('run').disabled = false; $('stop').disabled = true;
  wakeLock?.release(); wakeLock = null;
}
async function start(request) {
  if (running) return;
  const file = request?.file || $('file').files[0];
  if (!file) { $('state').textContent = '動画を選んでください'; return; }
  running = true; worker?.terminate(); urls.splice(0).forEach(URL.revokeObjectURL);
  $('log').textContent = ''; $('results').replaceChildren(); $('report').replaceChildren(); $('capabilities').textContent = '';
  window.lastReport = null; window.lastError = null; window.completedMatches = [];
  $('run').disabled = true; $('stop').disabled = false; $('state').textContent = '動画と計算環境を確認しています';
  $('progress').value = 0; $('detail').textContent = '';
  const started = performance.now(); timer = setInterval(() => { $('elapsed').textContent = `経過 ${duration(performance.now() - started)}`; }, 250);
  try { wakeLock = await navigator.wakeLock?.request('screen'); } catch {}
  worker = new Worker(new URL('./worker.js', import.meta.url), {type: 'module'});
  worker.onerror = event => { window.lastError = event.message; $('state').textContent = '解析を中止しました'; $('detail').textContent = event.message; finish(); };
  worker.onmessage = ({data}) => {
    if (data.type === 'ready') {
      const c = data.capabilities;
      $('capabilities').textContent = `${c.provider === 'webgpu' ? 'GPU' : 'CPU'} / ${c.width} × ${c.height} / ${c.fps.toFixed(3)} コマ毎秒\n動画 ${duration(c.duration * 1000)} / 準備 ${duration(c.bootMs)}\n${c.adapter?.description || c.adapter?.architecture || ''}`;
    } else if (data.type === 'progress') {
      $('state').textContent = data.stage; $('progress').value = Math.max(0, Math.min(100, data.progress)); $('detail').textContent = data.detail || '';
    } else if (data.type === 'log') {
      $('log').textContent = ($('log').textContent + data.text + '\n').slice(-50000);
    } else if (data.type === 'detection') {
      download($('report'), '検出した区間を保存', 'detected-matches.json', data.detection);
    } else if (data.type === 'match') {
      const r = data.result; window.completedMatches.push(r);
      const row = document.createElement('div'); row.className = 'match';
      const title = document.createElement('p'); title.textContent = `試合 ${r.index} · 解析 ${duration(r.elapsedMs)}${r.needsCorrection ? ' · 修正が必要です' : ''}`; row.append(title);
      const names = document.createElement('p');
      names.textContent = ['p1', 'p2'].map(side => `${side.toUpperCase()}: ${r.autosave.playerNames?.[side]?.text || '名前を読み取れませんでした'}`).join(' / ');
      row.append(names);
      download(row, '確認用の解析結果を保存', `match-${r.index}.autosave.json`, r.autosave);
      const simulator = Object.entries(r.files).find(([name]) => name.endsWith('_links.html'));
      if (simulator) download(row, 'シミュレーター用リンクを保存', `match-${r.index}.simulator.html`, simulator[1]);
      addViewer(row, r);
      $('results').append(row);
    } else if (data.type === 'complete') {
      window.lastReport = data.report; $('state').textContent = '解析が終わりました'; $('progress').value = 100;
      $('detail').textContent = `${data.report.results.length} 試合 / 合計 ${duration(data.report.elapsedMs)}`;
      download($('report'), '時間・環境・解析結果の記録を保存', 'browser-analysis-report.json', data.report); finish();
    } else if (data.type === 'error') {
      window.lastError = data.error; $('state').textContent = '解析を中止しました'; $('detail').textContent = data.error; finish();
    }
  };
  const ranges = request?.ranges || ($('mode').value === 'range' ? [{start_seconds: Number($('start').value), end_seconds: Number($('end').value)}] : null);
  worker.postMessage({file, provider: request?.provider || $('provider').value, ranges,
    diagnostics: !!request?.diagnostics,
    detectOnly: request?.detectOnly || $('mode').value === 'detect'});
}
$('run').onclick = () => start();
$('stop').onclick = () => { worker?.terminate(); $('state').textContent = '中止しました。完了した試合は保存できます。'; finish(); };
// Used by repeatable local browser tests; it takes the same File objects as
// the ordinary input and executes the exact same UI/worker path.
window.startAnalysis = start;
document.addEventListener('visibilitychange', async () => {
  if (running && document.visibilityState === 'visible') {
    try { wakeLock = await navigator.wakeLock?.request('screen'); } catch {}
  }
});
