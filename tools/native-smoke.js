// Only injected by --smoke-desktop into a hidden WebView2 window.
window.addEventListener(
  'DOMContentLoaded',
  async () => {
    if (location.hostname !== '127.0.0.1') return;
    const check = async (condition) => {
      for (let n = 0; n < 150; n++) {
        if (condition()) return;
        await new Promise((r) => setTimeout(r, 35));
      }
      throw new Error('state timeout');
    };
    try {
      const get = (id) => document.getElementById(id);
      const a = document.querySelector('[data-node=A]');
      const before = a.style.left;
      if (!before || get('backend').value !== 'local') throw new Error('initialization');
      get('preview').click();
      await check(() => !get('ghost').hidden && get('ghost').dataset.side === 'right');
      const dest = get('ghost').style.left;
      if (!dest || dest === before) throw new Error('geometry');
      get('confirm').click();
      await check(() => a.style.left === dest && !get('undo').disabled);
      get('undo').click();
      await check(() => a.style.left === before);
      window.ipc.postMessage('skyrise:pass');
    } catch {
      window.ipc.postMessage('skyrise:fail');
    }
  },
  { once: true },
);
