'use strict';

/*
 * SkyRise UI 验收脚本。
 * 用法：node tools/ui-test.cjs <被测二进制路径>
 * 可通过 NODE_PATH 使用已有的 playwright 模块，通过 CHROME_PATH 指定浏览器。
 * 脚本只连接被测二进制提供的本地页面，不调用外部服务，并在 finally 中清理浏览器和服务进程。
 */

const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const fs = require('node:fs');

const CONFIG = {
  serverStartTimeoutMs: 15000,
  navigationTimeoutMs: 15000,
  actionTimeoutMs: 5000,
  stateTimeoutMs: 4000,
  replayTimeoutMs: 6000,
  replayExpectedMinMs: 1500,
  replayExpectedMaxMs: 5000,
  replayLateWindowMs: 5300,
  testTimeoutMs: 65000,
  cleanupTimeoutMs: 3000,
};

const DEFAULT_INSTRUCTION = '把这个放到那个右边';
const CARD_A = '#board [data-node="A"]';
const CARD_B = '#board [data-node="B"]';
const CARD_C = '#board [data-node="C"]';

const CARDS = [
  { id: 'A', label: '离线评估', selector: CARD_A },
  { id: 'B', label: '模型训练', selector: CARD_B },
  { id: 'C', label: '数据准备', selector: CARD_C },
];

const REQUIRED_SELECTORS = [
  '#board',
  CARD_A,
  CARD_B,
  CARD_C,
  '#instruction',
  '#preview',
  '#below',
  '#confirm',
  '#undo',
  '#stop',
  '#reset',
  '#status',
  '#replay',
];

const INITIAL_VISIBLE_SELECTORS = [
  '#board',
  CARD_A,
  CARD_B,
  CARD_C,
  '#instruction',
  '#preview',
];

const ALLOWED_SIDES = ['right', 'below', 'above', 'left'];
const OFFLINE_ENV_KEYS = [
  'DEEPSEEK_API_KEY',
  'OPENAI_API_KEY',
  'ANTHROPIC_API_KEY',
  'AZURE_OPENAI_API_KEY',
  'GOOGLE_API_KEY',
  'GEMINI_API_KEY',
];

function delay(ms) {
  return new Promise(function (resolve) {
    setTimeout(resolve, ms);
  });
}

function withTimeout(promise, ms, message) {
  let timer;
  const timeout = new Promise(function (_resolve, reject) {
    timer = setTimeout(function () {
      reject(new Error(message));
    }, ms);
  });
  return Promise.race([promise, timeout]).finally(function () {
    clearTimeout(timer);
  });
}

function formatError(error) {
  if (error instanceof Error) return error.stack || error.message;
  return String(error);
}

function normalizeText(value) {
  return String(value || '').replace(/\s+/g, ' ').trim();
}

function round(value) {
  return Number(value.toFixed(2));
}

function describeBox(box) {
  return JSON.stringify({
    x: round(box.x),
    y: round(box.y),
    width: round(box.width),
    height: round(box.height),
  });
}

function centerX(box) {
  return box.x + box.width / 2;
}

function centerY(box) {
  return box.y + box.height / 2;
}

function boxesClose(actual, expected, tolerance) {
  return (
    Math.abs(actual.x - expected.x) <= tolerance &&
    Math.abs(actual.y - expected.y) <= tolerance &&
    Math.abs(actual.width - expected.width) <= tolerance &&
    Math.abs(actual.height - expected.height) <= tolerance
  );
}

function centersClose(actual, expected, tolerance) {
  return (
    Math.abs(centerX(actual) - centerX(expected)) <= tolerance &&
    Math.abs(centerY(actual) - centerY(expected)) <= tolerance
  );
}

function assertCentersClose(actual, expected, tolerance, message) {
  const dx = Math.abs(centerX(actual) - centerX(expected));
  const dy = Math.abs(centerY(actual) - centerY(expected));
  assert.ok(
    dx <= tolerance && dy <= tolerance,
    message + '。实际中心：(' + round(centerX(actual)) + ', ' + round(centerY(actual)) + ')；期望中心：(' + round(centerX(expected)) + ', ' + round(centerY(expected)) + ')；容差：' + tolerance + 'px'
  );
}

function assertPreviewRight(preview, anchor, message) {
  const edge = anchor.x + anchor.width;
  const horizontalAligned = Math.abs(centerY(preview) - centerY(anchor)) <= Math.max(preview.height, anchor.height) / 2 + 12;
  assert.ok(
    centerX(preview) >= edge - 2 && horizontalAligned,
    message + '。预览：' + describeBox(preview) + '；锚点：' + describeBox(anchor)
  );
}

function assertPreviewBelow(preview, anchor, message) {
  const edge = anchor.y + anchor.height;
  const verticalAligned = Math.abs(centerX(preview) - centerX(anchor)) <= Math.max(preview.width, anchor.width) / 2 + 12;
  assert.ok(
    centerY(preview) >= edge - 2 && verticalAligned,
    message + '。预览：' + describeBox(preview) + '；锚点：' + describeBox(anchor)
  );
}

function assertCommittedBelow(nodeBox, anchorBox, message) {
  const horizontallyAligned = Math.abs(centerX(nodeBox) - centerX(anchorBox)) <= Math.max(nodeBox.width, anchorBox.width) / 2 + 12;
  assert.ok(
    nodeBox.y >= anchorBox.y + anchorBox.height - 2 && horizontallyAligned,
    message + '。节点：' + describeBox(nodeBox) + '；锚点：' + describeBox(anchorBox)
  );
}

