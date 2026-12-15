'use strict';
// A window lookup owns its own request number. It never enters the model prompt.
(() => {
  const modal = $('#guide-dialog'),
    status = $('#guide-status'),
    name = $('#control-name');
  const go = $('#guide-go'),
    cancel = $('#guide-cancel');
  const once = $('#guide-once'),
    follow = $('#guide-watch');
  const prepare = $('#watch-prepare'),
    apply = $('#watch-apply');
  const typeNames = {
    checkbox: '复选框',
    button: '按钮',
    tab: '选项卡',
    radio: '单选按钮',
    link: '链接',
    menu: '菜单项',
  };
  const finals = {
    ended: '跟踪已结束。',
    stale: '目标已经改变，已拒绝这次切换。请重新跟踪。',
    unknown: '无法确认操作结果。请在目标窗口检查实际状态，不要重复切换。',
    unsupported: '窗口已关闭、被最小化或不支持跟踪。',
    error: '窗口没有响应，或辅助功能接口不可用。',
  };
  let watching = false,
    active = null;
  const boolLabel = (b) => (b ? '已勾选' : '未勾选');
  const report = (text, tone = '') => {
    if (status.textContent !== text) status.textContent = text;
    status.className = tone;
  };
  function invalidate() {
    if (active) {
      active.ticket = null;
      active.preparing = false;
    }
    apply.hidden = $('#toggle-preview').hidden = true;
    apply.disabled = true;
  }
  function controls() {
    name.disabled = once.disabled = follow.disabled = !!active;
    go.hidden = !!active;
    go.disabled = !!active;
    cancel.textContent = active ? (watching ? '停止跟踪' : '取消指引') : '关闭';
    cancel.classList.toggle('stop-live', !!active);
    prepare.hidden = !(active?.eligible && !active?.ticket && !active?.applying);
    prepare.disabled = !!active?.preparing;
  }
  function mode(watch) {
    if (active) return;
    watching = watch;
    once.setAttribute('aria-pressed', String(!watch));
    follow.setAttribute('aria-pressed', String(watch));
    $('#observed').hidden = true;
    invalidate();
    controls();
    go.textContent = watch ? '开始跟踪' : '开始指引';
    $('#guide-help').textContent = watch
      ? '开始后，在 3 秒内把鼠标移到目标窗口上。只跟踪所选窗口，最长 60 秒。'
      : '输入控件名称，开始后在 3 秒内把鼠标移到目标窗口上，无需点击。';
    name.placeholder = watch ? '例如：自动换行' : '例如：保存';
    report(
      watch
        ? '只在本机查找。要切换复选框，请输入完整名称，并在预览后确认。'
        : '仅在本机查找控件。唯一匹配时标注 3 秒，不执行点击。',
    );
  }
  function finish(run, message, tone = '', notify = false) {
    if (active !== run) return;
    clearInterval(run.timer);
    invalidate();
    active = null;
    if (notify) {
      if (run.watch) api('watch/stop', run.id).catch(() => {});
      else api('stop', ++seq).catch(() => {});
    }
    $('#observed').hidden = true;
    controls();
    report(message, tone);
  }
  function close() {
    if (active) {
      const wasApplying = active.applying;
      finish(active, '', '', true);
      if (wasApplying) {
        show('已停止等待。切换可能已生效，请核对目标窗口。', 'error');
        log('target', '切换结果待核对');
      }
    }
    modal.close();
  }
  function update(run, observation) {
    if (active !== run) return;
    const { state: s, rev, kind, checked, canToggle } = observation;
    if (s === 'applied') {
      const ok = run.applying && checked === !run.old;
      const msg = ok ? '切换完成，已回读：' + boolLabel(checked) + '。' : finals.unknown;
      finish(run, msg, ok ? 'active' : 'error');
      log('target', ok ? '复选框已切换并核对' : '请核对目标窗口');
      return;
    }
    if (Object.hasOwn(finals, s)) {
      finish(
        run,
        run.applying && s !== 'stale' ? finals.unknown : finals[s],
        s === 'ended' ? '' : 'error',
      );
      return;
    }
    if (run.applying || s === 'applying') {
      report('正在等待目标应用回读，请勿重复操作。', 'active');
      return;
    }
    if (s === 'selecting') return;
    if (!['found', 'missing', 'ambiguous'].includes(s)) throw Error('无法识别控件状态。');
    const changed =
      run.rev !== rev ||
      run.checked !== checked ||
      run.kind !== kind ||
      run.last !== s ||
      run.canToggle !== canToggle;
    if (changed) {
      invalidate();
      run.generation++;
    }
    Object.assign(run, { rev, checked, kind, last: s, canToggle });
    run.eligible =
      s === 'found' && kind === 'checkbox' && canToggle === true && typeof checked === 'boolean';
    $('#observed').hidden = false;
    $('#watch-kind').textContent = typeNames[kind] || '未定位';
    $('#watch-value').textContent =
      s === 'found'
        ? kind === 'checkbox' && typeof checked === 'boolean'
          ? boolLabel(checked)
          : '只读'
        : '—';
    $('#watch-state').textContent =
      s === 'found' ? '已定位 · 持续跟踪' : s === 'missing' ? '等待控件出现' : '发现多个同名控件';
    $('#watch-age').textContent = '版本 ' + rev;
    if (changed) {
      report(
        s === 'missing'
          ? '等待控件重新出现。'
          : s === 'ambiguous'
            ? '请停止跟踪，换用更完整的名称。'
            : run.eligible
              ? '请先核对高亮的复选框，再预览切换。'
              : '此控件仅可跟踪，不会执行操作。',
        s === 'found' ? '' : 'error',
      );
    }
    controls();
  }
  function tick(run) {
    if (active !== run) return;
    const now = performance.now();
    const remaining = Math.ceil((run.start + 3000 - now) / 1000);
    if (!run.last && !run.applying)
      report(
        remaining > 0
          ? '请把鼠标移到目标窗口内 · ' + remaining + ' 秒后定位'
          : run.watch
            ? '正在识别目标窗口…'
            : '正在本机查找，匹配到的控件将短暂高亮。',
        'active',
      );
    if (run.ticket) {
      const left = Math.ceil((run.expires - now) / 1000);
      if (left <= 0) {
        invalidate();
        controls();
        report('确认已过期，请重新预览。', 'error');
      } else apply.textContent = '确认切换 · ' + left + ' 秒';
    }
  }
  async function start(e) {
    e.preventDefault();
    if (active || !name.value.trim()) return;
    const run = { id: ++seq, watch: watching, start: performance.now(), generation: 0 };
    active = run;
    controls();
    tick(run);
    run.timer = setInterval(() => tick(run), 200);
    try {
      const result = await api(watching ? 'watch/start' : 'guide', run.id, { text: name.value.trim() });
      if (active !== run) return;
      if (!run.watch) {
        finish(run, '已标出匹配的控件，没有执行点击。', 'active');
        log('target', '已完成一次本机窗口指引');
        return;
      }
      if (result.state) update(run, result);
      while (active === run) {
        await wait(160);
        if (active !== run) return;
        const receipt = await api('watch/poll', run.id);
        if (active !== run) return;
        update(run, receipt);
      }
    } catch (e) {
      finish(run, run.applying ? finals.unknown : e.message, 'error', true);
    }
  }
  prepare.onclick = async () => {
    const run = active;
    if (!run?.eligible || run.preparing || run.applying) return;
    const { rev, checked, generation } = run;
    run.preparing = true;
    controls();
    const startTime = performance.now();
    try {
      const confirmation = await api('watch/prepare', run.id, { version: rev });
      if (active !== run || generation !== run.generation || !run.eligible) return;
      if (confirmation.rev !== rev || confirmation.checked !== checked || !confirmation.ticket)
        throw Error('控件状态已改变，请重新预览。');
      run.ticket = confirmation.ticket;
      run.expires = startTime + 10000;
      $('#toggle-from').textContent = boolLabel(checked);
      $('#toggle-to').textContent = boolLabel(!checked);
      $('#toggle-preview').hidden = apply.hidden = false;
      apply.disabled = false;
      report('核对高亮位置和状态后，点击确认。');
      tick(run);
    } catch (e) {
      if (active === run) report(e.message, 'error');
    } finally {
      if (active === run) {
        run.preparing = false;
        controls();
      }
    }
  };
  apply.onclick = async () => {
    const run = active;
    if (!run?.ticket || !run.eligible || run.applying || performance.now() >= run.expires) return;
    const { id, rev, ticket } = run;
    run.applying = true;
    run.old = run.checked;
    invalidate();
    controls();
    report('正在等待目标应用回读，请勿重复操作。', 'active');
    try {
      const result = await api('watch/apply', id, { ticket, version: rev });
      if (active === run && result.state !== 'applying') update(run, result);
    } catch {
      finish(run, finals.unknown, 'error', true);
    }
  };
  $('#guide').onclick = () => {
    if (backend.value === 'server') forgetSession();
    else stop('已取消画布预览。');
    mode(false);
    modal.showModal();
    name.focus();
  };
  once.onclick = () => mode(false);
  follow.onclick = () => mode(true);
  $('#guide-close').onclick = cancel.onclick = close;
  $('#guide-form').onsubmit = start;
  modal.addEventListener('cancel', (e) => {
    e.preventDefault();
    close();
  });
  window.addEventListener('pagehide', () => {
    if (modal.open) close();
  });
  // Selecting another window is deliberate, but a pending confirmation should
  // never survive leaving the panel or a subsequent position/state change.
  window.addEventListener('blur', () => {
    if (active?.ticket || active?.preparing) {
      active.generation++;
      invalidate();
      controls();
      report('请重新预览后再确认。');
    }
  });
})();
