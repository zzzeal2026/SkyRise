'use strict';
const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => [...document.querySelectorAll(sel)];
const icons = {
  target:
    'M12 3a9 9 0 1 0 0 18 9 9 0 1 0 0-18M12 8a4 4 0 1 0 0 8 4 4 0 1 0 0-8M12 1v4m0 14v4M1 12h4m14 0h4',
  close: 'M5 5l14 14M19 5 5 19',
  flow: 'M4 3h6v6H4z M14 15h6v6h-6z M7 9v6q0 3 3 3h4',
  undo: 'M9 4 3 10l6 6 M3 10h11a6 6 0 0 1 0 12',
  reset: 'M4 5v6h6 M5 10a8 8 0 1 1 1 8',
  cpu: 'M5 5h14v14H5z M9 9h6v6H9z M9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3',
  chevron: 'm6 9 6 6 6-6',
  grid: 'M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z',
  play: 'M6 4v16l14-8z',
  data: 'M4 6a8 3 0 1 0 16 0 8 3 0 1 0-16 0M4 6v12a8 3 0 0 0 16 0V6 M4 12a8 3 0 0 0 16 0',
  boxes: 'm12 2 9 5-9 5-9-5z M3 12l9 5 9-5 M3 17l9 5 9-5',
  bars: 'M4 4v16h16 M9 15v-5m5 5V5m5 10v-3',
  pointer: 'M4 3l16 7-7 2.8L10 20z',
  mouse: 'M12 3a7 7 0 0 1 7 7v4a7 7 0 0 1-14 0v-4a7 7 0 0 1 7-7 M12 7v4',
  plus: 'M5 12h14M12 5v14',
  minus: 'M5 12h14',
  swap: 'M3 8h17l-4-4M21 16H4l4 4',
  mic: 'M9 5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0zM5 10v1a7 7 0 0 0 14 0v-1M12 18v4M9 22h6',
  left: 'M20 12H4m6-6-6 6 6 6',
  right: 'M4 12h16m-6-6 6 6-6 6',
  up: 'M12 20V4m-6 6 6-6 6 6',
  down: 'M12 4v16m-6-6 6 6 6-6',
  spark:
    'M11 3c.8 6.1 2.6 8.1 8.8 9-6.2.9-8 2.9-8.8 9-.9-6.1-2.8-8.1-9-9 6.2-.9 8.1-2.9 9-9z M19 2v5m-2.5-2.5h5',
  check: 'm4 12 5 5L20 6',
  square: 'M5 5h14v14H5z',
  history: 'M3 4v6h6M4 9a8.5 8.5 0 1 1 1.2 8M12 7v5l4 2',
  shield: 'M12 2 4 5v6c0 5 3.2 8.4 8 11 4.8-2.6 8-6 8-11V5zM8.5 11.5l2.5 2.6 4.8-5',
  move: 'M5 12h14M12 5v14M3 12l3-3m-3 3 3 3m15-3-3-3m3 3-3 3M12 3l-3 3m3-3 3 3m-3 15-3-3m3 3 3-3',
};
const svg = (name) =>
  '<svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><path d="' +
  icons[name] +
  '"/></svg>';
$$('[data-icon]').forEach((i) => (i.innerHTML = svg(i.dataset.icon)));
const token = $('meta[name=skyrise]').content;
const client = crypto.randomUUID();
const names = { A: '离线评估', B: '模型训练', C: '数据准备' };
const sides = { right: '右边', below: '下面', left: '左边', above: '上面' };
const cancelWords = new Set([
  '停止',
  '取消',
  '停',
  '停下',
  '停一下',
  '停止操作',
  '取消操作',
  '算了',
  '不要了',
  '结束',
]);
const dirs = { right: [1, 0], below: [0, 1], left: [-1, 0], above: [0, -1] };
const initial = { C: [-1, -0.76], B: [0, 0], A: [-1, 0.76] };
const original = '把这个放到那个右边';
const node = (id) => $('[data-node="' + id + '"]');
const board = $('#board'),
  input = $('#instruction'),
  ghost = $('#ghost'),
  backend = $('#backend');
