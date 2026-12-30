const CACHE_NAME = 'tetris-simulator-v97-ren-ai-look';
const APP_SHELL = [
  './index.html',
  './styles/simulator.css?v=app-v20',
  './simulator/app/virtual-controller.js?v=app-v21',
  './simulator/app/runtime-config.js?v=app-v63',
  './simulator/app/player-engine.js?v=app-v54',
  './simulator/app/pc-finder.js?v=app-v5',
  './simulator/app/editor.js?v=app-v21',
  './simulator/app/settings.js?v=app-v41',
  './shared/cell-cnn-inference.js?v=cell-cnn-v1',
  './simulator/app/scanner.js?v=cell-cnn-v1',
  './shared/tetris-event-codec.js?v=te1-v2',
  './simulator/app/state-transport.js?v=app-v21',
  './simulator/app/bootstrap.js?v=app-v23',
  './simulator/app/workspace.js?v=workflow-v2',
  './simulator/workers/cold-clear-wasm-worker.js?v=search-draws-v4',
  './simulator/workers/cold-clear-wasm.js?v=search-draws-v4',
  './simulator/workers/cold-clear.wasm?v=search-draws-v4',
  './simulator/workers/v3ai-worker.js?v=integer-ai-1',
  './simulator/workers/v3ai-wasm.js?v=integer-ai-1',
  './simulator/workers/v3ai.wasm?v=integer-ai-1',
  './simulator/workers/ren-ai-worker.js?v=ren-ai-29',
  './simulator/workers/ren-ai-wasm.js?v=ren-ai-29',
  './simulator/workers/ren-ai-subworker.js?v=ren-ai-29',
  './simulator/workers/ren-ai.wasm?v=ren-ai-29',
  './simulator/workers/ren-ai-look-worker.js?v=ren-ai-look-10',
  './simulator/workers/ren-ai-look-wasm.js?v=ren-ai-look-10',
  './simulator/workers/ren-ai-look-subworker.js?v=ren-ai-look-10',
  './simulator/workers/ren-ai-look.wasm?v=ren-ai-look-10',
  './simulator/workers/cold-clear-worker.js',
  './simulator/workers/cold-clear-core.js',
  './simulator/workers/pc-finder-worker.js?v=app-v5',
  './simulator/pc-solver/sfinder-pc.js?v=app-v5',
  './simulator/pc-solver/sfinder-pc.wasm?v=app-v5',
  './manifest.webmanifest',
  './icons/icon-192x192.png',
  './icons/icon-512x512.png'
];

// PPT Lab（/ppt-lab/）だけは「開いたときは常に最新」にする。コードを直したのに
// 古い画面が出続けると、サーバー側を直しても気づけないため。
// 通信できないときだけキャッシュを使う（network-first）。
// シミュレータなど他のパスは、これまでどおりキャッシュ優先のままにして
// オフラインで開けることを保つ。
const NETWORK_FIRST_PATHS = ['/ppt-lab/'];

const OPTIONAL_CANDIDATE_ASSETS = [];

// 1件の取りこぼしで install が終わらないと、新しい Service Worker が有効に
// ならず、古い cache-first のまま居座る。1件ずつ入れ、必ず時間で打ち切る。
function precache(cache, asset, timeout = 15000) {
  return new Promise(resolve => {
    const timer = setTimeout(resolve, timeout);
    // cache: 'reload' で HTTP キャッシュを通さずに取る。通常の fetch だと
    // 更新直後に HTTP キャッシュに残った古い版（特に ?v= の無いファイル）を
    // 新しいキャッシュへ入れてしまい、次の更新まで古いまま配り続ける。
    cache.add(new Request(asset, { cache: 'reload' })).catch(() => { /* 無いものは諦める */ })
      .then(() => { clearTimeout(timer); resolve(); });
  });
}

self.addEventListener('install', event => {
  event.waitUntil(caches.open(CACHE_NAME).then(async cache => {
    await Promise.all(APP_SHELL.map(asset => precache(cache, asset)));
    await Promise.all(OPTIONAL_CANDIDATE_ASSETS.map(asset => precache(cache, asset, 5000)));
  }));
  self.skipWaiting();
});

self.addEventListener('activate', event => {
  event.waitUntil(
    caches.keys().then(keys => Promise.all(
      keys.filter(key => key.startsWith('tetris-simulator-') && key !== CACHE_NAME)
        .map(key => caches.delete(key))
    ))
  );
  self.clients.claim();
});

self.addEventListener('fetch', event => {
  if (event.request.method !== 'GET') return;
  const requestUrl = new URL(event.request.url);
  const isLabRequest = requestUrl.origin === self.location.origin &&
    (requestUrl.pathname === '/ppt-lab' ||
     NETWORK_FIRST_PATHS.some(prefix => requestUrl.pathname.startsWith(prefix)));
  if (isLabRequest) {
    // PPT Lab は毎回ネットワークへ取りに行き（HTTP キャッシュも使わない）、
    // 取れたら控えを更新する。通信できないときだけ控えを返す。
    event.respondWith((async () => {
      try {
        const response = await fetch(event.request, { cache: 'reload' });
        if (response && response.ok) {
          const cache = await caches.open(CACHE_NAME);
          await cache.put(event.request, response.clone());
        }
        return response;
      } catch (error) {
        const cached = await caches.match(event.request, { ignoreSearch: true });
        if (cached) return cached;
        throw error;
      }
    })());
    return;
  }
  const isCandidateBuildAsset = OPTIONAL_CANDIDATE_ASSETS.some(asset =>
    new URL(asset, self.location.href).pathname === requestUrl.pathname
  );
  if (isCandidateBuildAsset) {
    // Candidate builds reuse an isolated filename while training iterates.
    // Prefer the newest online artifact, update its offline fallback, and use
    // the cache only when the host cannot be reached.
    event.respondWith(
      fetch(event.request).then(async response => {
        if (response.ok) {
          const cache = await caches.open(CACHE_NAME);
          await cache.put(event.request, response.clone());
        }
        return response;
      }).catch(async error => {
        const cached = await caches.match(event.request, { ignoreSearch: true });
        if (cached) return cached;
        throw error;
      })
    );
    return;
  }
  event.respondWith(caches.match(event.request).then(hit => hit || fetch(event.request)));
});