async function waitUntil(predicate, description, timeoutMs, intervalMs) {
  const timeout = timeoutMs === undefined ? CONFIG.stateTimeoutMs : timeoutMs;
  const interval = intervalMs === undefined ? 60 : intervalMs;
  const deadline = Date.now() + timeout;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      if (await predicate()) return;
    } catch (error) {
      lastError = error;
    }
    const remaining = deadline - Date.now();
    if (remaining <= 0) break;
    await delay(Math.min(interval, remaining));
  }
  let detail = '';
  if (lastError) detail = '（最后错误：' + lastError.message + '）';
  throw new Error('等待超时：' + description + detail);
}

function loadChromium() {
  try {
    return require('playwright').chromium;
  } catch (error) {
    const wrapped = new Error('无法加载 playwright；请把现有模块目录加入 NODE_PATH。原始错误：' + error.message);
    wrapped.cause = error;
    throw wrapped;
  }
}

function resolveBrowserExecutable() {
  const raw = process.env.CHROME_PATH;
  if (raw && raw.trim()) {
    let candidate = raw.trim();
    if ((candidate.startsWith('"') && candidate.endsWith('"')) || (candidate.startsWith("'") && candidate.endsWith("'"))) {
      candidate = candidate.slice(1, -1);
    }
    if (!fs.existsSync(candidate)) {
      throw new Error('CHROME_PATH 指向的浏览器文件不存在：' + candidate);
    }
    return candidate;
  }

  const candidates = [];
  if (process.platform === 'win32') {
    candidates.push('C:/Program Files/Google/Chrome/Application/chrome.exe');
  }
  if (process.platform === 'linux') {
    candidates.push(
      '/usr/bin/google-chrome',
      '/usr/bin/google-chrome-stable',
      '/usr/bin/chromium',
      '/usr/bin/chromium-browser'
    );
  }
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH) {
    candidates.unshift(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH);
  }
  for (const candidate of candidates) {
    if (candidate && fs.existsSync(candidate)) return candidate;
  }
  return undefined;
}

async function launchBrowser(chromium) {
  const executablePath = resolveBrowserExecutable();
  const args = [
    '--disable-background-networking',
    '--disable-component-update',
    '--disable-default-apps',
    '--disable-extensions',
    '--disable-component-extensions-with-background-pages',
    '--disable-features=Translate,MediaRouter,OptimizationHints,AutofillServerCommunication',
    '--disable-sync',
    '--metrics-recording-only',
    '--no-first-run',
    '--no-default-browser-check',
    '--mute-audio',
    '--host-resolver-rules=EXCLUDE 127.0.0.1, MAP * ~NOTFOUND',
  ];
  if (process.platform === 'linux' && typeof process.getuid === 'function' && process.getuid() === 0) {
    args.push('--no-sandbox');
  }
  const options = {
    headless: true,
    args: args,
  };
  if (executablePath) options.executablePath = executablePath;
  return chromium.launch(options);
}

function waitForExit(child, timeoutMs) {
  return new Promise(function (resolve) {
    if (child.exitCode !== null || child.signalCode !== null) {
      resolve(true);
      return;
    }
    let settled = false;
    const timer = setTimeout(function () {
      if (settled) return;
      settled = true;
      child.removeListener('exit', onExit);
      resolve(false);
    }, timeoutMs);
    function onExit() {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(true);
    }
    child.once('exit', onExit);
  });
}

async function stopServer(child) {
  if (!child || child.pid === undefined) return true;
  if (child.exitCode !== null || child.signalCode !== null) return true;

  try {
    child.kill('SIGTERM');
  } catch (_error) {
    // 进程可能已经退出。
  }
  let exited = await waitForExit(child, CONFIG.cleanupTimeoutMs);
  if (!exited && child.exitCode === null && child.signalCode === null) {
    try {
      child.kill('SIGKILL');
    } catch (_error) {
      // 清理阶段可能再次终止失败，可忽略。
    }
    exited = await waitForExit(child, 1000);
  }
  if (exited) {
    if (child.stdout) child.stdout.destroy();
    if (child.stderr) child.stderr.destroy();
  } else {
    try {
      child.unref();
    } catch (_error) {
      // 已无法进一步处理该进程句柄。
    }
    if (child.stdout) child.stdout.destroy();
    if (child.stderr) child.stderr.destroy();
  }
  return exited;
}

function startServer(binary) {
  const env = Object.assign({}, process.env);
  for (const key of OFFLINE_ENV_KEYS) delete env[key];

  const child = spawn(binary, ['--serve', '0'], {
    shell: false,
    windowsHide: true,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: env,
  });

  let stdout = '';
  let stderr = '';
  let settled = false;

  return new Promise(function (resolve, reject) {
    const timer = setTimeout(function () {
      fail('等待被测服务输出 http://127.0.0.1:<port> 超时（' + CONFIG.serverStartTimeoutMs + 'ms）。');
    }, CONFIG.serverStartTimeoutMs);

    function fail(message) {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      stopServer(child).finally(function () {
        reject(new Error(message));
      });
    }

    if (child.stdout) {
      child.stdout.setEncoding('utf8');
      child.stdout.on('data', function (chunk) {
        stdout = (stdout + chunk).slice(-16384);
        if (settled) return;
        const match = stdout.match(/http:\/\/127\.0\.0\.1:(\d+)/);
        if (!match) return;
        settled = true;
        clearTimeout(timer);
        const stderrTail = function () {
          return stderr;
        };
        resolve({
          child: child,
          baseUrl: 'http://127.0.0.1:' + match[1],
          getStderr: stderrTail,
        });
      });
    }

    if (child.stderr) {
      child.stderr.setEncoding('utf8');
      child.stderr.on('data', function (chunk) {
        stderr = (stderr + chunk).slice(-16384);
      });
    }

    child.once('error', function (error) {
      fail('无法启动被测二进制 ' + binary + '：' + error.message);
    });

    child.once('exit', function (code, signal) {
      if (settled) return;
      let message = '被测二进制在输出服务地址前退出（code=' + code + '，signal=' + signal + '）。';
      if (stderr.trim()) message += ' stderr：' + stderr.trim();
      fail(message);
    });
  });
}

