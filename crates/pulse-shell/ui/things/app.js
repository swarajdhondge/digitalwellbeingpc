// One app (design: app/AppLive, app.md): the time of one app against its limit, and its rules (daily limit, when time is up, off-limits hours,
// work or fun). The page opens from Home, All apps and "Now using" with Things.openApp(key, name). The rules are always today's.
(function (g) {
  'use strict';
  const T = g.Things, S = T.S, D = T.D, W = T.W, h = T.h, fmt = T.fmtMin;
  const P = { data: null, sel: -2, all: false, extra: 0 };
  const MOVE = 'data-move', NS = 'http://www.w3.org/2000/svg', MAXDAYS = 31;
  const clock = (t) => T.clockAt(t, true);
  const nowMinute = () => { const a = S.today && S.today.as_of; return a ? Math.floor((((a.utc_ms + a.offset_min * 60000) % 864e5) + 864e5) % 864e5 / 60000) : 0; };
  T.openApp = (key, name) => { S.app = { key, name }; P.sel = -2; P.extra = 0; T.frame().go('app'); };

  P.load = async () => {
    if (!S.today || !S.app) return;
    const key = S.app.key, one = D.a === D.b, wk = D.week(D.b), a = one ? wk.a : D.a, b = one ? wk.b : D.b, aa = Math.min(a, b + MAXDAYS - 1), ids = []; for (let n = aa; n >= b; n--) ids.push(n);
    const c = T.call, q = T.quiet, from = D.dayText(a), to = D.dayText(b);
    const per = await Promise.all(ids.map((n) => q(c('usage.apps', { from: D.dayText(n), to: D.dayText(n), top: 100 }))));
    const [rules, cats, ctl, sites, rng, today] = await Promise.all([q(c('rules.get')), q(c('categories.get')), q(c('controls.get')), q(c('usage.sites', { from, to, top: 50 })), q(c('usage.range', { from, to })), q(c('usage.apps', { from: T.todayDay(), to: T.todayDay(), top: 100 }))]);
    if (rules) S.rules = rules;
    if (rng && rng.earliest_day !== undefined) D.setEarliest(rng.earliest_day);
    const secs = per.map((r) => { const x = r && r.apps.find((y) => y.app === key); return x ? x.seconds : 0; });
    const row = per.map((r) => r && r.apps.find((y) => y.app === key)).find(Boolean) || (today && today.apps.find((y) => y.app === key));
    P.data = { key, ids, secs, per: !!per.length, rules, cat: cats ? (cats.categories.find((x) => x.app === key) || { category: row ? row.category : 'uncategorized' }).category : 'uncategorized', ctl: ctl ? [].concat(ctl.time_limits, ctl.blocks).find((x) => x.target === key) : null,
      sites: sites && sites.enabled ? sites.sites.filter((s) => s.browser === key) : [], total: rng ? rng.total_seconds : 0, usedToday: today ? ((today.apps.find((y) => y.app === key) || { seconds: 0 }).seconds) / 60 : 0, one, from, to };
    T.ensureIcon(key);
  };

  const limitOf = () => { const d = P.data; return d && d.rules ? d.rules.limits.find((l) => l.app === d.key) || null : null; };
  const put = async (x) => {
    const d = P.data, l = limitOf(), n = Object.assign({ app: d.key, enabled: true, enforcement: 'warn', daily_minutes: 0, schedule: null, remind_every_minutes: null }, l || {}, x);
    try {
      if (!n.daily_minutes && !n.schedule) { if (l) { await T.change('limit.delete', { app: d.key }); d.rules.limits = d.rules.limits.filter((y) => y.app !== d.key); } }
      else { const p = { app: n.app, daily_minutes: n.daily_minutes, enabled: n.enabled, enforcement: n.enforcement, remind_every_minutes: n.remind_every_minutes === null ? 15 : n.remind_every_minutes }; if (n.schedule) p.schedule = n.schedule; const r = await T.change('limit.put', p); if (l) Object.assign(l, r); else d.rules.limits.push(r); }
      T.changed();
    } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); }
  };
  const setKind = async (cat) => { try { await T.change('category.set', { app: P.data.key, category: cat }); P.data.cat = cat; T.changed(); } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); } };
  const addFive = async () => { try { await T.change('limit.more_time', { app: P.data.key }); P.extra += 5; P.data.ctl = (await T.quiet(T.call('controls.get')).then((c) => c && [].concat(c.time_limits, c.blocks).find((x) => x.target === P.data.key))) || P.data.ctl; T.changed(); } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); } };

  const view = () => {
    const d = P.data; if (!d || !S.app) return null;
    const l = limitOf(), cap = l && l.enabled && l.daily_minutes ? l.daily_minutes : 0, hours = l && l.schedule, live0 = D.a === 0 && D.b === 0, mins = d.secs.map((s) => Math.round(s / 60));
    const sum = mins.reduce((a, b) => a + b, 0), allow = cap + P.extra, used = d.usedToday;
    const inHours = !!(l && l.enabled && hours && (hours.start_minute < hours.end_minute ? nowMinute() >= hours.start_minute && nowMinute() < hours.end_minute : nowMinute() >= hours.start_minute || nowMinute() < hours.end_minute));
    const reached = cap > 0 && used >= allow, up = live0 && (reached || inHours);
    const sel = P.sel === -2 ? (d.one ? d.ids.indexOf(D.a) : -1) : P.sel;
    const isT = (i) => d.ids[i] === 0, over = (x) => cap && x > cap;
    const verdict = (x) => (!cap ? W('Things_NoLimit') : x > cap ? W('Things_OverTheLimit', [fmt(x - cap)]) : x === cap ? W('Things_RightOnTheLimit') : W('Things_UnderTheLimit', [fmt(cap - x)]));
    const dn = (n) => (n === 0 ? W('Things_Today') : D.a - D.b + 1 > 7 && !d.one ? D.name(n) : D.weekdayName(n));
    const rows = mins.map((x, i) => ({ letter: dn(d.ids[i])[0], name: dn(d.ids[i]), sub: isT(i) && cap && x < allow ? W('Things_Left', [fmt(allow - x)]) : verdict(x), m: x, over: over(x) || (isT(i) && up), now: isT(i) }));
    const m = sel < 0 ? sum : mins[sel], max = Math.max(1, ...mins, cap), bi = mins.indexOf(Math.max(...mins));
    return { name: S.app.name, key: d.key, cap, l, hours, allow, used, reached, up, inHours, live0, rows, sel, m, sum, max, bi, one: d.one, nDays: d.ids.length, cat: d.cat, total: d.total, canMore: d.ctl ? !!d.ctl.more_time_available : false, sites: d.sites,
      pill: sel < 0 ? W('Things_ADay2', [fmt(Math.round(sum / Math.max(1, d.ids.length)))]) : !isT(sel) ? verdict(m) : inHours ? W('Things_OffLimitsNow') : reached ? W('Things_TimeIsUp') : cap ? W('Things_Left', [fmt(allow - used)]) : W('Things_NoLimit'),
      small: sel < 0 ? W('Things_InDays', [d.ids.length]) : isT(sel) ? (cap ? W('Things_OfToday', [fmt(allow)]) : W('Things_Today3')) : W('Things_On2', [dn(d.ids[sel])]),
      head: !live0 ? D.span(D.a, D.b) : W('Things_Today2', [fmt(used)]) };
  };

  const NSP = (tag, a) => { const e = g.document.createElementNS(NS, tag); Object.keys(a || {}).forEach((k) => e.setAttribute(k, a[k])); return e; };
  const card = (cls, key, title, ic, hue, pic, body, sw, on) => h('section', { class: 'p-card ' + cls, [MOVE]: '1', 'data-k': key, 'data-on': on === undefined ? null : on ? 'true' : 'false', 'aria-label': title, style: { '--hue': 'var(' + hue + ')', background: 'color-mix(in srgb, var(' + hue + ') 20%, var(--Bg-Card))' } },
    h('div', { class: 'p-ch' }, h('div', { style: { display: 'flex', alignItems: 'center', gap: '10px', fontSize: '18px', fontWeight: '600' } }, T.icon(ic, 24), title), sw || null), pic, body);
  const words = (big, mid, sm, extra, step) => h('div', { class: 'p-words' }, h('div', { class: 'p-set' }, h('span', { class: 'p-big', 'aria-live': 'polite' }, big), step || null), h('span', { class: 'p-mid' }, mid), sm ? h('span', { class: 'p-sm' }, sm) : null, extra || null);

  P.render = () => {
    const v = view(), main = h('main', { class: 'p-main' }), roomy = S.mode === 'full' || S.mode === 'window';
    if (!v) { main.appendChild(h('header', { class: 'p-head' }, h('div', {}, h('h1', {}, W('Things_App'))), T.frame().themeButton())); return main; }
    const icon = S.icons[v.key];
    main.appendChild(h('header', { class: 'p-head', [MOVE]: '1', 'data-k': 'head' }, h('button', { class: 'p-back2', type: 'button', onClick: () => T.frame().go('home') }, T.arrow(false), W('Things_Home')), h('span', { 'aria-hidden': 'true', class: 'p-ico' }, icon ? h('img', { src: icon, alt: '', style: { width: '34px', height: '34px' } }) : v.name[0]),
      h('div', {}, h('h1', {}, v.name), h('div', { class: 'p-sub' }, v.head)), g.ThingsHome.dateEl(), T.frame().themeButton()));
    // ring: one arc of this app, against its limit
    const one = 816.8 / (v.sel < 0 ? Math.max(v.sum, (v.cap || 250) * v.nDays) : v.cap ? Math.max(isNaN(v.allow) ? v.cap : (v.rows[v.sel] && v.rows[v.sel].now ? v.allow : v.cap), v.m) : Math.max(250, v.m));
    const svg = NSP('svg', { role: 'img', 'aria-label': W('Things_In', [fmt(v.m), v.name]), viewBox: '0 0 320 320', fill: 'none', 'stroke-width': 36, 'stroke-linecap': 'round' });
    const tr = NSP('circle', { cx: 160, cy: 160, r: 130 }); tr.style.stroke = 'var(--track)'; svg.appendChild(tr);
    const arcHue = (v.sel >= 0 && v.rows[v.sel] && v.rows[v.sel].over) || v.up && v.sel >= 0 && v.rows[v.sel].now ? '--Status-Danger' : '--Accent-Primary', len = v.m * one;
    if (v.m) { const c = NSP('circle', { cx: 160, cy: 160, r: 130, 'stroke-dasharray': Math.max(len - 40, 0.1).toFixed(1) + ' 900', 'stroke-dashoffset': (-20).toFixed(1) }); c.style.stroke = 'var(' + arcHue + ')'; svg.appendChild(c); }
    const ring = h('div', { class: 'p-ring', [MOVE]: '2', 'data-k': 'ring' }, svg, h('div', { class: 'p-ringin', 'aria-live': 'polite' }, h('div', { class: 'p-ringbig' }, fmt(v.m)), h('div', { class: 'p-ringsm' }, v.small), h('div', { class: 'a-pill' }, v.pill)));
    // list
    const list = h('div', { class: 'p-list', [MOVE]: '2', 'data-k': 'list' });
    if (v.up) list.appendChild(h('div', { class: 'a-call', role: 'status' }, h('span', { class: 'p-lt' }, h('b', {}, v.inHours ? W('Things_OffLimitsUntil', [clock(v.hours.end_minute)]) : W('Things_TimeIsUp')), h('span', {}, v.inHours ? W('Things_StaysClosed', [v.name]) : v.canMore ? W('Things_YouCanAdd5MoreMinutes') : W('Things_NoExtraTimeLeftTodayYou'))),
      !v.inHours && v.canMore ? h('button', { type: 'button', class: 'p-pill', onClick: addFive }, W('Things_5MoreMinutes')) : null));
    const rows = h('div', { class: 'p-scroll' }), short = S.mode === 'small' || S.mode === 'narrow', fold = short && v.rows.length > 7, shown = fold && !P.all ? v.rows.slice(-7) : v.rows;
    shown.forEach((r) => { const i = v.rows.indexOf(r), on = v.sel === i;
      rows.appendChild(h('button', { type: 'button', class: 'p-row', 'aria-pressed': on ? 'true' : 'false', onClick: () => { P.sel = on ? -1 : i; T.changed(); } },
        h('span', { 'aria-hidden': 'true', style: { position: 'absolute', left: '0', top: '0', bottom: '0', minWidth: '62px', borderRadius: '36px', width: (r.m / v.max * 100) + '%', background: 'color-mix(in srgb, var(' + (r.over ? '--Status-Danger' : '--Accent-Primary') + ') ' + (on ? 45 : 34) + '%, var(' + (on ? '--Text-Primary' : '--Bg-Elevated') + '))' } }),
        h('span', { 'aria-hidden': 'true', class: 'p-ico' }, r.letter), h('span', { class: 'p-nm' }, h('b', {}, r.name), h('span', {}, r.sub)), h('b', { style: { position: 'relative' } }, fmt(r.m)))); });
    list.appendChild(h('div', { class: 'p-ch p-lh' }, h('div', { style: { fontSize: '20px', fontWeight: '600' } }, v.one ? (D.week(D.b).k === 0 ? W('Things_ThisWeek') : D.week(D.b).k === 1 ? W('Things_LastWeek') : W('Things_ThatWeek')) : D.label(D.a, D.b)))); list.appendChild(rows);
    if (fold) list.appendChild(h('button', { type: 'button', class: 'p-txt', onClick: () => { P.all = !P.all; T.changed(); } }, P.all ? W('Things_ShowFewer') : W('Things_ShowAll', [v.rows.length])));
    main.appendChild(h('section', { class: 'p-hero', 'aria-label': W('Things_ThisWeek2', [v.name]), [MOVE]: '1', 'data-k': 'hero' }, ring, list));
    void roomy;
    const pc = (n, o) => T.pic(n, 'p-pic', o), l = v.l, on = !!v.cap, kinds = [['work', 'Things_KindWork', 'Things_CountsAsWork'], ['entertainment', 'Things_Fun2', 'Things_CountsAsFun'], ['uncategorized', 'Things_KindOther', 'Things_CountsAsOther']], ki = kinds.findIndex((k) => k[0] === v.cat);
    main.appendChild(card('p-c1', 'c1', W('Things_DailyLimit'), 'hourglass', '--Section-Weekly', pc('app-daily-limit'), words(on ? fmt(v.cap) : W('Things_Off'), on ? W('Things_ADay') : W('Things_NoDailyLimit'), !on ? W('Things_TurnOnToSetOne') : v.reached ? W('Things_AllUsedToday') : W('Things_LeftToday', [fmt(v.allow - v.used)]), null,
      T.stepper(() => put({ daily_minutes: Math.max(15, v.cap - 15) }), () => put({ daily_minutes: Math.min(1440, v.cap + 15) }))), T.sw(on, W('Things_DailyLimit'), () => put({ daily_minutes: on ? 0 : 60 })), on));
    const block = l && l.enforcement !== 'warn';
    main.appendChild(card('p-c2', 'c2', W('Things_WhenTimeIsUp'), 'bell', '--Accent-Primary', pc('app-when-time-is-up'), words(block ? W('Things_ClosesIt') : W('Things_RemindsYou'), block ? W('Things_AndItStaysClosed') : W('Things_Every15Minutes'), '', h('div', { class: 'p-two' },
      h('button', { type: 'button', 'aria-pressed': !block ? 'true' : 'false', onClick: () => put({ enforcement: 'warn' }) }, W('Things_Remind')), h('button', { type: 'button', 'aria-pressed': block ? 'true' : 'false', onClick: () => { if (!block) put({ enforcement: 'block' }); } }, W('Things_CloseIt'))))));
    const hp = pc('app-off-limits'); if (v.hours) { const sp = Math.min((v.hours.end_minute - v.hours.start_minute + 1440) % 1440, 719), turn = (t) => { const a = (t % 720) / 720 * Math.PI * 2 - Math.PI / 2; return [108 + 66 * Math.cos(a), 78 + 66 * Math.sin(a)]; }, p0 = turn(v.hours.start_minute), p1 = turn(v.hours.start_minute + sp); const w = NSP('path', { d: 'M108 78L' + p0[0].toFixed(1) + ' ' + p0[1].toFixed(1) + 'A66 66 0 ' + (sp > 360 ? 1 : 0) + ' 1 ' + p1[0].toFixed(1) + ' ' + p1[1].toFixed(1) + 'Z' }); w.style.fill = 'var(--Section-Sound)'; hp.insertBefore(w, hp.children[1]); }
    const times = (cur, set, label) => { const sel = h('select', { 'aria-label': label, onChange: (e) => set(+e.target.value) }); for (let i = 0; i < 48; i++) sel.appendChild(h('option', { value: String(i * 30) }, clock(i * 30))); sel.value = String(cur); return sel; };
    main.appendChild(card('p-c3', 'c3', W('Things_OffLimits'), 'clock', '--Section-Sound', hp, words(v.hours ? W('Things_On3') : W('Things_Off'), v.hours ? W('Things_EveryDay') : W('Things_OpenAtAnyTime'), '', v.hours ? h('div', { class: 'p-hours a-hrs' }, times(v.hours.start_minute, (x) => put({ schedule: { start_minute: x, end_minute: v.hours.end_minute } }), W('Things_From')), h('span', {}, W('Things_To2')), times(v.hours.end_minute, (x) => put({ schedule: { start_minute: v.hours.start_minute, end_minute: x } }), W('Things_To'))) : null),
      T.sw(!!v.hours, W('Things_OffLimitsHours'), () => put(v.hours ? { schedule: null } : { schedule: { start_minute: 1320, end_minute: 420 } })), !!v.hours));
    main.appendChild(card('p-c4', 'c4', W('Things_WorkOrFun'), 'scale', '--Section-ScreenTime', pc('app-work-or-fun'), words(W(kinds[ki][1]), W(kinds[ki][2]), '', h('div', { class: 'p-two' }, kinds.map((k) => h('button', { type: 'button', 'aria-pressed': k[0] === v.cat ? 'true' : 'false', onClick: () => setKind(k[0]) }, W(k[1])))))));
    // more
    const more = [card('p-cm p-mc', 'm1', W('Things_InTotal'), 'layout-grid', '--Section-Weekly', pc('app-in-total'), words(fmt(v.sum), W('Things_InDays', [v.nDays]), W('Things_OfYourScreenTime', [Math.round(v.sum * 60 / Math.max(1, v.total) * 100)]))),
      card('p-cm p-mc', 'm2', W('Things_BiggestDay'), 'flag', '--Section-Focus', pc('app-biggest-day'), words(v.rows.length ? v.rows[v.bi].name : '', fmt(v.rows.length ? v.rows[v.bi].m : 0), v.rows.length ? v.rows[v.bi].sub : ''))];
    if (v.sites.length) { const s0 = v.sites[0], tot = v.sites.reduce((t, x) => t + x.seconds, 0) || 1; more.push(card('p-cm p-mc', 'm3', W('Things_TopWebsite'), 'globe', '--Section-ScreenTime', pc('app-top-website'), words(s0.hostname, T.fmt(s0.seconds), v.sites.slice(1, 3).map((x) => x.hostname + ' ' + T.fmt(x.seconds)).join(', ')))); void tot; }
    main.appendChild(h('section', { class: 'p-more', 'aria-label': W('Things_More') }, h('button', { type: 'button', class: 'p-mh', onClick: () => { const e = g.document.querySelector('.p-mg'); if (e) e.scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth', block: 'start' }); } }, h('span', {}, W('Things_MoreAbout', [v.name])), (() => { const s = T.mark('M4 7l6 6l6 -6'); s.setAttribute('width', 20); s.setAttribute('height', 20); s.setAttribute('viewBox', '0 0 20 20'); return s; })()), h('div', { class: 'p-mg' }, more)));
    return main;
  };
  P.sig = () => JSON.stringify([view(), S.icons, P.sel, P.all, P.extra, D.a, D.b, D.maxBack(), S.app]);
  g.ThingsPages = g.ThingsPages || {};
  g.ThingsPages.app = { load: P.load, sig: P.sig, render: P.render, enter: () => { P.all = false; } };
})(window);
