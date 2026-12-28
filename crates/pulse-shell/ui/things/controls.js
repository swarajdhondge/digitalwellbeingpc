// Controls (design: controls/ControlsLive, controls.md): app limits and the four cards (goal, bedtime, screen breaks, focus), each with a
// "More" sheet. Reads rules.get; every change is a door call that the door may lock behind the PIN (Things.change). The words are
// wrapped in W: the English text is its own key.
(function (g) {
  'use strict';
  const T = g.Things, S = T.S, W = T.W, h = T.h, fmt = T.fmtMin;
  const P = { rules: null, apps: [], order: null, sel: null, adding: false, all: false, brkAt: 0, goalKeep: 360 };
  const MOVE = 'data-move';
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
  const clock = (t) => T.clockAt(t, true);
  const nowMinute = () => { const a = S.today && S.today.as_of; return a ? Math.floor((((a.utc_ms + a.offset_min * 60000) % 864e5) + 864e5) % 864e5 / 60000) : 0; };
  const parent = (r) => !!(r && r.set_by === 'parent');
  const light = () => !!(S.status && S.status.family && S.status.family.light);
  const HUES = ['--Accent-Primary', '--Section-ScreenTime', '--Section-Sound', '--Section-Focus', '--Section-Weekly'];
  const hueOf = (key) => { let n = 0; for (let i = 0; i < key.length; i++) n = (n * 31 + key.charCodeAt(i)) >>> 0; return HUES[n % HUES.length]; };

  // ---- reading ----
  const state = (l) => {
    const used = l.used_seconds_today / 60, cap = l.daily_minutes, inside = !!l.schedule && (l.schedule.start_minute < l.schedule.end_minute ? nowMinute() >= l.schedule.start_minute && nowMinute() < l.schedule.end_minute : nowMinute() >= l.schedule.start_minute || nowMinute() < l.schedule.end_minute);
    const shut = l.enabled && inside, over = l.enabled && cap > 0 && cap - used <= 0;
    return { used, cap, shut, over, left: cap - used };
  };
  P.load = async () => {
    const [rules, usage] = await Promise.all([T.quiet(T.call('rules.get')), T.quiet(T.call('usage.apps', { from: T.todayDay(), to: T.todayDay(), top: 100 }))]);
    if (rules) { P.rules = rules; S.rules = rules; }
    P.apps = usage ? usage.apps : [];
    if (P.rules && !P.order) {
      // Off-limits or time up first, then the least time left. Set when the page opens, so a row does not jump while it is changed.
      const rank = (l) => { const x = state(l); return x.shut || x.over ? -1e9 : l.daily_minutes ? x.left : 1e8; };
      P.order = P.rules.limits.slice().sort((a, b) => rank(a) - rank(b)).map((l) => l.app);
      if (!P.sel || !P.order.includes(P.sel)) P.sel = P.order[0] || null;
    }
  };
  P.enter = () => { P.order = null; P.adding = false; P.sel = null; };
  const limits = () => (P.order || []).map((k) => P.rules.limits.find((l) => l.app === k)).filter(Boolean);
  const cur = () => (P.rules && P.rules.limits.find((l) => l.app === P.sel)) || null;
  const icon = (key, name, cls) => { const url = key && S.icons[key]; T.ensureIcon(key); return h('span', { class: cls || 'p-ico', 'aria-hidden': 'true' }, url ? h('img', { src: url, alt: '', style: { width: '28px', height: '28px', objectFit: 'contain' } }) : (name || '?')[0].toUpperCase()); };

  // ---- changes ----
  const run = async (method, params, then) => {
    try { const r = await T.change(method, params); if (then) then(r); T.changed(); return r; } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); return null; }
  };
  const putLimit = (l, x) => {
    const n = Object.assign({}, l, x);
    const p = { app: n.app, daily_minutes: n.daily_minutes, enabled: n.enabled, enforcement: n.enforcement, remind_every_minutes: n.remind_every_minutes === null || n.remind_every_minutes === undefined ? 15 : n.remind_every_minutes };
    if (n.schedule) p.schedule = n.schedule;
    return run('limit.put', p, (r) => { Object.assign(l, r || n); });
  };
  const putRule = (key, method, params) => run(method, params, (r) => { if (r) Object.assign(P.rules[key], r); });

  // ---- the page ----
  const pickRow = (l) => {
    const a = state(l), on = !P.adding && P.sel === l.app, hue = a.shut || a.over ? '--Status-Danger' : hueOf(l.app);
    const fill = h('span', { 'aria-hidden': 'true', style: { position: 'absolute', left: '0', top: '0', bottom: '0', borderRadius: '36px', minWidth: (a.shut || a.used ? 72 : 0) + 'px', width: (a.shut || a.over ? 100 : a.cap ? Math.min(100, a.used / a.cap * 100) : 0) + '%', background: 'color-mix(in srgb, var(' + hue + ') ' + (on ? 45 : 34) + '%, var(' + (on ? '--Text-Primary' : '--Bg-Elevated') + '))' } });
    const sub = a.cap ? W('Things_OfUsed', [a.used ? fmt(a.used) : '0m', fmt(a.cap)]) : W('Things_OffLimitsTo', [clock(l.schedule.start_minute), clock(l.schedule.end_minute)]);
    const left = !l.enabled ? W('Things_Paused') : a.shut ? W('Things_OffNow') : !a.cap ? W('Things_AllowedNow') : a.over ? W('Things_TimeIsUp') : W('Things_Left', [fmt(a.left)]);
    const b = h('button', { type: 'button', class: 'p-row', 'aria-pressed': on ? 'true' : 'false', onClick: () => { P.sel = l.app; P.adding = false; T.changed(); } },
      fill, icon(l.app, l.name), h('span', { class: 'p-nm' }, h('b', {}, l.name), h('span', {}, sub)), h('b', { style: { position: 'relative' } }, left), (() => { const s = T.arrow(true); s.setAttribute('class', 'p-go'); s.setAttribute('width', 20); s.setAttribute('height', 20); return s; })());
    return b;
  };

  const editor = () => {
    const l = cur(), ed = h('div', { class: 'p-edit', [MOVE]: '2', 'data-k': 'edit' });
    if (P.adding) {
      const more = P.apps.filter((a) => !P.rules.limits.some((l2) => l2.app === a.app));
      ed.appendChild(h('div', { class: 'p-ed' }, h('b', { style: { fontSize: '21px' } }, W('Things_WhichApp')),
        h('div', { class: 'p-pick' }, more.map((a) => h('button', { type: 'button', class: 'p-row p-in', onClick: async () => {
          // A new limit starts at 1 hour a day, "Remind me", and goes to the top.
          const r = await run('limit.put', { app: a.app, daily_minutes: 60, enforcement: 'warn' }, (x) => { P.rules.limits.push(x); P.order.unshift(a.app); P.sel = a.app; P.adding = false; });
          void r; } }, icon(a.app, a.name), h('span', { class: 'p-nm' }, h('b', {}, a.name), h('span', {}, a.seconds ? W('Things_Today2', [T.fmt(a.seconds)]) : W('Things_NotUsedToday')))))),
        h('button', { type: 'button', class: 'p-txt', onClick: () => { P.adding = false; T.changed(); } }, W('Things_Cancel'))));
    } else if (l) {
      const a = state(l), hours = !!l.schedule, block = l.enforcement !== 'warn';
      const times = (cur2, set, label) => { const sel = h('select', { 'aria-label': label, onChange: (e) => set(+e.target.value) }); for (let i = 0; i < 48; i++) { const o = h('option', { value: String(i * 30) }, clock(i * 30)); if (i * 30 === cur2) o.setAttribute('selected', ''); sel.appendChild(o); } sel.value = String(cur2); return sel; };
      ed.appendChild(h('div', { class: 'p-ed' },
        h('div', { class: 'p-ch' }, h('span', { style: { display: 'flex', alignItems: 'center', gap: '12px', fontSize: '21px', fontWeight: '700' } }, icon(l.app, l.name), l.name),
          h('span', { style: { display: 'flex', alignItems: 'center', gap: '4px' } }, h('button', { type: 'button', class: 'p-txt', onClick: async () => { await run('limit.delete', { app: l.app }, () => { P.rules.limits = P.rules.limits.filter((x) => x.app !== l.app); P.order = P.order.filter((k) => k !== l.app); P.sel = P.order[0] || null; }); } }, W('Things_Remove')),
            h('button', { type: 'button', class: 'x-more', onClick: () => T.frame().sheet(() => limSheet()) }, W('Things_More')))),
        h('div', { class: 'p-set' }, h('span', { style: { display: 'flex', flexDirection: 'column', gap: '4px' } }, h('span', { class: 'p-big', 'aria-live': 'polite' }, l.daily_minutes ? fmt(l.daily_minutes) : W('Things_NoLimit')),
          h('span', { class: 'p-mid' }, (!l.enabled ? W('Things_ADayPaused') : l.daily_minutes ? W('Things_ADay') : W('Things_OnTimeADay')) + (parent(l) ? W('Things_SetByAParent') : ''))),
          T.stepper(() => putLimit(l, { daily_minutes: clamp(l.daily_minutes - 15, hours ? 0 : 15, 1440) }), () => putLimit(l, { daily_minutes: clamp(l.daily_minutes + 15, 15, 1440) }))),
        h('div', { class: 'p-line' }, h('span', { class: 'p-mid' }, W('Things_WhenTimeIsUp')), h('span', { class: 'p-two' },
          h('button', { type: 'button', 'aria-pressed': !block ? 'true' : 'false', onClick: () => putLimit(l, { enforcement: 'warn' }) }, W('Things_RemindMe')),
          h('button', { type: 'button', 'aria-pressed': block ? 'true' : 'false', onClick: () => { if (!block) putLimit(l, { enforcement: 'block' }); } }, W('Things_CloseTheApp')))),
        h('div', { class: 'p-line' }, h('span', { class: 'p-mid' }, W('Things_OffLimitsHours')), T.sw(hours, W('Things_OffLimitsHours'), () => putLimit(l, hours ? { schedule: null, daily_minutes: l.daily_minutes || 60 } : { schedule: { start_minute: 1320, end_minute: 420 } }))),
        hours ? h('div', { class: 'p-hours' }, times(l.schedule.start_minute, (v) => putLimit(l, { schedule: { start_minute: v, end_minute: l.schedule.end_minute } }), W('Things_From')), h('span', {}, W('Things_To2')), times(l.schedule.end_minute, (v) => putLimit(l, { schedule: { start_minute: l.schedule.start_minute, end_minute: v } }), W('Things_To'))) : null));
      void a;
    } else ed.appendChild(h('div', { class: 'p-ed', style: { justifyContent: 'center', textAlign: 'center' } }, h('b', { style: { fontSize: '21px' } }, W('Things_NoAppLimitsYet')), h('span', { class: 'p-mid' }, W('Things_AddOneToStopAnApp'))));
    return ed;
  };

  // ---- the sheets ("More") ----
  const nag = [[5, 'Every 5m'], [15, '15m'], [30, '30m'], [60, '1h']];
  const swRow = (name, sub, on, flip) => ({ name: W(name), sub: sub ? W(sub) : '', sw: true, on, flip });
  const segRow = (name, sub, list, val, pick) => ({ name: W(name), sub: sub ? W(sub) : '', seg: list.map(([v, n]) => ({ name: W(n), on: val === v, pick: () => pick(v) })) });
  const limSheet = () => {
    const l = cur(); if (!l) return { title: '' };
    const rem = l.remind_every_minutes === null || l.remind_every_minutes === undefined ? 15 : l.remind_every_minutes;
    return { title: l.name, hue: '--Section-Weekly', rows: [swRow('Pause this limit', 'It stays in the list and does nothing', !l.enabled, () => putLimit(l, { enabled: !l.enabled })), segRow('After time is up, remind me', '', [[0, 'Once']].concat(nag), rem, (v) => putLimit(l, { remind_every_minutes: v }))],
      note: light() ? W('Things_YouHaveTheLightVersionSo') : '' };
  };
  const goalSheet = () => { const r = P.rules.goal; return { title: W('Things_DailyGoal'), hue: '--Section-Weekly', rows: [swRow('Tell me when I pass it', 'With an alert', !!r.notify, () => putRule('goal', 'goal.set', { minutes: r.minutes || 0, notify: !r.notify }))].concat(r.notify ? [segRow('Then remind me', '', [[0, 'Once a day']].concat(nag), r.remind_every_minutes || 0, (v) => putRule('goal', 'goal.set', { minutes: r.minutes || 0, remind_every_minutes: v }))] : []) }; };
  const bedSheet = () => {
    const r = P.rules.winddown, lock = T.capState('screen_lock'), set = (x) => putRule('winddown', 'winddown.set', x);
    const lockRow = lock === 'no' ? { name: W('Things_LockThisPC'), sub: W('Things_NotOnThisPCTheSystem') } : light() ? { name: W('Things_LockThisPC'), sub: W('Things_NeedsTheFullVersionTheScreen') } : swRow('Lock this PC', 'It warns you 30 seconds before', !!r.lock, () => set({ lock: !r.lock }));
    return { title: W('Things_Bedtime'), hue: '--Accent-Primary', rows: [{ name: W('Things_EndsAt'), sub: clock(r.end_minute), step: true, less: () => set({ end_minute: clamp(r.end_minute - 30, 240, 720) }), more: () => set({ end_minute: clamp(r.end_minute + 30, 240, 720) }) }, lockRow,
      swRow('Tell me when it starts', 'With an alert', !!r.show_notification, () => set({ show_notification: !r.show_notification })), swRow('Things_SoftGlow', 'Around the edge of the screen', !!r.show_visual_cue, () => set({ show_visual_cue: !r.show_visual_cue }))]
      .concat(r.show_visual_cue ? [segRow('Glow colour', '', [['amber', 'Amber'], ['purple', 'Purple'], ['dim', 'Dim']], r.visual_style, (v) => set({ visual_style: v })), { name: W('Things_GlowStrength'), sub: Math.round(r.visual_opacity * 100) + '%', step: true, less: () => set({ visual_opacity: clamp(Math.round(r.visual_opacity * 10 - 1) / 10, 0.1, 1) }), more: () => set({ visual_opacity: clamp(Math.round(r.visual_opacity * 10 + 1) / 10, 0.1, 1) }) }] : []) };
  };
  const brkSheet = () => { const r = P.rules.break; return { title: W('Things_ScreenBreaks'), hue: '--Section-ScreenTime', rows: [swRow('Play a sound', 'When it is time for a break', !!r.sound, () => putRule('break', 'break.set', { sound: !r.sound }))] }; };
  const focSheet = () => {
    const r = P.rules.focus, set = (x) => putRule('focus', 'focus.set', x);
    return { title: W('Things_Focus'), hue: '--Section-Focus', rows: [segRow('When I open another app', '', [['warn', 'Things_RemindMe'], ['block', 'Things_CloseTheApp']], r.enforcement === 'warn' ? 'warn' : 'block', (v) => set({ enforcement: v })),
      swRow('Fun apps count as another app', 'Videos, games and music', !!r.block_entertainment, () => set({ block_entertainment: !r.block_entertainment })), swRow('Work apps are always fine', 'You choose work or fun on the page of an app', !!r.allow_work_apps, () => set({ allow_work_apps: !r.allow_work_apps })),
      swRow('Play a sound at the end', '', !!r.sound_on_complete, () => set({ sound_on_complete: !r.sound_on_complete })), swRow('Follow my PC', 'Starts when you turn on focus in your system', !!r.os_focus_integration, () => set({ os_focus_integration: !r.os_focus_integration }))] };
  };

  // ---- the four cards ----
  const card = (cls, key, title, ic, hue, on, flip, pic, big, step, mid, sm, more, label) => {
    const c = h('section', { class: 'p-card ' + cls, [MOVE]: '1', 'data-k': key, 'data-on': on ? 'true' : 'false', 'aria-label': label || title, style: { '--hue': 'var(' + hue + ')', background: 'color-mix(in srgb, var(' + hue + ') 20%, var(--Bg-Card))' } },
      h('div', { class: 'p-ch' }, h('div', { style: { display: 'flex', alignItems: 'center', gap: '10px', fontSize: '20px', fontWeight: '600' } }, T.icon(ic, 24), title), flip ? T.sw(on, title, flip) : null), pic,
      h('div', { class: 'p-words' }, h('div', { class: 'p-set' }, h('span', { class: 'p-big', 'aria-live': 'polite' }, big), step), h('span', { class: 'p-mid' }, mid), h('div', { class: 'x-foot' }, h('span', { class: 'p-sm' }, sm), h('button', { type: 'button', class: 'x-more', 'aria-label': W('Things_MoreFor', [title]), onClick: more }, W('Things_More')))));
    return c;
  };
  const picOf = (name, fn) => { const p = T.pic(name, 'p-pic'); if (fn) fn(p); return p; };
  const slide = (el, css) => { if (el) Object.keys(css).forEach((k) => { el.style[k] = css[k]; }); };

  P.render = () => {
    const rules = P.rules, main = h('main', { class: 'p-main' });
    if (!rules) return main;
    const fam = S.status && S.status.family && S.status.family.on, steps = [15, 20, 30, 45, 60], roomy = S.mode === 'full' || S.mode === 'window', FEW = 4;
    const list = limits(), sh = (fn) => () => T.frame().sheet(fn);
    main.appendChild(h('header', { class: 'p-head', [MOVE]: '1', 'data-k': 'head' }, h('img', { class: 'p-hlogo', src: 'logo.png', alt: '' }), h('div', {}, h('h1', {}, W('Things_Controls')), h('div', { class: 'p-sub' }, W('Things_ChangesSaveByThemselves'))), T.frame().themeButton()));
    // limits
    const rows = h('div', { class: 'p-scroll' }), spot = list.findIndex((l) => l.app === P.sel);
    list.forEach((l, i) => { const b = pickRow(l); b.style.order = String(i * 2 + 2); b.style.display = roomy || P.all || i < FEW || (!P.adding && P.sel === l.app) ? 'flex' : 'none'; rows.appendChild(b); });
    const ed = editor(); ed.style.order = String(P.adding || !cur() ? 1 : spot * 2 + 3);
    const head = h('div', { class: 'p-ch p-lh' }, h('div', { style: { display: 'flex', alignItems: 'center', gap: '10px', fontSize: '20px', fontWeight: '600' } }, T.icon('hourglass', 24), W('Things_AppLimits') + ' ', h('span', { style: { color: 'var(--Text-Secondary)' } }, String(list.length))), h('button', { type: 'button', class: 'p-pill', onClick: () => { P.adding = true; T.changed(); } }, W('Things_AddALimit')));
    const fold = !roomy && list.length > FEW ? h('button', { type: 'button', class: 'p-txt', style: { order: '999' }, onClick: () => { P.all = !P.all; T.changed(); } }, P.all ? W('Things_ShowFewer') : W('Things_ShowAll', [list.length])) : null;
    main.appendChild(h('section', { class: 'p-hero', 'aria-label': W('Things_AppLimits'), [MOVE]: '1', 'data-k': 'hero' }, h('div', { class: 'p-list', [MOVE]: '2', 'data-k': 'list' }, head, rows, fold), ed));
    // goal
    const g0 = rules.goal, gOn = g0.minutes !== null && g0.minutes !== undefined, used = (S.today ? S.today.screen_seconds : 0) / 60, rest = (g0.minutes || 0) - used, sand = clamp(rest / (g0.minutes || 1), 0, 1);
    if (gOn) P.goalKeep = g0.minutes;
    main.appendChild(card('p-c1', 'c1', W('Things_DailyGoal'), 'goal', '--Section-Weekly', gOn, () => putRule('goal', 'goal.set', { minutes: gOn ? 0 : P.goalKeep }).then(() => { if (gOn) g0.minutes = null; }),
      picOf('controls-hourglass', (p) => { slide(p.querySelector('[data-role=sandtop]'), { transform: 'translateY(' + 56 * (1 - sand) + 'px)', transition: 'transform 0.3s' }); slide(p.querySelector('[data-role=sandlow]'), { transform: 'translateY(' + 60 * sand + 'px)', transition: 'transform 0.3s' }); }),
      gOn ? fmt(g0.minutes) : W('Things_Off'), T.stepper(() => putRule('goal', 'goal.set', { minutes: clamp(g0.minutes - 30, 30, 1440) }), () => putRule('goal', 'goal.set', { minutes: clamp(g0.minutes + 30, 30, 1440) })), gOn ? W('Things_OfScreenTimeADay') : W('Things_NoDailyGoal'),
      parent(g0) ? W('Things_SetByAParent2') : !gOn ? W('Things_TurnOnToSetOne') : rest > 0 ? W('Things_LeftToday', [fmt(rest)]) : rest < 0 ? W('Things_OverToday', [fmt(-rest)]) : W('Things_ReachedForToday'), sh(goalSheet)));
    // bedtime
    const w0 = rules.winddown, lock = T.capState('screen_lock'), lockOn = lock !== 'no' && w0.lock, lt = light();
    main.appendChild(card('p-c2', 'c2', W('Things_Bedtime'), 'moon', '--Accent-Primary', w0.enabled, () => putRule('winddown', 'winddown.set', { enabled: !w0.enabled }), picOf('controls-moon'),
      w0.enabled ? clock(w0.start_minute) : W('Things_Off'), T.stepper(() => putRule('winddown', 'winddown.set', { start_minute: ((clamp((w0.start_minute < 600 ? w0.start_minute + 1440 : w0.start_minute) - 30, 1080, 1620)) % 1440) }), () => putRule('winddown', 'winddown.set', { start_minute: ((clamp((w0.start_minute < 600 ? w0.start_minute + 1440 : w0.start_minute) + 30, 1080, 1620)) % 1440) })),
      w0.enabled ? W('Things_Until2', [clock(w0.end_minute)]) : W('Things_NoBedtime'),
      parent(w0) ? W('Things_SetByAParent2') : !w0.enabled ? W('Things_TurnOnToWindDown') : !lockOn ? (w0.show_visual_cue ? W('Things_SoftGlow') : W('Things_AnAlertOnly')) : (w0.show_visual_cue ? W('Things_GlowThen') : W('Things_Then')) + (lt ? W('Things_Grey') : W('Things_Lock')), sh(bedSheet)));
    // breaks
    const b0 = rules.break, i = steps.indexOf(b0.interval_minutes), drink = P.brkAt ? clamp((Date.now() - P.brkAt) / (b0.interval_minutes * 60000), 0, 1) : 0.5;
    const left = P.brkAt ? Math.max(0, b0.interval_minutes - Math.floor((Date.now() - P.brkAt) / 60000)) : 0;
    const newBrk = (x) => putRule('break', 'break.set', x).then(() => { P.brkAt = Date.now(); });
    main.appendChild(card('p-c3', 'c3', W('Things_ScreenBreaks'), 'coffee', '--Section-ScreenTime', b0.enabled, () => newBrk({ enabled: !b0.enabled }),
      picOf('controls-mug', (p) => slide(p.querySelector('[data-role=pour]'), { transform: 'translateY(' + (148 - 84 * drink) + 'px)', transition: 'transform 0.3s' })),
      b0.enabled ? fmt(b0.interval_minutes) : W('Things_Off'), T.stepper(() => newBrk({ interval_minutes: steps[Math.max(0, i - 1)] }), () => newBrk({ interval_minutes: steps[Math.min(4, i + 1)] })), b0.enabled ? W('Things_BetweenReminders') : W('Things_NoReminders'),
      !b0.enabled ? W('Things_TurnOnToRestYourEyes') : parent(b0) ? W('Things_SetByAParent2') : P.brkAt ? W('Things_NextOneIn', [fmt(left)]) : '', sh(brkSheet)));
    // focus
    const f0 = rules.focus;
    main.appendChild(card('p-c4', 'c4', W('Things_Focus'), 'target', '--Section-Focus', true, null, picOf('home-focus'), fmt(f0.default_minutes),
      T.stepper(() => putRule('focus', 'focus.set', { default_minutes: clamp(f0.default_minutes - 5, 5, 240) }), () => putRule('focus', 'focus.set', { default_minutes: clamp(f0.default_minutes + 5, 5, 240) })), W('Things_EachSession'), parent(f0) ? W('Things_SetByAParent2') : W('Things_StartOnHome'), sh(focSheet)));
    void fam;
    return main;
  };
  P.sig = () => JSON.stringify([P.rules, P.order, P.sel, P.adding, P.all, S.icons, P.brkAt, S.today && S.today.screen_seconds, S.caps, S.status && S.status.family, Math.floor(nowMinute() / 5)]);
  g.ThingsPages = g.ThingsPages || {};
  g.ThingsPages.controls = { load: P.load, sig: P.sig, render: P.render, enter: P.enter };
})(window);
