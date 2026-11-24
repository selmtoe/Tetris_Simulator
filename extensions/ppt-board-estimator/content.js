// YouTube のページ側。ツールバーのアイコン（background.js）が押されたら:
//   1. 今の時刻 t で止め、t の数秒前に戻って音を消して再生し、t の少し先まで読む
//      （t を含む手の終わり＝次に NEXT が変わる時刻が分かると、解析エンジンと同じく後ろ 0.85 秒を除いて読める）
//   2. t に戻して止め、見えない読み取り役（panel.html）に両者の盤面を推定させる
//   3. 盤面・操作中のミノ・HOLD・NEXT をシミュレータの新しいタブで開く
// 切り出しは atlas.js。画像は外部へ送らない（拡張機能のページの中で処理する）。
(() => {
    // 拡張機能を更新すると、開いていたタブには古い版が「切れた状態」で残る（アイコンにも反応せず、タブも開けない）。
    // 生きている版があればそれに任せ、切れた版なら片付けてこの版が引き継ぐ。
    const alive = () => { try { return !!chrome.runtime.id; } catch { return false; } };
    const previous = window.__pptBoardEstimator;
    if (previous && typeof previous.alive === 'function' && previous.alive()) return;
    if (previous && typeof previous.stop === 'function') previous.stop();

    // PPT Lab の「シミュレータで開く」と同じ入口（直下の URL はハブへ転送されて盤面が消える）
    const SIMULATOR = 'https://selmtoe.github.io/Tetris_Simulator/hub/?entry=simulator';
    const BEFORE_SECONDS = 6.5;        // 推定に使う t より前の再生
    const AFTER_SECONDS = 1.6;         // t を含む手の終わりを探す先読みの上限
    const PANEL_ORIGIN = new URL(chrome.runtime.getURL('')).origin;
    let video = null, panel = null, panelReady = null, frameHandle = 0, pending = 0;
    let job = null;                    // 読み取り中: {t, phase: 'seek'|'play'|'return', muted, resolve}

    function findVideo() {
        return document.querySelector('video.html5-main-video') || document.querySelector('video');
    }

    function send(message, transfer) {
        if (panel) panel.contentWindow.postMessage(message, PANEL_ORIGIN, transfer || []);
    }

    // ---- 動画の上に出す短いお知らせ -------------------------------------------
    let toastEl = null, toastTimer = 0;
    function toast(text, seconds = 0) {
        const host = document.querySelector('#movie_player') || document.documentElement;
        if (!toastEl) {
            toastEl = document.createElement('div');
            Object.assign(toastEl.style, {
                position: 'absolute', left: '50%', top: '12px', transform: 'translateX(-50%)', zIndex: 2147483647,
                padding: '6px 14px', borderRadius: '14px', background: 'rgba(0,0,0,.78)', color: '#fff',
                font: 'bold 13px/1.5 sans-serif', pointerEvents: 'none', whiteSpace: 'pre', textAlign: 'center',
            });
        }
        if (toastEl.parentNode !== host) host.appendChild(toastEl);
        toastEl.textContent = text;
        toastEl.style.display = 'block';
        clearTimeout(toastTimer);
        if (seconds) toastTimer = setTimeout(() => { toastEl.style.display = 'none'; }, seconds * 1000);
    }

    // ---- 見えない読み取り役 ---------------------------------------------------
    function ensurePanel() {
        if (panelReady) return panelReady;
        panelReady = new Promise((resolve, reject) => {
            panel = document.createElement('iframe');
            panel.src = chrome.runtime.getURL('panel.html');
            panel.setAttribute('aria-hidden', 'true');
            Object.assign(panel.style, {position: 'fixed', width: '1px', height: '1px', left: '-10px', top: '-10px',
                                        border: '0', opacity: '0', pointerEvents: 'none'});
            panel.__ready = resolve;
            panel.__failed = reject;
            document.documentElement.appendChild(panel);
        });
        panelReady.catch(() => { panelReady = null; });
        return panelReady;
    }

    // ---- フレームの取り込み（読み取り中だけ） -----------------------------------
    function onFrame(_now, meta) {
        frameHandle = 0;
        if (!job || !video) return;
        const time = meta.mediaTime;
        if (job.phase === 'play' && time >= job.t - BEFORE_SECONDS - 0.5) {
            try {
                // 読み取り役が追いつかないときは盤面を省いて HOLD/NEXT だけ送る（区切りの時刻は落とさない）
                const withBoards = pending < 6;
                const image = PPTAtlas.draw(video, withBoards);
                if (image) {
                    pending++;
                    send({type: 'frame', time, boards: withBoards, width: image.width, height: image.height,
                          data: image.data.buffer}, [image.data.buffer]);
                }
            } catch (error) {
                finish({error: String(error && error.message || error)});
                return;
            }
            if (time >= job.t + AFTER_SECONDS) returnToT();
        }
        schedule();
    }

    function schedule() {
        if (job && video && !frameHandle) frameHandle = video.requestVideoFrameCallback(onFrame);
    }

    function returnToT() {
        if (!job || job.phase !== 'play') return;
        job.phase = 'return';
        video.pause();
        video.currentTime = job.t;
        video.addEventListener('seeked', () => {
            if (!job) return;
            video.muted = job.muted;
            send({type: 'estimate', t: job.t});
            toast('盤面を推定しています…');
        }, {once: true});
    }

    function finish(result) {
        const j = job;
        job = null;
        if (!j) return;
        if (j.phase !== 'return' && video) {
            video.pause();
            video.currentTime = j.t;
            video.muted = j.muted;
        }
        j.resolve(result);
    }

    async function capture() {
        if (job) return;
        video = findVideo();
        if (!video || !video.videoWidth) {
            toast('動画が見つかりません', 3);
            return;
        }
        if (document.querySelector('#movie_player.ad-showing')) {
            toast('広告の再生中は読めません', 3);
            return;
        }
        const t = video.currentTime;
        video.pause();
        toast('読み取りの準備をしています…');
        try {
            await ensurePanel();
        } catch (error) {
            toast('モデルを読み込めませんでした: ' + error.message, 6);
            return;
        }
        const result = await new Promise(resolve => {
            if (!alive()) return resolve({error: '拡張機能が更新されました。ページを再読み込みしてください'});
            job = {t, phase: 'seek', muted: video.muted, resolve};
            pending = 0;
            send({type: 'reset'});
            send({type: 'lookahead', t});
            toast(`${formatTime(t)} の盤面を読み取っています…`);
            video.muted = true;
            video.currentTime = Math.max(0, t - BEFORE_SECONDS);
            video.addEventListener('seeked', () => {
                if (!job) return;
                job.phase = 'play';
                schedule();
                video.play().catch(error => finish({error: '再生できませんでした: ' + error.message}));
            }, {once: true});
            // 途中で止められた・動画が終わった等で進まないとき
            setTimeout(() => { if (job && job.resolve === resolve) finish({error: '時間内に読み終わりませんでした'}); }, 40000);
        });
        return show(result);
    }

    function formatTime(t) {
        const m = Math.floor(t / 60), s = Math.floor(t % 60);
        return `${m}:${String(s).padStart(2, '0')}`;
    }

    const LEVEL = {sure: '確実', maybe: 'やや不確実', unsure: '不確実'};

    function show(result) {
        if (result.error) {
            toast('読み取れませんでした: ' + result.error, 6);
            return null;
        }
        const [p1, p2] = result.sides || [];
        if (!p1 && !p2) {
            toast('この時刻には試合の盤面が見つかりませんでした', 5);
            return null;
        }
        const label = (name, s) => `${name} ${s ? LEVEL[s.level] : '読めず'}`;
        toast(`シミュレータを開きます（${label('1P', p1)} / ${label('2P', p2)}）`, 5);
        return simulatorUrl(p1, p2);   // タブは background.js が開く
    }

    // シミュレータの共有リンクと同じ形（state-transport.js: v2、盤面は 40 段の文字列、NEXT の先頭が操作中のミノ）
    function simulatorUrl(p1, p2) {
        const player = s => {
            const rows = s ? s.rows : Array(20).fill('_'.repeat(10));
            const clean = v => String(v || '').replace(/[^IOTLJSZ]/g, '');
            return {b: '_'.repeat(200) + rows.join(''), n: s ? clean(s.active) + clean(s.next) : '', h: s ? clean(s.hold) : ''};
        };
        const json = JSON.stringify({v: 2, m: '2P', p1: player(p1), p2: player(p2)});
        const bytes = new TextEncoder().encode(json);
        let binary = '';
        bytes.forEach(b => { binary += String.fromCharCode(b); });
        return SIMULATOR + '#' + btoa(binary);
    }

    function onPanelMessage(event) {
        if (event.origin !== PANEL_ORIGIN || !panel || event.source !== panel.contentWindow) return;
        const msg = event.data || {};
        if (msg.type === 'ready') {
            panel.__ready();
        } else if (msg.type === 'failed') {
            panel.__failed(new Error(msg.message));
            panel.remove();
            panel = null;
        } else if (msg.type === 'done') {
            pending = Math.max(0, pending - (msg.count || 1));
        } else if (msg.type === 'lookahead-done') {
            if (job && job.phase === 'play' && video.currentTime > job.t) returnToT();
        } else if (msg.type === 'result') {
            finish(msg);
        }
    }
    window.addEventListener('message', onPanelMessage);

    // ツールバーのアイコン（background.js）から。読み終わったらシミュレータの URL を返す
    chrome.runtime.onMessage.addListener((msg, _sender, reply) => {
        if (!msg || msg.type !== 'capture') return;
        capture().then(url => reply({url: url || null}), error => reply({url: null, error: String(error)}));
        return true;
    });

    window.__pptBoardEstimator = {
        alive,
        stop() {
            job = null;
            window.removeEventListener('message', onPanelMessage);
            if (panel) panel.remove();
            if (toastEl) toastEl.remove();
            panel = null;
        },
    };
})();
