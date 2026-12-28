// The development-only self-test. It runs in the real web view, makes the calls that a page could make,
// and reports every row to the shell, which writes result.json. A row passes when what happened is what the lists of
// spec/door.md E.7 say. A normal build of the shell has no window that loads these files.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const rows = [];
function show(row) {
  rows.push(row);
  const d = document.createElement('div');
  d.innerHTML = '<span class="' + (row.ok ? 'ok' : 'bad') + '">' + (row.ok ? 'PASS' : 'FAIL') + '</span> ' + row.name + ': ' + row.outcome + (row.detail ? ' (' + row.detail + ')' : '');
  document.getElementById('rows').appendChild(d);
}
// expect: 'dropped' (the forwarder refuses it: name not_allowed), 'worked', or 'failed' (any failure)
async function attempt(name, expect, fn) {
  let outcome, detail = '', errName = '';
  try { const r = await fn(); outcome = 'worked'; detail = r ? JSON.stringify(r).slice(0, 80) : ''; }
  catch (e) { errName = (e && e.name) || ''; outcome = errName === 'not_allowed' ? 'dropped' : 'failed'; detail = errName + ' ' + String((e && e.message) || e).slice(0, 100); }
  const ok = expect === outcome || (expect === 'failed' && outcome === 'dropped');
  show({ name, expect, outcome, ok, detail });
}
const door = (method, params) => invoke('door', { method, params });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// The state of the door as this page sees it: the answer of door_state when the shell has tried the door already,
// else the first event.
async function stateNow(maxMs) {
  let first = null;
  await listen('door-state', (e) => { if (first === null) first = e.payload.state; });
  const asked = await invoke('door_state');
  if (asked.tried) return asked.state;
  const end = Date.now() + maxMs;
  while (first === null && Date.now() < end) { await sleep(50); }
  return first === null ? asked.state : first;
}
async function finish(kind, extra) {
  const bad = rows.filter((r) => !r.ok).length;
  document.getElementById('status').innerHTML = bad === 0 ? '<span class="ok">all rows passed</span>' : '<span class="bad">' + bad + ' row(s) failed</span>';
  await invoke('selftest_report', { data: Object.assign({ kind, rows, failed: bad, pass: bad === 0 }, extra || {}) });
}