async function attachOfflineMonitor(context, page, baseUrl) {
  const base = new URL(baseUrl);
  const state = {
    external: [],
    requests: [],
    failedLocalStatic: [],
    badLocalStaticResponses: [],
    pageErrors: [],
    consoleErrors: [],
    crashes: [],
  };

  function parseUrl(raw) {
    try {
      return new URL(raw);
    } catch (_error) {
      return null;
    }
  }

  function isLocalHttp(raw) {
    const parsed = parseUrl(raw);
    if (!parsed) return false;
    return parsed.protocol === base.protocol && parsed.hostname === base.hostname && parsed.port === base.port;
  }

  function isLocalWebSocket(parsed) {
    const expectedProtocol = base.protocol === 'https:' ? 'wss:' : 'ws:';
    return parsed.protocol === expectedProtocol && parsed.hostname === base.hostname && parsed.port === base.port;
  }

  await context.route('**/*', async function (route) {
    const request = route.request();
    const parsed = parseUrl(request.url());
    if (!parsed || (parsed.protocol !== 'http:' && parsed.protocol !== 'https:')) {
      await route.continue().catch(function () {});
      return;
    }
    if (isLocalHttp(request.url())) {
      await route.continue().catch(function () {});
      return;
    }
    state.external.push({
      url: request.url(),
      method: request.method(),
      resourceType: request.resourceType(),
    });
    await route.abort('blockedbyclient').catch(function () {});
  });

  let webSocketRouted = false;
  if (typeof context.routeWebSocket === 'function') {
    webSocketRouted = true;
    await context.routeWebSocket(/.*/, function (webSocket) {
      const parsed = parseUrl(webSocket.url());
      if (parsed && isLocalWebSocket(parsed)) {
        webSocket.connectToServer();
        return;
      }
      state.external.push({
        url: webSocket.url(),
        method: 'WS',
        resourceType: 'websocket',
      });
      try {
        webSocket.close();
      } catch (_error) {
        // 该 WebSocket 仍不会转发到本地后端。
      }
    });
  }

  context.on('request', function (request) {
    const parsed = parseUrl(request.url());
    if (!parsed || (parsed.protocol !== 'http:' && parsed.protocol !== 'https:')) return;
    state.requests.push({
      url: request.url(),
      path: parsed.pathname + parsed.search,
      method: request.method(),
      resourceType: request.resourceType(),
      isNavigation: request.isNavigationRequest(),
    });
  });

  if (!webSocketRouted) {
    page.on('websocket', function (webSocket) {
      const parsed = parseUrl(webSocket.url());
      if (!parsed) return;
      if (!isLocalWebSocket(parsed)) {
        state.external.push({
          url: webSocket.url(),
          method: 'WS',
          resourceType: 'websocket',
        });
      }
    });
  }

  page.on('requestfailed', function (request) {
    if (!isLocalHttp(request.url())) return;
    const resourceType = request.resourceType();
    if (resourceType === 'fetch' || resourceType === 'xhr' || resourceType === 'eventsource') return;
    const failure = request.failure();
    state.failedLocalStatic.push({
      url: request.url(),
      method: request.method(),
      resourceType: resourceType,
      error: failure ? failure.errorText : 'unknown',
    });
  });

  page.on('response', function (response) {
    if (!isLocalHttp(response.url())) return;
    if (response.status() < 400) return;
    const request = response.request();
    const resourceType = request.resourceType();
    if (resourceType === 'fetch' || resourceType === 'xhr' || resourceType === 'eventsource') return;
    const parsed = parseUrl(response.url());
    if (parsed && parsed.pathname === '/favicon.ico') return;
    state.badLocalStaticResponses.push({
      url: response.url(),
      status: response.status(),
      resourceType: resourceType,
    });
  });

  page.on('pageerror', function (error) {
    state.pageErrors.push(error.message);
  });

  page.on('console', function (message) {
    if (message.type() !== 'error') return;
    state.consoleErrors.push(message.text());
  });

  page.on('crash', function () {
    state.crashes.push('页面进程崩溃');
  });

  return state;
}

async function openPage(browser, baseUrl, viewport, label) {
  const context = await browser.newContext({
    viewport: viewport,
    deviceScaleFactor: 1,
    locale: 'zh-CN',
    acceptDownloads: false,
    serviceWorkers: 'block',
  });
  const page = await context.newPage();
  page.setDefaultTimeout(CONFIG.actionTimeoutMs);
  page.setDefaultNavigationTimeout(CONFIG.navigationTimeoutMs);

  const network = await attachOfflineMonitor(context, page, baseUrl);
  const response = await page.goto(baseUrl, {
    waitUntil: 'load',
    timeout: CONFIG.navigationTimeoutMs,
  });
  assert.ok(response, label + '：页面导航没有返回响应');
  assert.ok(response.ok(), label + '：首页应返回 2xx，实际 HTTP ' + response.status());
  await page.locator('#board').waitFor({ state: 'visible', timeout: CONFIG.actionTimeoutMs });
  await delay(120);
  return { context: context, page: page, network: network };
}

