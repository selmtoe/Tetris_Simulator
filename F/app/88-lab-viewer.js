/* The same viewer can follow a published Lab video or a private local study. */
(() => {
    if (new URLSearchParams(location.search).get('labViewer') !== '1' || window.parent === window) return;
    let parentOrigin;
    try {
        const source = new URL(document.referrer);
        if (source.origin !== 'https://selmtoe.github.io' && !(source.protocol === 'http:' && ['127.0.0.1', 'localhost'].includes(source.hostname))) return;
        parentOrigin = source.origin;
    } catch { return; }
    document.documentElement.dataset.labVideoViewer = 'true';
    let ready = false, key = null, applying = false, resizeFrame = 0, lastSize = '', setPlaying = () => {};
    const notify = (type, data = {}) => window.parent.postMessage({type, key, ...data}, parentOrigin);
    const fit = () => {
        resizeFrame = 0;
        const canvas = document.getElementById('viewerCanvas'), controls = document.getElementById('viewer-controls');
        if (!canvas?.width || !canvas.offsetWidth) return;
        const top = controls.querySelector('.viewer-controls-shell').getBoundingClientRect().bottom + 18;
        const width = Math.max(1, innerWidth - 24), height = width * canvas.height / canvas.width;
        const root = document.documentElement;root.dataset.labViewerFit = 'true';
        root.style.setProperty('--lab-viewer-width', width + 'px');
        root.style.setProperty('--lab-viewer-center', (top + height / 2) + 'px');
        const frameHeight = Math.ceil(top + height + 18), size = key + ':' + frameHeight;
        if (key && size !== lastSize) { lastSize = size;notify('labViewerSize', {height:frameHeight}); }
    };
    const schedule = () => { if (!resizeFrame) resizeFrame = requestAnimationFrame(fit); };
    window.addEventListener('tetris:viewer-ready', () => {
        const original = loadPage;
        loadPage = function(index) {
            const before = currentPageIndex, result = original(index);
            if (!applying && key && before !== currentPageIndex) notify('labViewerPage', {index: currentPageIndex});
            return result;
        };
        const style = document.createElement('style');
        style.textContent = `
            html[data-lab-video-viewer] #back-to-editor-btn,html[data-lab-video-viewer] .lab-settings-open{display:none!important}
            html[data-lab-video-viewer] #viewer-container{user-select:none;-webkit-user-select:none;-webkit-touch-callout:none}
            html[data-lab-video-viewer] #viewer-controls-panel{display:none!important}
        `;
        document.head.append(style);
        document.getElementById('viewerCanvas').setAttribute('aria-label', 'P1・P2の盤面。各盤面の左がHOLD、右がNEXTです。');
        document.getElementById('viewer-simulator-btn').textContent = 'シミュレータ';
        if (!document.getElementById('viewer-analysis-btn')) document.getElementById('viewer-ai-score-btn').textContent = '分析';
        window.TetrisWorkspace.practice = () => notify('labViewerPractice');
        for (const id of ['viewer-share-btn', 'viewer-export-btn', 'viewer-ai-score-btn', 'viewer-analysis-btn']) document.getElementById(id)?.addEventListener('click', () => notify('labViewerPause'), true);
        // Touch screens: previous/next buttons beside the page number (shown by
        // fumen.css only for coarse pointers) and a horizontal
        // swipe on the board. Both go through loadPage, so the Lab video follows.
        const step = delta => {
            if (!fumenPages.length) return;
            const target = Math.max(0, Math.min(fumenPages.length - 1, currentPageIndex + delta));
            if (target !== currentPageIndex) loadPage(target);
        };
        const controls = document.getElementById('viewer-controls');
        for (const [delta, label, text] of [[-1, '前の局面', '‹'], [1, '次の局面', '›']]) {
            const button = document.createElement('button');
            button.type = 'button';
            button.className = 'lab-viewer-step';
            button.dataset.step = delta < 0 ? 'prev' : 'next';
            button.setAttribute('aria-label', label);
            button.title = label;
            button.textContent = text;
            button.addEventListener('click', () => step(delta));
            controls.append(button);
        }
        // Play/pause for the Lab's video (touch screens only, like the step
        // buttons). The Lab plays or pauses and answers with action 'playing'.
        const play = document.createElement('button');
        play.type = 'button';
        play.className = 'lab-viewer-play';
        const showPlaying = playing => {
            play.dataset.playing = String(Boolean(playing));
            const label = playing ? '動画を一時停止' : '動画を再生';
            play.setAttribute('aria-label', label);
            play.title = label;
            play.innerHTML = playing
                ? '<svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"><rect x="6" y="5" width="4" height="14" rx="1" fill="currentColor"/><rect x="14" y="5" width="4" height="14" rx="1" fill="currentColor"/></svg>'
                : '<svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"><path d="M8 5.5v13a1 1 0 0 0 1.5.86l10.2-6.5a1 1 0 0 0 0-1.72L9.5 4.64A1 1 0 0 0 8 5.5z" fill="currentColor"/></svg>';
        };
        showPlaying(false);
        play.addEventListener('click', () => notify('labViewerTogglePlay'));
        controls.append(play);
        setPlaying = showPlaying;
        const syncStep = () => {
            for (const button of controls.querySelectorAll('.lab-viewer-step'))
                button.disabled = button.dataset.step === 'prev' ? currentPageIndex <= 0 : currentPageIndex >= fumenPages.length - 1;
        };
        const update = updatePageControls;
        updatePageControls = function() { const result = update.apply(this, arguments);syncStep();return result; };
        syncStep();
        const container = document.getElementById('viewer-container');
        let swipe = null;
        container.addEventListener('pointerdown', event => {
            swipe = event.pointerType === 'mouse' || event.target.closest('#viewer-controls') ? null : {id:event.pointerId, x:event.clientX, y:event.clientY};
        });
        container.addEventListener('pointerup', event => {
            if (!swipe || swipe.id !== event.pointerId) return;
            const dx = event.clientX - swipe.x, dy = event.clientY - swipe.y;
            swipe = null;
            if (Math.abs(dx) >= 40 && Math.abs(dx) > Math.abs(dy) * 1.5) step(dx < 0 ? 1 : -1);
        });
        container.addEventListener('pointercancel', () => { swipe = null; });
        new ResizeObserver(schedule).observe(document.getElementById('viewer-container'));
        new ResizeObserver(schedule).observe(document.getElementById('viewer-controls'));
        new MutationObserver(schedule).observe(document.getElementById('viewerCanvas'), {attributes:true, attributeFilter:['width','height']});
        window.addEventListener('resize', schedule);
        ready = true;notify('labViewerReady');schedule();
    });
    window.addEventListener('message', event => {
        if (event.origin !== parentOrigin || event.source !== window.parent || event.data?.type !== 'labViewerRequest' || !ready) return;
        const message = event.data;
        try {
            if (message.action === 'ready') { notify('labViewerReady');return; }
            if (message.action === 'theme') { window.LabAppearance?.setTheme(message.theme);return; }
            if (message.action === 'playing') { setPlaying(message.playing === true);return; }
            if (message.action === 'load') {
                if (typeof message.key !== 'string' || !Array.isArray(message.pages) || !message.pages.length || message.pages.length > 50000) return;
                applying = true;key = message.key;
                applyCollectionData({v:3,m:'2P',cases:[{name:String(message.title||'動画解析'),kind:'snapshot',gameMode:'2P',pages:message.pages}]});
                loadPage(Math.max(0, Math.min(fumenPages.length - 1, Number(message.index) || 0)));
                document.getElementById('view-mode-btn').click();
                window.LabAppearance?.setTheme(message.theme);notify('labViewerLoaded', {index:currentPageIndex});schedule();
            } else if (message.action === 'seek' && message.key === key && Number.isInteger(message.index)) {
                applying = true;loadPage(message.index);
            }
        } catch (error) { notify('labViewerError', {message:error.message}); }
        finally { applying = false; }
    });
})();