let state = 'idle',
  seq = 0,
  version = 0,
  coords = structuredClone(initial),
  history = [],
  source = 'A',
  anchor = 'B',
  picking = '',
  pending = null,
  zoom = 1;
let over = null,
  record = null,
  canVoice = false,
  animation = 0;
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
async function api(route, id, extra = {}) {
  const response = await fetch('/' + route, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-SkyRise': token },
    body: JSON.stringify({ client, seq: id, version, ...extra }),
    keepalive: route === 'stop',
  });
  if (!response.ok) throw Error('本机服务没有接受请求，请重试。');
  const data = await response.json();
  if (data.error) throw Error(data.error);
  return data;
}
function log(icon, text) {
  const li = document.createElement('li'),
    label = document.createElement('span');
  label.textContent = text;
  const i = document.createElement('i');
  i.innerHTML = svg(icon);
  const stamp = document.createElement('small');
  stamp.textContent = new Date().toLocaleTimeString('zh-CN', {
    hour12: false,
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
  li.append(i, label, stamp);
  $('#log').prepend(li);
  while ($('#log').children.length > 4) $('#log').lastElementChild.remove();
}
function show(message, tone = 'ready') {
  $('#status').textContent = message;
  $('#status').parentElement.dataset.state = tone;
}
function sync() {
  const preview = state === 'preview',
    committing = state === 'confirm',
    listening = state === 'listening';
  $('#preview').hidden = preview || committing;
  $('#preview').disabled =
    state === 'planning' || listening || state === 'replay' || !input.value.trim() || !!picking;
  $('#preview span').textContent =
    { planning: '正在解析…', replay: '正在重播…', listening: '正在聆听…' }[state] || '预览移动';
  $('#confirm').hidden = !preview && !committing;
  $('#confirm').disabled = !preview;
  $('#undo').disabled = !history.length;
  $('#stop').disabled = state === 'idle' && !picking;
  $('#replay').disabled = state === 'replay';
  $('#voice').classList.toggle('recording', listening);
  $('#voice span').textContent = listening ? '结束聆听' : '中文语音';
  $('#from strong').textContent = names[source];
  $('#to strong').textContent = names[anchor];
  $('#from').classList.toggle('selecting', picking === 'source');
  $('#to').classList.toggle('selecting', picking === 'anchor');
  $('#hint').textContent =
    picking === 'anchor'
      ? '点击另一个节点，指定“那个”'
      : picking === 'source'
        ? '点击要移动的节点，指定“这个”'
        : listening
          ? '说出“这个”和“那个”时，把鼠标分别停在对应节点上'
          : '依次点击两个节点，更换移动对象和参照物';
  for (const id in names) {
    const n = node(id);
    const role = id === source ? 'source' : id === anchor ? 'anchor' : '';
    if (role) n.dataset.bind = role;
    else delete n.dataset.bind;
    n.querySelector('.tag').textContent = role === 'source' ? '这个' : '那个';
    n.setAttribute(
      'aria-label',
      names[id] + (role === 'source' ? '，移动对象' : role === 'anchor' ? '，参照物' : ''),
    );
  }
  $$('button[data-side]').forEach((b) => {
    const selected = pending?.plan.side === b.dataset.side;
    b.classList.toggle('selected', selected);
    b.setAttribute('aria-pressed', String(selected));
  });
  ghost.hidden = !pending;
  if (pending) {
    const n = node(pending.plan.source);
    ghost.dataset.side = pending.plan.side;
    for (const sel of ['.node-label', '.node-badge'])
      ghost
        .querySelector(sel)
        .replaceChildren(...[...n.querySelector(sel).childNodes].map((n) => n.cloneNode(true)));
  }
  draw();
}
function destination(plan) {
  const [dx, dy] = dirs[plan.side],
    [x, y] = coords[plan.anchor];
  let dest = [x + dx, y + dy];
  while (
    Object.entries(coords).some(
      ([id, [a, b]]) =>
        id !== plan.source && Math.abs(a - dest[0]) < 0.88 && Math.abs(b - dest[1]) < 0.7,
    )
  ) {
    dest = [dest[0] + dx, dest[1] + dy];
  }
  return dest;
}
function draw() {
  const visible = Object.values(coords);
  if (pending) visible.push(pending.dest);
  const axis = (d, size, span) => {
    const a = Math.min(-1, ...visible.map((v) => v[d])),
      b = Math.max(1, ...visible.map((v) => v[d]));
    const step = (size * span * 2) / (b - a);
    return [(v) => size / 2 + (v - (a + b) / 2) * step, step];
  };
  const [x, sx] = axis(0, board.clientWidth, 0.309),
    [y, sy] = axis(1, board.clientHeight, 0.31);
  const base = node('A');
  const scale = Math.min(zoom, (0.92 * sx) / base.offsetWidth, (0.82 * sy) / base.offsetHeight);
  board.style.setProperty('--scale', String(scale));
  function put(n, p) {
    n.style.left = x(p[0]) + 'px';
    n.style.top = y(p[1]) + 'px';
  }
  for (const id in names) put(node(id), coords[id]);
  if (pending) put(ghost, pending.dest);
  $('#zoom').textContent = Math.round(zoom * 100) + '%';
  $('#minus').disabled = zoom <= 0.8;
  $('#plus').disabled = zoom >= 1.2;
  drawWires();
  cancelAnimationFrame(animation);
  const until = performance.now() + 275;
  function tick() {
    drawWires();
    if (performance.now() < until) animation = requestAnimationFrame(tick);
  }
  animation = requestAnimationFrame(tick);
}
function drawWires() {
  const box = board.getBoundingClientRect();
  const rect = (id) => {
    const b = node(id).getBoundingClientRect();
    return {
      x: b.x - box.x + b.width / 2,
      y: b.y - box.y + b.height / 2,
      w: b.width / 2,
      h: b.height / 2,
    };
  };
  function route(a, b) {
    let x = a.x,
      y = a.y,
      u = b.x,
      v = b.y;
    if (Math.abs(u - x) > (a.w + b.w) * 0.92) {
      const s = Math.sign(u - x);
      x += s * (a.w + 5);
      u -= s * (b.w + 7);
      const m = (x + u) / 2;
      return 'M' + x + ' ' + y + ' C' + m + ' ' + y + ' ' + m + ' ' + v + ' ' + u + ' ' + v;
    }
    const s = Math.sign(v - y);
    y += s * (a.h + 4);
    v -= s * (b.h + 6);
    const m = (y + v) / 2;
    return 'M' + x + ' ' + y + ' C' + x + ' ' + m + ' ' + u + ' ' + m + ' ' + u + ' ' + v;
  }
  $('#wire1').setAttribute('d', route(rect('C'), rect('B')));
  $('#wire2').setAttribute('d', route(rect('B'), rect('A')));
}
function clearRound(notify = true) {
  const busy = state !== 'idle';
  ++seq;
  pending = null;
  record = null;
  state = 'idle';
  picking = '';
  $('#cursor').hidden = true;
  $$('.node').forEach((n) => delete n.dataset.active);
  if (notify && busy) api('stop', seq).catch(() => {});
  return seq;
}
function stop(why = '已停止，未确认的操作已取消。') {
  if (state === 'idle' && !picking) return;
  clearRound();
  sync();
  show(why);
  log('square', '已取消当前指令');
}
function fail(id, e) {
  if (seq !== id) return;
  clearRound();
  sync();
  show(e.message || '无法预览，请重新指选。', 'error');
}
async function preview(extra = {}, forceLocal = false) {
  const text = input.value.trim();
  if (!text) return;
  if (cancelWords.has(text)) {
    if (state === 'idle') show('没有正在执行的指令。');
    else stop();
    return;
  }
  const id = clearRound(false);
  state = 'planning';
  sync();
  const channel = forceLocal ? 'local' : backend.value;
  show(channel === 'local' ? '正在核对指令…' : 'DeepSeek Flash 正在解析，可随时停止。', 'busy');
  try {
    const result = await api('plan', id, { text, source, anchor, backend: channel, ...extra });
    if (id !== seq) return;
    const p = result.plan;
    source = p.source;
    anchor = p.anchor;
    const dest = destination(p);
    if (coords[source].every((n, i) => n === dest[i])) {
      throw Error('该节点已在指定位置，请换一个方向。');
    }
    pending = { ...result, dest, version };
    state = 'preview';
    sync();
    show('虚线为预览，确认后移动到“' + names[anchor] + '”' + sides[p.side] + '。');
    log(
      'spark',
      (channel === 'local' ? '本地' : 'Flash') +
        '预览：' +
        names[source] +
        ' → ' +
        sides[p.side] +
        ' · ' +
        (result.ms < 1 ? '<1' : result.ms) +
        ' ms',
    );
  } catch (e) {
    fail(id, e);
  }
}
async function confirmMove() {
  if (!pending || state !== 'preview') return;
  const current = pending,
    id = seq;
  state = 'confirm';
  sync();
  try {
    const { commit } = await api('confirm', id, { ticket: current.ticket });
    if (seq !== id || current.version !== version) return;
    if (!['rev', 'source', 'anchor', 'side'].every((k) => commit[k] === current.plan[k]))
      throw Error('预览已经改变，请重新确认。');
    history.push(structuredClone(coords));
    if (history.length > 32) history.shift();
    coords[commit.source] = current.dest;
    version++;
    clearRound(false);
    sync();
    const msg = '已将' + names[commit.source] + '移到' + names[commit.anchor] + sides[commit.side];
    log('check', msg);
    show('移动完成，可按 Ctrl + Z 撤销。');
  } catch (e) {
    fail(id, e);
  }
}
function undo() {
  if (!history.length) return;
  clearRound();
  coords = history.pop();
  version++;
  sync();
  show('已恢复上一步布局。');
  log('undo', '已撤销上一次移动');
}
function reset() {
  clearRound();
  coords = structuredClone(initial);
  history = [];
  source = 'A';
  anchor = 'B';
  input.value = original;
  version++;
  zoom = 1;
  sync();
  show('等待指令，确认后才会移动节点。');
  $('#log').replaceChildren();
  log('flow', '已载入实验流程 · 3 个节点');
}
function pick(id) {
  const role = picking || 'source';
  clearRound();
  if (role === 'source') {
    if (id === anchor) anchor = source;
    source = id;
    picking = 'anchor';
    show('已选中“' + names[id] + '”，请点击参照物。');
  } else if (id === source) {
    picking = 'anchor';
    show('请选择另一个节点作为参照物。', 'error');
  } else {
    anchor = id;
    show('已绑定两个节点，可以预览移动。');
    log('pointer', names[source] + ' → ' + names[anchor]);
  }
  sync();
}
function trace(target) {
  over = target;
  if (!record) return;
  if (record.hits.at(-1)?.target !== target) record.hits.push({ at: performance.now(), target });
}
async function listen() {
  if (state === 'listening') {
    stop();
    return;
  }
  if (!canVoice) return;
  const id = clearRound();
  state = 'listening';
  sync();
  record = { hits: [{ at: performance.now(), target: over }] };
  show('正在打开本机麦克风…', 'busy');
  try {
    await api('voice/start', id);
    while (seq === id) {
      const sent = performance.now();
      const { event, elapsed } = await api('voice/poll', id);
      if (seq !== id) return;
      const at = (performance.now() + sent) / 2;
      if (Number.isFinite(elapsed)) record.zero = at - elapsed;
      if (event.type === 'error') throw Error(event.message);
      if (event.type === 'ready') show('请说指令。说“这个”和“那个”时分别指向节点。', 'busy');
      if (event.type === 'partial') show('听到：' + event.text, 'busy');
      if (event.type === 'final') {
        const text = event.text.replace(/\s/g, '');
        if (cancelWords.has(text)) {
          stop();
          return;
        }
        input.value = text;
        if (text.includes('这个') || text.includes('那个')) {
          if (event.mentions?.length !== 2 || !Number.isFinite(record.zero))
            throw Error('未取得可靠的词时间，请重新指向并说出指令。');
          const hits = record.hits.map((h) => ({
            target: h.target,
            t: Math.max(0, Math.round(h.at - record.zero)),
          }));
          const time = Math.max(elapsed, ...hits.map((h) => h.t));
          await preview({ hits, mentions: event.mentions, elapsed: time });
          return;
        }
        await preview();
        return;
      }
      await wait(75);
    }
  } catch (e) {
    fail(id, e);
  }
}
async function replay() {
  const id = clearRound();
  state = 'replay';
  source = 'A';
  anchor = 'B';
  input.value = original;
  sync();
  show('在原音频时间上匹配两次指向…', 'busy');
  for (const [target, caption, delay] of [
    ['A', '把这个…', 950],
    ['B', '放到那个…', 1000],
    ['C', '右边。等待转写返回…', 850],
  ]) {
    if (id !== seq) return;
    const n = node(target);
    $$('.node').forEach((b) => delete b.dataset.active);
    n.dataset.active = 'true';
    const cursor = $('#cursor');
    cursor.hidden = false;
    cursor.style.left = n.offsetLeft + n.offsetWidth * 0.18 + 'px';
    cursor.style.top = n.offsetTop + n.offsetHeight * 0.26 + 'px';
    show(caption, 'busy');
    await wait(delay);
  }
  if (seq !== id) return;
  log('pointer', '转写到达时，指针已移至数据准备');
  await preview(
    {
      hits: [
        { t: 0, target: 'A' },
        { t: 950, target: 'B' },
        { t: 1950, target: 'C' },
      ],
      mentions: [
        { word: '这个', start: 200, end: 680 },
        { word: '那个', start: 1100, end: 1700 },
      ],
      elapsed: 2800,
    },
    true,
  );
}
for (const id in names) {
  const n = node(id);
  n.onclick = () => pick(id);
  n.onpointerenter = () => trace(id);
  n.onpointerleave = () => trace(null);
}
$('#from').onclick = () => {
  clearRound();
  picking = 'source';
  sync();
  show('请在画布上点击要移动的对象。');
};
$('#to').onclick = () => {
  clearRound();
  picking = 'anchor';
  sync();
  show('请在画布上点击参照物。');
};
$('#swap').onclick = () => {
  clearRound();
  [source, anchor] = [anchor, source];
  sync();
  show('已交换两个对象，请重新预览。');
};
$('#confirm').onclick = confirmMove;
$('#stop').onclick = () => stop();
$('#reset').onclick = reset;
$('#undo').onclick = undo;
$('#preview').onclick = () => preview();
$('#replay').onclick = replay;
$('#voice').onclick = listen;
$$('button[data-side]').forEach(
  (b) =>
    (b.onclick = () => {
      input.value = '把这个放到那个' + sides[b.dataset.side];
      preview({}, true);
    }),
);
input.addEventListener('input', () => {
  clearRound();
  sync();
  show('指令已更新，请重新预览。');
});
input.addEventListener('keydown', (e) => {
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && !e.repeat) {
    e.preventDefault();
    if (state !== 'preview' && !$('#preview').disabled) preview();
  }
});
document.addEventListener('keydown', (e) => {
  if ($('#guide-dialog').open) return;
  if (e.key === 'Escape') stop();
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z' && document.activeElement !== input) {
    e.preventDefault();
    undo();
  }
});
for (const event of ['pagehide', 'blur'])
  window.addEventListener(event, () => {
    if (state !== 'idle') stop('已离开当前窗口，待确认指令已取消。');
  });
