// Measure dispatch -> visible DOM state by the next submitted frame. This is not speech latency.
const { chromium } = require('playwright');
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const { once } = require('node:events');
const assert = require('node:assert/strict');
const binary = process.argv[2];
if (!binary) throw Error('node tools/latency.cjs <skyrise.exe>');
const server = spawn(binary, ['--serve', '0'], {
  windowsHide: true,
  stdio: ['ignore', 'pipe', 'inherit'],
});
let browser;
(async () => {
  const watchdog = setTimeout(() => server.kill(), 60000);
  try {
    const [chunk] = await once(server.stdout, 'data');
    const url = chunk.toString().trim();
    assert.match(url, /^http:\/\/127\.0\.0\.1:\d+$/);
    const chrome = process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe';
    browser = await chromium.launch({
      headless: true,
      executablePath: fs.existsSync(chrome) ? chrome : undefined,
    });
    const page = await browser.newPage({
      viewport: { width: 1190, height: 790 },
      reducedMotion: 'reduce',
    });
    await page.goto(url);
    const results = await page.evaluate(async () => {
      const el = (id) => document.getElementById(id);
      const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
      const times = { preview: [], stop: [] };
      for (let i = 0; i < 105; i++) {
        const started = performance.now();
        el('preview').click();
        while (el('ghost').hidden) {
          if (performance.now() - started > 2000) throw Error('No preview');
          await frame();
        }
        await frame();
        const spent = performance.now() - started;
        if (el('ghost').dataset.side !== 'right') throw Error('Wrong placement');
        const before = performance.now();
        el('stop').click();
        if (!el('confirm').disabled || !el('ghost').hidden) throw Error('Stop failed');
        await frame();
        if (i >= 5) {
          times.preview.push(spent);
          times.stop.push(performance.now() - before);
        }
      }
      return times;
    });
    for (const [metric, samples] of Object.entries(results)) {
      const ms = samples.slice().sort((a, b) => a - b);
      const pct = (p) => ms[Math.ceil(ms.length * p) - 1].toFixed(1);
      console.log(
        metric +
          ' n=' +
          ms.length +
          ' p50=' +
          pct(0.5) +
          ' ms p95=' +
          pct(0.95) +
          ' ms max=' +
          pct(1) +
          ' ms',
      );
    }
  } finally {
    clearTimeout(watchdog);
    await browser?.close();
    server.kill();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