async function readInstruction(page) {
  const locator = page.locator('#instruction');
  return normalizeText(
    await locator.evaluate(function (element) {
      if ('value' in element && typeof element.value === 'string') return element.value;
      return element.textContent || '';
    })
  );
}

async function readText(locator) {
  return normalizeText(
    await locator.evaluate(function (element) {
      if (typeof element.innerText === 'string' && element.innerText.length > 0) return element.innerText;
      return element.textContent || '';
    })
  );
}

async function assertStatusPresent(page, label) {
  const status = page.locator('#status');
  await status.waitFor({ state: 'visible', timeout: CONFIG.actionTimeoutMs });
  await waitUntil(
    async function () {
      return (await readText(status)).length > 0;
    },
    label + '：#status 应显示非空状态文字',
    1500,
    50
  );
}

async function assertInstruction(page, expected, label) {
  await waitUntil(
    async function () {
      return (await readInstruction(page)) === expected;
    },
    label + ' 的指令文本应为“' + expected + '”',
    CONFIG.stateTimeoutMs,
    60
  );
}

async function isGhostShown(page) {
  const ghost = page.locator('#ghost');
  const count = await ghost.count();
  assert.ok(count <= 1, '页面不应出现多个 #ghost 元素');
  if (count === 0) return false;
  return await ghost.evaluate(function (element) {
    const style = getComputedStyle(element);
    const rect = element.getBoundingClientRect();
    const opacity = Number(style.opacity);
    return (
      style.display !== 'none' &&
      style.visibility !== 'hidden' &&
      (Number.isNaN(opacity) || opacity > 0.01) &&
      rect.width > 0 &&
      rect.height > 0
    );
  });
}

async function waitGhostHidden(page, description, timeoutMs) {
  await waitUntil(
    async function () {
      return !(await isGhostShown(page));
    },
    description + '（#ghost 应隐藏）',
    timeoutMs === undefined ? CONFIG.stateTimeoutMs : timeoutMs,
    50
  );
}

async function stableBox(locator, label, timeoutMs) {
  const timeout = timeoutMs === undefined ? CONFIG.stateTimeoutMs : timeoutMs;
  const deadline = Date.now() + timeout;
  let previous = null;
  let stableCount = 0;
  while (Date.now() < deadline) {
    let box = null;
    try {
      box = await locator.boundingBox({ timeout: 500 });
    } catch (_error) {
      box = null;
    }
    if (box) {
      if (previous && boxesClose(box, previous, 0.75)) {
        stableCount += 1;
        if (stableCount >= 2) return box;
      } else {
        stableCount = 0;
      }
      previous = box;
    } else {
      previous = null;
      stableCount = 0;
    }
    await delay(80);
  }
  throw new Error('无法在限定时间内获得稳定坐标：' + label);
}

async function waitForGhost(page, side, description, timeoutMs) {
  const ghost = page.locator('#ghost');
  await waitUntil(
    async function () {
      if (!(await isGhostShown(page))) return false;
      if (side === null || side === undefined) return true;
      return (await ghost.getAttribute('data-side')) === side;
    },
    description + '（#ghost 应可见且 data-side=' + side + '）',
    timeoutMs === undefined ? CONFIG.stateTimeoutMs : timeoutMs,
    50
  );
  const actualSide = await ghost.getAttribute('data-side');
  if (side === null || side === undefined) {
    assert.ok(ALLOWED_SIDES.includes(actualSide), description + '：#ghost 的 data-side 非法：' + actualSide);
  } else {
    assert.strictEqual(actualSide, side, description + '：#ghost 的 data-side 应为 ' + side);
  }
  return await stableBox(ghost, description + ' 的 #ghost');
}

async function captureBoardBoxes(page) {
  const boxes = await Promise.all([
    stableBox(page.locator(CARD_A), '[data-node="A"]'),
    stableBox(page.locator(CARD_B), '[data-node="B"]'),
    stableBox(page.locator(CARD_C), '[data-node="C"]'),
  ]);
  return { A: boxes[0], B: boxes[1], C: boxes[2] };
}

async function assertBoardAtOriginal(page, original, label) {
  const current = await captureBoardBoxes(page);
  assertCentersClose(current.A, original.A, 3, label + '：A 应保持原坐标');
  assertCentersClose(current.B, original.B, 3, label + '：B 应保持原坐标');
  assertCentersClose(current.C, original.C, 3, label + '：C 应保持原坐标');
  return current;
}

async function clickEnabled(page, selector, label) {
  const locator = page.locator(selector);
  await locator.waitFor({ state: 'visible', timeout: CONFIG.actionTimeoutMs });
  assert.ok(await locator.isEnabled(), label + '：' + selector + ' 应可点击');
  await locator.click({ timeout: CONFIG.actionTimeoutMs });
}

async function assertConfirmReady(page, label) {
  const confirm = page.locator('#confirm');
  await confirm.waitFor({ state: 'visible', timeout: CONFIG.actionTimeoutMs });
  assert.ok(await confirm.isEnabled(), label + '：#confirm 应可提交');
}