document.addEventListener('visibilitychange', () => {
  if (document.hidden) stop('当前画布已隐藏，待确认指令已取消。');
});
$('#minus').onclick = () => {
  zoom = Math.max(0.8, Math.round((zoom - 0.1) * 10) / 10);
  draw();
};
$('#plus').onclick = () => {
  zoom = Math.min(1.2, Math.round((zoom + 0.1) * 10) / 10);
  draw();
};
$('#zoom').onclick = () => {
  zoom = 1;
  draw();
};
backend.onchange = () => {
  clearRound();
  sync();
  const local = backend.value === 'local';
  $('#privacy').textContent = local
    ? '仅在本机处理，不采集桌面'
    : backend.value === 'cli'
      ? '由本机 CLI 调用 Flash · 发送指令与节点'
      : '由 Flash API 解析指令与节点';
  show(
    local
      ? '使用本地规则解析中文方向。'
      : '预览时将指令和节点交给 Flash。快捷方向和回放始终在本机处理。',
  );
};
new ResizeObserver(draw).observe(board);
reset();
fetch('/capabilities')
  .then((r) => r.json())
  .then((c) => {
    $('#guide').hidden = !c.guide;
    canVoice = c.voice;
    $('#voice').disabled = !c.voice;
    if (!c.voice) {
      $('#voice-note').hidden = false;
      $('#voice-note').textContent = '语音不可用：请安装中文识别器及语音组件。';
    }
    $('#voice').title = c.voice
      ? '单次聆听，最长 12 秒；录音不上传'
      : '需安装 Windows 中文语音识别和 skyrise-voice.exe';
    for (const key of ['api', 'cli'])
      backend.querySelector('option[value=' + key + ']').disabled = !c[key];
  })
  .catch(() => show('无法获取可用功能，请重启本机服务。', 'error'));

