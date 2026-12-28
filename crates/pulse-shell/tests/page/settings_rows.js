// Settings page, rows that depend on the install (run by JavaScriptCore like run.js: `jsc settings_rows.js -- <crate folder>`).
// The real ui/things/settings.js is drawn against a small fake document and a scripted Things core, and the text of what it drew is read:
//  - the full install (status.family.light false) shows no "Back up" row and no "Restore a backup" row (the door refuses both in system mode,
//    spec/door.md), and keeps the export rows; the light install shows all of them;
//  - the Store build (update.status reason "store") shows "Your system updates Pulse" and no update button;
//  - Linux (a data folder that starts with "/") never says that: "Up to date", or "Update available: v..." with a Download button that opens the release page.
const crate = arguments[0];
var window = this;
var console = { error: function () {} };
const ui = crate + '/ui/things/';
load(ui + 'words.js');
const Words = window.ThingsWords;
const en = JSON.parse(read(crate + '/../../texts/en.json'));
Words.init(en);
const W = Words.t;

let failed = 0, passed = 0;
function check(name, cond, detail) { if (cond) { passed++; return; } failed++; print('FAIL ' + name + (detail ? ': ' + detail : '')); }

// ---- a fake document: elements keep their children, text, attributes and click handlers ----
function node(tag) {
  const n = { tag: tag, nodeType: 1, kids: [], attrs: {}, on: {}, style: { setProperty: function () {} }, className: '', parent: null };
  n.appendChild = function (c) { c.parent = n; n.kids.push(c); return c; };
  n.setAttribute = function (k, v) { n.attrs[k] = v; };
  n.addEventListener = function (ev, f) { n.on[ev] = f; };
  n.classList = { add: function () {}, remove: function () {}, toggle: function () {} };
  return n;
}
window.document = {
  createElement: node, createElementNS: function (ns, tag) { return node(tag); },
  createTextNode: function (t) { return { nodeType: 3, text: String(t), kids: [] }; }, querySelector: function () { return null; }
};
const textOf = (n) => (n.nodeType === 3 ? n.text : n.kids.map(textOf).join(' '));
const all = (n, out) => { out = out || []; out.push(n); n.kids.forEach((k) => all(k, out)); return out; };
const buttonTexts = (root) => all(root).filter((n) => n.tag === 'button').map((n) => textOf(n).trim());

// ---- a scripted core of the pack (the parts settings.js reads) ----
const h = (tag, props, ...kids) => {
  const el = node(tag);
  Object.keys(props || {}).forEach((k) => { const v = props[k]; if (v === null || v === undefined || v === false) return; if (k === 'class') el.className = v; else if (k === 'style') return; else if (k.indexOf('on') === 0) el.on[k.slice(2).toLowerCase()] = v; else el.setAttribute(k, String(v)); });
  const add = (c) => { if (c === null || c === undefined || c === false) return; if (Array.isArray(c)) c.forEach(add); else el.appendChild(c.nodeType ? c : document.createTextNode(String(c))); };
  kids.forEach(add);
  return el;
};
let sheetFn = null;
const T = {
  S: { status: null, settings: { update_mode: 'download_and_ask', retention_months: 12, language: '' }, mode: 'full', theme: 'auto', caps: null },
  D: { today: '2026-12-27', locale: 'en-US', todayN: 0, num: () => 0, str: () => '2026-12-25' },
  W: W, h: h, B: {}, icon: () => node('svg'), arrow: () => node('svg'), pic: () => node('div'), sw: () => node('button'), stepper: () => node('span'),
  capState: () => 'yes', changed: function () {}, clockOf: () => '', applyTheme: function () {},
  frame: () => ({ themeButton: () => node('button'), sheet: (f) => { sheetFn = f; }, go: function () {} }),
};
window.Things = T;
window.ThingsPages = {};
load(ui + 'settings.js');
const page = window.ThingsPages.settings;

// Load the page's state through its own loader (P.upd comes from update.status).
async function load_(light, reason, upd, folder) {
  T.S.status = { family: { on: false, light: light, child_is_admin: false, pin_session: false, unlock_minutes: 10, wait_seconds: 0 }, data_folder: folder || 'C:\\ProgramData\\Pulse' };
  T.call = async (m) => (m === 'update.status' ? (upd || { state: 'unavailable', current_version: '3.0.0', reason: reason }) : m === 'settings.get' ? T.S.settings : m === 'status.get' ? T.S.status : m === 'family.users' ? { users: [] } : { requests: [] });
  T.quiet = (p) => p; T.change = T.call;
  await page.load();
}