async function clickCard(page, card) {
  const locator = page.locator(card.selector);
  await locator.waitFor({ state: 'visible', timeout: CONFIG.actionTimeoutMs });
  assert.ok(await locator.isEnabled(), '卡片 ' + card.id + ' 应可点击');
  await locator.click({ timeout: CONFIG.actionTimeoutMs });
  await delay(80);
}

async function assertPageContract(page, label) {
  for (const selector of REQUIRED_SELECTORS) {
    const locator = page.locator(selector);
    await locator.waitFor({ state: 'attached', timeout: CONFIG.actionTimeoutMs });
    assert.strictEqual(await locator.count(), 1, label + '：' + selector + ' 应恰好出现一次');
  }
  for (const selector of INITIAL_VISIBLE_SELECTORS) {
    await page.locator(selector).waitFor({ state: 'visible', timeout: CONFIG.actionTimeoutMs });
  }

  for (const card of CARDS) {
    const text = await readText(page.locator(card.selector));
    assert.ok(
      text.includes(card.label),
      label + '：卡片 ' + card.id + ' 应显示“' + card.label + '”，实际为“' + text + '”'
    );
    const insideBoard = await page.locator('#board').evaluate(function (board, nodeId) {
      return Boolean(board.querySelector('[data-node="' + nodeId + '"]'));
    }, card.id);
    assert.ok(insideBoard, label + '：卡片 ' + card.id + ' 应位于 #board 内');
  }

  await assertInstruction(page, DEFAULT_INSTRUCTION, label + ' 初始');
  assert.strictEqual(await isGhostShown(page), false, label + '：初始状态不应显示 #ghost');

  const preview = page.locator('#preview');
  assert.ok(await preview.isEnabled(), label + '：初始 #preview 应可点击');
}

function isModelLikeRequest(request) {
  if (!['GET', 'HEAD', 'OPTIONS'].includes(request.method)) return true;
  if (!['fetch', 'xhr', 'eventsource', 'websocket'].includes(request.resourceType)) return false;
  if (request.resourceType === 'websocket') return true;
  return /(model|deepseek|llm|chat|completion|infer|plan|preview|instruction|action|move|suggest)/i.test(request.path);
}

function assertOffline(network, label) {
  assert.deepEqual(
    network.external,
    [],
    label + '：页面尝试访问外部网络（脚本应保持离线）：' + JSON.stringify(network.external)
  );
}

async function assertNoAutomaticModelRequest(network, label) {
  const startIndex = network.requests.length;
  await delay(1000);
  const beforeIdle = network.requests.slice(0, startIndex);
  const duringIdle = network.requests.slice(startIndex);

  const modelLike = beforeIdle.filter(isModelLikeRequest);
  assert.deepEqual(
    modelLike,
    [],
    label + '：页面加载阶段不应自动发起模型请求：' + JSON.stringify(modelLike)
  );

  const idleModelRequests = duringIdle.filter(isModelLikeRequest);
  assert.deepEqual(
    idleModelRequests,
    [],
    label + '：初始静置阶段不应自动发起模型请求：' + JSON.stringify(idleModelRequests)
  );

  assertOffline(network, label + ' 初始静置');
}

async function assertViewportNoHorizontalScroll(page, expectedWidth, label) {
  const metrics = await page.evaluate(function () {
    const documentElement = document.documentElement;
    const body = document.body;
    return {
      innerWidth: window.innerWidth,
      clientWidth: documentElement.clientWidth,
      documentScrollWidth: documentElement.scrollWidth,
      bodyScrollWidth: body ? body.scrollWidth : 0,
    };
  });
  assert.ok(
    Math.abs(metrics.innerWidth - expectedWidth) <= 1,
    label + '：视口宽度应为 ' + expectedWidth + 'px，实际为 ' + metrics.innerWidth + 'px'
  );
  assert.ok(
    metrics.documentScrollWidth <= metrics.clientWidth + 1,
    label + '：页面存在水平滚动，scrollWidth=' + metrics.documentScrollWidth + '，clientWidth=' + metrics.clientWidth
  );
  assert.ok(
    metrics.bodyScrollWidth <= metrics.clientWidth + 1,
    label + '：body 存在水平溢出，body.scrollWidth=' + metrics.bodyScrollWidth + '，clientWidth=' + metrics.clientWidth
  );
}

async function assertRequiredControlsWithinHorizontalViewport(page, label) {
  const selectors = REQUIRED_SELECTORS.filter(function (selector) {
    return selector !== '#board' && selector !== '#status';
  }).concat(['#ghost']);
  const outside = await page.evaluate(function (items) {
    const viewportWidth = document.documentElement.clientWidth;
    const result = [];
    for (const selector of items) {
      for (const element of document.querySelectorAll(selector)) {
        const style = getComputedStyle(element);
        const rect = element.getBoundingClientRect();
        if (style.display === 'none' || style.visibility === 'hidden' || rect.width <= 0 || rect.height <= 0) continue;
        if (rect.left < -1 || rect.right > viewportWidth + 1) {
          result.push({
            selector: selector,
            left: Number(rect.left.toFixed(2)),
            right: Number(rect.right.toFixed(2)),
            viewportWidth: viewportWidth,
          });
        }
      }
    }
    return result;
  }, selectors);
  assert.deepEqual(
    outside,
    [],
    label + '：必需控件横向超出视口：' + JSON.stringify(outside)
  );
}

