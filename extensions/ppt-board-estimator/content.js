// YouTube のページ側: 再生中のフレームから「両者の盤面」と「HOLD/NEXT 12枠」だけを切り出してパネルへ送る
// （切り出しは atlas.js）。画像は外部へ送らない（拡張機能のパネルの中で処理する）。
(() => {
    if (window.__pptBoardEstimator) return;
    window.__pptBoardEstimator = true;

    const PANEL_ORIGIN = new URL(chrome.runtime.getURL('')).origin;
    let video = null, panel = null, panelReady = false, enabled = false;
    let pending = 0, lastTime = null, rewindTarget = null, frameHandle = 0;

    function findVideo() {
        return document.querySelector('video.html5-main-video') || document.querySelector('video');
    }

    function send(message, transfer) {
        if (panel && panelReady) panel.contentWindow.postMessage(message, PANEL_ORIGIN, transfer || []);
    }

    function onFrame(_now, meta) {
        frameHandle = 0;
        if (!enabled || !video) return;
        const time = meta.mediaTime;
        if (returning) { schedule(); return; }
        if (lastTime !== null && (time < lastTime - 0.05 || time > lastTime + 1.0)) send({type: 'reset'});
        lastTime = time;
        try {
            // パネルの処理が追いつかないときは盤面を省いて HOLD/NEXT だけ送る（区切りの時刻は落とさない）
            const withBoards = pending < 6;
            const image = PPTAtlas.draw(video, withBoards);
            if (image) {
                pending++;
                send({type: 'frame', time, boards: withBoards, width: image.width, height: image.height,
                      data: image.data.buffer}, [image.data.buffer]);
            }
        } catch (error) {
            send({type: 'error', message: String(error && error.message || error)});
        }
        if (rewindTarget !== null && time >= rewindTarget - 0.001) {
            // 巻き戻して読み直したときも、止める時刻の少し先まで見てから戻る
            const target = rewindTarget;
            rewindTarget = null;
            startLookahead(target);
        }
        if (lookahead && time >= lookahead.t + LOOKAHEAD_SECONDS) finishLookahead();
        schedule();
    }

    // 一時停止した時刻 t を含む手の「区間の終わり」（次に NEXT が変わる時刻）を知るため、
    // 音を消して最大 LOOKAHEAD_SECONDS だけ先を再生し、t に戻して止める。
    // 区間の終わりが分かると、解析エンジンと同じく後ろ 0.85 秒（ライン消去の演出）を除いて読める。
    const LOOKAHEAD_SECONDS = 1.6;
    let lookahead = null;

    function startLookahead(t) {
        lookahead = {t, muted: video.muted};
        video.muted = true;
        send({type: 'lookahead', t});
        video.play();
    }

    let ignorePause = false, returning = false;

    function finishLookahead() {
        if (!lookahead) return;
        const {t, muted} = lookahead;
        lookahead = null;
        // ここでの一時停止とシークは自分で起こしたもの（先読みをやり直したり、履歴を消したりしない）
        ignorePause = true;
        returning = true;
        video.pause();
        video.currentTime = t;
        video.addEventListener('seeked', () => {
            returning = false;
            ignorePause = false;
            video.muted = muted;
            lastTime = t;              // 続けて再生したとき、履歴を消さずにつなぐ
            send({type: 'estimate', t});
        }, {once: true});
    }

    function schedule() {
        if (enabled && video && !frameHandle) frameHandle = video.requestVideoFrameCallback(onFrame);
    }

    function attach() {
        const v = findVideo();
        if (!v || v === video) return;
        video = v;
        frameHandle = 0;
        video.addEventListener('pause', () => {
            if (!enabled || rewindTarget !== null || lookahead || ignorePause) return;
            startLookahead(video.currentTime);
        });
        video.addEventListener('seeking', () => {
            if (rewindTarget === null && !lookahead && !returning) send({type: 'reset'});
        });
        schedule();
    }

    function createPanel() {
        panel = document.createElement('iframe');
        panel.src = chrome.runtime.getURL('panel.html');
        panel.id = 'ppt-board-estimator-panel';
        Object.assign(panel.style, {
            position: 'fixed', right: '12px', bottom: '64px', width: '400px', height: '520px', zIndex: 2147483646,
            border: '1px solid #444', borderRadius: '10px', background: '#111', boxShadow: '0 6px 24px rgba(0,0,0,.5)',
        });
        document.documentElement.appendChild(panel);
    }

    const toggle = document.createElement('button');
    toggle.textContent = '盤面推定';
    Object.assign(toggle.style, {
        position: 'fixed', right: '12px', bottom: '16px', zIndex: 2147483647, padding: '8px 14px',
        borderRadius: '18px', border: 'none', background: '#c00', color: '#fff', font: 'bold 13px sans-serif',
        cursor: 'pointer', boxShadow: '0 2px 8px rgba(0,0,0,.4)',
    });
    toggle.addEventListener('click', () => {
        enabled = !enabled;
        toggle.style.background = enabled ? '#0a7' : '#c00';
        if (enabled && !panel) createPanel();
        if (panel) panel.style.display = enabled ? 'block' : 'none';
        lastTime = null;
        attach();
        schedule();
    });
    document.documentElement.appendChild(toggle);

    window.addEventListener('message', event => {
        if (event.origin !== PANEL_ORIGIN || !panel || event.source !== panel.contentWindow) return;
        const msg = event.data || {};
        if (msg.type === 'ready') {
            panelReady = true;
            send({type: 'reset'});
        } else if (msg.type === 'done') {
            pending = Math.max(0, pending - (msg.count || 1));
        } else if (msg.type === 'rewind' && video) {
            // 推定に必要な数秒前から再生し直し、元の時刻で止める
            const target = typeof msg.t === 'number' ? msg.t : video.currentTime;
            rewindTarget = target;
            send({type: 'reset'});
            lastTime = null;
            video.currentTime = Math.max(0, target - (msg.seconds || 6.5));
            video.play();
        } else if (msg.type === 'lookahead-done') {
            finishLookahead();          // 両者とも t の後で NEXT が変わったのが見えたので、早めに戻る
        } else if (msg.type === 'estimate-now' && video) {
            send({type: 'estimate', t: video.currentTime});
        }
    });

    // YouTube は画面遷移で video 要素を作り直すことがあるので見張る
    setInterval(attach, 1500);
})();