async function run() {
  // The pane that shows depends on P.at (default "look"); click the menu rows to move there.
  async function pane(light, reason, id, upd, folder) {
    await load_(light, reason, upd, folder);
    page.enter();
    let main = page.render();
    const menu = all(main).find((n) => n.className && n.className.indexOf('p-menu') >= 0);
    const names = { gen: W('Things_General'), data: W('Things_YourData') };
    const btn = all(menu).find((n) => n.tag === 'button' && textOf(n).trim().indexOf(names[id]) === 0);
    btn.on.click();
    main = page.render();
    return main;
  }
  // light (user mode) install: Back up and Restore a backup are there
  let main = await pane(true, 'no_source', 'data');
  let texts = buttonTexts(main);
  check('light install shows the Back up button', texts.indexOf(W('Things_BackUp')) >= 0, JSON.stringify(texts));
  all(main).find((n) => n.tag === 'button' && textOf(n).trim() === W('Things_Open2') && textOf(n.parent.kids[0]).indexOf(W('Things_CopyRestoreOrDelete')) >= 0).on.click();
  let sheetRows = sheetFn().rows.map((r) => r.name);
  check('light install lists Restore a backup in the data sheet', sheetRows.indexOf('Restore a backup') >= 0 || sheetRows.indexOf(W('Restore a backup')) >= 0, JSON.stringify(sheetRows));
  // full (system mode) install: both are gone, the export rows stay
  main = await pane(false, 'no_source', 'data');
  texts = buttonTexts(main);
  check('full install shows no Back up button', texts.indexOf(W('Things_BackUp')) < 0 && textOf(main).indexOf(W('Things_Backup')) < 0, JSON.stringify(texts));
  all(main).find((n) => n.tag === 'button' && textOf(n).trim() === W('Things_Open2') && textOf(n.parent.kids[0]).indexOf(W('Things_CopyRestoreOrDelete')) >= 0).on.click();
  sheetRows = sheetFn().rows.map((r) => r.name);
  check('full install lists no Restore a backup in the data sheet', sheetRows.indexOf('Restore a backup') < 0, JSON.stringify(sheetRows));
  check('full install keeps Save a copy and Save a copy for Pulse 2', sheetRows.indexOf('Save a copy') >= 0 && sheetRows.indexOf('Save a copy for Pulse 2') >= 0, JSON.stringify(sheetRows));
  // updates: the Store build and Linux say the system updates Pulse and show no button on that line
  for (const reason of ['store']) {
    main = await pane(true, reason, 'gen');
    const line = all(main).find((n) => n.className === 'p-ln' && textOf(n).indexOf(W('Things_Updates')) >= 0);
    check('update reason ' + reason + ' says the system updates Pulse', textOf(line).indexOf(W('Things_YourSystemUpdatesPulse')) >= 0, textOf(line));
    check('update reason ' + reason + ' has no button on the updates line', all(line).filter((n) => n.tag === 'button').length === 0, textOf(line));
  }
  // Linux: no claim that the system updates Pulse; a newer version shows its number and a button that opens the release page
  const lin = '/home/someone/.local/share/pulse';
  main = await pane(false, null, 'gen', { state: 'available', current_version: '3.0.0', available_version: '3.0.1', reason: null }, lin);
  let lline = all(main).find((n) => n.className === 'p-ln' && textOf(n).indexOf(W('Things_Updates')) >= 0);
  check('Linux with a newer version shows the number', textOf(lline).indexOf(W('Settings_UpdateAvailableStatus', ['3.0.1'])) >= 0, textOf(lline));
  check('Linux with a newer version does not say the system updates Pulse', textOf(lline).indexOf(W('Things_YourSystemUpdatesPulse')) < 0, textOf(lline));
  const dl = all(lline).filter((n) => n.tag === 'button');
  check('Linux with a newer version has one button, Download', dl.length === 1 && textOf(dl[0]).trim() === W('Dash_LinkGo'), JSON.stringify(dl.map(textOf)));
  let opened = null;
  T.B.openLink = (which) => { opened = which; };
  dl[0].on.click();
  check('the Linux button opens the release page', opened === 'releases', String(opened));
  main = await pane(false, null, 'gen', { state: 'idle', current_version: '3.0.0', available_version: null, reason: null }, lin);
  lline = all(main).find((n) => n.className === 'p-ln' && textOf(n).indexOf(W('Things_Updates')) >= 0);
  check('Linux with nothing new says up to date and not that the system updates Pulse', textOf(lline).indexOf(W('Things_UpToDate')) >= 0 && textOf(lline).indexOf(W('Things_YourSystemUpdatesPulse')) < 0, textOf(lline));
  main = await pane(true, 'no_source', 'gen');
  const line = all(main).find((n) => n.className === 'p-ln' && textOf(n).indexOf(W('Things_Updates')) >= 0);
  check('a build with an updater keeps its Change button', all(line).filter((n) => n.tag === 'button').length === 1, textOf(line));
}
let done = false, err = null;
run().then(() => { done = true; }, (e) => { done = true; err = e; });
if (typeof drainMicrotasks === 'function') drainMicrotasks();
if (!done) print('FAIL the checks did not finish');
if (err) { failed++; print('FAIL ' + err + ' ' + (err.stack || '')); }
print('settings rows tests: ' + passed + ' passed, ' + failed + ' failed');
if (failed) throw new Error(failed + ' checks failed');
