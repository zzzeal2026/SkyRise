// Run only via window-flow.py. Never attach the test to an installed guide.
'use strict';
const { chromium } = require('playwright');
const fs = require('node:fs');
const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const path = require('node:path');
const os = require('node:os');
async function run() {
  const host = path.resolve(process.argv[2] || '.');
  const directory = path.dirname(host);
  assert.equal(path.dirname(directory).toLowerCase(), path.resolve(os.tmpdir()).toLowerCase());
  assert.match(path.basename(directory), /^skyrise-owned-window-/);
  assert.equal(process.env.SKYRISE_ISOLATED_TEST_DIR, directory);
  assert.equal(path.basename(host), 'skyrise.exe');
  const child = spawn(host, ['--serve', '0'], {
    cwd: directory,
    windowsHide: true,
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  let browser;
  const guard = setTimeout(() => child.kill(), 55000);
  try {
    const [chunk] = await once(child.stdout, 'data');
    const origin = String(chunk).trim();
    assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
    const chrome = process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe';
    browser = await chromium.launch({
      headless: true,
      executablePath: fs.existsSync(chrome) ? chrome : undefined,
    });
    const page = await browser.newPage({
      viewport: { width: 1190, height: 790 },
      reducedMotion: 'reduce',
    });
    const errors = [];
    const routes = [];
    page.setDefaultTimeout(8500);
    page.on('pageerror', (e) => errors.push(e.message));
    await page.route('**/*', (route) => {
      const url = new URL(route.request().url());
      if (
        url.origin !== origin ||
        url.pathname.startsWith('/voice') ||
        ['/guide', '/plan'].includes(url.pathname)
      ) {
        errors.push('Unexpected request: ' + url.pathname);
        return route.abort();
      }
      routes.push(url.pathname);
      return route.continue();
    });
    const click = (s) => page.locator(s).click();
    const start = async (text) => {
      await click('#guide');
      await click('#guide-watch');
      await page.fill('#control-name', text);
      await click('#guide-go');
      await page.locator('#observed').waitFor();
      assert.equal(await page.locator('#guide-go').isVisible(), false);
    };
    await page.goto(origin);
    await start('GuideWatchSelfTestButton');
    assert.equal(await page.locator('#watch-kind').innerText(), '按钮');
    assert.equal(await page.locator('#watch-prepare').isVisible(), false);
    await click('#guide-cancel');
    await start('WatchSelfTestCheck');
    await page.waitForFunction(() => document.querySelector('#watch-age').textContent !== '版本 1');
    assert.equal(await page.locator('#watch-prepare').isVisible(), false);
    await click('#guide-cancel');
    await start('GuideWatchSelfTestCheck');
    await click('#watch-prepare');
    await page.locator('#watch-apply').waitFor();
    assert.equal(await page.locator('#toggle-from').innerText(), '未勾选');
    assert.equal(await page.locator('#toggle-to').innerText(), '已勾选');
    await page.evaluate(() => window.dispatchEvent(new Event('blur')));
    assert.equal(await page.locator('#watch-apply').isVisible(), false);
    assert.equal(routes.filter((r) => r === '/watch/apply').length, 0);
    await page.setViewportSize({ width: 390, height: 844 });
    await click('#watch-prepare');
    await page.locator('#watch-apply').waitFor();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    await click('#watch-apply');
    await page.locator('#guide-status').filter({ hasText: '切换完成，已回读：已勾选' }).waitFor();
    assert.equal(routes.filter((r) => r === '/watch/apply').length, 1);
    assert.equal(await page.locator('#watch-apply').isVisible(), false);
    await click('#guide-cancel');
    assert.deepEqual(errors, []);
    console.log(
      'PASS owned WinForms only: read-only button, partial-name refusal, lost-focus expiry, preview, confirmed UIA toggle and read-back on narrow screen',
    );
  } finally {
    clearTimeout(guard);
    await browser?.close();
    child.kill();
  }
}
run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
