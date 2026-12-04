'use strict';
// 区間読み取りモデルの学習データの正解レビュー。ルート: #<動画ID>（一覧） / #<動画ID>/<手の番号>（1手）
const CELLS = '_GSZLJOIT';
const NAMES = ['空', 'G', 'S', 'Z', 'L', 'J', 'O', 'I', 'T'];
const STATUS = { ok: '確認済み', fixed: '直した', exclude: '除外' };
const $ = (id) => document.getElementById(id);

let video = null;       // summary
let cur = null;         // 今の手の詳細
let board = null;       // 編集中の盤面（200文字の配列）
let color = 1;
let page = 0;
let dirty = false;
const PAGE = 200;
let orderKey = localStorage.getItem('order') || 'v5';
const KIND = { 1: '要確認', 2: '学習時に自動で直る' };

// 並び順: v5 が正解を疑う順（v5.npz が無い動画は従来の順）
function curOrder() {
  return video.orders[orderKey] || video.orders.reach;
}

async function api(path, body) {
  const r = await fetch(path, body ? { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {});
  const j = await r.json();
  if (!r.ok) throw new Error(j.error || r.status);
  return j;
}

function toast(t) {
  const m = $('msg');
  m.textContent = t;
  m.classList.add('show');
  clearTimeout(toast.t);
  toast.t = setTimeout(() => m.classList.remove('show'), 1400);
}

function showProgress() {
  if (!video) { $('progress').textContent = ''; return; }
  const p = video.progress;
  let t = `${video.n} 手 ・ 確認済み ${p.ok} ・ 直した ${p.fixed} ・ 除外 ${p.exclude} ・ 届かない ${video.unreachable}/${video.judged}`;
  t += video.v5 ? ` ・ v5 で怪しい ${video.v5.suspicious}（要確認 ${video.v5.need}・自動で直る ${video.v5.auto}）` : ' ・ v5 の推定なし（従来の順）';
  $('progress').textContent = t;
}

// ---------- 盤面 ----------
function makeGrid(el, big) {
  el.innerHTML = '';
  for (let i = 0; i < 200; i++) {
    const d = document.createElement('div');
    d.className = 'c';
    d.dataset.i = i;
    el.appendChild(d);
  }
}

function paintGrid(el, text, opts = {}) {
  const cells = el.children;
  for (let i = 0; i < 200; i++) {
    const v = CELLS.indexOf(text[i]);
    const c = cells[i];
    c.style.background = v > 0 ? `var(--c${v})` : '';
    if (opts.vote) {
      const w = CELLS.indexOf(opts.vote[i]);
      const mm = w !== v;
      c.classList.toggle('mm', mm);
      if (mm) c.style.setProperty('--v', `var(--c${w})`);
      c.title = mm ? `CNN: ${NAMES[w]}（${opts.voteN[i]}/6 コマ）` : '';
    }
    if (opts.other) c.classList.toggle('chg', opts.other[i] !== text[i]);
    if (opts.v5 !== undefined) {
      const w = opts.v5 ? CELLS.indexOf(opts.v5[i]) : v;
      const mm = w !== v;
      c.classList.toggle('v5mm', mm);
      if (mm) {
        c.style.setProperty('--w', `var(--c${w})`);
        c.title = (c.title ? c.title + ' / ' : '') + `v5: ${NAMES[w]}`;
      }
    }
  }
}

function renderBoards() {
  paintGrid($('grid'), board, { vote: cur.vote, voteN: cur.voteN, v5: cur.v5 ? cur.v5.board : null });
  const t = board.join('');
  if (cur.v5) paintGrid($('gV5'), cur.v5.board, { other: t });
  paintGrid($('gPrev'), cur.prevTruth || '_'.repeat(200), { other: cur.prevTruth ? t : null });
  paintGrid($('gVote'), cur.vote);
  paintGrid($('gNext'), cur.nextTruth || '_'.repeat(200), { other: cur.nextTruth ? t : null });
}

// ---------- 一覧 ----------
function filtered() {
  const f = document.querySelector('input[name=flt]:checked').value;
  return curOrder().filter((i) => {
    const m = video.moves[i];
    if (f === 'todo') return !m[5];
    if (f === 'v5need') return m[8] === 1;
    if (f === 'v5auto') return m[8] === 2;
    if (f === 'bad') return m[3] === 0;
    if (f === 'done') return !!m[5];
    return true;
  });
}

function renderList() {
  const ids = filtered();
  const maxPage = Math.max(0, Math.ceil(ids.length / PAGE) - 1);
  page = Math.min(page, maxPage);
  const tb = document.querySelector('#moves tbody');
  const rows = ids.slice(page * PAGE, page * PAGE + PAGE).map((i, k) => {
    const m = video.moves[i];
    const reach = m[3] === -1 ? '—（最初の手）' : m[3] ? '届く' : '<span class="bad">届かない</span>';
    const st = m[5] ? `<span class="st-${m[5]}">${STATUS[m[5]]}</span>` : '';
    const v5 = video.hasV5
      ? `<td class="v5col">${m[6]}</td><td class="v5col">${m[7]}</td><td class="v5col">${m[8] ? `<span class="k${m[8]}">${KIND[m[8]]}</span>` : ''}${m[9] > 1 ? ` ・ ${m[9]} 手続く` : ''}</td>`
      : '<td class="v5col"></td><td class="v5col"></td><td class="v5col"></td>';
    return `<tr data-i="${i}"><td>${page * PAGE + k + 1}</td><td>${i}</td><td>${m[2]}</td><td>P${m[1]}</td><td>${reach}</td><td>${m[4]}</td>${v5}<td>${st}</td></tr>`;
  });
  tb.innerHTML = rows.join('');
  const label = video.orders[orderKey] ? $('orderSel').selectedOptions[0].textContent : '届かない手 → CNN 食い違い順（v5 の推定なし）';
  $('listInfo').textContent = `${ids.length} 手（${label}）`;
  $('pgInfo').textContent = `${page + 1} / ${maxPage + 1}`;
}

// ---------- 1手 ----------
function navOrder() {
  if (!$('skipDone').checked) return curOrder();
  return curOrder().filter((i) => !video.moves[i][5] || i === cur.n);
}

function step(d) {
  const ord = navOrder();
  const k = ord.indexOf(cur.n);
  const j = k + d;
  if (j < 0 || j >= ord.length) { toast(d > 0 ? '最後の手です' : '最初の手です'); return; }
  location.hash = `${video.video}/${ord[j]}`;
}

function fmtTime(f) {
  const s = f / cur.fps;
  const m = Math.floor(s / 60);
  return `${Math.floor(m / 60)}:${String(m % 60).padStart(2, '0')}:${(s % 60).toFixed(2).padStart(5, '0')}`;
}

function renderMove() {
  const m = cur;
  const ord = curOrder();
  $('pos').textContent = `${video.orders[orderKey] ? 'v5 が疑う順' : '怪しい順'} ${ord.indexOf(m.n) + 1} / ${ord.length}`;
  let reach;
  if (m.reach === null) reach = '前の手なし（試合・側の最初）';
  else if (m.reach === false) reach = '<span class="bad">前の手の正解から届かない</span>';
  else reach = `前の手から: ${m.reach.piece} を置く` + (m.reach.cleared ? `・${m.reach.cleared} 段消去` : '') +
    (m.reach.garbage ? `・せり上がり ${m.reach.garbage} 段` : '') + (m.reach.hidden ? `（${m.reach.hidden} マスは画面外）` : '');
  $('info').innerHTML = `手 <b>${m.n}</b> ・ 試合 ${m.match} ・ P${m.side} ・ 操作中 ${m.active} ・ ホールド ${m.hold} ・ ` +
    `CNN と違うマス <b>${m.diff}</b> ・ ${reach}`;
  m.frames.forEach((f, j) => {
    $('img' + j).src = `/api/video/${video.video}/img/${m.n}/${m.imageK[j]}`;
    $('cap' + j).textContent = `${j === 0 ? '区間の真ん中' : '区間の最後'} ・ ${fmtTime(f)}（${f}）`;
  });
  board = m.truth.split('');
  $('v5Box').hidden = $('v5Btn').hidden = !m.v5;
  $('v5info').innerHTML = m.v5 ? v5Text(m.v5) : 'v5 の推定なし';
  renderBoards();
  renderStatus();
}

function v5Text(v) {
  let t = `v5 と違うマス <b>${v.mis}</b>（自信 0.9 超 ${v.hc}） ・ 点 ${v.score}`;
  if (v.rise) t += ` ・ v5 は正解より下のゴミ段が <b>${v.rise}</b> 段多い（せり上がりの抜け・遅れ？）`;
  if (v.kind === 1) t += `<br><span class="k1">要確認</span>: 学習で使う正解（後の手のせり上がりを前倒し）でも v5 と違う（${v.misClean} マス、点 ${v.scoreClean}）`;
  else if (v.kind === 2) t += '<br><span class="k2">学習時に自動で直る</span>: 後の手のせり上がりを前倒しした正解は v5 と合う';
  if (v.runLen > 1) t += `<br>同じ試合・側で ${v.runLen} 手続く疑い（${v.runPos} 手目、最初は手 ${v.run}）`;
  return t;
}

function renderStatus() {
  const fx = cur.fix;
  const edited = board.join('') !== cur.orig;
  let t = fx ? `<span class="st-${fx.status}">${STATUS[fx.status]}</span> <small>${fx.at}</small>` : '未確認';
  if (edited) t += ' ・ 元の正解から変更あり';
  $('status').innerHTML = t;
  $('exBtn').textContent = '';
  $('exBtn').append(fx && fx.status === 'exclude' ? '除外を取り消す' : 'この手は学習から除外');
  const k = document.createElement('kbd'); k.textContent = 'X'; $('exBtn').append(k);
}

async function save(status) {
  const truth = board.join('');
  const res = await api(`/api/video/${video.video}/move/${cur.n}`, { truth: truth !== cur.orig ? truth : null, status });
  const was = cur.n;
  cur = res;
  board = cur.truth.split('');
  const m = video.moves[was];
  m[5] = cur.fix ? cur.fix.status : null;
  m[4] = cur.diff;
  if (cur.v5) m[7] = cur.v5.mis;
  m[3] = cur.reach === null ? -1 : cur.reach ? 1 : 0;
  if (cur.next >= 0) video.moves[cur.next][3] = cur.nextReachOk ? 1 : 0;
  video.progress = cur.progress;
  video.unreachable = video.moves.filter((x) => x[3] === 0).length;
  showProgress();
  renderMove();
}

async function saveEdit() {
  if (!dirty) return;
  dirty = false;
  const st = cur.fix && cur.fix.status === 'exclude' ? 'exclude' : 'fixed';
  try { await save(st); toast('保存しました'); } catch (e) { toast('保存に失敗: ' + e.message); }
}

async function markOk() {
  const edited = board.join('') !== cur.orig;
  try { await save(edited ? 'fixed' : 'ok'); step(1); } catch (e) { toast('保存に失敗: ' + e.message); }
}

async function toggleExclude() {
  const edited = board.join('') !== cur.orig;
  const st = cur.fix && cur.fix.status === 'exclude' ? (edited ? 'fixed' : null) : 'exclude';
  try { await save(st); toast(st === 'exclude' ? '除外にしました' : '除外を取り消しました'); } catch (e) { toast('保存に失敗: ' + e.message); }
}

async function useV5() {
  if (!cur.v5) return;
  if (board.join('') === cur.v5.board) { toast('もう v5 の盤面と同じです'); return; }
  board = cur.v5.board.split('');
  const st = cur.fix && cur.fix.status === 'exclude' ? 'exclude' : 'fixed';
  try { await save(board.join('') === cur.orig ? (st === 'exclude' ? st : null) : st); toast('v5 の盤面を正解にしました'); } catch (e) { toast('保存に失敗: ' + e.message); }
}

async function undo() {
  board = cur.orig.split('');
  try { await save(null); toast('元の正解に戻しました'); } catch (e) { toast('保存に失敗: ' + e.message); }
}

// 塗る
let painting = null;
function cellAt(e) {
  const el = document.elementFromPoint(e.clientX, e.clientY);
  return el && el.parentElement === $('grid') ? +el.dataset.i : -1;
}
function paintAt(i) {
  if (i < 0 || board[i] === CELLS[painting]) return;
  board[i] = CELLS[painting];
  dirty = true;
  renderBoards();
}
function setupPaint() {
  const g = $('grid');
  g.addEventListener('contextmenu', (e) => e.preventDefault());
  g.addEventListener('pointerdown', (e) => {
    e.preventDefault();
    painting = e.button === 2 ? 0 : color;
    g.setPointerCapture(e.pointerId);
    paintAt(cellAt(e));
  });
  g.addEventListener('pointermove', (e) => { if (painting !== null) paintAt(cellAt(e)); });
  const end = () => { if (painting === null) return; painting = null; renderStatus(); saveEdit(); };
  g.addEventListener('pointerup', end);
  g.addEventListener('pointercancel', end);
}

function setupPalette() {
  const p = $('palette');
  NAMES.forEach((n, v) => {
    const b = document.createElement('button');
    b.dataset.v = v;
    b.textContent = n;
    b.title = `${n}（キー ${v}）`;
    b.style.background = v ? `var(--c${v})` : 'var(--c0)';
    b.onclick = () => selectColor(v);
    p.appendChild(b);
  });
  selectColor(1);
}
function selectColor(v) {
  color = v;
  for (const b of $('palette').children) b.classList.toggle('sel', +b.dataset.v === v);
}

// ---------- ルーティング ----------
async function loadVideo(vid) {
  if (video && video.video === vid) return;
  $('progress').textContent = '読み込み中…（初回は CNN 多数決と届くかの判定で十数秒）';
  video = await api(`/api/video/${vid}`);
  $('video').value = vid;
  showProgress();
}

async function route() {
  const h = decodeURIComponent(location.hash.slice(1));
  const [vid, n] = h.split('/');
  if (!vid) {
    const v = $('video').options[0];
    if (v && v.value) location.hash = v.value;
    return;
  }
  try {
    await loadVideo(vid);
    if (n === undefined || n === '') {
      $('move').hidden = true; $('list').hidden = false;
      renderList();
    } else {
      cur = await api(`/api/video/${vid}/move/${+n}`);
      dirty = false;
      $('list').hidden = true; $('move').hidden = false;
      renderMove();
    }
  } catch (e) {
    $('progress').textContent = 'エラー: ' + e.message;
  }
}

async function init() {
  makeGrid($('grid')); makeGrid($('gPrev')); makeGrid($('gVote')); makeGrid($('gNext')); makeGrid($('gV5'));
  setupPalette();
  setupPaint();
  const { videos } = await api('/api/videos');
  $('video').innerHTML = videos.length ? videos.map((v) => `<option value="${v}">${v}</option>`).join('') : '<option value="">（完成した動画なし）</option>';
  // 動画一覧に v5 で怪しい手の数（後から届く）
  api('/api/v5counts').then((counts) => {
    for (const o of $('video').options) {
      const c = counts[o.value];
      if (o.value) o.textContent = c ? `${o.value}（v5 要確認 ${c.need}・自動で直る ${c.auto}）` : `${o.value}（v5 なし）`;
    }
  }).catch(() => {});
  $('orderSel').value = orderKey;
  $('orderSel').onchange = () => {
    orderKey = $('orderSel').value;
    localStorage.setItem('order', orderKey);
    page = 0;
    if (!video) return;
    if ($('move').hidden) renderList(); else renderMove();
  };
  $('video').onchange = () => { location.hash = $('video').value; };
  $('helpBtn').onclick = () => { $('help').hidden = !$('help').hidden; };
  document.querySelectorAll('input[name=flt]').forEach((r) => (r.onchange = () => { page = 0; renderList(); }));
  $('pgPrev').onclick = () => { page = Math.max(0, page - 1); renderList(); };
  $('pgNext').onclick = () => { page++; renderList(); };
  document.querySelector('#moves tbody').onclick = (e) => {
    const tr = e.target.closest('tr');
    if (tr) location.hash = `${video.video}/${tr.dataset.i}`;
  };
  $('backList').onclick = (e) => { e.preventDefault(); location.hash = video.video; };
  $('prevBtn').onclick = () => step(-1);
  $('nextBtn').onclick = () => step(1);
  $('okBtn').onclick = markOk;
  $('exBtn').onclick = toggleExclude;
  $('undoBtn').onclick = undo;
  $('v5Btn').onclick = useV5;
  $('skipDone').checked = localStorage.getItem('skipDone') === '1';
  $('skipDone').onchange = () => localStorage.setItem('skipDone', $('skipDone').checked ? '1' : '0');
  document.addEventListener('keydown', (e) => {
    if ($('move').hidden || e.ctrlKey || e.metaKey || e.altKey || e.target.tagName === 'SELECT') return;
    const k = e.key;
    if (k === 'ArrowRight' || k === 'j') step(1);
    else if (k === 'ArrowLeft' || k === 'k') step(-1);
    else if (k === 'Enter' || k === 'o') markOk();
    else if (k === 'x') toggleExclude();
    else if (k === 'u') undo();
    else if (k === 'a') useV5();
    else if (k === 'v') $('grid').classList.toggle('nomark');
    else if (k === 'Escape') location.hash = video.video;
    else if (/^[0-8]$/.test(k)) selectColor(+k);
    else return;
    e.preventDefault();
  });
  window.addEventListener('hashchange', route);
  route();
}
init();
