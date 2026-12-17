/* Node VM adapter around simulator/app/runtime-config.js + player-engine.js (AZ-PREP-TASKS P0-4).
 * Loaded into a vm context after those two scripts. Exposes globalThis.__rulesGolden with:
 *   shapeCells(piece, rot, x, y)  -> [[x, yTop], ...] (the cells lockPiece would write)
 *   runCase(caseData)             -> JS engine result for one generated case
 * The adapter only drives the simulator's own Player methods with a fake clock; it does not change them.
 */
(function (global) {
    'use strict';

    global.playerInputSuspended = () => false;
    global.logCurrentGameState = () => {};
    global.gamepadBindingPressed = () => false;
    global.gamepadIndexForBinding = () => 0;
    global.virtualController = { isButtonPressed: () => false };
    if (!global.window) global.window = {};
    global.window.PCFinder = undefined;
    global.window.recordReplayLock = undefined;
    global.gameState = 'TEST';
    global.gameStartTime = 1;
    global.players = [];

    const EMPTY_BOARD = () => Array.from({ length: 40 }, () => Array(10).fill(null));

    function shapeCells(piece, rot, x, y) {
        const shape = Player.prototype.getShape.call(null, piece, rot);
        return shape.map(([bx, by]) => [Math.floor(x + bx), Math.floor(y + by)]);
    }

    function boardFromMasks(masksBottom) {
        const b = EMPTY_BOARD();
        for (let y = 0; y < 40; y++) {
            const mask = masksBottom[y] | 0;
            for (let x = 0; x < 10; x++) {
                if ((mask >> x) & 1) b[39 - y][x] = '#';
            }
        }
        return b;
    }

    function masksFromBoard(board) {
        const out = new Array(40).fill(0);
        for (let yTop = 0; yTop < 40; yTop++) {
            const row = board[yTop];
            let bits = 0;
            for (let x = 0; x < 10; x++) {
                const c = row[x];
                if (c !== null && c !== undefined && c !== 0 && c !== false && c !== '') bits |= 1 << x;
            }
            out[39 - yTop] = bits;
        }
        return out;
    }

    function freshPlayer(id) {
        editorData[`p${id}`].board = EMPTY_BOARD();
        editorData[`p${id}`].nextQueue = [];
        const p = new Player(id, 0, keyBindings.p1, 0, false);
        return p;
    }

    function preparePlayer(p, pin) {
        p.board = boardFromMasks(pin.board);
        p.player = { x: pin.x, y: pin.y, pieceType: pin.piece, rotation: pin.rot };
        p.nextQueue = ['I', 'O', 'T', 'L', 'J', 'S', 'Z', 'I', 'O', 'T'];
        p.holdPiece = null;
        p.canHold = true;
        p.holdActionUsed = false;
        p.isAi = false;
        p.isAiThinking = false;
        p.route = null;
        p.gameOver = false;
        p.gameClear = false;
        p.isClearingLine = false;
        p.isSpawning = false;
        p.lineClearDelayTimer = 0;
        p.lineClearDelayEndsAtMs = null;
        p.spawnDelayTimer = 0;
        p.spawnDelayEndsAtMs = null;
        p.linesClearedLastLock = 0;
        p.specialMoveText = [];
        p.customGhosts = [];
        p.activeRuleHooks = {};
        p.ruleWorker = null;
        p.lastLockAtMs = 0;
        p.pendingGarbage = pin.pending || 0;
        p.garbageQueue = (pin.incoming || []).map(g => ({
            lines: g.lines,
            receivedTime: g.confirmAt - gameSettings.garbageGrace
        }));
        p.ren = pin.ren;
        p.isB2B = !!pin.b2b;
        p.lastMoveWasRotation = !!pin.lastRot;
        p.lastSrsKickIndex = pin.kick5 ? 4 : 0;
        p.pieceStartedAtMs = performance.now();
        p.averagePieceMs = 350;
        p.pieceCount = 0;
        p.measuredPieceCount = 0;
        p.lockTimer = 0;
        p.lockdownResets = 0;
        p.lockdownLowestRow = null;
        p.gravityTimer = gameSettings.gravity;
        p.dasTimer = 0;
        p.arrTimer = 0;
        p.sdfTimer = 0;
        p.dasDirection = 0;
        p.lastGarbageHoleX = -1;
        p.keys = {};
        p.specialMoveTextTimer = 0;
        p.stats = {
            tSpinSingle: 0, tSpinDouble: 0, tSpinTriple: 0,
            miniTSpinSingle: 0, miniTSpinDouble: 0,
            perfectClear: 0, tetris: 0, ren: -1
        };
    }

    function runSingle(c) {
        const pin = c.p0;
        __fakeNow = pin.lockTime;
        const p = freshPlayer('1');
        preparePlayer(p, pin);
        players = [p];
        p.opponent = null;
        gameState = 'TEST';
        gameStartTime = 1;
        gameSettings.debugEnabled = true;
        analysisData = [];
        const spinStr = p.checkForTSpin();
        const spin = spinStr === 'TSPIN' ? 2 : (spinStr === 'MINI_TSPIN' ? 1 : 0);
        p.lockPiece();
        let lines = 0;
        let attack = 0;
        for (const e of analysisData) {
            if (e && e.type === 'action' && e.playerId === '1') {
                lines = e.lines;
                attack = e.attack;
            }
        }
        const isPc = lines > 0 && p.board.every(row => row.every(cell => cell === null));
        return {
            board: masksFromBoard(p.board),
            spin,
            lines,
            attack,
            pc: isPc ? 1 : 0,
            b2b: p.isB2B ? 1 : 0,
            ren: p.ren,
            alive: p.gameOver ? 0 : 1
        };
    }

    function runCancel(c) {
        const pins = [c.p0, c.p1];
        const T = pins[0].lockTime;
        __fakeNow = T;
        const p0 = freshPlayer('1');
        const p1 = freshPlayer('2');
        preparePlayer(p0, pins[0]);
        preparePlayer(p1, pins[1]);
        p0.opponent = p1;
        p1.opponent = p0;
        players = [p0, p1];
        gameState = 'PLAYING';
        gameStartTime = 1;
        gameSettings.debugEnabled = true;
        resetGarbageDeliveryBatch();
        analysisData = [];
        p0.processGarbageQueue();
        p1.processGarbageQueue();
        p0.lockPiece();
        p1.lockPiece();
        const preFlush = [p0.garbageQueue.length, p1.garbageQueue.length];
        flushGarbageDeliveryBatch();
        const ps = [p0, p1];
        const raw = { '1': { lines: 0, attack: 0 }, '2': { lines: 0, attack: 0 } };
        for (const e of analysisData) {
            if (e && e.type === 'action' && raw[e.playerId]) {
                raw[e.playerId].lines = e.lines;
                raw[e.playerId].attack = e.attack;
            }
        }
        const result = {};
        for (let i = 0; i < 2; i++) {
            const p = ps[i];
            const deliveredHere = p.garbageQueue.slice(preFlush[i]).reduce((a, g) => a + g.lines, 0);
            const rawAtk = raw[p.id].attack;
            result[`p${i}`] = {
                board: masksFromBoard(p.board),
                b2b: p.isB2B ? 1 : 0,
                ren: p.ren,
                lines: raw[p.id].lines,
                attack: rawAtk,
                sent: deliveredHere, // amount this player delivered to the other in this lock
                pending: p.pendingGarbage,
                incoming: p.garbageQueue.map(g => ({
                    lines: g.lines,
                    confirmAt: g.receivedTime + gameSettings.garbageGrace
                })),
                cx: Math.max(0, rawAtk - deliveredHere),
                alive: p.gameOver ? 0 : 1
            };
        }
        // deliveredHere is what the OTHER player sent to me; sent[i] is what I sent to the other.
        result.p0.sent = ps[1].garbageQueue.slice(preFlush[1]).reduce((a, g) => a + g.lines, 0);
        result.p1.sent = ps[0].garbageQueue.slice(preFlush[0]).reduce((a, g) => a + g.lines, 0);
        result.p0.cx = Math.max(0, result.p0.attack - result.p0.sent);
        result.p1.cx = Math.max(0, result.p1.attack - result.p1.sent);
        return result;
    }

    function runRise(c) {
        const pin = c.p0;
        const T = pin.lockTime;
        __fakeNow = T;
        const p = freshPlayer('1');
        preparePlayer(p, pin);
        // A two-player match has an opponent, so the player's clear attack cancels its own pending /
        // incoming garbage before the line-clear delay ends (same as v3core::game's match loop).
        const op = {
            gameOver: false,
            opponent: p,
            garbageQueue: [],
            pendingGarbage: 0,
            addGarbage(lines) { this.garbageQueue.push({ lines, receivedTime: performance.now() }); }
        };
        players = [p, op];
        p.opponent = op;
        gameState = 'PLAYING';
        gameStartTime = 0;
        gameSettings.debugEnabled = false;
        resetGarbageDeliveryBatch();
        p.processGarbageQueue(); // updateFrame processes the queue before a lock on the same frame
        __randomFn = () => 0.5; // deterministic holes; only row counts/timing are compared
        const riseEvents = [];
        const origRise = p.riseGarbage.bind(p);
        p.riseGarbage = function () {
            if (this.pendingGarbage <= 0) return origRise();
            const pendingBefore = this.pendingGarbage;
            const board = this.board;
            let pushed = 0;
            const origPush = board.push;
            board.push = function (...args) {
                pushed += args.length;
                return origPush.apply(this, args);
            };
            let ret;
            try {
                ret = origRise();
            } finally {
                delete board.push;
            }
            riseEvents.push({
                time: __fakeNow,
                pendingBefore,
                rowsAdded: pushed,
                gameOver: !!this.gameOver
            });
            return ret;
        };
        p.lockPiece(); // lines == 0 may call riseGarbage immediately at T
        const horizon = T + gameSettings.lineClearDelay + 1200;
        let guard = 0;
        while (__fakeNow < horizon && guard++ < 100000) {
            const dt = Math.min(10, horizon - __fakeNow);
            __fakeNow += dt;
            p.updateFrame(dt);
            if (p.gameOver) break;
        }
        const ev = riseEvents.length ? riseEvents[0] : null;
        return {
            riseTime: ev ? ev.time : -1,
            riseEventCount: riseEvents.length,
            rowsRisen: riseEvents.reduce((a, e) => a + e.rowsAdded, 0),
            alive: p.gameOver ? 0 : 1,
            pending: p.pendingGarbage,
            incomingTotal: p.garbageQueue.reduce((a, g) => a + g.lines, 0),
            board: masksFromBoard(p.board)
        };
    }

    global.__rulesGolden = {
        shapeCells,
        runCase(c) {
            if (c.kind === 'single' || c.kind === 'lockout') return runSingle(c);
            if (c.kind === 'cancel') return runCancel(c);
            if (c.kind === 'rise') return runRise(c);
            throw new Error('unknown case kind ' + c.kind);
        }
    };
})(globalThis);