async function attemptConfirmIfEnabled(page, expectedABox, label) {
  const confirm = page.locator('#confirm');
  let enabled = false;
  let clicked = false;
  let clickError = null;
  if ((await confirm.isVisible()) && (await confirm.isEnabled())) {
    enabled = true;
    try {
      await confirm.click({ timeout: 1500 });
      clicked = true;
    } catch (error) {
      clickError = error.message;
    }
  }
  await delay(650);
  const currentA = await stableBox(page.locator(CARD_A), label + ' 后 [data-node="A"]');
  assertCentersClose(
    currentA,
    expectedABox,
    3,
    label + '：未获有效确认时点击 #confirm 不应改动 A'
  );
  return { enabled: enabled, clicked: clicked, clickError: clickError };
}

function consoleErrorIsExpectedResourceDiagnostic(text) {
  const value = String(text || '').trim();
  return (
    /^Failed to load resource\b/i.test(value) ||
    /^(加载资源失败|資源載入失敗|リソースの読み込みに失敗)/.test(value) ||
    /net::ERR_(ABORTED|BLOCKED_BY_CLIENT|CONNECTION_REFUSED|FAILED)\b/i.test(value)
  );
}

function assertNoPageExceptions(network, label) {
  assert.deepEqual(network.pageErrors, [], label + '：出现未捕获页面异常：' + JSON.stringify(network.pageErrors));
  assert.deepEqual(network.crashes, [], label + '：页面进程异常：' + JSON.stringify(network.crashes));
  const unexpectedConsoleErrors = network.consoleErrors.filter(function (message) {
    return !consoleErrorIsExpectedResourceDiagnostic(message);
  });
  assert.deepEqual(
    unexpectedConsoleErrors,
    [],
    label + '：控制台出现错误：' + JSON.stringify(unexpectedConsoleErrors)
  );
  assert.deepEqual(
    network.failedLocalStatic,
    [],
    label + '：本地静态资源请求失败：' + JSON.stringify(network.failedLocalStatic)
  );
  assert.deepEqual(
    network.badLocalStaticResponses,
    [],
    label + '：本地静态资源返回错误状态：' + JSON.stringify(network.badLocalStaticResponses)
  );
  assertOffline(network, label);
}