// The user must explicitly request one lookup. Switching to the selected window
// is intentional in this mode. The guide has no shared planning or writing state.
const gd = $('#guide-dialog'),
  guideStatus = $('#guide-status'),
  controlName = $('#control-name');
const guideHint = guideStatus.textContent;
let lookup = 0,
  countdown;
function closeGuide() {
  clearInterval(countdown);
  if (lookup) {
    lookup = 0;
    api('stop', ++seq).catch(() => {});
  }
  gd.close();
}
$('#guide').onclick = () => {
  stop('已取消画布预览。');
  guideStatus.textContent = guideHint;
  guideStatus.className = '';
  $('#guide-go').disabled = controlName.disabled = false;
  gd.showModal();
  controlName.focus();
};
$('#guide-close').onclick = $('#guide-cancel').onclick = closeGuide;
gd.addEventListener('cancel', (e) => {
  e.preventDefault();
  closeGuide();
});
window.addEventListener('pagehide', () => {
  if (lookup) closeGuide();
});
$('#guide-form').onsubmit = async (e) => {
  e.preventDefault();
  if (lookup || !controlName.value.trim()) return;
  const id = ++seq;
  lookup = id;
  $('#guide-go').disabled = controlName.disabled = true;
  guideStatus.className = 'active';
  let seconds = 3;
  const tick = () => {
    guideStatus.textContent =
      seconds > 0
        ? '请把鼠标移到目标窗口内 · ' + seconds + ' 秒后定位'
        : '正在本机查找，匹配到的控件将短暂高亮。';
    seconds--;
  };
  tick();
  countdown = setInterval(tick, 1000);
  try {
    const r = await api('guide', id, { text: controlName.value.trim() });
    if (lookup !== id) return;
    if (r.found) {
      guideStatus.textContent = '已标出匹配的控件，没有执行点击。';
      log('target', '已完成一次本机窗口指引');
    }
  } catch (err) {
    if (lookup === id) {
      guideStatus.className = 'error';
      guideStatus.textContent = err.message;
    }
  } finally {
    if (lookup === id) {
      lookup = 0;
      clearInterval(countdown);
      $('#guide-go').disabled = controlName.disabled = false;
    }
  }
};
