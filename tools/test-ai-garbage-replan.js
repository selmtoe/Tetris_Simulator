/* Run with Node.js: node tools/test-ai-garbage-replan.js */

'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { performance } = require('perf_hooks');

const assert = (condition, message) => {
    if (!condition) throw new Error(message);
};

const context = vm.createContext({
    console,
    performance,
    setTimeout,
    clearTimeout,
    BOARD_WIDTH: 10,
    BOARD_HEIGHT: 40,
    gameState: 'PLAYING',
    gameSettings: {
        aiMoveDelay: 0,
        aiSdfDelay: 0,
        debugEnabled: false,
        garbageRandomness: 0
    },
    document: { getElementById: () => null }
});

const source = fs.readFileSync(path.join(__dirname, '../simulator/app/player-engine.js'), 'utf8');
vm.runInContext(`${source}\nglobalThis.PlayerUnderTest = Player;`, context);
const Player = context.PlayerUnderTest;
const emptyBoard = () => Array.from({ length: 40 }, () => Array(10).fill(null));

function makeAi(aiModel = 'cold-clear') {
    const messages = [];
    const player = Object.create(Player.prototype);
    Object.assign(player, {
        isAi: true,
        isAiThinking: true,
        aiRequestId: 11,
        aiRequestStartedAtMs: new Map([[11, 0]]),
        aiSearchInitialized: true,
        aiWorker: { postMessage: message => messages.push(message) },
        aiModel,
        gameOver: false,
        board: emptyBoard(),
        player: { pieceType: 'T', x: 3, y: 20, rotation: 0 },
        canHold: true,
        lastGarbageHoleX: 4
    });
    return { player, messages };
}

(async () => {
    const risen = makeAi();
    risen.player.pendingGarbage = 2;
    risen.player.riseGarbage();

    assert(risen.player.pendingGarbage === 0, 'Applied garbage was not consumed.');
    assert(risen.player.aiRequestId === 12, 'Garbage rise did not invalidate the current AI request.');
    assert(!risen.player.isAiThinking && !risen.player.aiSearchInitialized, 'Garbage rise retained stale AI state.');
    assert(risen.player.aiRequestStartedAtMs.size === 0, 'Garbage rise retained stale request timing.');
    assert(risen.messages.some(message => message.type === 'reset'), 'Garbage rise did not reset the Cold Clear worker.');
    // One rise is one block: with garbageRandomness 0 both rows share one hole column
    // (each separate rise starts in a fresh random column, as in PPT2).
    const risenRows = risen.player.board.slice(-2);
    assert(risenRows.every(row => row.filter(Boolean).length === 9), 'Garbage rows were not applied as expected.');
    assert(risenRows[0].indexOf(null) === risenRows[1].indexOf(null), 'Garbage rows of one rise did not share a hole column.');

    const ownRisen = makeAi('ren-ai');
    ownRisen.player.pendingGarbage = 2;
    ownRisen.player.riseGarbage();
    assert(ownRisen.player.aiRequestId === 12, 'REN AI garbage rise did not invalidate the current request.');
    assert(ownRisen.messages.some(message => message.type === 'reset'), 'REN AI retained a stale search after garbage rose.');
    assert(ownRisen.player.aiRequestStartedAtMs.size === 0, 'REN AI retained stale request timing.');

    const unreachable = makeAi();
    unreachable.player.findShortestPath_forAI = () => null;
    unreachable.player.getShape = () => [[0, 0]];
    unreachable.player.lockPiece = () => { throw new Error('Unreachable placement was locked.'); };
    await unreachable.player.executeAiMove({ requestId: 11, piece: 'T', x: 7, y: 35, rotation: 0 });

    assert(unreachable.player.player.x === 3 && unreachable.player.player.y === 20, 'Unreachable placement teleported the active piece.');
    assert(!unreachable.messages.some(message => message.type === 'commit'), 'Unreachable placement was committed to Cold Clear.');
    assert(unreachable.messages.some(message => message.type === 'reset'), 'Unreachable placement did not request a fresh search.');

    const staleTarget = makeAi();
    staleTarget.player.findShortestPath_forAI = () => [];
    staleTarget.player.getShape = () => [[0, 0]];
    staleTarget.player.board[35][7] = 'G';
    staleTarget.player.lockPiece = () => { throw new Error('Occupied placement was locked.'); };
    await staleTarget.player.executeAiMove({ requestId: 11, piece: 'T', x: 7, y: 35, rotation: 0 });

    assert(staleTarget.player.player.x === 3 && staleTarget.player.player.y === 20, 'Occupied placement teleported the active piece.');
    assert(!staleTarget.messages.some(message => message.type === 'commit'), 'Occupied placement was committed to Cold Clear.');

    const valid = makeAi();
    let locks = 0;
    valid.player.findShortestPath_forAI = () => [];
    valid.player.getShape = () => [[0, 0]];
    valid.player.lockPiece = () => { locks++; };
    await valid.player.executeAiMove({ requestId: 11, piece: 'T', x: 7, y: 35, rotation: 0 });

    assert(valid.player.player.x === 7 && valid.player.player.y === 35, 'Valid placement was not applied.');
    assert(valid.messages.some(message => message.type === 'commit'), 'Valid placement was not committed to Cold Clear.');
    assert(locks === 1, 'Valid placement was not locked exactly once.');

    console.log(JSON.stringify({ passed: true, cases: 5 }, null, 2));
})().catch(error => {
    console.error(error.stack || error);
    process.exitCode = 1;
});
