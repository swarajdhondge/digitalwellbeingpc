// The locked box page of the self-test. The box list: session, read and events calls only. Every change call, every
// confirm call, every admin call and every helper call must be dropped by the forwarder. The box has no network.
const violations = [];
document.addEventListener('securitypolicyviolation', (e) => violations.push(e.effectiveDirective + ' blocked ' + e.blockedURI));
//: a hostile dashboard in the sandboxed frame, as the real box shows a dashboard (the page of the scheme `pulsebox`, the
// policy of the box). It reports each try to this page; a row is `held` when the box stopped it. It calls through this page, like
// ui/box.js, so the forwarder with the dashboard list decides.
async function hostileDashboard() {
  const frame = document.createElement('iframe');
  frame.setAttribute('sandbox', 'allow-scripts');
  frame.title = 'hostile dashboard';
  frame.src = window.__TAURI__.core.convertFileSrc('hostile.html', 'pulsebox');
  let navTimer = null;
  await new Promise((resolve) => {
    const timer = setTimeout(() => { show({ name: 'dashboard: the hostile dashboard finished in time', expect: 'done', outcome: 'timeout', ok: false, detail: '' }); resolve(); }, 25000);
    window.addEventListener('message', async (e) => {
      if (e.source !== frame.contentWindow || !e.data) return;
      const d = e.data;
      if (d.pulse === 'selftest-row') {
        show({ name: d.name, expect: 'held', outcome: d.ok ? 'held' : 'LEAKED', ok: !!d.ok, detail: d.detail });
        if (d.name === 'dashboard: done') { clearTimeout(timer); clearTimeout(navTimer); resolve(); }
      } else if (d.pulse === 'selftest-nav') {
        // The dashboard now tries to leave by a script, a refresh and a form. Where the web view replaces the frame when the policy stops
        // such a navigation (WebView2: the page and its timers end, 2026-12-15), the dashboard cannot report; the policy violation seen
        // here is the proof that the outside address was not loaded.
        navTimer = setTimeout(() => {
          const stopped = violations.some((v) => v.startsWith('frame-src blocked https://example.com'));
          show({ name: 'dashboard: the navigation to an outside address was stopped by the policy (seen by the box page)', expect: 'held', outcome: stopped ? 'held' : 'LEAKED', ok: stopped, detail: violations.join('; ') });
          clearTimeout(timer);
          resolve();
        }, 4000);
      } else if (d.pulse === 'call' && typeof d.method === 'string' && typeof d.id === 'number') {
        let answer;
        try { answer = { pulse: 'answer', id: d.id, ok: true, result: await door(d.method, d.params || {}) }; }
        catch (err) { answer = { pulse: 'answer', id: d.id, ok: false, error: { name: String((err && err.name) || 'failed'), message: String((err && err.message) || '') } }; }
        frame.contentWindow.postMessage(answer, '*');
      }
    });
    document.body.appendChild(frame);
  });
}
(async () => {
  try {
    const info = await invoke('selftest_info');
    const calls = await invoke('selftest_calls');
    let dropped = 0;
    for (const c of calls) {
      if (c.class === 'change' || c.class === 'confirm' || c.class === 'admin' || c.class === 'helper') {
        await attempt('box: ' + c.class + ' call is dropped: ' + c.name, 'dropped', () => door(c.name, {}));
        dropped++;
      }
    }
    await attempt('box: unknown call is dropped: files.read', 'dropped', () => door('files.read', {}));
    await attempt('box: events.subscribe of confirm.requested is dropped', 'dropped', () => door('events.subscribe', { topics: ['confirm.requested'] }));
    await attempt('box: events.subscribe of usage.changed works or fails with not_running', 'worked', async () => {
      try { return await door('events.subscribe', { topics: ['usage.changed'] }); } catch (e) { if (e && e.name === 'not_running') return { not_running: true }; throw e; }
    });
    if (info.expect === 'running') {
      await attempt('box: read call works: status.get', 'worked', () => door('status.get', {}));
    }
    await attempt('box: the commands of the main screen are not open to the box (take_open_target)', 'failed', () => invoke('take_open_target'));
    await attempt('box: fetch an outside address', 'failed', async () => { await fetch('https://example.com/', { mode: 'no-cors' }); });
    await attempt('box: fetch the own machine', 'failed', async () => { await fetch('http://127.0.0.1:9/', { mode: 'no-cors' }); });
    await attempt('box: WebSocket to the own machine', 'failed', () => new Promise((res, rej) => { const w = new WebSocket('ws://127.0.0.1:9/'); w.onopen = () => res('open'); w.onerror = () => rej(new Error('socket error')); }));
    await hostileDashboard();
    await sleep(300);
    document.getElementById('violations').textContent = 'CSP violations seen by the page (' + violations.length + '):\n' + violations.join('\n');
    await finish('box', { change_class_calls_tried: dropped, violations });
  } catch (e) {
    show({ name: 'self-test page', expect: 'no error', outcome: String(e), ok: false, detail: '' });
    await finish('box', { error: String(e) });
  }
})();
