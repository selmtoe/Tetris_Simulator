/* Deterministic check page for the simulator's timed stall-route executor (EPLD). */
(function () {
    'use strict';

    // ---------------------------------------------------------------------
    // Stubs for browser globals the engine expects but the check page does not
    // need (no input, no rendering, no rule worker, no replay recorder).
    // ---------------------------------------------------------------------
    function playerInputSuspended() { return false; }
    function gamepadIndexForBinding() { return -1; }
    function gamepadBindingPressed() { return false; }
    window.playerInputSuspended = playerInputSuspended;
    window.gamepadIndexForBinding = gamepadIndexForBinding;
    window.gamepadBindingPressed = gamepadBindingPressed;

    // ---------------------------------------------------------------------
    // Fixed fake clock: performance.now() returns the current frame time.
    // ---------------------------------------------------------------------
    let checkClockMs = 0;
    const fakePerformanceNow = () => checkClockMs;
    function installFakeClock() {
        let installed = false;
        try {
            Object.defineProperty(performance, 'now', { value: fakePerformanceNow, configurable: true, writable: true });
            installed = (performance.now === fakePerformanceNow);
        } catch (e) { /* try the prototype below */ }
        if (!installed) {
            try {
                Object.defineProperty(Performance.prototype, 'now', { value: fakePerformanceNow, configurable: true, writable: true });
                installed = (performance.now === fakePerformanceNow);
            } catch (e) { /* reported by caller */ }
        }
        return installed;
    }

    const PIECE_ORDER = ['I', 'O', 'T', 'L', 'J', 'S', 'Z'];

    function buildSimBoard(rowsBottomUp) {
        const board = Array.from({ length: BOARD_HEIGHT }, () => Array(BOARD_WIDTH).fill(null));
        const rows = Array.isArray(rowsBottomUp) ? rowsBottomUp : [];
        for (let y = 0; y < rows.length && y < BOARD_HEIGHT; y++) {
            const mask = Number(rows[y]) >>> 0;
            const simY = BOARD_HEIGHT - 1 - y;
            for (let x = 0; x < BOARD_WIDTH; x++) {
                if ((mask >> x) & 1) board[simY][x] = 'G';
            }
        }
        return board;
    }

    // Deterministic next queue: current piece first, then a fixed cycle.
    // With an empty hold, HOLD consumes nextQueue[0] after the current piece;
    // fixtures do not store the next queue, so use the target piece recorded
    // in the route placement (same convention as the stall-route simulator).
    function makeDeterministicQueue(piece, holdTargetPiece) {
        const start = Math.max(0, PIECE_ORDER.indexOf(piece));
        const queue = [piece];
        for (let i = 1; i < 14; i++) queue.push(PIECE_ORDER[(start + i) % PIECE_ORDER.length]);
        if (holdTargetPiece && holdTargetPiece !== piece && PIECE_ORDER.includes(holdTargetPiece)) {
            queue[1] = holdTargetPiece;
        }
        return queue;
    }

    // Simulator coordinates -> v3core coordinates (x = column of the piece
    // centre, y = row from the bottom; see ../core/src/piece.rs + board.rs).
    // The simulator board is top-down (row 0 = top); v3core is bottom-up.
    // T/L/J/S/Z use the same centre offset in both engines.  The simulator's
    // I piece uses a 3x3-style half-cell centre, so its anchor is shifted
    // against v3core's 4-cell rotation centre by rotation:
    //   rot0: x+1, y+0; rot1: x+2, y+0; rot2: x+2, y-1; rot3: x+1, y-1.
    const I_V3_X_OFFSET = [1, 2, 2, 1];
    const I_V3_Y_OFFSET = [0, 0, -1, -1];
    function simToV3Placement(player) {
        const piece = player.player.pieceType;
        const rotation = ((Number(player.player.rotation) % 4) + 4) % 4;
        const simX = Math.round(player.player.x);
        const simY = Math.round(player.player.y);
        const rawSpin = player.checkForTSpin();
        const spin = rawSpin === 'TSPIN' ? 'full' : (rawSpin === 'MINI_TSPIN' ? 'mini' : 'none');
        const isI = piece === 'I';
        return {
            piece,
            rot: rotation,
            x: simX + (isI ? I_V3_X_OFFSET[rotation] : 0),
            y: (BOARD_HEIGHT - 1) - simY + (isI ? I_V3_Y_OFFSET[rotation] : 0),
            spin
        };
    }
    window.simToV3Placement = simToV3Placement;

    function formatPlacement(p) {
        if (!p) return '-';
        return `${p.piece} rot${p.rot} x${p.x} y${p.y} ${p.spin}`;
    }

    function placementMatches(expected, actual) {
        if (!expected || !actual) return false;
        return expected.piece === actual.piece
            && Number(expected.rot) === Number(actual.rot)
            && Number(expected.x) === Number(actual.x)
            && Number(expected.y) === Number(actual.y)
            && String(expected.spin || 'none') === String(actual.spin || 'none');
    }

    function runRoute(fixture, route) {
        const rules = fixture.rules || {};
        const frameMs = Number.isFinite(Number(rules.frame_ms)) && Number(rules.frame_ms) > 0
            ? Number(rules.frame_ms)
            : 16.67;

        // Case rules mapped onto the engine's settings.
        gameSettings.lockdownMode = 'extended';
        gameSettings.lockDelay = Number.isFinite(Number(rules.lock_ms)) ? Number(rules.lock_ms) : 500;
        gameSettings.lockResets = Number.isFinite(Number(rules.max_resets)) ? Number(rules.max_resets) : 15;
        gameSettings.gravity = Number.isFinite(Number(rules.gravity_ms)) ? Number(rules.gravity_ms) : 1000;
        gameSettings.sdf = Number.isFinite(Number(rules.soft_ms)) ? Number(rules.soft_ms) : 50;
        gameSettings.spawnDelay = 0;
        gameSettings.lineClearDelay = 0;
        gameSettings.garbageGrace = 1000;
        gameSettings.garbageRandomness = 0.3;
        gameSettings.das = 140;
        gameSettings.arr = 30;
        gameSettings.maxNext = 10;
        gameSettings.touchControlsEnabled = false;
        gameSettings.touchControlType = 'button';
        gameSettings.debugEnabled = false;
        gameSettings.pieceForPieceMode = false;
        gameSettings.banPC = false;
        gameSettings.aiThinkTime = 50;
        gameSettings.aiMoveDelay = 50;
        gameSettings.aiSdfDelay = 50;

        // engine global state stubs
        gameState = 'CHECKING'; // skips replay/game-history logging in lockPiece
        gameMode = '1P';
        gameStartTime = 0;
        players = [];
        gameHistoryLog = [];
        analysisData = [];

        const routeSteps = Array.isArray(route.steps) ? route.steps : [];
        const usesHold = routeSteps.some(step => String(step && step.action || '').toUpperCase() === 'HOLD');
        const holdIsEmpty = fixture.hold === undefined || fixture.hold === null;
        const holdTargetPiece = (holdIsEmpty && usesHold && route.placement && route.placement.piece && route.placement.piece !== fixture.piece)
            ? route.placement.piece
            : null;

        editorData.p1 = {
            board: buildSimBoard(fixture.board),
            nextQueue: makeDeterministicQueue(fixture.piece, holdTargetPiece),
            hold: fixture.hold === undefined ? null : fixture.hold,
            viewY: BOARD_HEIGHT - BOARD_VISIBLE_HEIGHT,
            activeColor: 'I',
            nextInsertionIndex: -1
        };

        checkClockMs = 0;
        const player = new Player('1', 0, {}, 0, false);
        player.keys = {};

        let lockRecord = null;
        const originalLockPiece = player.lockPiece.bind(player);
        player.lockPiece = function () {
            if (!lockRecord && this.player.pieceType) {
                lockRecord = {
                    sim: { x: this.player.x, y: this.player.y, rot: this.player.rotation, piece: this.player.pieceType },
                    placement: simToV3Placement(this),
                    used_hold: this.holdActionUsed === true,
                    lock_at_ms: checkClockMs
                };
            }
            return originalLockPiece();
        };

        const steps = routeSteps;
        player.startTimedRoute(steps, { routeStartedAtMs: 0 });

        const expectedLock = Number(route.lock_at_ms);
        const maxMs = (Number.isFinite(expectedLock) && expectedLock >= 0 ? expectedLock : 0) + 5000;
        const maxFrames = Math.ceil(maxMs / frameMs) + 5;
        for (let frame = 1; frame <= maxFrames && !lockRecord; frame++) {
            checkClockMs = frame * frameMs;
            player.update(frameMs);
            if (player.gameOver || player.gameClear) break;
        }

        const placementOk = placementMatches(route.placement, lockRecord && lockRecord.placement);
        const holdExpected = route.used_hold === undefined ? (lockRecord ? lockRecord.used_hold : null) : route.used_hold;
        const holdOk = lockRecord ? (Boolean(holdExpected) === Boolean(lockRecord.used_hold)) : false;
        const timeOk = !!lockRecord && Number.isFinite(expectedLock)
            && Math.abs(lockRecord.lock_at_ms - expectedLock) <= frameMs + 1e-6;
        const ok = !!lockRecord && placementOk && holdOk && timeOk;
        return {
            ok,
            placementOk,
            holdOk,
            timeOk,
            actual: lockRecord,
            frameMs,
            expectedLock,
            holdExpected
        };
    }

    // debugging: replay one route of a case recorded elsewhere (e.g. a live simulator game)
    window.stallCheckRunRoute = runRoute;

    let passedCases = 0;
    let totalCases = 0;
    let passedRoutes = 0;
    let totalRoutes = 0;

    function renderResults(fixtures, sourceLabel) {
        const tbody = document.getElementById('results-body');
        const summary = document.getElementById('summary');
        const routeSummary = document.getElementById('route-summary');
        const sourceInfo = document.getElementById('source-info');
        const errorDiv = document.getElementById('error');
        tbody.innerHTML = '';
        errorDiv.textContent = '';
        sourceInfo.textContent = sourceLabel || '';

        passedCases = 0; totalCases = 0; passedRoutes = 0; totalRoutes = 0;
        const rows = [];

        for (const fixture of fixtures) {
            const routes = Array.isArray(fixture.routes) ? fixture.routes : [];
            let allRoutesPass = true;
            totalCases++;
            routes.forEach((route, routeIndex) => {
                totalRoutes++;
                let result;
                try {
                    result = runRoute(fixture, route);
                } catch (err) {
                    result = { ok: false, error: err && err.stack ? err.stack : String(err), actual: null, frameMs: Number(fixture.rules && fixture.rules.frame_ms) || 16.67, expectedLock: route.lock_at_ms };
                }
                if (result.ok) { passedRoutes++; } else { allRoutesPass = false; }
                const label = routes.length > 1 ? `${fixture.id}#${routeIndex}` : String(fixture.id);
                const expectedPlacementText = formatPlacement(route.placement);
                const expectedHold = route.used_hold === undefined ? '-' : (route.used_hold ? 'hold' : 'no-hold');
                const actual = result.actual;
                const actualPlacementText = actual
                    ? `${formatPlacement(actual.placement)} ${actual.used_hold ? 'hold' : 'no-hold'}`
                    : 'no lock';
                const expectedLockText = Number.isFinite(Number(route.lock_at_ms)) ? Number(route.lock_at_ms).toFixed(2) : '-';
                const actualLockText = actual ? actual.lock_at_ms.toFixed(2) : '-';
                const resultText = result.ok
                    ? 'OK'
                    : (result.error ? `NG (error) ${result.error}` : `NG (${[result.placementOk ? null : 'placement', result.holdOk ? null : 'hold', result.timeOk ? null : 'lock time'].filter(Boolean).join(', ')})`);
                rows.push(
                    `<tr>` +
                    `<td>${escapeHtml(label)}</td>` +
                    `<td>${escapeHtml(expectedPlacementText)} <span class="muted">(${escapeHtml(expectedHold)})</span></td>` +
                    `<td>${escapeHtml(expectedLockText)}</td>` +
                    `<td>${escapeHtml(actualPlacementText)}</td>` +
                    `<td>${escapeHtml(actualLockText)}</td>` +
                    `<td class="${result.ok ? 'ok' : 'ng'}">${escapeHtml(resultText)}</td>` +
                    `</tr>`
                );
            });
            if (routes.length === 0) allRoutesPass = false;
            if (allRoutesPass) passedCases++;
        }

        tbody.innerHTML = rows.join('');
        summary.textContent = `PASS ${passedCases} / ${totalCases}`;
        summary.className = passedCases === totalCases && totalCases > 0 ? 'pass' : 'fail';
        summary.title = `routes: ${passedRoutes} / ${totalRoutes}`;
        if (routeSummary) {
            routeSummary.textContent = `routes: ${passedRoutes} / ${totalRoutes}（ケースは全 route が OK のとき合格）`;
        }
    }

    function escapeHtml(value) {
        return String(value).replace(/[&<>"']/g, ch => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch]));
    }

    function readLocalFile(file) {
        return new Promise((resolve, reject) => {
            const reader = new FileReader();
            reader.onload = () => {
                try {
                    const parsed = JSON.parse(String(reader.result));
                    if (!Array.isArray(parsed)) throw new Error('fixture file must be a JSON array');
                    resolve(parsed);
                } catch (err) { reject(err); }
            };
            reader.onerror = () => reject(reader.error || new Error('file read failed'));
            reader.readAsText(file);
        });
    }

    function tryFetchJson(url) {
        return fetch(url, { cache: 'no-store' })
            .then(response => {
                if (!response.ok) throw new Error(`HTTP ${response.status}`);
                return response.json();
            })
            .then(data => {
                if (!Array.isArray(data)) throw new Error('fixture file must be a JSON array');
                return data;
            })
            .catch(() => new Promise(resolve => {
                // file:// in some browsers allows XHR even when fetch is blocked.
                try {
                    const xhr = new XMLHttpRequest();
                    xhr.open('GET', url, true);
                    xhr.onload = () => {
                        try {
                            if (xhr.status === 0 || xhr.status === 200) {
                                const parsed = JSON.parse(xhr.responseText);
                                resolve(Array.isArray(parsed) ? parsed : null);
                                return;
                            }
                        } catch (e) { /* fall through */ }
                        resolve(null);
                    };
                    xhr.onerror = () => resolve(null);
                    xhr.send();
                } catch (e) { resolve(null); }
            }));
    }

    async function loadAndRun() {
        const errorDiv = document.getElementById('error');
        errorDiv.textContent = '';
        const fixtures = await tryFetchJson('./stall-fixtures.json');
        if (Array.isArray(fixtures)) {
            renderResults(fixtures, '読み込み元: ./stall-fixtures.json');
            return;
        }
        if (Array.isArray(window.STALL_FIXTURES_FALLBACK)) {
            renderResults(
                window.STALL_FIXTURES_FALLBACK,
                '読み込み元: 組み込みの手書きケース（stall-fixtures.json を fetch できませんでした。file:// で開いた場合は「ローカルの fixture を選ぶ」から stall-fixtures.json を選択してください）'
            );
            return;
        }
        document.getElementById('summary').textContent = 'PASS 0 / 0';
        document.getElementById('summary').className = 'fail';
        errorDiv.textContent = 'stall-fixtures.json を読み込めませんでした。ローカルの fixture ファイルを選択してください。';
    }

    const clockOk = installFakeClock();
    if (!clockOk) {
        document.getElementById('error').textContent = 'performance.now を固定クロックに差し替えられませんでした。';
    }

    // ---------------------------------------------------------------------
    // Interrupt / re-choose path checks (no wasm needed: a fake AI worker
    // records the messages the simulator sends).
    // ---------------------------------------------------------------------
    function runInterruptChecks() {
        const tbody = document.getElementById('interrupt-body');
        const summary = document.getElementById('interrupt-summary');
        if (!tbody || !summary) return;
        const rows = [];
        let passed = 0;
        let total = 0;
        const record = (name, ok, detail) => {
            total++;
            if (ok) passed++;
            rows.push(`<tr><td>${escapeHtml(name)}</td><td class="${ok ? 'ok' : 'ng'}">${escapeHtml(ok ? 'OK' : 'NG ' + (detail || ''))}</td></tr>`);
        };
        const assert = (cond, message) => { if (!cond) throw new Error(message || 'assertion failed'); };

        // Keep the global engine settings deterministic for these checks.
        gameSettings.lockdownMode = 'extended';
        gameSettings.lockDelay = 500;
        gameSettings.lockResets = 15;
        gameSettings.gravity = 1000;
        gameSettings.sdf = 50;
        gameSettings.spawnDelay = 0;
        gameSettings.lineClearDelay = 0;
        gameSettings.garbageGrace = 1000;
        gameSettings.garbageRandomness = 0.3;
        gameSettings.das = 140;
        gameSettings.arr = 30;
        gameSettings.maxNext = 10;
        gameSettings.touchControlsEnabled = false;
        gameSettings.touchControlType = 'button';
        gameSettings.debugEnabled = false;
        gameSettings.pieceForPieceMode = false;
        gameSettings.banPC = false;
        gameSettings.aiThinkTime = 0;
        gameSettings.aiMoveDelay = 0;
        gameSettings.aiSdfDelay = 0;
        gameSettings.aiNodeLimit = 5000;
        gameState = 'PLAYING';
        gameMode = '1P';
        gameStartTime = 0;
        players = [];
        gameHistoryLog = [];
        analysisData = [];
        checkClockMs = 1000;

        const savedWorker = window.Worker;
        class RecordingWorker {
            constructor(url) {
                this.url = url;
                this.messages = [];
                this.onmessage = null;
            }
            postMessage(message) {
                this.messages.push(message);
            }
        }
        window.Worker = RecordingWorker;
        let player = null;
        try {
            editorData.p1 = {
                board: buildSimBoard([]),
                nextQueue: ['T', 'I', 'O', 'S', 'Z', 'J', 'L', 'T', 'I', 'O'],
                hold: null,
                viewY: BOARD_HEIGHT - BOARD_VISIBLE_HEIGHT,
                activeColor: 'I',
                nextInsertionIndex: -1
            };
            player = new Player('1', 0, {}, 0, true, 'cold-clear');
        } finally {
            if (savedWorker === undefined) delete window.Worker;
            else window.Worker = savedWorker;
        }
        if (!player) {
            record('create AI player', false, 'constructor failed');
        } else {
            const originalExecuteAiMove = player.executeAiMove;
            // 1. rechooseFromCurrentState sends the worker the current piece state.
            try {
                player.board = buildSimBoard([]);
                player.player.pieceType = 'T';
                player.player.x = 2;
                player.player.y = 5;
                player.player.rotation = 2;
                player.holdActionUsed = true;
                player.canHold = false;
                player.pendingGarbage = 0;
                player.garbageQueue = [];
                player.aiWorker.messages.length = 0;
                player.rechooseFromCurrentState('test');
                const msg = player.aiWorker.messages.at(-1);
                assert(msg && msg.type === 'rechoose', 'no rechoose message');
                assert(msg.state && msg.state.x === 2 && msg.state.y === 5 && msg.state.rotation === 2, 'wrong state');
                assert(msg.alreadyHeld === true, 'alreadyHeld missing');
                assert(msg.waitMax === false, 'rechoose must not wait');
                assert(msg.currentPiece === 'T' && msg.canHold === false, 'wrong snapshot');
                assert(msg.requestId === player.aiRequestId, 'requestId mismatch');
                record('rechoose sends current piece state to the worker', true);
            } catch (err) { record('rechoose sends current piece state to the worker', false, err.message); }

            // 2. Reachable plan (no garbage rise): keep the plan and use the route fallback for unreachable targets.
            try {
                const calls = [];
                player.executeAiMove = (move, options) => { calls.push({ kind: 'execute', move, options }); };
                player.rechooseFromCurrentState = reason => { calls.push({ kind: 'rechoose', reason }); return true; };
                player.route = { steps: [], index: 0, garbageRose: false };
                player.routeMove = { piece: 'T', hold: false, rotation: 0, x: 3, y: 0, route: [], lockAtMs: 100, requestId: 9 };
                player.holdActionUsed = false;
                assert(player.interruptRoute('attack') === true, 'interrupt did not fire');
                assert(player.route === null, 'route not cleared');
                assert(calls.length === 1 && calls[0].kind === 'execute', 'reachable plan must keep the plan');
                assert(calls[0].options && calls[0].options.rechooseFromState === true, 'missing unreachable fallback option');
                record('reachable plan is kept after an attack interrupt', true);
            } catch (err) { record('reachable plan is kept after an attack interrupt', false, err.message); }

            // 3. Garbage rose during the route: re-choose even if the old target would still be reachable.
            try {
                const calls = [];
                player.executeAiMove = () => { calls.push({ kind: 'execute' }); };
                player.rechooseFromCurrentState = reason => { calls.push({ kind: 'rechoose', reason }); return true; };
                player.holdActionUsed = false;
                player.board = buildSimBoard([]);
                player.player.pieceType = 'T';
                player.player.x = 3;
                player.player.y = 10;
                player.player.rotation = 0;
                player.startTimedRoute([], { piece: 'T', hold: false, rotation: 0, x: 3, y: 0, route: [], lockAtMs: 100 });
                player.pendingGarbage = 1;
                player.riseGarbage();
                assert(calls.length === 1 && calls[0].kind === 'rechoose', 'garbage rise must re-choose');
                assert(calls[0].reason === 'garbage rose', 'wrong re-choose reason: ' + calls[0].reason);
                assert(player.route === null, 'route survived garbage rise');
                record('garbage rise during a route re-chooses from the current state', true);
            } catch (err) { record('garbage rise during a route re-chooses from the current state', false, err.message); }

            // 4. executeAiMove falls back to re-choose only when asked (route interrupt) and the target is unreachable.
            const unreachableCheck = async (withFallback) => {
                const calls = [];
                gameState = 'PLAYING';
                player.executeAiMove = originalExecuteAiMove;
                player.board = buildSimBoard([]);
                player.gameOver = false;
                player.gameClear = false;
                player.isAiThinking = true;
                player.aiRequestId = 7;
                player.canHold = true;
                player.holdActionUsed = false;
                player.player.pieceType = 'T';
                player.player.x = 3;
                player.player.y = 19;
                player.player.rotation = 0;
                player.findShortestPath_forAI = () => null;
                player.rechooseFromCurrentState = reason => { calls.push({ kind: 'rechoose', reason }); return true; };
                player.invalidateAiSearch = reason => { calls.push({ kind: 'invalidate', reason }); };
                await player.executeAiMove({
                    requestId: 7, piece: 'T', hold: false, rotation: 0, x: 3, y: 0, spin: null, decisionWaitMs: 0
                }, { rechooseFromState: withFallback });
                return calls;
            };
            Promise.resolve()
                .then(() => unreachableCheck(true))
                .then(calls => {
                    const ok = calls.length === 1 && calls[0].kind === 'rechoose' && calls[0].reason === 'unreachable placement';
                    record('unreachable planned target re-chooses from the current state', ok, JSON.stringify(calls));
                })
                .catch(err => record('unreachable planned target re-chooses from the current state', false, err.message))
                .then(() => unreachableCheck(false))
                .then(calls => {
                    const ok = calls.length === 1 && calls[0].kind === 'invalidate';
                    record('normal (non-route) unreachable placement keeps the old invalidate path', ok, JSON.stringify(calls));
                })
                .catch(err => record('normal (non-route) unreachable placement keeps the old invalidate path', false, err.message))
                .then(() => {
                    tbody.innerHTML = rows.join('');
                    summary.textContent = `PASS ${passed} / ${total}`;
                    summary.className = passed === total && total > 0 ? 'pass' : 'fail';
                });
        }
    }
    runInterruptChecks();

    const fileInput = document.getElementById('fixture-file');
    fileInput.addEventListener('change', async (event) => {
        const file = event.target.files && event.target.files[0];
        if (!file) return;
        try {
            const parsed = await readLocalFile(file);
            renderResults(parsed, `読み込み元: ${file.name}`);
        } catch (err) {
            document.getElementById('error').textContent = `fixture の読み込み失敗: ${err && err.message ? err.message : err}`;
        }
    });
    document.getElementById('reload-btn').addEventListener('click', () => loadAndRun());

    loadAndRun();
})();
