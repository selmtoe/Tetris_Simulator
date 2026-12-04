// Repeatable real-browser end-to-end test; no mocked decoder or inference.
const fs = require('node:fs');
const path = require('node:path');
const {chromium} = require(process.env.PLAYWRIGHT_MODULE ||
  'C:/Users/hirom/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
async function main() {
  const [casePath, outputPath, provider = 'webgpu'] = process.argv.slice(2);
  if (!casePath || !outputPath) throw new Error('Usage: node test-browser.cjs case.json output.json [webgpu|wasm|auto]');
  const specification = JSON.parse(fs.readFileSync(casePath, 'utf8').replace(/^\uFEFF/, ''));
  const browser = await chromium.launch({channel: 'msedge', headless: true});
  const context = await browser.newContext({viewport: {width: 1200, height: 1000}});
  const page = await context.newPage();
  const errors = [], requests = [];
  page.on('pageerror', error => { errors.push(error.message); console.log('page_error', error.message); });
  page.on('request', request => requests.push({url: request.url(), method: request.method()}));
  page.on('console', message => { if (message.type() === 'error') console.log('console_error', message.text().slice(0, 1000)); });
  try {
    await page.goto(process.env.BROWSER_TEST_URL || 'http://127.0.0.1:8768');
    await page.locator('#file').setInputFiles(specification.source);
    await page.evaluate(({ranges, provider, detectOnly, diagnostics}) => window.startAnalysis({provider, ranges, detectOnly, diagnostics}),
      {ranges: specification.ranges, detectOnly: specification.detectOnly, diagnostics: specification.diagnostics, provider});
    const started = Date.now(); let last = 0, savedMatches = 0;
    while (Date.now() - started < (specification.timeoutSeconds || 900) * 1000) {
      const state = await page.evaluate(() => ({done: !!window.lastReport, error: window.lastError,
        state: document.getElementById('state').textContent, detail: document.getElementById('detail').textContent,
        progress: document.getElementById('progress').value, matches: window.completedMatches?.length}));
      if (Date.now() - last > 15000) { console.log(JSON.stringify(state)); last = Date.now(); }
      if (state.matches > savedMatches) {
        const partial = await page.evaluate(() => ({results: window.completedMatches,
          analysisLog: document.getElementById('log').textContent}));
        fs.writeFileSync(outputPath.replace(/\.json$/, '.partial.json'), JSON.stringify(partial));
        savedMatches = state.matches;
      }
      if (state.error) throw new Error(state.error);
      if (state.done) break;
      await new Promise(resolve => setTimeout(resolve, 1000));
    }
    const result = await page.evaluate(() => window.lastReport);
    if (!result) throw new Error('Browser test timed out');
    result.analysisLog = await page.locator('#log').textContent();
    result.test = {browserVersion: browser.version(), headless: true, errors, requests,
      onlyLocalRequests: requests.every(r => new URL(r.url).hostname === '127.0.0.1' && r.method === 'GET')};
    fs.writeFileSync(outputPath, JSON.stringify(result, null, 2));
    await page.screenshot({path: outputPath.replace(/\.json$/, '.png'), fullPage: true});
    console.log(JSON.stringify({completed: result.results.length, elapsedMs: result.elapsedMs,
      stats: result.stats, capabilities: result.capabilities}));
  } catch (error) {
    fs.writeFileSync(outputPath.replace(/\.json$/, '.error.json'), JSON.stringify({error: String(error.stack),
      errors, text: await page.locator('body').innerText()}, null, 2));
    throw error;
  } finally { await browser.close(); }
}
main().catch(error => {console.error(error); process.exitCode = 1;});