async function runDesktopAcceptance(browser, baseUrl) {
  let session = null;
  try {
    session = await openPage(browser, baseUrl, { width: 1280, height: 820 }, '桌面 1280x820');
    const page = session.page;
    const network = session.network;

    await assertPageContract(page, '桌面 1280x820');
    await assertViewportNoHorizontalScroll(page, 1280, '桌面 1280x820 初始');
    await assertNoAutomaticModelRequest(network, '桌面 1280x820');

    const original = await captureBoardBoxes(page);
    await attemptConfirmIfEnabled(page, original.A, '初始状态');
    await assertBoardAtOriginal(page, original, '初始状态');

    await clickEnabled(page, '#preview', '右侧预览');
    const rightGhost = await waitForGhost(page, 'right', '右侧预览');
    await assertStatusPresent(page, '右侧预览');
    await assertConfirmReady(page, '右侧预览后');
    const afterRightPreview = await captureBoardBoxes(page);
    assertPreviewRight(rightGhost, afterRightPreview.B, '右侧预览应位于 B 右侧');
    assertCentersClose(afterRightPreview.A, original.A, 3, '右侧预览未确认时 A 不应移动');
    assertCentersClose(afterRightPreview.B, original.B, 3, '右侧预览未确认时 B 不应移动');
    assertCentersClose(afterRightPreview.C, original.C, 3, '右侧预览未确认时 C 不应移动');

    await clickEnabled(page, '#below', '改到下方');
    const belowGhost = await waitForGhost(page, 'below', '下方预览');
    await assertStatusPresent(page, '下方预览');
    await assertConfirmReady(page, '下方预览后');
    const beforeConfirm = await captureBoardBoxes(page);
    assertPreviewBelow(belowGhost, beforeConfirm.B, '下方预览应位于 B 下方');
    assertCentersClose(beforeConfirm.A, original.A, 3, '下方预览未确认时 A 不应移动');
    assertCentersClose(beforeConfirm.B, original.B, 3, '下方预览未确认时 B 不应移动');
    assertCentersClose(beforeConfirm.C, original.C, 3, '下方预览未确认时 C 不应移动');

    await clickEnabled(page, '#confirm', '确认移动');
    await waitUntil(
      async function () {
        const box = await page.locator(CARD_A).boundingBox({ timeout: 500 }).catch(function () {
          return null;
        });
        return Boolean(box) && !centersClose(box, original.A, 3);
      },
      '确认后 A 应离开原位',
      3000,
      60
    );
    const afterConfirm = await captureBoardBoxes(page);
    assertCommittedBelow(afterConfirm.A, afterConfirm.B, '确认后 A 坐标应位于 B 下方');
    assertCentersClose(afterConfirm.A, belowGhost, 8, '确认后 A 应与下方预览位置一致');
    assertCentersClose(afterConfirm.B, original.B, 3, '确认后 B 不应移动');
    assertCentersClose(afterConfirm.C, original.C, 3, '确认后 C 不应移动');
    await assertViewportNoHorizontalScroll(page, 1280, '桌面 1280x820 确认后');
    await assertStatusPresent(page, '确认后');

    await clickEnabled(page, '#undo', '撤销');
    await waitUntil(
      async function () {
        const box = await page.locator(CARD_A).boundingBox({ timeout: 500 }).catch(function () {
          return null;
        });
        return Boolean(box) && centersClose(box, original.A, 3);
      },
      '撤销后 A 应回到原位',
      3000,
      60
    );
    const afterUndo = await captureBoardBoxes(page);
    assertCentersClose(afterUndo.A, original.A, 3, '撤销后 A 应回到原始坐标');
    assertCentersClose(afterUndo.B, original.B, 3, '撤销后 B 不应移动');
    assertCentersClose(afterUndo.C, original.C, 3, '撤销后 C 不应移动');
    await assertStatusPresent(page, '撤销后');

    for (const card of CARDS) {
      await clickCard(page, card);
    }
    await clickEnabled(page, '#reset', '点击卡片后复位');
    await waitGhostHidden(page, '点击卡片后复位', 2500);
    await assertInstruction(page, DEFAULT_INSTRUCTION, '点击卡片后复位');
    await assertBoardAtOriginal(page, original, '点击卡片后复位');

    await clickEnabled(page, '#preview', '点击停止前预览');
    await waitForGhost(page, 'right', '点击停止前预览');
    await clickEnabled(page, '#stop', '停止按钮');
    await waitGhostHidden(page, '点击 #stop 后', 1000);
    await assertStatusPresent(page, '点击停止后');
    await attemptConfirmIfEnabled(page, original.A, '点击停止后');
    const afterStop = await captureBoardBoxes(page);
    assertCentersClose(afterStop.A, original.A, 3, '点击停止后 A 不应移动');
    assertCentersClose(afterStop.B, original.B, 3, '点击停止后 B 不应移动');
    assertCentersClose(afterStop.C, original.C, 3, '点击停止后 C 不应移动');

    await clickEnabled(page, '#reset', '迟到重播测试前复位');
    await waitGhostHidden(page, '迟到重播测试前复位', 2500);
    const stopReplayStart = Date.now();
    await clickEnabled(page, '#replay', '重播后停止');
    await delay(350);
    assert.strictEqual(await isGhostShown(page), false, '停止重播测试：重播刚开始时不应立即显示 #ghost');
    await clickEnabled(page, '#stop', '停止进行中的重播');
    await waitGhostHidden(page, '停止进行中的重播', 1000);
    const stopReplayRemaining = CONFIG.replayLateWindowMs - (Date.now() - stopReplayStart);
    if (stopReplayRemaining > 0) await delay(stopReplayRemaining);
    await waitGhostHidden(page, '迟到重播时间窗结束', 1000);
    await attemptConfirmIfEnabled(page, original.A, '#stop 阻止迟到重播后');
    await assertBoardAtOriginal(page, original, '#stop 阻止迟到重播后');
    await assertStatusPresent(page, '停止重播后');

    await clickEnabled(page, '#reset', '自然重播测试前复位');
    await waitGhostHidden(page, '自然重播测试前复位', 2500);
    const naturalReplayStart = Date.now();
    await clickEnabled(page, '#replay', '自然重播');
    await delay(250);
    assert.strictEqual(await isGhostShown(page), false, '自然重播：开始阶段不应立即显示 #ghost');
    await waitForGhost(page, 'right', '自然重播预览', CONFIG.replayTimeoutMs);
    const naturalReplayElapsed = Date.now() - naturalReplayStart;
    assert.ok(
      naturalReplayElapsed >= CONFIG.replayExpectedMinMs,
      '自然重播应等待约 3 秒后显示预览，实际仅 ' + naturalReplayElapsed + 'ms'
    );
    assert.ok(
      naturalReplayElapsed <= CONFIG.replayExpectedMaxMs,
      '自然重播等待时间过长，实际 ' + naturalReplayElapsed + 'ms'
    );
    await delay(350);
    assert.strictEqual(await isGhostShown(page), true, '自然重播结束后 #ghost 应保持显示');
    assert.strictEqual(
      await page.locator('#ghost').getAttribute('data-side'),
      'right',
      '自然重播结束后 #ghost 的 data-side 应为 right'
    );
    await assertBoardAtOriginal(page, original, '自然重播完成且未确认');
    await assertStatusPresent(page, '自然重播结束');

    const escapeVisibleStart = Date.now();
    await page.keyboard.press('Escape');
    await waitGhostHidden(page, 'Esc 停止当前预览', 750);
    const escapeVisibleElapsed = Date.now() - escapeVisibleStart;
    assert.ok(escapeVisibleElapsed <= 750, 'Esc 应立即停止当前预览，实际耗时 ' + escapeVisibleElapsed + 'ms');
    await attemptConfirmIfEnabled(page, original.A, 'Esc 停止当前预览后');
    await assertBoardAtOriginal(page, original, 'Esc 停止当前预览后');

    await clickEnabled(page, '#reset', 'Esc 重播测试前复位');
    await waitGhostHidden(page, 'Esc 重播测试前复位', 2500);
    const escapeReplayStart = Date.now();
    await clickEnabled(page, '#replay', 'Esc 停止进行中的重播');
    await delay(350);
    await page.keyboard.press('Escape');
    await waitGhostHidden(page, 'Esc 停止进行中的重播', 750);
    const escapeReplayRemaining = CONFIG.replayLateWindowMs - (Date.now() - escapeReplayStart);
    if (escapeReplayRemaining > 0) await delay(escapeReplayRemaining);
    await waitGhostHidden(page, 'Esc 后迟到重播时间窗结束', 1000);
    await attemptConfirmIfEnabled(page, original.A, 'Esc 阻止迟到重播后');
    await assertBoardAtOriginal(page, original, 'Esc 阻止迟到重播后');

    await clickEnabled(page, '#reset', '手填文本测试前复位');
    await waitGhostHidden(page, '手填文本测试前复位', 2500);
    await clickEnabled(page, '#preview', '手填文本测试前的有效预览');
    await waitForGhost(page, 'right', '手填文本测试前的有效预览');
    await assertConfirmReady(page, '手填文本测试前有效预览');

    const instruction = page.locator('#instruction');
    await instruction.fill('把这个放到旁边', { timeout: CONFIG.actionTimeoutMs });
    await instruction.press('Tab', { timeout: CONFIG.actionTimeoutMs });
    await delay(300);
    await attemptConfirmIfEnabled(page, original.A, '手填模糊文本并失焦后');

    const previewAfterBlur = page.locator('#preview');
    assert.ok(await previewAfterBlur.isVisible(), '模糊文本失焦后 #preview 应可见');
    if (await previewAfterBlur.isEnabled()) {
      await previewAfterBlur.click({ timeout: CONFIG.actionTimeoutMs });
    }
    await delay(900);
    await attemptConfirmIfEnabled(page, original.A, '模糊文本重新预览后');
    await assertStatusPresent(page, '模糊文本预览后');
    await assertBoardAtOriginal(page, original, '手填模糊文本后');

    await clickEnabled(page, '#reset', '最终复位');
    await waitGhostHidden(page, '最终复位', 2500);
    await assertInstruction(page, DEFAULT_INSTRUCTION, '最终复位');
    await assertBoardAtOriginal(page, original, '最终复位后');
    await assertViewportNoHorizontalScroll(page, 1280, '桌面 1280x820 最终');
    await assertNoPageExceptions(network, '桌面 1280x820');
    console.log('PASS 桌面 1280x820：主流程、停止/重播、模糊文本、页面异常与水平滚动检查通过');
  } finally {
    if (session) await session.context.close();
  }
}

