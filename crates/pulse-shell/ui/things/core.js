// The core of the Things pack: the state, the small helpers, and the way to Pulse. The pack talks to Pulse only through
// window.PulseBridge (ui/bridge.js; the preview page puts a scripted bridge in its place). Nothing here draws.
(function (g) {
  'use strict';
  const B = g.PulseBridge, D = g.ThingsDates, W = g.ThingsWords.t;
  const doc = g.document;

  // ---- tiny helpers ----
  // h('div', { class: 'x', onClick: fn, style: { width: '4px' } }, child, 'text') makes an element. Text is always text, never markup.
  const h = (tag, props, ...kids) => {
    const el = doc.createElement(tag);
    Object.keys(props || {}).forEach((k) => {
      const v = props[k];
      if (v === null || v === undefined || v === false) return;
      if (k === 'class') el.className = v;
      else if (k === 'style') Object.keys(v).forEach((p) => { if (p.indexOf('--') === 0) el.style.setProperty(p, v[p]); else el.style[p] = v[p]; });
      else if (k.indexOf('on') === 0) el.addEventListener(k.slice(2).toLowerCase(), v);
      else el.setAttribute(k, v === true ? '' : String(v));
    });
    const add = (c) => { if (c === null || c === undefined || c === false) return; if (Array.isArray(c)) c.forEach(add); else el.appendChild(c.nodeType ? c : doc.createTextNode(String(c))); };
    kids.forEach(add);
    return el;
  };
  const icon = (name, size, stroke) => g.ThingsIcons.icon(name, size, stroke === undefined ? 2.1 : stroke);
  const pic = (name, cls, opts) => g.ThingsPictures.make(name, cls, opts);
  const NSV = 'http://www.w3.org/2000/svg';
  const mark = (d) => { const s = doc.createElementNS(NSV, 'svg'); [['aria-hidden', 'true'], ['width', 18], ['height', 18], ['viewBox', '0 0 18 18'], ['fill', 'none'], ['stroke', 'currentColor'], ['stroke-width', 2.6], ['stroke-linecap', 'round'], ['stroke-linejoin', 'round']].forEach(([k, v]) => s.setAttribute(k, v)); const p = doc.createElementNS(NSV, 'path'); p.setAttribute('d', d); s.appendChild(p); return s; };
  const minus = () => mark('M3 9h12'), plus = () => mark('M3 9h12M9 3v12'), arrow = (right) => mark(right ? 'M7 3l6 6l-6 6' : 'M11 3l-6 6l6 6');
  const sw = (on, label, fn) => h('button', { class: 'p-sw', type: 'button', role: 'switch', 'aria-checked': on ? 'true' : 'false', 'aria-label': label, onClick: fn }, h('span', {}));
  const stepper = (less, more, extra) => h('span', { class: 'p-step' }, h('button', { type: 'button', 'aria-label': 'Less', onClick: less }, minus()), h('button', { type: 'button', 'aria-label': 'More', onClick: more }, plus()));

  // The clock as the language writes it (Intl): 3:50 pm in English (the style of the design), 15:50 in German, 午後3:50 in Japanese. One helper for the
  // whole pack. `short` leaves out the minutes when they are zero, in English only (9 am); other languages always show them, because a bare hour (09, 9) is not clear. Minutes are counted from midnight.
  const clockAt = (totalMinutes, short) => {
    const m = ((Math.round(totalMinutes) % 1440) + 1440) % 1440, loc = D.locale === 'en-GB' ? 'en-US' : D.locale;
    const opt = { hour: 'numeric', timeZone: 'UTC' }; if (!(short && loc === 'en-US') || m % 60) opt.minute = '2-digit';
    const t = new Date(Date.UTC(1970, 0, 1, Math.floor(m / 60), m % 60)).toLocaleTimeString(loc, opt);
    return loc === 'en-US' ? t.replace(/\s?(AM|PM)$/, (x, p) => ' ' + p.toLowerCase()) : t;
  };
  // A stamp { utc_ms, offset_min } as a clock text and as an hour.
  const clockOf = (stamp) => clockAt(Math.floor(((stamp.utc_ms + stamp.offset_min * 60000) % 864e5 + 864e5) % 864e5 / 60000));
  const hourText = (hh) => clockAt(hh * 60, true);
  const hourOf = (stamp) => Math.floor(((stamp.utc_ms + stamp.offset_min * 60000) % 864e5 + 864e5) % 864e5 / 3600000);
  // Minutes and hours as the design writes them: 40m, 2h, 4h 10m; from 100 hours the hours only.
  const fmtMin = (m) => { m = Math.max(0, Math.floor(m)); return m < 60 ? m + 'm' : Math.floor(m / 60) + 'h' + (m % 60 ? ' ' + (m % 60) + 'm' : ''); };
  const fmt = (seconds) => fmtMin(seconds / 60);
  const fmtBig = (seconds) => { const m = Math.floor(seconds / 60); return m >= 6000 ? Math.round(m / 60) + 'h' : fmtMin(m); };

  // ---- the state ----
  const S = {
    door: 'unknown', status: null, caps: null, rules: null, settings: null, today: null, todayAt: 0,
    keyLost: false, helperSince: null, focus: null, focusAt: 0, home: null,
    page: 'home', mode: 'full', theme: 'auto', pcDark: false,
    view: 'Things_Apps', sel: -1, mins: 25, menu: false, cal: null, sheet: null, pin: null,
    fam: { till: 0, open: false }, icons: {}, opened: false, error: ''
  };
  const listeners = [];
  const changed = () => listeners.forEach((f) => f());

  // ---- the door ----
  const call = (method, params) => B.door(method, params);
  const quiet = (p) => p.catch(() => null);
  const capState = (item) => { const c = S.caps && S.caps.items.find((i) => i.item === item); return c ? c.state : 'yes'; };

  // A call that changes something. The door decides which calls need the parent's PIN ("Family lock: yes"): such a call answers
  // pin_required. Then the PIN box shows first, and the same call is made again once the PIN was right. There is no list of locked
  // calls in this pack. A person who closes the box gets a failure named `cancelled`, which callers leave alone.
  const change = async (method, params) => {
    try { return await call(method, params); } catch (e) {
      if (!(e && e.name === 'pin_required')) throw e;
      const ok = await Pin.ask(method);
      if (!ok) throw { name: 'cancelled', message: 'The PIN box was closed.' };
      return call(method, params);
    }
  };

  const Pin = {
    // The PIN box (of the old screen, design own/OwnLive). Six digits. From the fifth wrong try in a row the door sends a wait.
    ask(method) {
      return new Promise((resolve) => {
        const wait = S.status && S.status.family && S.status.family.wait_seconds ? S.status.family.wait_seconds : 0;
        S.pin = { resolve, five: method === 'limit.more_time', value: '', bad: 0, help: false, until: wait ? Date.now() + wait * 1000 : 0, busy: false };
        changed();
      });
    },
    close(ok) { const p = S.pin; S.pin = null; changed(); if (p) p.resolve(!!ok); },
    waitLeft() { return S.pin && S.pin.until > Date.now() ? Math.ceil((S.pin.until - Date.now()) / 1000) : 0; },
    async try(value) {
      const p = S.pin; if (!p || value.length < 6 || p.busy || Pin.waitLeft()) return;
      p.busy = true;
      try {
        const r = await call('pin.open', { pin: value });
        S.fam.till = r && r.expires_after_seconds ? Date.now() + r.expires_after_seconds * 1000 : 0; S.fam.open = true;
        if (S.status && S.status.family) S.status.family.pin_session = true;
        Pin.close(true);
      } catch (e) {
        p.busy = false; p.value = '';
        const ms = e && e.data && e.data.retry_after_ms;
        if (ms) p.until = Date.now() + ms;
        if (!(e && e.name === 'busy')) p.bad += 1; // a call that was turned away (busy) is not a wrong try
        changed();
      }
    },
    async lock() { try { await call('pin.close'); } catch (e) { console.error('pin.close failed: ' + (e && e.name)); } S.fam.till = 0; S.fam.open = false; if (S.status && S.status.family) S.status.family.pin_session = false; changed(); },
    unlockedMinutes() { return S.fam.open && (S.fam.till === 0 || S.fam.till > Date.now()) ? (S.fam.till ? Math.max(1, Math.ceil((S.fam.till - Date.now()) / 60000)) : -1) : 0; }
  };

  // ---- the theme ----
  const resolvedTheme = () => (S.theme === 'dark' || (S.theme !== 'light' && S.pcDark)) ? 'dark' : 'light';
  let sentTheme = '';
  const applyTheme = () => {
    doc.documentElement.setAttribute('data-theme', resolvedTheme());
    // The system's own title bar (Linux) follows the theme: dark, light, or the desktop's own for auto. The shell ignores it elsewhere.
    const want = 'theme_' + (S.theme === 'dark' || S.theme === 'light' ? S.theme : 'auto');
    if (B && B.windowControl && want !== sentTheme) { sentTheme = want; Promise.resolve(B.windowControl(want)).catch((e) => console.error('the window theme was not sent', e)); }
  };
  const setTheme = async (t) => {
    // The door keeps the theme: light, dark or auto. It is a setting, so family mode asks for the PIN.
    try { await change('settings.set', { theme: t }); S.theme = t; applyTheme(); changed(); } catch (e) { if (!(e && e.name === 'cancelled')) fail(e); }
  };
  const fail = (e) => { console.error('call failed: ' + (e && e.name) + ' ' + (e && e.message)); S.error = (e && e.message) || String(e); changed(); };

  // ---- the texts: the shell gives the texts of the language of the setting; the pack asks again when the language changes ----
  const loadTexts = async (tag) => {
    if (S.textsTag === tag) return;
    try { const r = await B.texts(tag || ''); g.ThingsWords.init(r.texts); S.textsTag = tag || ''; D.locale = r.tag === 'en' ? 'en-GB' : r.tag; } catch (e) { console.error('the texts could not be loaded: ' + (e && e.name)); }
  };

  // ---- loading ----
  const todayDay = () => (S.today && S.today.day) || D.today;
  let loading = false, again = false;
  const loadAll = async () => {
    if (loading) { again = true; return; }
    loading = true;
    try {
      do {
        again = false;
        const [status, settings] = await Promise.all([quiet(call('status.get')), quiet(call('settings.get'))]);
        if (status) S.status = status;
        S.keyLost = !!(status && status.state === 'key_lost');
        await loadTexts(settings ? settings.language : '');
        if (settings) { S.settings = settings; S.theme = settings.theme || 'auto'; applyTheme(); }
        if (status && status.state === 'running') {
          const [caps, rules, today, focus] = await Promise.all([quiet(call('capabilities.get')), quiet(call('rules.get')), quiet(call('usage.today')), quiet(call('focus.current'))]);
          if (caps) S.caps = caps; if (rules) S.rules = rules;
          if (today) { S.today = today; S.todayAt = Date.now(); D.setToday(today.day); }
          S.focus = focus ? focus.session : null; S.focusAt = Date.now();
          const fam = status.family;
          if (fam && fam.pin_session && !S.fam.open) { S.fam.open = true; S.fam.till = fam.unlock_minutes > 0 ? Date.now() + fam.unlock_minutes * 60000 : 0; }
          if (fam && !fam.pin_session) S.fam.open = false;
          const h2 = (status.helpers || []).find((x) => x.present === false);
          S.helperSince = h2 ? h2.since : null;
          await g.ThingsFrame.reload();
        } else if (status && status.state === 'importing') await g.ThingsFrame.reload();
        changed();
      } while (again);
    } finally { loading = false; }
  };
  const refreshToday = async () => {
    const today = await quiet(call('usage.today')); if (today) { S.today = today; S.todayAt = Date.now(); D.setToday(today.day); }
    const focus = await quiet(call('focus.current')); S.focus = focus ? focus.session : null; S.focusAt = Date.now();
    await g.ThingsFrame.reload(); changed();
  };

  // ---- events (the page never polls: a read after an event is the reaction to it) ----
  const onEvent = (method, p) => {
    if (method === 'usage.changed') { S.today = p; S.todayAt = Date.now(); if (D.isToday() || D.b === 0) refreshToday(); else changed(); }
    else if (method === 'rules.changed') { S.rules = p && p.rules ? p.rules : p; g.ThingsFrame.reload(); }
    else if (method === 'settings.changed') { const s = p && p.settings ? p.settings : p; if (s) { S.settings = s; S.theme = s.theme || 'auto'; applyTheme(); loadTexts(s.language).then(changed); } }
    else if (method === 'capabilities.changed') { S.caps = { items: p.items }; changed(); }
    else if (method === 'helper.missing') { S.helperSince = p && p.since ? p.since : { utc_ms: Date.now(), offset_min: 0 }; changed(); }
    else if (method === 'helper.back') { S.helperSince = null; changed(); }
    else if (method === 'front_app.changed') { if (S.today) { S.today.front_app = { app: p.app, name: p.name, since: p.at }; changed(); } }
    else if (method === 'session.changed') { refreshToday(); }
    else if (method === 'import.progress') { if (p && (p.phase === 'done' || p.phase === 'failed')) loadAll(); else g.ThingsFrame.reload(); }
    else if (method === 'service.stopping') { /* the state event that follows says not_running */ }
  };
  const onState = (state) => {
    S.door = state;
    if (state === 'running') loadAll(); else changed();
  };

  // ---- app icons (door apps.icon): asked once for each app on the screen; no icon: the letter shows ----
  // A miss is asked again up to 8 times, 4 s longer each time (about 2 minutes in all) (the helper sends the icon the first time the app is in front, which can be after the row is drawn); never more than ICON_TRIES asks for one app.
  const ICON_TRIES = 8, iconTries = {};
  const askIcon = async (app) => {
    iconTries[app] = (iconTries[app] || 0) + 1;
    const r = await quiet(call('apps.icon', { app }));
    if (r && r.found && r.data) { S.icons[app] = 'data:' + r.type + ';base64,' + r.data; changed(); }
    else if (iconTries[app] < ICON_TRIES && g.setTimeout) g.setTimeout(() => askIcon(app), 4000 * iconTries[app]);
  };
  const ensureIcon = (app) => {
    if (!app || S.icons[app] !== undefined) return;
    S.icons[app] = '';
    askIcon(app);
  };

  g.Things = { loadTexts, frame: () => g.ThingsFrame, B, S, D, W, h, icon, pic, minus, plus, arrow, mark, sw, stepper, call, change, quiet, capState, fmt, fmtMin, fmtBig, clockAt, hourText, clockOf, hourOf, Pin, applyTheme, setTheme, fail, loadAll, refreshToday, onEvent, onState, ensureIcon, resolvedTheme, todayDay,
    on(f) { listeners.push(f); }, changed };
})(window);
