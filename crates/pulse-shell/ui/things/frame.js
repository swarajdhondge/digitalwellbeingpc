// The frame of the Things pack (ticket P0): the window bar, the menu, the four sizes, the theme menu, the sheet, the PIN box, the family
// bar, the red strip and the full-page states. Pages (Home now) give the content of the middle; the frame puts it in place.
// Nothing here makes a number: every value comes from the pages, which read the door through window.PulseBridge.
(function (g) {
  'use strict';
  const T = g.Things, S = T.S, D = T.D, W = T.W, h = T.h, B = T.B;
  const doc = g.document, MOVE = '[data-move]';
  const PAGES = [['home', 'Things_Home', 'house'], ['controls', 'Things_Controls', 'hourglass'], ['health', 'Things_Health', 'heart-pulse'], ['insights', 'Things_Insights', 'chart-column']];
  // The click targets of the shell (`--open <target>`, a tray entry or an alert) and the page that each opens.
  const TARGETS = { today: 'home', focus: 'home', week: 'insights', limits: 'controls', sound: 'health', settings: 'settings', show_only: 'home', insights: 'insights', health: 'health', controls: 'controls', help: 'help', home: 'home' };
  const THEMES = [['light', 'Things_Light', 'sun'], ['dark', 'Things_Dark', 'moon'], ['auto', 'Things_System', 'monitor']];
  const F = { root: null, slots: {}, sig: {} };

  const modeOf = (w) => (w >= 1500 ? 'full' : w >= 1250 ? 'window' : w >= 700 ? 'small' : 'narrow');
  const themeNow = () => THEMES.find((t) => t[0] === S.theme) || THEMES[2];

  // ---- the shell commands behind the window bar ----
  // The shell has the commands: windowControl(action) with `minimize`, `toggle_maximize` and `close` (the system's own bar is off on Windows
  // and Linux), and startPulse for "Start Pulse" and "Restart Pulse". The preview page's bridge answers both.
  F.windowControl = (action) => { if (B.windowControl) return B.windowControl(action); console.error('windowControl(' + action + ') is not in the shell yet'); return null; };
  F.restart = async () => {
    // The shell starts the service (nothing answers) or the helper (only it is missing); a moment later the door is asked again.
    if (B.startPulse) { try { await B.startPulse(); await new Promise((r) => g.setTimeout(r, 1500)); } catch (e) { T.fail(e); return; } }
    try { const r = await B.doorState(); S.door = r.state; } catch (e) { T.fail(e); }
    T.loadAll();
  };
  // Each page is an object in window.ThingsPages: { load (reads the door), sig (text that changes when the page must be drawn again), render (the <main>), tick }.
  const PG = () => (g.ThingsPages || {})[S.page];
  F.reload = () => { const p = PG(), st = (g.ThingsPages || {}).start; return Promise.all([st && st.load ? st.load() : null, p && p.load ? p.load() : null]).then(T.changed); };
  F.go = (page) => { S.page = page; S.menu = false; S.cal = null; S.sheet = null; const np = PG(); if (np && np.enter) np.enter(); T.changed(); const m = doc.querySelector('.p-main'); if (m) m.scrollTop = 0; F.reload(); };

  // ---- pieces ----
  F.themeButton = () => h('button', { class: 'p-hth', type: 'button', 'aria-expanded': S.menu ? 'true' : 'false', 'aria-label': W('Things_ThemeTip', [W(themeNow()[1])]), onClick: () => { S.menu = !S.menu; S.cal = null; T.changed(); } }, T.icon(themeNow()[2], 20), W(themeNow()[1]));

  const railEl = () => {
    const item = (id, name, ic, extra) => h('button', Object.assign({ class: 'p-it p-it-' + id, type: 'button', 'aria-current': S.page === id ? 'page' : null, onClick: () => F.go(id) }, extra || {}), h('span', {}, T.icon(ic, 24)), W(name));
    const nav = h('nav', { class: 'p-rail', 'aria-label': W('Things_Menu') }, h('img', { class: 'p-logo', src: 'logo.png', alt: '' }),
      PAGES.map((p) => item(p[0], p[1], p[2])),
      h('button', { class: 'p-it p-theme', type: 'button', 'aria-expanded': S.menu ? 'true' : 'false', 'aria-label': W('Things_ThemeTip', [W(themeNow()[1])]), onClick: () => { S.menu = !S.menu; S.cal = null; T.changed(); } }, h('span', {}, T.icon(themeNow()[2], 24)), h('b', { style: { fontWeight: 'inherit' } }, W(themeNow()[1]))),
      item('help', 'Things_Help', 'circle-help'), item('settings', 'Things_Settings', 'settings-2'));
    return nav;
  };

  const titleEl = () => {
    const fam = S.status && S.status.family, mins = T.Pin.unlockedMinutes();
    const bar = fam && fam.on && !fam.light ? h('div', { class: 'x-fam' }, mins === 0 ? h('span', {}, T.icon('lock', 20), W('Things_FamilyMode')) : [h('span', {}, T.icon('lock-open', 20), mins > 0 ? W('Things_Unlocked', [mins]) : W('Things_UnlockedUntil')), h('button', { type: 'button', onClick: () => T.Pin.lock() }, W('Things_LockNow'))]) : null;
    const s12 = (d, w) => { const s = doc.createElementNS('http://www.w3.org/2000/svg', 'svg'); [['aria-hidden', 'true'], ['width', 12], ['height', 12], ['viewBox', '0 0 12 12'], ['fill', 'none'], ['stroke', 'currentColor'], ['stroke-width', 1.3]].forEach(([k, v]) => s.setAttribute(k, v)); const p = doc.createElementNS('http://www.w3.org/2000/svg', 'path'); p.setAttribute('d', d); s.appendChild(p); return s; };
    const max = S.maximised;
    // The Mac keeps the system's own bar (the shell sets PULSE_NATIVE_BAR), so the page draws no second set of the three buttons there.
    if (g.PULSE_NATIVE_BAR) return h('div', { class: 'p-title' }, bar);
    return h('div', { class: 'p-title' }, h('div', { class: 'p-drag', 'data-tauri-drag-region': '' }), bar,
      h('button', { type: 'button', 'aria-label': W('Things_Minimise'), title: W('Things_Minimise'), onClick: () => F.windowControl('minimize') }, s12('M1 6h10')),
      h('button', { type: 'button', 'aria-label': max ? W('Things_Restore') : W('Things_Maximise'), title: max ? W('Things_Restore') : W('Things_Maximise'), onClick: () => { F.windowControl('toggle_maximize'); } }, s12(max ? 'M1.5 3.5h7v7h-7zM3.5 3.5v-2h7v7h-2' : 'M1.5 1.5h9v9h-9z')),
      h('button', { class: 'p-x', type: 'button', 'aria-label': W('Things_Close'), title: W('Things_Close'), onClick: () => F.windowControl('close') }, s12('M1.5 1.5l9 9M10.5 1.5l-9 9')));
  };

  const menuEl = () => {
    if (!S.menu) return null;
    return [h('button', { class: 'p-mb', type: 'button', 'aria-label': W('Things_CloseMenu'), onClick: () => { S.menu = false; T.changed(); } }),
      h('div', { class: 'p-tm', role: 'group', 'aria-label': W('Things_Theme') }, THEMES.map(([id, name, ic]) => h('button', { type: 'button', 'aria-pressed': S.theme === id ? 'true' : 'false', onClick: () => { S.menu = false; T.setTheme(id); T.changed(); } }, T.icon(ic, 20), W(name))))];
  };

  // The sheet: a card over the page with a title, a line of text, rows (switch, choice, step or button) and one big button.
  // F.sheet(fn) opens it; fn answers the sheet as it is now: { title, text, code, rows, note, ok, go, red, ready, hue }. It is asked again at each change.
  F.sheet = (fn) => { S.sheet = fn; S.sheetFrom = doc.activeElement; T.changed(); g.setTimeout(() => { const e = doc.querySelector('.x-sheet'); if (e) e.focus(); }, 0); };
  F.closeSheet = () => { S.sheet = null; T.changed(); if (S.sheetFrom && S.sheetFrom.focus) S.sheetFrom.focus(); };
  const sheetEl = () => {
    if (!S.sheet) return null;
    const x = S.sheet(), ready = x.ready !== false, redo = () => T.changed();
    const row = (r) => r.pick ? h('button', { type: 'button', class: 'p-row', 'aria-pressed': r.on ? 'true' : 'false', style: r.red ? { color: 'color-mix(in srgb, var(--Status-Danger) 62%, var(--Text-Primary))' } : {}, onClick: () => { r.pick(); redo(); } }, h('span', { class: 'p-nm' }, h('b', {}, r.name), r.sub ? h('span', {}, r.sub) : null), r.end ? h('b', { style: { position: 'relative' } }, r.end) : null) : h('div', { class: 'x-row' }, h('div', { class: 'p-ln' }, h('span', { class: 'p-lt' }, h('b', {}, r.name), r.sub ? h('span', {}, r.sub) : null),
      r.sw ? h('button', { class: 'p-sw', type: 'button', role: 'switch', 'aria-checked': r.on ? 'true' : 'false', 'aria-label': r.name, onClick: () => { r.flip(); redo(); } }, h('span', {})) : null,
      r.step ? h('span', { class: 'p-step' }, h('button', { type: 'button', 'aria-label': 'Less', onClick: () => { r.less(); redo(); } }, T.minus()), h('button', { type: 'button', 'aria-label': 'More', onClick: () => { r.more(); redo(); } }, T.plus())) : null,
      r.day ? h('input', { class: 'x-date', type: 'date', 'aria-label': r.name, value: r.day, min: r.min, max: r.max, onChange: (e) => { r.set(e.target.value); redo(); } }) : null,
      r.act ? h('button', { class: 'p-soft', type: 'button', onClick: () => { r.go(); redo(); } }, r.act) : null),
      r.seg ? h('div', { class: 'x-seg', role: 'group', 'aria-label': r.name }, r.seg.map((q) => h('button', { type: 'button', 'aria-pressed': q.on ? 'true' : 'false', onClick: () => { q.pick(); redo(); } }, q.name))) : null);
    return h('div', { class: 'x-shade' }, h('button', { class: 'p-mb2', type: 'button', 'aria-label': W('Things_Close'), tabindex: '-1', onClick: F.closeSheet }),
      h('div', { class: 'x-sheet', role: 'dialog', 'aria-modal': 'true', 'aria-label': x.title, tabindex: '-1', style: { '--hue': 'var(' + (x.hue || '--Accent-Primary') + ')' }, onKeyDown: (e) => { if (e.key === 'Escape') { e.stopPropagation(); F.closeSheet(); } } },
        h('div', { class: 'p-ch' }, h('b', {}, x.title), h('button', { class: 'p-txt p-no', type: 'button', onClick: F.closeSheet }, W('Things_Close'))),
        x.text ? h('p', {}, x.text) : null, x.code ? h('code', {}, x.code) : null, x.pin ? h('input', { class: 'k-pin', type: 'password', 'aria-label': W('Things_PinLabel'), inputmode: 'numeric', autocomplete: 'off', maxlength: '6', placeholder: W('Things_PinPlaceholder'), value: x.pinValue || '', onInput: (e) => { x.setPin(e.target.value.replace(/\D/g, '').slice(0, 6)); redo(); } }) : null, h('div', { class: 'x-rows' }, (x.rows || []).map(row)),
        x.note ? h('p', { class: 'x-note', role: 'status' }, x.note) : null,
        x.ok ? h('button', { class: 'p-pill x-ok', type: 'button', 'aria-disabled': ready ? 'false' : 'true', style: x.red ? { background: '#C9363B', color: '#fff' } : {}, onClick: () => { if (ready) x.go(); } }, x.ok) : null));
  };

  // The PIN box. The door decides which call needs it; see Things.change. Six digits; after the fifth wrong try in a row the door sends
  // a wait (retry_after_ms) and the box shows it. Enter tries; Escape and Cancel close.
  let pinTimer = null;
  const pinEl = () => {
    const p = S.pin; if (!p) return null;
    const left = T.Pin.waitLeft(), wait = left > 0;
    const title = p.help ? W('Things_PinForgotTitle') : wait ? W('Things_PinWait') : p.bad ? W('Things_PinWrong') : p.five ? W('Things_PinFive') : W('Things_PinTitle');
    const text = p.help ? W('Things_PinForgotText') : wait ? W('Things_PinWaitText', [secondsText(left)]) : p.bad ? W('Things_PinWrongText') : p.five ? W('Things_PinFiveText') : W('Things_PinText');
    const input = h('input', { class: 'k-pin', type: 'password', 'aria-label': W('Things_PinLabel'), inputmode: 'numeric', autocomplete: 'off', maxlength: '6', placeholder: W('Things_PinPlaceholder'), value: p.value,
      onInput: (e) => { p.value = e.target.value.replace(/\D/g, '').slice(0, 6); e.target.value = p.value; } });
    const ask = !wait && !p.help;
    // The wait of the PIN box counts down with a timeout that sets itself again (the page has no interval timers: it listens to events).
    const countDown = () => { pinTimer = null; if (!S.pin || !T.Pin.waitLeft()) { T.changed(); return; } const t = doc.querySelector('.k-in p'); if (t) t.textContent = W('Things_PinWaitText', [secondsText(T.Pin.waitLeft())]); pinTimer = g.setTimeout(countDown, 1000); };
    if (wait && !pinTimer) pinTimer = g.setTimeout(countDown, 1000);
    const box = h('div', { class: 'k-box', role: 'dialog', 'aria-modal': 'true', 'aria-label': title, onKeyDown: (e) => { if (e.key === 'Enter' && e.target.tagName === 'INPUT') T.Pin.try(p.value); if (e.key === 'Escape') { e.stopPropagation(); T.Pin.close(false); } } },
      h('div', { class: 'k-art' }, T.pic('window-pin')),
      h('div', { class: 'k-in' }, h('h2', {}, title), h('p', { 'aria-live': 'polite' }, text), ask ? input : null,
        h('div', { class: 'k-btns' }, ask ? h('button', { class: 'p-pill', type: 'button', onClick: () => T.Pin.try(p.value) }, p.five ? W('Things_AddFive') : W('Things_Unlock')) : null, h('button', { class: 'k-soft', type: 'button', onClick: () => T.Pin.close(false) }, W('Things_Cancel'))),
        h('button', { class: 'k-link', type: 'button', onClick: () => { p.help = true; T.changed(); } }, W('Things_PinForgot'))));
    g.setTimeout(() => { const i = doc.querySelector('.k-pin'); if (i) i.focus(); }, 0);
    return h('div', { class: 'k-shade' }, box);
  };
  const secondsText = (n) => (n >= 120 ? W('Things_MinutesN', [Math.ceil(n / 60)]) : n === 1 ? W('Things_Seconds1') : W('Things_SecondsN', [n]));

  // ---- the full-page states: they take the place of every page ----
  const stateOf = () => {
    if (S.keyLost) return 'keylost';
    if (S.door !== 'running' && S.door !== 'unknown') return 'notrunning';
    if (S.door === 'unknown') return null;
    if (S.status && (S.status.state === 'starting' || S.status.state === 'importing')) return 'starting';
    return null;
  };
  const stateEl = (k) => {
    const hue = { starting: '--Section-Weekly', notrunning: '--Section-Focus', keylost: '--Status-Danger' }[k];
    const title = { starting: W('Things_Starting'), notrunning: W('Things_NotRunning'), keylost: W('Things_KeyTitle') }[k], text = { starting: W('Things_StartingText'), notrunning: W('Things_NotRunningText'), keylost: W('Things_KeyText') }[k];
    const btns = k === 'starting' ? null : h('div', { class: 'k-btns' }, h('button', { class: 'p-pill', type: 'button', onClick: k === 'notrunning' ? F.restart : () => F.restart() }, k === 'notrunning' ? W('Things_StartPulse') : W('Things_TryAgain')),
      k === 'keylost' ? h('button', { class: 'k-soft', type: 'button', onClick: () => { B.openFolder('data'); S.opened = true; T.changed(); } }, S.opened ? W('Things_FolderOpened') : W('Things_OpenFolder')) : null);
    return h('div', { class: 'x-state', role: 'status' }, h('div', { class: 'x-card', style: { '--hue': 'var(' + hue + ')' } }, h('div', { class: 'k-art' }, T.pic('state-' + k)), h('div', { class: 'k-in' }, h('h2', {}, title), h('p', {}, text), btns)));
  };

  // A page that is not built yet: its name, and a plain "coming next".
  const laterEl = () => {
    const name = { controls: 'Things_Controls', health: 'Things_Health', insights: 'Things_Insights', settings: 'Things_Settings', help: 'Things_Help', app: 'App', allapps: 'All apps' }[S.page] || S.page;
    return h('main', { class: 'p-main' }, h('header', { class: 'p-head', 'data-move': '1', 'data-k': 'head' }, h('img', { class: 'p-hlogo', src: 'logo.png', alt: '' }), h('div', {}, h('h1', {}, name)), F.themeButton()),
      h('section', { class: 'x-later', 'data-move': '1', 'data-k': 'hero' }, h('b', {}, W('Things_Later')), h('span', {}, W('Things_LaterText'))));
  };


  // ---- drawing: each part is built again only when what it shows has changed ----
  const mount = (key, sig, make) => {
    if (F.sig[key] === sig) return;
    F.sig[key] = sig;
    const slot = F.slots[key], saved = key === 'page' && slot.firstChild ? slot.firstChild.scrollTop : 0;
    const typing = g.document.activeElement && g.document.activeElement.classList && g.document.activeElement.classList.contains('k-pin') && slot.contains(g.document.activeElement);
    const made = make();
    slot.replaceChildren(...(Array.isArray(made) ? made : made ? [made] : []));
    if (key === 'page' && saved && slot.firstChild) slot.firstChild.scrollTop = saved;
    if (typing) { const i = slot.querySelector('.k-pin'); if (i) { i.focus(); const n = i.value.length; i.setSelectionRange(n, n); } }
  };
  F.render = () => {
    const mode = modeOf(F.width()), turn = F.root.getAttribute('data-mode') && F.root.getAttribute('data-mode') !== mode;
    // A change of size: note where every card is, switch the size, build the parts again, and let each card slide from its old place.
    const before = turn && !reduced() ? boxes() : null;
    if (turn || !F.root.getAttribute('data-mode')) F.root.setAttribute('data-mode', mode);
    S.mode = mode;
    F.root.setAttribute('data-page', S.page);
    const pgs = g.ThingsPages || {}, first = pgs.start && pgs.start.active() ? pgs.start : null, state = first ? null : stateOf(), pageKey = first ? 'start' : state || S.page, pg = first || PG();
    if (first) { F.root.setAttribute('data-page', 'start'); F.root.setAttribute('data-bare', ''); } else F.root.removeAttribute('data-bare');
    mount('page', pageKey + '|' + (state ? S.opened : pg ? pg.sig() + '|' + [S.cal ? 1 : 0, S.menu ? 1 : 0, S.theme, S.mode, S.textsTag].join() : [S.theme, S.menu, S.mode, S.textsTag].join()), () => (state ? stateEl(state) : pg ? pg.render() : laterEl()));
    // The language is part of each key: a changed language redraws the words of the rail, the bar and the menu at once.
    mount('rail', [S.page, S.theme, S.menu, S.textsTag].join('|'), railEl);
    mount('title', [S.status && S.status.family && JSON.stringify(S.status.family), T.Pin.unlockedMinutes(), S.maximised, S.textsTag].join('|'), titleEl);
    mount('menu', 'm' + S.menu + S.theme + S.mode + S.textsTag, menuEl);
    mount('cal', S.cal ? JSON.stringify([S.cal, D.a, D.b, g.ThingsHome.month[S.cal.mon] && g.ThingsHome.month[S.cal.mon].length, D.maxBack()]) : '', g.ThingsHome.calEl);
    mount('sheet', S.sheet ? 'open' + JSON.stringify(S.sheet()) : '', sheetEl);
    mount('pin', S.pin ? JSON.stringify([S.pin.bad, S.pin.help, S.pin.until, S.pin.five]) : '', pinEl);
    if (before) F.glide(before);
    doc.documentElement.setAttribute('data-ready', '1');
  };

  // ---- the four sizes: by the width of the window, never of the screen ----
  F.width = () => Math.max(380, doc.documentElement.clientWidth);
  const reduced = () => g.matchMedia && g.matchMedia('(prefers-reduced-motion: reduce)').matches;
  // The cards by name (data-k), so that a card that is built again still finds its old place.
  const boxes = () => new Map([...F.root.querySelectorAll(MOVE)].map((e) => [e.getAttribute('data-k'), { el: e, rect: e.getBoundingClientRect() }]));
  // The cards slide from where they were to where they are now: 420 ms, and not at all when the person asked for less movement.
  F.glide = (before) => {
    const after = boxes(), ease = { duration: 420, easing: 'cubic-bezier(0.2, 0, 0, 1)' };
    const step = (k) => (before.has(k) && after.has(k) ? { x: before.get(k).rect.left - after.get(k).rect.left, y: before.get(k).rect.top - after.get(k).rect.top } : { x: 0, y: 0 });
    after.forEach((a, k) => {
      const d = step(k), up = a.el.parentElement && a.el.parentElement.closest(MOVE);
      if (up) { const p = step(up.getAttribute('data-k')); d.x -= p.x; d.y -= p.y; }
      if (d.x || d.y) a.el.animate([{ transform: 'translate(' + d.x + 'px, ' + d.y + 'px)' }, { transform: 'none' }], ease);
    });
    const rail = F.root.querySelector('.p-rail'); if (rail) rail.animate([{ opacity: 0 }, { opacity: 1 }], ease);
  };

  // ---- start ----
  F.build = () => {
    F.root = h('div', { class: 'p-app', 'data-mode': '' });
    ['rail', 'page', 'menu', 'cal', 'sheet', 'pin', 'title'].forEach((k) => { F.slots[k] = h('div', { class: 'slot' }); F.root.appendChild(F.slots[k]); });
    doc.getElementById('root').appendChild(F.root);
    F.root.addEventListener('keydown', (e) => { if (e.key === 'Escape') { if (S.menu) { S.menu = false; T.changed(); } else if (S.cal) g.ThingsHome.closeCal(); } });
  };
  // The window's least and first size are in css pixels, and only the page knows how big a css pixel is (screen scale times the text size of Windows).
  let lastScale = 0;
  const tellScale = () => { if (!B.cssScale || g.devicePixelRatio === lastScale) return; lastScale = g.devicePixelRatio; Promise.resolve(B.cssScale(lastScale)).catch((e) => console.error('the window scale was not sent', e)); };
  // The maximise button shows "restore" when the window is maximised. The page asks the shell (the window's own state) instead of keeping its own flag,
  // so a maximise done another way (a double click on the bar, Win+Up, a restore by the shell) shows the right button too. The size of the window is
  // not enough: on GNOME (Wayland) the page sees the whole monitor as the screen, and a maximised window leaves out the top bar and the dock. Without a
  // shell answer (the preview page) the size is compared with the screen.
  const sizeMax = () => g.outerWidth >= g.screen.availWidth - 2 && g.outerHeight >= g.screen.availHeight - 2;
  const setMax = (m) => { if (m !== S.maximised) { S.maximised = m; T.changed(); } };
  const readMax = () => { Promise.resolve(B.windowControl ? B.windowControl('is_maximized') : null).then((m) => setMax(typeof m === 'boolean' ? m : sizeMax()), (e) => { console.error('the window state was not read', e); setMax(sizeMax()); }); };
  let queued = false;
  const schedule = () => { if (queued) return; queued = true; g.queueMicrotask(() => { queued = false; F.render(); }); };
  F.start = async () => {
    const mq = g.matchMedia ? g.matchMedia('(prefers-color-scheme: dark)') : null;
    if (mq) { S.pcDark = mq.matches; mq.addEventListener('change', () => { S.pcDark = mq.matches; T.applyTheme(); T.changed(); }); }
    T.applyTheme();
    // The texts first (English, or the language of the last answer of the shell), so that the first picture has words.
    await T.loadTexts('');
    tellScale(); readMax();
    F.build(); T.on(schedule); D.on(() => { F.reload(); T.changed(); });
    let last = F.width();
    new g.ResizeObserver(() => { tellScale(); readMax(); const w = F.width(); if (w !== last) { last = w; schedule(); } }).observe(doc.documentElement);
    // The clock of the page (the countdown of a focus session, the minutes of "Now using", the time left of an unlocked PIN) ticks once a second
    // with a timeout that sets itself again, and does nothing while the window is hidden. It makes no call of the door.
    const tick = () => { g.setTimeout(tick, 1000); if (doc.hidden) return; const pg = PG(); if (pg && pg.tick) pg.tick(); if (S.fam.open && S.fam.till && S.fam.till <= Date.now()) { S.fam.open = false; T.changed(); } else if (S.fam.till) schedule(); };
    g.setTimeout(tick, 1000);
    F.render();
    await B.onEvent(T.onEvent); await B.onState(T.onState);
    if (B.onTarget) await B.onTarget((t) => { if (TARGETS[t]) F.go(TARGETS[t]); });
    const first = await B.doorState(); S.door = first.state;
    if (S.door === 'running') await T.loadAll(); else T.changed();
    if (B.takeTarget) { const t = await B.takeTarget(); if (t && TARGETS[t]) F.go(TARGETS[t]); }
    T.changed();
  };
  g.ThingsFrame = F;
})(window);
