// Insights (design: insights/InsightsLive, insights.md): always one whole week. The ring and rows show its days, two tip cards act on the door's
// insights (insights.list, act, dismiss, undo, restore), then work and fun, focus and six more cards from this week.
(function (g) {
  'use strict';
  const T = g.Things, S = T.S, D = T.D, W = T.W, h = T.h, fmt = T.fmtMin;
  const P = { data: null, sel: -1, slots: [null, null], tips: {} };
  const MOVE = 'data-move', NS = 'http://www.w3.org/2000/svg';
  const clock = (t) => T.clockAt(t, true);
  const hourText = (x) => T.hourText(x);
  const min = (s) => Math.round(s / 60);

  P.load = async () => {
    if (!S.today) return;
    const wk = D.week(D.b), cur = wk.k === 0, date = D.dayText(wk.b), prevDate = D.dayText(wk.a + 1), from = D.dayText(wk.a), to = D.dayText(wk.b);
    const c = T.call, q = T.quiet, n = wk.a - wk.b + 1;
    const [week, prev, tips, apps, papps, days, snd, rng] = await Promise.all([q(c('usage.week', { date })), q(c('usage.week', { date: prevDate })), q(c('insights.list', cur ? {} : { date })),
      q(c('usage.apps', { from, to, top: 100 })), q(c('usage.apps', { from: D.dayText(wk.a + 7), to: D.dayText(wk.b + 7), top: 100 })), q(c('usage.days', { from, to })), q(c('usage.sound', { from, to })),
      D.earliestN === null ? q(c('usage.range', { from: T.todayDay(), to: T.todayDay() })) : Promise.resolve(null)]);
    if (rng && rng.earliest_day !== undefined) D.setEarliest(rng.earliest_day);
    // The tip cards keep a tip that the person acted on, even when the door hides it from the list now.
    const list = (tips && tips.insights) || [];
    P.slots = P.slots.map((s) => (s && P.tips[s.id] ? s : null));
    list.forEach((it) => { if (!P.slots.some((s) => s && s.id === it.id)) { const i = P.slots.indexOf(null); if (i >= 0) P.slots[i] = it; } });
    P.data = { wk, cur, week, prev, apps, papps, days: days ? days.days : [], snd, n, from, to };
  };

  const view = () => {
    const d = P.data; if (!d || !d.week) return null;
    const { wk, cur, week } = d, today = D.todayN, earliest = D.earliestN;
    const wkStart = D.nOf(wk.a);   // the Monday, as a day number
    const alive = week.days.map((x, i) => ({ x, i, n: wkStart + i })).filter((o) => o.n <= today && (earliest === null || o.n >= earliest));
    const goals = alive.map((o) => o.x.goal_minutes), total = alive.reduce((t, o) => t + o.x.screen_seconds, 0), gsum = goals.reduce((t, x) => t + (x || 0) * 60, 0);
    const prevDays = d.prev ? d.prev.days.slice(0, alive.length ? alive[alive.length - 1].i + 1 : 0) : [], before = prevDays.reduce((t, x) => t + x.screen_seconds, 0), gap = total - before;
    const rows = alive.map((o) => { const m = min(o.x.screen_seconds), gl = o.x.goal_minutes, isNow = cur && o.n === today;
      const dnm = D.weekdayName(D.todayN - o.n);
      return { dow: o.i, lname: dnm, letter: dnm[0].toUpperCase(), name: isNow ? W('Things_Today') : dnm, m, goal: gl, over: gl !== null && gl !== undefined && m > gl, sub: gl === null || gl === undefined ? '' : m > gl ? W('Things_OverGoal2', [fmt(m - gl)]) : m === gl ? W('Things_RightOnGoal') : fmt(gl - m) + (isNow ? ' ' + W('Things_LeftToday2') : ' ' + W('Things_UnderGoal')) }; });
    const sel = P.sel >= 0 && P.sel < rows.length ? P.sel : -1;
    const cat = week.categories, fun = min(cat.entertainment_seconds), work = min(cat.work_seconds), other = min(cat.other_seconds);
    const mid = (n) => (n === 1 ? W('Things_1Session') : W('Things_Sessions', [n]));
    // more
    const apps = (d.apps && d.apps.apps) || [], pap = (d.papps && d.papps.apps) || [];
    let chg = null; apps.forEach((a) => { const o = pap.find((x) => x.app === a.app), dv = a.seconds - (o ? o.seconds : 0); if (!chg || Math.abs(dv) > Math.abs(chg.dv)) chg = { name: a.name, key: a.app, dv }; });
    pap.forEach((o) => { if (!apps.find((a) => a.app === o.app) && (!chg || o.seconds > Math.abs(chg.dv))) chg = { name: o.name, key: o.app, dv: -o.seconds }; });
    const hours = new Array(24).fill(0), busy = []; d.days.forEach((x) => { (x.hours || []).forEach((v, i) => { hours[i] += v; }); const mx = Math.max(...(x.hours || [0])); busy.push(mx > 0 ? x.hours.indexOf(mx) : -1); });
    const bh = hours.indexOf(Math.max(...hours)), bhDays = busy.filter((v) => v === bh).length, nd = d.days.filter((x) => x.screen_seconds > 0).length;
    const firsts = d.days.filter((x) => x.first_screen).map((x) => { const t = x.first_screen, loc = Math.floor((((t.utc_ms + t.offset_min * 60000) % 864e5) + 864e5) % 864e5 / 60000); return loc; });
    const avgFirst = firsts.length ? Math.round(firsts.reduce((a, b) => a + b, 0) / firsts.length) : null, breaks = d.days.reduce((t, x) => t + (x.breaks_taken || 0), 0);
    const loud = d.snd ? min(d.snd.totals.harmful_seconds) : 0, heard = d.snd ? min(d.snd.totals.listening_seconds) : 0, off = T.capState('sound_level') === 'no';
    const top = apps[0];
    return { cur, wk, rows, sel, total, before, gap, gsum, hasGoal: gsum > 0, first: !before, name: wk.k === 0 ? W('Things_ThisWeek') : wk.k === 1 ? W('Things_LastWeek') : W('Things_ThatWeek'), under: wk.k === 0 ? W('Things_UnderThisWeek') : wk.k === 1 ? W('Things_LastWeek2') : W('Things_UnderThatWeek'), moreKey: wk.k === 0 ? 'Things_MoreFromThisWeek' : wk.k === 1 ? 'Things_MoreFromLastWeek' : 'Things_MoreFromThatWeek', than: wk.k === 0 ? W('Things_LastWeek2') : W('Things_WeekBefore'),
      dates: D.span(wk.a, wk.b), noData: alive.length === 0, scarce: earliest !== null && D.todayN - earliest + 1 < 3, daysSince: earliest === null ? 0 : D.todayN - earliest + 1,
      fun, work, other, focus: [week.focus_sessions_completed, min(week.focus_seconds)], mid,
      more: { muKey: top ? top.app : '', chKey: chg ? chg.key : '', chUp: chg ? chg.dv >= 0 : true, mu: top ? [top.name, T.fmt(top.seconds), W('Things_OfYourWeek', [Math.round(top.seconds / Math.max(1, total) * 100)])] : ['', '', ''],
        ch: chg && chg.dv ? [chg.name, (chg.dv < 0 ? W('Things_Down') : W('Things_Up')) + ' ' + T.fmt(Math.abs(chg.dv)), chg.dv < 0 ? W('Things_LessThanTheWeekBefore') : W('Things_MoreThanTheWeekBefore')] : null, bhour: bh,
        bh: Math.max(...hours) > 0 ? [W('Things_To', [hourText(bh), hourText((bh + 1) % 24)]), bhDays * 2 > nd ? W('Things_MostDays') : W('Things_SomeDays'), W('Things_OfDays', [bhDays, nd])] : null,
        st: avgFirst !== null ? [clock(avgFirst), W('Things_OnAverage'), W('Things_OverDays', [firsts.length])] : null,
        ld: off ? null : loud ? [fmt(loud), W('Things_TooLoud'), W('Things_OfListening2', [fmt(heard)])] : [W('Things_AllSafe'), W('Things_NothingTooLoud'), W('Things_OfListening3', [fmt(heard)])],
        br: [breaks === 1 ? W('Things_1Break') : W('Things_Breaks2', [breaks]), W('Things_Of15mOrMore'), nd ? W('Things_AboutADay', [Math.round(breaks / nd)]) : ''] } };
  };

  // ---- tips ----
  const label = (it) => { const a = it.action; if (!a) return ''; const p = a.params || {}; return a.control === 'block' ? W('Things_CloseItAt', [fmt(p.daily_minutes)]) : a.control === 'time_limit' ? W('Things_RemindMeAt', [fmt(p.daily_minutes)]) : a.control === 'bedtime' ? W('Things_TurnOnBedtime') : a.control === 'focus_session' ? W('Things_StartAFocusSession') : W('Things_TurnOnScreenBreaks'); };
  const doneText = (r, it) => { const ch = r && r.changed, af = ch && ch.after; if (!af) return it.text; return ch.control === 'block' ? W('Things_NowClosesAt', [af.name, fmt(af.daily_minutes)]) : ch.control === 'time_limit' ? W('Things_NowRemindsAt', [af.name, fmt(af.daily_minutes)]) : ch.control === 'bedtime' ? W('Things_BedtimeStartsAt', [clock(af.start_minute)]) : ch.control === 'break' ? W('Things_BreaksEveryMin', [af.interval_minutes]) : W('Things_FocusSessionStarted'); };
  const act = async (it) => { try { const r = await T.change('insights.act', { id: it.id }); P.tips[it.id] = { st: 'done', text: doneText(r, it), undo: !r || !r.changed || r.changed.undoable !== false }; T.changed(); } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); } };
  const drop = async (it) => { const t = P.tips[it.id]; try { if (!t) { await T.call('insights.dismiss', { id: it.id }); P.tips[it.id] = { st: 'dropped' }; } else if (t.st === 'dropped') { await T.call('insights.restore', { id: it.id }); delete P.tips[it.id]; } else { await T.change('insights.undo', { id: it.id }); delete P.tips[it.id]; } T.changed(); } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); } };
  const NOW = (v) => v.cur;

  const card = (cls, key, title, ic, hue, pic, body, extra, on) => h('section', { class: 'p-card ' + cls, [MOVE]: '1', 'data-k': key, 'data-on': on === undefined ? null : on ? 'true' : 'false', 'aria-label': title, style: { '--hue': 'var(' + hue + ')', background: 'color-mix(in srgb, var(' + hue + ') 20%, var(--Bg-Card))' } },
    h('div', { class: 'p-ch' }, h('div', { style: { display: 'flex', alignItems: 'center', gap: '10px', fontSize: '20px', fontWeight: '600' } }, T.icon(ic, 24), title), extra || null), pic, body);
  const words = (big, mid, sm, btn) => h('div', { class: 'p-words' }, h('div', { class: 'p-set' }, h('span', { class: 'p-big', 'aria-live': 'polite' }, big)), h('span', { class: 'p-mid' }, mid), sm ? h('span', { class: 'p-sm' }, sm) : null, btn || null);

  const tipCard = (v, i) => {
    const it = P.slots[i], cls = 'p-c' + (i + 1), hue = i ? '--Accent-Primary' : '--Section-Weekly', pic = T.pic(i ? 'insights-tip-2' : 'insights-tip', 'p-pic');
    let big, mid, btn = null, drop2 = null, on = true;
    if (v.scarce) { big = i ? W('Things_Learning') : W('Things_MoreDays', [Math.max(1, 3 - v.daysSince)]); mid = i ? W('Things_PulseIsStillLearning') : W('Things_UntilYourFirstTip'); on = false; }
    else if (!it) { big = W('Things_AllGood'); mid = W('Things_NothingStoodOut'); on = false; }
    else {
      const t = P.tips[it.id], days = it.args && it.args.days ? (+it.args.days === 1 ? W('Things_1Day') : W('Things_Days', [it.args.days])) : '';
      big = t ? (t.st === 'done' ? W('Things_Done') : W('Things_Hidden')) : days || W('Things_Tip'); mid = t ? (t.st === 'done' ? t.text : W('Things_BackInAWeekIfIt')) : it.text;
      if (NOW(v)) { drop2 = h('button', { class: 'p-txt p-no', type: 'button', onClick: () => drop(it) }, t ? W('Things_Undo') : W('Things_NotNow')); if (!t && it.action) btn = h('button', { class: 'p-pill p-do', type: 'button', onClick: () => act(it) }, label(it)); }
      on = !t;
      if (t && t.st === 'done' && t.undo === false) drop2 = null;
    }
    return card(cls, 'c' + (i + 1), W('Things_Tip'), 'lightbulb', hue, pic, words(big, mid, '', btn), drop2, on);
  };

  P.render = () => {
    const v = view(), main = h('main', { class: 'p-main' }), roomy = S.mode === 'full' || S.mode === 'window';
    main.appendChild(h('header', { class: 'p-head', [MOVE]: '1', 'data-k': 'head' }, h('img', { class: 'p-hlogo', src: 'logo.png', alt: '' }), h('div', {}, h('h1', {}, W('Things_Insights')), h('div', { class: 'p-sub' }, W('Things_HowYourWeekIsGoing'))), g.ThingsHome.dateEl(true), T.frame().themeButton()));
    if (!v) return main;
    const GOALMAX = Math.max(v.gsum, v.total), one = 816.8 / Math.max(1, GOALMAX), maxm = Math.max(1, ...v.rows.map((r) => r.m));
    const svg = g.document.createElementNS(NS, 'svg'); [['role', 'img'], ['aria-label', W('Things_OnScreen', [T.fmt(v.total), v.name])], ['viewBox', '0 0 320 320'], ['fill', 'none'], ['stroke-width', 36], ['stroke-linecap', 'round']].forEach(([k, x]) => svg.setAttribute(k, x));
    const circle = (dash, off, hue, op) => { const c = g.document.createElementNS(NS, 'circle'); [['cx', 160], ['cy', 160], ['r', 130]].forEach(([k, x]) => c.setAttribute(k, x)); if (dash) { c.setAttribute('stroke-dasharray', dash); c.setAttribute('stroke-dashoffset', off); } c.style.stroke = hue; if (op !== undefined) c.style.opacity = op; svg.appendChild(c); };
    circle(null, null, 'var(--track)'); let at = 0;
    v.rows.forEach((r, i) => { const len = r.m ? r.m * 60 * one : 0; if (r.m) circle(Math.max(len - 40, 0.1).toFixed(1) + ' 900', (-(at + 20)).toFixed(1), r.over ? 'var(--Status-Danger)' : 'var(--Accent-Primary)', v.sel < 0 || v.sel === i ? 1 : 0.25); at += len; });
    const r0 = v.rows[v.sel], big = fmt(r0 ? r0.m : min(v.total)), small = r0 ? W('Things_On2', [r0.lname]) : v.under;
    const pill = r0 ? (r0.sub || '') : v.first ? W('Things_FirstWeekWithPulse') : T.fmt(Math.abs(v.gap)) + ' ' + W('Things_Vs') + ' ' + (v.cur ? v.than : W('Things_Before'));
    const arrow = !r0 && !v.first ? T.mark('M12 5v14M6 13l6 6 6-6') : null; if (arrow) { arrow.setAttribute('viewBox', '0 0 24 24'); arrow.setAttribute('width', 16); arrow.setAttribute('height', 16); arrow.firstChild.setAttribute('d', 'M12 5v14M6 13l6 6 6-6'); arrow.setAttribute('stroke-width', 2.8); if (v.gap > 0) arrow.style.transform = 'rotate(180deg)'; }
    const ring = h('div', { class: 'p-ring', [MOVE]: '2', 'data-k': 'ring' }, svg, h('div', { class: 'p-ringin', 'aria-live': 'polite' }, h('div', { class: 'p-ringbig' }, big), h('div', { class: 'p-ringsm' }, small), pill ? h('div', { class: 'p-diff' }, arrow, pill) : null));
    const rows = h('div', { class: 'p-scroll' });
    v.rows.forEach((r, i) => { const on = v.sel === i;
      rows.appendChild(h('button', { type: 'button', class: 'p-row', 'aria-pressed': on ? 'true' : 'false', onClick: () => { P.sel = on ? -1 : i; T.changed(); } },
        h('span', { 'aria-hidden': 'true', style: { position: 'absolute', left: '0', top: '0', bottom: '0', minWidth: '62px', borderRadius: '31px', width: (r.m / maxm * 100) + '%', background: 'color-mix(in srgb, var(' + (r.over ? '--Status-Danger' : '--Accent-Primary') + ') ' + (on ? 45 : 34) + '%, var(' + (on ? '--Text-Primary' : '--Bg-Elevated') + '))' } }),
        h('span', { 'aria-hidden': 'true', class: 'p-ico' }, r.letter), h('span', { class: 'p-nm' }, h('b', {}, r.name), r.sub ? h('span', {}, r.sub) : null), h('b', { style: { position: 'relative' } }, fmt(r.m)))); });
    main.appendChild(h('section', { class: 'p-hero', 'aria-label': W('Things_YourWeek'), [MOVE]: '1', 'data-k': 'hero' }, ring, h('div', { class: 'p-list', [MOVE]: '2', 'data-k': 'list' }, h('div', { class: 'p-ch p-lh' }, h('div', { 'aria-live': 'polite', style: { fontSize: '20px', fontWeight: '600' } }, v.name + ' ', h('span', { style: { color: 'var(--Text-Secondary)' } }, v.dates))), rows)));
    void roomy;
    main.appendChild(tipCard(v, 0)); main.appendChild(tipCard(v, 1));
    // work and fun: the scale tips to the heavier side
    const scale = T.pic('insights-work-and-fun', 'p-pic');
    if (v.work > v.fun) { scale.style.transform = 'scaleX(-1)'; scale.querySelectorAll('*').forEach((e) => { ['fill', 'stroke'].forEach((p) => { const x = e.style[p]; if (x && x.indexOf('--Section-ScreenTime') > -1) e.style[p] = x.replace('--Section-ScreenTime', '--Section-Weekly'); else if (x && x.indexOf('--Section-Weekly') > -1) e.style[p] = x.replace('--Section-Weekly', '--Section-ScreenTime'); }); }); }
    main.appendChild(card('p-c3', 'c3', W('Things_WorkAndFun'), 'scale', '--Section-ScreenTime', scale, words(fmt(v.fun), W('Things_OfFun'), W('Things_OfWorkOther', [fmt(v.work), fmt(v.other)]))));
    main.appendChild(card('p-c4', 'c4', W('Things_Focus'), 'target', '--Section-Focus', T.pic('insights-focus', 'p-pic'), words(v.focus[0] === 1 ? W('Things_1Session') : W('Things_Sessions', [v.focus[0]]), W('Things_Finished'), W('Things_OfFocus', [fmt(v.focus[1])]))));
    // more
    const m = v.more, cards = [];
    const one3 = (cls, key, title, ic, hue, pic, x, none, opts) => card('p-cm p-mc', key, title, ic, hue, T.pic(pic, 'p-pic', opts), x ? words(x[0], x[1], x[2]) : h('div', { class: 'p-words' }, h('span', { class: 'p-mid' }, none || W('Things_NotOnThisPC'))));
    cards.push(one3('', 'm1', W('Things_MostUsed'), 'layout-grid', '--Section-Weekly', 'insights-most-used', m.mu[0] ? m.mu : null, W('Things_NoAppsYet'), { image: S.icons[m.muKey] || '' }));
    cards.push(one3('', 'm2', W('Things_BiggestChange'), 'chart-column', '--Accent-Primary', 'insights-biggest-change', m.ch, W('Things_NothingChangedMuch'), { image: S.icons[m.chKey] || '', rotate: m.chUp ? 0 : 180 }));
    cards.push(one3('', 'm3', W('Things_BusiestHour'), 'clock', '--Section-ScreenTime', 'insights-busiest-hour', m.bh, W('Things_NoScreenTimeYet'), { rotate: m.bhour * 30 + 15 }));
    cards.push(one3('', 'm4', W('Things_FirstScreen'), 'sun', '--Section-Focus', 'insights-first-screen', m.st, W('Things_NoScreenTimeYet')));
    const ld = one3('', 'm5', W('Things_LoudSound'), 'headphones', '--Section-Sound', 'insights-loud-sound', m.ld); if (!m.ld) ld.querySelector('.p-pic').classList.add('x-grey'); cards.push(ld);
    cards.push(one3('', 'm6', W('Things_ScreenBreaks'), 'coffee', '--Section-ScreenTime', 'insights-screen-breaks', m.br));
    main.appendChild(h('section', { class: 'p-more', 'aria-label': W('Things_More') }, h('button', { type: 'button', class: 'p-mh', onClick: () => { const e = g.document.querySelector('.p-mg'); if (e) e.scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth', block: 'start' }); } }, h('span', {}, W(v.moreKey)), (() => { const s = T.mark('M4 7l6 6l6 -6'); s.setAttribute('width', 20); s.setAttribute('height', 20); s.setAttribute('viewBox', '0 0 20 20'); return s; })()), h('div', { class: 'p-mg' }, cards)));
    return main;
  };
  P.sig = () => JSON.stringify([view(), S.icons, P.sel, P.slots, P.tips, D.a, D.b, D.maxBack()]);
  g.ThingsPages = g.ThingsPages || {};
  g.ThingsPages.insights = { load: P.load, sig: P.sig, render: P.render, enter: () => { P.sel = -1; P.slots = [null, null]; P.tips = {}; } };
})(window);
