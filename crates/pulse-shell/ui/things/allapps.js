// All apps (design: all-apps/DayLive, all-apps.md): every app of the chosen days, four cards (first screen, last screen, breaks, longest stretch)
// and, for one day, the strip "When the screen was on" (usage.timeline). Opens from Home ("All 11 apps").
(function (g) {
  'use strict';
  const T = g.Things, S = T.S, D = T.D, W = T.W, h = T.h, fmt = T.fmtMin;
  const P = { data: null, sel: -1, blob: -1, all: false };
  const MOVE = 'data-move', NS = 'http://www.w3.org/2000/svg';
  const HUES = ['--Accent-Primary', '--Section-ScreenTime', '--Section-Sound', '--Section-Focus', '--Section-Weekly'];
  const clock = (t) => T.clockAt(t);
  const localMin = (st) => Math.floor((((st.utc_ms + st.offset_min * 60000) % 864e5) + 864e5) % 864e5 / 60000);

  P.load = async () => {
    if (!S.today) return;
    const from = D.dayText(D.a), to = D.dayText(D.b), single = D.a === D.b, c = T.call, q = T.quiet;
    const [apps, range, days, tl] = await Promise.all([q(c('usage.apps', { from, to, top: 100 })), q(c('usage.range', { from, to })), q(c('usage.days', { from, to })), single ? q(c('usage.timeline', { day: from })) : Promise.resolve(null)]);
    if (range && range.earliest_day !== undefined) D.setEarliest(range.earliest_day);
    P.data = { apps: apps ? apps.apps : [], range, days: days ? days.days : [], tl, single, from, to };
    P.data.apps.slice(0, 12).forEach((a) => T.ensureIcon(a.app));
  };

  const view = () => {
    const d = P.data; if (!d || !d.range) return null;
    const live0 = D.a === 0 && D.b === 0, single = d.single, apps = d.apps, total = single && live0 ? (S.today ? S.today.screen_seconds : 0) : d.range.total_seconds;
    let goal = 0; d.range.days.forEach((x) => { if (x.goal_minutes) goal += x.goal_minutes * 60; });
    const days = d.days, nd = Math.max(1, days.length), segs = d.tl ? d.tl.segments.map((x) => { const a = localMin(x.start); return [a, a + Math.max(1, Math.round(x.seconds / 60))]; }) : [];
    const firsts = days.filter((x) => x.first_screen).map((x) => localMin(x.first_screen)), lasts = days.filter((x) => x.last_screen).map((x) => localMin(x.last_screen)), avg = (a) => (a.length ? Math.round(a.reduce((p, q2) => p + q2, 0) / a.length) : null);
    const breaks = days.reduce((t, x) => t + (x.breaks_taken || 0), 0), lg = days.reduce((m, x) => (x.longest_stretch_seconds > (m ? m.longest_stretch_seconds : -1) ? x : m), null);
    const lgs = lg && lg.longest_stretch_start ? localMin(lg.longest_stretch_start) : null;
    const lastEnd = single && live0 && segs.length ? segs[segs.length - 1] : null;
    return { live0, single, apps, total, goal, segs, count: apps.length, nd, first: firsts.length ? { t: single ? firsts[0] : avg(firsts) } : null, last: lasts.length ? { t: single ? lasts[0] : avg(lasts) } : null, lastEnd,
      breaks, hasDays: days.length > 0, lg: lg && lg.longest_stretch_seconds ? { m: Math.round(lg.longest_stretch_seconds / 60), s: lgs, day: D.todayN - D.num(lg.day) } : null, title: W('Things_AllApps2'),
      date: single ? (D.a === 0 ? W('Things_Today') + ', ' + D.dayMonth(0, true) : D.a === 1 ? W('Things_Yesterday') + ', ' + D.dayMonth(1, true) : D.name(D.a, true)) : D.span(D.a, D.b) };
  };

  const card = (cls, key, title, ic, hue, pic, big, mid, sm) => h('section', { class: 'p-card ' + cls, [MOVE]: '1', 'data-k': key, 'aria-label': title, style: { '--hue': 'var(' + hue + ')', background: 'color-mix(in srgb, var(' + hue + ') 20%, var(--Bg-Card))' } },
    h('div', { class: 'p-ch' }, h('div', { style: { display: 'flex', alignItems: 'center', gap: '10px', fontSize: '18px', fontWeight: '600' } }, T.icon(ic, 24), title)), pic, h('div', { class: 'p-words' }, h('div', { class: 'p-set' }, h('span', { class: 'p-big', 'aria-live': 'polite' }, big)), h('span', { class: 'p-mid' }, mid), sm ? h('span', { class: 'p-sm' }, sm) : null));

  P.render = () => {
    const v = view(), main = h('main', { class: 'p-main' }), short = S.mode === 'small' || S.mode === 'narrow';
    main.appendChild(h('header', { class: 'p-head', [MOVE]: '1', 'data-k': 'head' }, h('button', { class: 'p-back2', type: 'button', onClick: () => T.frame().go('home') }, T.arrow(false), W('Things_Home')), h('div', {}, h('h1', {}, W('Things_AllApps2')), h('div', { class: 'p-sub' }, v ? v.date : '')), g.ThingsHome.dateEl(), T.frame().themeButton()));
    if (!v) return main;
    const apps = v.apps, rest = apps.slice(5).reduce((t, a) => t + a.seconds, 0), parts = apps.slice(0, 5).map((a, i) => ({ m: a.seconds, hue: 'var(' + HUES[i] + ')' })); if (rest) parts.push({ m: rest, hue: 'color-mix(in srgb, var(--Text-Secondary) 55%, var(--Bg-Card))' });
    const one = 816.8 / Math.max(v.goal, v.total, 1), sel = P.sel >= 0 && P.sel < apps.length ? P.sel : -1, a = apps[sel];
    const svg = g.document.createElementNS(NS, 'svg'); [['role', 'img'], ['aria-label', W('Things_OnScreen2', [T.fmt(v.total)])], ['viewBox', '0 0 320 320'], ['fill', 'none'], ['stroke-width', 36], ['stroke-linecap', 'round']].forEach(([k, x]) => svg.setAttribute(k, x));
    const circle = (dash, off, hue, op) => { const c = g.document.createElementNS(NS, 'circle'); [['cx', 160], ['cy', 160], ['r', 130]].forEach(([k, x]) => c.setAttribute(k, x)); if (dash) { c.setAttribute('stroke-dasharray', dash); c.setAttribute('stroke-dashoffset', off); } c.style.stroke = hue; if (op !== undefined) c.style.opacity = op; svg.appendChild(c); };
    circle(null, null, 'var(--track)'); let at = 0; parts.forEach((p, i) => { const len = p.m * one; circle(Math.max(len - 40, 0.1).toFixed(1) + ' 900', (-(at + 20)).toFixed(1), p.hue, sel < 0 || sel === Math.min(i, 5) ? 1 : 0.25); at += len; });
    const pill = a ? '' : !v.goal ? '' : v.total > v.goal ? W('Things_OverGoal2', [T.fmt(v.total - v.goal)]) : T.fmt(v.goal - v.total) + (v.live0 ? ' ' + W('Things_Left2') : ' ' + W('Things_UnderGoal'));
    const ring = h('div', { class: 'p-ring', [MOVE]: '2', 'data-k': 'ring' }, svg, h('div', { class: 'p-ringin', 'aria-live': 'polite' }, h('div', { class: 'p-ringbig' }, T.fmtBig(a ? a.seconds : v.total)), h('div', { class: 'p-ringsm' }, a ? W('Things_In2', [a.name]) : v.goal ? W('Things_OfGoal', [T.fmtBig(v.goal)]) : ''),
      pill ? h('div', { class: 'a-pill' }, pill) : null, a ? h('button', { class: 'p-open', type: 'button', onClick: () => T.openApp(a.app, a.name) }, W('Things_Open', [a.name])) : null));
    const fold = short && apps.length > 6, shown = fold && !P.all ? apps.slice(0, 5) : apps, rows = h('div', { class: 'p-scroll' });
    shown.forEach((x, i) => { const on = sel === i, url = S.icons[x.app], pct = Math.max(1, Math.round(x.seconds / Math.max(1, v.total) * 100));
      rows.appendChild(h('button', { type: 'button', class: 'p-row', 'aria-pressed': on ? 'true' : 'false', onClick: () => { P.sel = on ? -1 : i; T.changed(); } },
        h('span', { 'aria-hidden': 'true', style: { position: 'absolute', left: '0', top: '0', bottom: '0', minWidth: '62px', borderRadius: '36px', width: (x.seconds / apps[0].seconds * 100) + '%', background: 'color-mix(in srgb, var(' + (i < 5 ? HUES[i] : '--Text-Secondary') + ') ' + (on ? 45 : 34) + '%, var(' + (on ? '--Text-Primary' : '--Bg-Elevated') + '))' } }),
        h('span', { 'aria-hidden': 'true', class: 'p-ico' }, url ? h('img', { src: url, alt: '', style: { width: '28px', height: '28px', objectFit: 'contain' } }) : x.name[0].toUpperCase()), h('span', { class: 'p-nm' }, h('b', {}, x.name), h('span', {}, W('Things_Of', [pct, v.single ? W('Things_TheDay') : W('Things_TheTime')]))), h('b', { style: { position: 'relative' } }, T.fmt(x.seconds)))); });
    main.appendChild(h('section', { class: 'p-hero', 'aria-label': W('Things_AllApps2'), [MOVE]: '1', 'data-k': 'hero' }, ring, h('div', { class: 'p-list', [MOVE]: '2', 'data-k': 'list' }, h('div', { class: 'p-ch p-lh' }, h('div', { style: { fontSize: '20px', fontWeight: '600' } }, W('Things_AllApps2') + ' ', h('span', { style: { color: 'var(--Text-Secondary)' } }, String(v.count)))), rows,
      fold ? h('button', { type: 'button', class: 'p-txt', onClick: () => { P.all = !P.all; T.changed(); } }, P.all ? W('Things_ShowFewer') : W('Things_ShowAll', [apps.length])) : null)));
    const pc = (n) => T.pic(n, 'p-pic');
    main.appendChild(card('p-c1', 'c1', W('Things_FirstScreen'), 'sun', '--Section-Focus', pc('all-apps-first-screen'), v.first ? clock(v.first.t) : W('Things_None'), v.single ? W('Things_YouStarted') : W('Things_OnAverage'), v.single ? W('Things_FirstScreenOfTheDay') : W('Things_FirstScreenDays', [v.nd])));
    main.appendChild(card('p-c2', 'c2', W('Things_LastScreen'), 'moon', '--Accent-Primary', pc('all-apps-last-screen'), v.live0 && v.single && v.lastEnd ? W('Things_StillOn') : v.last ? clock(v.last.t) : W('Things_None'), v.live0 && v.single && v.lastEnd ? W('Things_RightNow') : v.single ? W('Things_YouStopped') : W('Things_OnAverage'), v.live0 && v.single && v.lastEnd ? W('Things_Since', [clock(v.lastEnd[0])]) : v.single ? W('Things_LastScreenOfTheDay') : W('Things_LastScreenDays', [v.nd])));
    main.appendChild(card('p-c3', 'c3', W('Things_ScreenBreaks'), 'coffee', '--Section-ScreenTime', pc('all-apps-screen-breaks'), v.breaks === 1 ? W('Things_1Break') : v.breaks ? W('Things_Breaks2', [v.breaks]) : W('Things_NoBreaks'), v.breaks ? W('Things_Of15mOrMore') : W('Things_OneShortVisit'), !v.breaks ? W('Things_YouWereOnOnce') : v.single ? W('Things_GoodForYourEyes') : W('Things_AboutADay', [Math.round(v.breaks / v.nd)])));
    main.appendChild(card('p-c4', 'c4', W('Things_LongestStretch'), 'eye', '--Section-Sound', pc('all-apps-longest-stretch'), v.lg ? T.fmtMin(v.lg.m) : W('Things_None'), W('Things_WithoutABreak'), v.lg && v.lg.s !== null ? (v.single ? clock(v.lg.s) + ' ' + W('Things_To2') + ' ' + clock(v.lg.s + v.lg.m) : D.weekdayName(v.lg.day)) : ''));
    if (v.single) {
      const track = h('div', { class: 'd-track' }), b = P.blob >= 0 && P.blob < v.segs.length ? P.blob : -1;
      track.style.background = 'linear-gradient(to right, color-mix(in srgb, var(--Accent-Primary) 16%, var(--Bg-Elevated)) 25%, var(--Bg-Elevated) 25%)';
      const names = v.segs.map(([x, y]) => W('Things_To', [clock(x), clock(y)]) + ', ' + T.fmtMin(y - x));
      v.segs.forEach(([x, y], i) => { const bt = h('button', { type: 'button', 'aria-label': names[i], 'aria-pressed': b === i ? 'true' : 'false', title: names[i], onClick: () => { P.blob = b === i ? -1 : i; T.changed(); } }); bt.style.left = (x / 1440 * 100) + '%'; bt.style.width = ((y - x) / 1440 * 100) + '%'; bt.style.background = b === i ? 'var(--Text-Primary)' : 'var(--Accent-Primary)'; bt.style.opacity = b < 0 || b === i ? '1' : '0.4'; track.appendChild(bt); });
      main.appendChild(h('section', { class: 'p-more d-day', [MOVE]: '1', 'data-k': 'day', 'aria-label': W('Things_WhenTheScreenWasOn') }, h('div', { class: 'p-ch' }, h('div', { style: { fontSize: '20px', fontWeight: '600' } }, W('Things_WhenTheScreenWasOn')), h('div', { class: 'd-cap', 'aria-live': 'polite' }, b >= 0 ? names[b] : v.segs.length === 1 ? W('Things_Once2') : W('Things_TimesTapOneToSeeWhen', [v.segs.length]))),
        h('div', { class: 'd-path' }, h('span', { 'aria-hidden': 'true', class: 'd-end' }, T.icon('sunrise', 24)), track, h('span', { 'aria-hidden': 'true', class: 'd-end' }, T.icon('moon', 24))),
        h('div', { class: 'd-hours', 'aria-hidden': 'true' }, [W('Things_Midnight'), W('Things_6Am'), W('Things_Noon'), W('Things_6Pm'), W('Things_Midnight')].map((x) => h('span', {}, x)))));
    }
    return main;
  };
  P.sig = () => JSON.stringify([view(), S.icons, P.sel, P.blob, P.all, D.a, D.b, D.maxBack()]);
  g.ThingsPages = g.ThingsPages || {};
  g.ThingsPages.allapps = { load: P.load, sig: P.sig, render: P.render, enter: () => { P.sel = -1; P.blob = -1; P.all = false; } };
})(window);