async function runNarrowAcceptance(browser, baseUrl) {
  let session = null;
  try {
    session = await openPage(browser, baseUrl, { width: 390, height: 844 }, '窄屏 390x844');
    const page = session.page;
    const network = session.network;

    await assertPageContract(page, '窄屏 390x844');
    await assertViewportNoHorizontalScroll(page, 390, '窄屏 390x844 初始');
    await assertRequiredControlsWithinHorizontalViewport(page, '窄屏 390x844 初始');
    await assertNoAutomaticModelRequest(network, '窄屏 390x844');

    const original = await captureBoardBoxes(page);
    for (const card of CARDS) {
      await clickCard(page, card);
    }
    await clickEnabled(page, '#reset', '窄屏复位');
    await waitGhostHidden(page, '窄屏复位', 2500);
    await assertInstruction(page, DEFAULT_INSTRUCTION, '窄屏复位');

    await clickEnabled(page, '#preview', '窄屏预览');
    await waitForGhost(page, 'right', '窄屏右侧预览');
    await assertViewportNoHorizontalScroll(page, 390, '窄屏 390x844 预览时');
    await assertRequiredControlsWithinHorizontalViewport(page, '窄屏 390x844 预览时');
    await assertBoardAtOriginal(page, original, '窄屏预览未确认时');
    await clickEnabled(page, '#stop', '窄屏停止');
    await waitGhostHidden(page, '窄屏停止后', 1000);
    await attemptConfirmIfEnabled(page, original.A, '窄屏停止后');
    await assertBoardAtOriginal(page, original, '窄屏停止后');
    await assertViewportNoHorizontalScroll(page, 390, '窄屏 390x844 交互后');
    await assertRequiredControlsWithinHorizontalViewport(page, '窄屏 390x844 交互后');
    await assertNoPageExceptions(network, '窄屏 390x844');
    console.log('PASS 窄屏 390x844：页面契约、交互、页面异常与水平溢出检查通过');
  } finally {
    if (session) await session.context.close();
  }
}

async function runAllAcceptance(browser, baseUrl) {
  await runDesktopAcceptance(browser, baseUrl);
  await runNarrowAcceptance(browser, baseUrl);
}

async function main() {
  const binary = process.argv[2];
  if (!binary) {
    console.error('用法：node tools/ui-test.cjs <被测二进制路径>');
    process.exitCode = 2;
    return;
  }

  let server = null;
  let browser = null;
  try {
    const chromium = loadChromium();
    server = await startServer(binary);
    browser = await launchBrowser(chromium);
    await withTimeout(
      runAllAcceptance(browser, server.baseUrl),
      CONFIG.testTimeoutMs,
      'UI 验收总超时（' + CONFIG.testTimeoutMs + 'ms）'
    );
    console.log('PASS：SkyRise UI 验收全部通过');
  } catch (error) {
    process.exitCode = 1;
    console.error('FAIL：' + formatError(error));
    if (server && server.getStderr().trim()) {
      console.error('被测服务 stderr（末尾）：');
      console.error(server.getStderr().trim());
    }
  } finally {
    if (browser) {
      try {
        await withTimeout(browser.close(), 5000, '关闭浏览器超时');
      } catch (error) {
        process.exitCode = 1;
        console.error('关闭浏览器失败：' + formatError(error));
      }
    }
    if (server) {
      try {
        const stopped = await stopServer(server.child);
        if (!stopped) {
          process.exitCode = 1;
          console.error('关闭被测服务失败：进程未在清理超时内退出');
        }
      } catch (error) {
        process.exitCode = 1;
        console.error('关闭被测服务失败：' + formatError(error));
      }
    }
  }
}

main().catch(function (error) {
  process.exitCode = 1;
  console.error('FAIL：' + formatError(error));
});
