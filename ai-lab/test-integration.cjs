'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const crypto = require('node:crypto');
const { load } = require('./simulator.cjs');

test('no AI model blocks 1P start; debug-only models need debug mode; current NEXT10 remains intact', () => {
  const loaded = load();
  const result = vm.runInContext(`({
    standard: aiStartBlockReason('1P', true, 'cold-clear'),
    integer: aiStartBlockReason('1P', true, 'integer-ai'),
    ren: aiStartBlockReason('1P', true, 'ren-ai'),
    gaGone: normalizeAiModelId('ga-v1'),
    renHidden: normalizeAiModelId('ren-ai'),
    next: gameSettings.maxNext
  })`, loaded.context);
  for (const key of ['standard', 'integer', 'ren']) assert.equal(result[key], '');
  assert.equal(result.gaGone, 'cold-clear');
  assert.equal(result.renHidden, 'cold-clear');
  assert.equal(result.next, 10);
  const bootstrap = fs.readFileSync(path.join(__dirname, '../simulator/app/bootstrap.js'), 'utf8');
  assert.equal((bootstrap.match(/const aiBlockReason = aiStartBlockReason\(/g) || []).length, 2, 'start and retry both guard before construction');
});
