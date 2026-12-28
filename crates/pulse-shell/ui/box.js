// The page of the locked box. It does three things and nothing else:
//  1. It shows the dashboard in the sandboxed frame (the page of the scheme `pulsebox`, made by the shell).
//  2. It passes the calls of the frame to the forwarder of this window. The forwarder has the list of a dashboard (session, read and
//     events calls only) and drops everything else; this page does not check the call again, and it never adds one.
//  3. It says every two seconds that it lives (a frozen page is hidden by the shell) and has one button: our main screen.
(function () {
  'use strict';
  const core = window.__TAURI__.core, ev = window.__TAURI__.event;
  const frame = document.getElementById('dash'), back = document.getElementById('back');
  const door = (method, params) => core.invoke('door', { method, params });

  // The address of the dashboard: the scheme of the shell (the scheme `pulsebox` on macOS and Linux, the host `pulsebox.localhost` on Windows).
  frame.src = core.convertFileSrc('dashboard.html', 'pulsebox');

  // The calls of the frame. Only a message from this frame, only the shape of one call.
  window.addEventListener('message', async (e) => {
    if (e.source !== frame.contentWindow) return;
    const d = e.data;
    if (!d || d.pulse !== 'call' || typeof d.method !== 'string' || typeof d.id !== 'number') return;
    const params = d.params && typeof d.params === 'object' ? d.params : {};
    let answer;
    try { answer = { pulse: 'answer', id: d.id, ok: true, result: await door(d.method, params) }; }
    catch (err) { answer = { pulse: 'answer', id: d.id, ok: false, error: { name: String((err && err.name) || 'failed'), message: String((err && err.message) || '') } }; }
    frame.contentWindow.postMessage(answer, '*');
  });

  // The door events go to the frame as they come.
  ev.listen('door-event', (e) => {
    const p = e.payload || {};
    frame.contentWindow.postMessage({ pulse: 'event', method: p.method, params: p.params }, '*');
  });

  // I live.
  const beat = () => core.invoke('box_beat').catch(() => {});
  beat();
  setInterval(beat, 2000);

  core.invoke('box_info').then((i) => { back.textContent = i.back; }).catch(() => { back.textContent = 'Pulse'; });
  back.addEventListener('click', () => core.invoke('box_open_main'));
})();
