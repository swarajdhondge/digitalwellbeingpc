// Home of the Things pack (design: today/ThingsLive, today.md, dates.md). Loads what Home shows for the chosen days, makes one plain
// view model from it (view), and draws that (render). Every number comes from a door call; a value that the door does not give
// yet (door fields of the tickets N3 to N7) is read when it is there and its line is left out when it is not: see FALLBACKS below.
//
// Fields from the new door (usage.days, goal_minutes of a day, last_break_ms) are read as they are. A read that fails leaves its part
// out: no breaks card numbers for a day that has passed when usage.days fails, and never an empty or invented value.
(function (g) {
  'use strict';
  const T = g.Things, D = T.D, W = T.W, S = T.S, h = T.h;
  const HUES = ['--Accent-Primary', '--Section-ScreenTime', '--Section-Sound', '--Section-Focus', '--Section-Weekly'];
  const NS = 'http://www.w3.org/2000/svg';
  const MOVE = 'data-move';
  const svg = (tag, attrs) => { const el = g.document.createElementNS(NS, tag); Object.keys(attrs || {}).forEach((k) => el.setAttribute(k, attrs[k])); return el; };
  const chevron = (dir) => { const s = svg('svg', { 'aria-hidden': 'true', width: 18, height: 18, viewBox: '0 0 18 18', fill: 'none', stroke: 'currentColor', 'stroke-width': 2.6, 'stroke-linecap': 'round', 'stroke-linejoin': 'round' }); s.appendChild(svg('path', { d: dir < 0 ? 'M11 3l-6 6l6 6' : 'M7 3l6 6l-6 6' })); return s; };
  const small = (d, w, extra) => { const s = svg('svg', Object.assign({ 'aria-hidden': 'true', width: w, height: w, viewBox: '0 0 24 24', fill: 'none', stroke: 'currentColor', 'stroke-linecap': 'round', 'stroke-linejoin': 'round' }, extra)); s.appendChild(svg('path', { d })); return s; };

  const H = { data: null, month: {} };

  // ---- loading: the door calls Home needs for the chosen days ----
  H.load = async () => {
    if (!S.today) return;
    const live0 = D.a === 0 && D.b === 0, single = D.a === D.b;
    const from = D.dayText(D.a), to = D.dayText(D.b), pv = D.prev(D.a, D.b), pfrom = D.dayText(pv[0]), pto = D.dayText(pv[1]);
    const wk = D.week(D.b), wkNew = live0 ? 1 : D.a, weekNeeded = single && wk.a >= wkNew;
    const sound = T.capState('sound_level') !== 'no' && T.capState('sound_device') !== 'no';
    const q = T.quiet, c = T.call;
    const [range, apps, prange, papps, sites, snd, flist, days, wrange] = await Promise.all([
      q(c('usage.range', { from, to })), q(c('usage.apps', { from, to, top: 100 })),
      q(c('usage.range', { from: pfrom, to: pto })), q(c('usage.apps', { from: pfrom, to: pto, top: 100 })),
      q(c('usage.sites', { from, to, top: 20 })), sound ? q(c('usage.sound', { from, to })) : Promise.resolve(null),
      live0 ? Promise.resolve(null) : q(c('focus.list', { from, to })),
      live0 ? Promise.resolve(null) : q(c('usage.days', { from, to })),
      weekNeeded ? q(c('usage.range', { from: D.dayText(wk.a), to: D.dayText(wkNew) })) : Promise.resolve(null)
    ]);
    if (range && range.earliest_day !== undefined) D.setEarliest(range.earliest_day);
    H.data = { from, to, range, apps, prange, papps, sites, snd, flist, days, wrange, live0, single, loadedFor: from + '/' + to };
    (apps && apps.apps || []).slice(0, 5).forEach((a) => T.ensureIcon(a.app));
    if (S.today.front_app) T.ensureIcon(S.today.front_app.app);
  };

  // The goal of a day in minutes (the goal that was in force on that day), or null for "no goal".
  const goalOf = (entry, isToday) => {
    if (isToday && S.today && S.today.goal) return S.today.goal.goal_minutes;
    return entry ? entry.goal_minutes : null;
  };

  // ---- the view model: plain data, no elements ----
  H.view = () => {
    const d = H.data; if (!d || !d.apps) return null;
    const live0 = d.live0, single = d.single, mode = S.mode, today = S.today;
    const total = live0 ? today.screen_seconds : (d.range ? d.range.total_seconds : 0);
    const day1 = live0 && total === 0 && (d.apps.apps || []).length === 0;
    const kind = D.kind(D.a, D.b);
    // goal for all the chosen days
    const dayList = (d.range && d.range.days) || [];
    let goalSec = 0; dayList.forEach((e) => { const gm = goalOf(e, e.day === T.todayDay()); if (gm) goalSec += gm * 60; });
    if (!dayList.length && live0) { const gm = goalOf(null, true); if (gm) goalSec = gm * 60; }
    // apps and types
    const all = d.apps.apps || [], pall = (d.papps && d.papps.apps) || [];
    const was = (key) => { const x = pall.find((p) => p.app === key); return x ? x.seconds : 0; };
    const ptotal = d.prange ? d.prange.total_seconds : 0;
    const apps = all.slice(0, 5).map((a, i) => ({ key: a.app, label: a.name, m: a.seconds, d: a.seconds - was(a.app), hue: HUES[i], letter: (a.name || '?')[0].toUpperCase() }));
    const sum = (cat) => all.filter((a) => a.category === cat).reduce((t, a) => t + a.seconds, 0);
    const ent = sum('entertainment'), work = sum('work'), other = Math.max(0, total - ent - work);
    const pent = pall.filter((a) => a.category === 'entertainment').reduce((t, a) => t + a.seconds, 0), pwork = pall.filter((a) => a.category === 'work').reduce((t, a) => t + a.seconds, 0), pother = Math.max(0, ptotal - pent - pwork);
    const kinds = [[W('Things_KindFun'), '--Section-Weekly', 'E', ent, pent], [W('Things_KindWork'), '--Section-ScreenTime', 'W', work, pwork], [W('Things_KindOther'), '--Section-Help', 'O', other, pother]]
      .map(([label, hue, letter, m, pm]) => ({ key: '', label, hue, letter, m, d: m - pm })).sort((a, b) => b.m - a.m).filter((k) => k.m > 0);
    const data = S.view === 'Things_Apps' ? apps : kinds;
    const sel = S.sel >= 0 && S.sel < data.length ? S.sel : -1;
    // sites of a browser, under its row
    if (d.sites && d.sites.enabled && S.view === 'Things_Apps') {
      (d.sites.sites || []).forEach((s) => {
        const b = String(s.browser || '').toLowerCase(), row = apps.find((a) => { const k = a.key.toLowerCase(); return k === b || k.indexOf(b) >= 0 || (b && b.indexOf(k) >= 0); });
        if (row) { row.sites = row.sites || []; if (row.sites.length < 3) row.sites.push({ host: s.hostname, time: T.fmt(s.seconds) }); }
      });
    }
    const max = data.length ? data[0].m : 1, one = 816.8 / Math.max(goalSec, total, 1);
    let at = 0; const segs = [];
    for (let i = 0; i < 5; i++) { const a = data[i], len = a ? a.m * one : 0; segs.push({ dash: Math.max(len - 40, 0.1).toFixed(1) + ' 900', off: (-(at + 20)).toFixed(1), hue: a ? a.hue : '', op: !a ? 0 : sel < 0 || sel === i ? 1 : 0.25 }); at += len; }
    const a = data[sel];
    const diffSec = a ? a.d : total - ptotal;
    const showDiff = !a && !day1 && ptotal >= 0 && pvNewestOk() && !(ptotal === 0 && total === 0);
    function pvNewestOk() { const pv = D.prev(D.a, D.b); return pv[1] <= D.maxBack(); }
    const vs = !live0 && mode === 'narrow' ? W('Things_VsBefore') : !single ? (kind === 'week' ? (D.b ? W('Things_VsWeekBefore') : W('Things_VsLastWeek')) : W('Things_VsBefore')) : live0 ? W('Things_VsYesterday') : W('Things_VsDayBefore');
    const ring = { big: T.fmtBig(a ? a.m : total), small: a ? a.label : (goalSec ? W('Things_OfGoal', [T.fmtBig(goalSec)]) : ''), diff: showDiff ? T.fmt(Math.abs(diffSec)) + ' ' + vs : '', up: diffSec > 0, open: view_open(a), openKey: a ? a.key : '',
      label: goalSec ? W('Things_RingLabel', [T.fmt(total), T.fmtBig(goalSec), S.view === 'Things_Apps' ? W('Things_ByApp') : W('Things_ByType')]) : W('Things_RingLabelNoGoal', [T.fmt(total), '', S.view === 'Things_Apps' ? W('Things_ByApp') : W('Things_ByType')]) };
    function view_open(x) { return S.view === 'Things_Apps' && x ? x.label : ''; }
    // header
    const hour = T.hourOf(today.as_of);
    const title = live0 ? (hour < 12 ? W('Things_GoodMorning') : hour < 18 ? W('Things_GoodAfternoon') : W('Things_GoodEvening')) : single ? (D.a === 1 ? W('Things_Yesterday') : D.weekdayName(D.a)) : D.label(D.a, D.b);
    const sub = day1 ? W('Things_FirstDay') : live0 ? D.name(0, true) : single ? D.name(D.a, true) : D.span(D.a, D.b);
    // the card of breaks
    const breaks = { big: '', mid: '', sm: '' };
    if (live0) {
      const nb = today.breaks_taken || 0;
      if (day1) Object.assign(breaks, { big: W('Things_NoBreaks'), mid: W('Things_JustStarted') });
      else if (typeof today.last_break_ms === 'number') Object.assign(breaks, { big: T.fmt((today.as_of.utc_ms - today.last_break_ms) / 1000), mid: W('Things_WithoutBreak'), sm: nb ? (nb === 1 ? W('Things_BreaksOne') : W('Things_BreaksOf', [nb])) : '' });
      else if (today.last_break_ms === null && nb === 0) Object.assign(breaks, { big: W('Things_NoBreaks'), mid: W('Things_OfFifteen') });
      else Object.assign(breaks, { big: nb === 0 ? W('Things_NoBreaks') : nb === 1 ? W('Things_BreakBig1') : W('Things_BreaksBig', [nb]), mid: W('Things_OfFifteen') });
    } else if (d.days && d.days.days) {
      const nb = d.days.days.reduce((t, x) => t + (x.breaks_taken || 0), 0), longest = Math.max(0, ...d.days.days.map((x) => x.longest_stretch_seconds || 0));
      Object.assign(breaks, { big: nb === 0 ? W('Things_NoBreaks') : nb === 1 ? W('Things_BreakBig1') : W('Things_BreaksBig', [nb]), mid: W('Things_OfFifteen'), sm: longest ? W('Things_Longest', [T.fmt(longest)]) : '' });
    }
    // the card of hearing
    const hearing = { off: T.capState('sound_level') === 'no' || T.capState('sound_device') === 'no', big: '', mid: '', sm: '' };
    if (!hearing.off && d.snd) {
      const lis = d.snd.totals.listening_seconds, loud = d.snd.totals.harmful_seconds;
      if (day1) Object.assign(hearing, { big: W('Things_Quiet'), mid: W('Things_NoListeningYet') });
      else if (loud) Object.assign(hearing, { big: T.fmtBig(loud), mid: live0 ? W('Things_TooLoudToday') : W('Things_TooLoud'), sm: W('Things_WasSafe', [T.fmtBig(lis - loud)]) });
      else if (lis) Object.assign(hearing, { big: W('Things_AllSafe'), mid: W('Things_NothingLoud'), sm: W('Things_WasSafe', [T.fmtBig(lis)]) });
      else Object.assign(hearing, { big: W('Things_Quiet'), mid: W('Things_NoListening') });
    }
    // the plant: the days of the week so far (one day), or the chosen days
    const earliestN = D.earliestN;
    let wdays = [];
    if (single) wdays = d.wrange ? d.wrange.days : []; else wdays = dayList;
    wdays = wdays.filter((e) => { const n = D.num(e.day); return n !== null && (earliestN === null || n >= earliestN) && n <= D.todayN && goalOf(e, e.day === T.todayDay()) !== null; });
    const overDays = wdays.filter((e) => e.screen_seconds > goalOf(e, e.day === T.todayDay()) * 60), len = wdays.length, green = len - overDays.length;
    const wk = D.week(D.b);
    const nL = len > 7 ? Math.round(5 * green / len) : Math.min(5, green), nF = len > 7 ? Math.min(3, Math.ceil(3 * overDays.length / len)) : Math.min(3, overDays.length);
    const dn = (e) => D.weekdayName(D.todayN - D.num(e.day));
    const week = { name: single ? (wk.k === 0 ? W('Things_ThisWeekCard') : W('Things_ThatWeek')) : W('Things_DailyGoal'), under: nL, over: nF,
      big: len ? W('Things_UnderOf', [green, len]) : W('Things_FirstDayBig'), mid: len ? W('Things_DaysUnder') : W('Things_OfTheWeek'),
      sm: !len ? '' : !overDays.length ? W('Things_NoneOver') : overDays.length === 1 ? W('Things_OnlyOver', [dn(overDays[0])]) : W('Things_ManyOver', [overDays.length]) };
    if (day1) Object.assign(week, { under: 1, over: 0, big: W('Things_FirstDayBig'), mid: goalSec ? W('Things_GoalIs', [T.fmtBig(goalSec)]) : W('Things_OfTheWeek'), sm: '' });
    // the focus card
    const f = S.focus, focus = { mode: live0 ? (f ? 'run' : 'idle') : 'past' };
    if (focus.mode === 'run') Object.assign(focus, { total: f.planned_minutes * 60, left0: f.remaining_seconds, until: W('Things_Until', [T.clockOf({ utc_ms: f.start.utc_ms + f.planned_minutes * 60000, offset_min: f.start.offset_min })]) });
    else if (focus.mode === 'idle') focus.mins = S.mins;
    else {
      const done = ((d.flist && d.flist.sessions) || []).filter((x) => x.end), n = done.length, mins = done.reduce((t, x) => t + Math.round((x.end.utc_ms - x.start.utc_ms) / 60000), 0);
      Object.assign(focus, { big: n === 1 ? W('Things_Sessions1') : n ? W('Things_Sessions', [n]) : W('Things_NoSessions'), mid: n ? W('Things_OfFocus', [T.fmtMin(mins)]) : W('Things_NoFocus'), has: !!d.flist });
    }
    const fa = today.front_app;
    const now = live0 && !day1 && fa ? { key: fa.app, name: fa.name, since: fa.since.utc_ms } : null;
    return { live0, single, day1, mode, title, sub, total, ring, segs, data: data.map((x, i) => ({ key: x.key, label: x.label, hue: x.hue, letter: x.letter, m: x.m, w: x.m / max, on: i === sel, sites: x.sites || null })),
      allName: W('Things_AllApps', [all.length]), view: S.view, breaks, hearing, week, focus, now, sel,
      past: !D.isToday(), ban: S.helperSince, fromFirst: !!kind };
  };

  // ---- drawing ----
  const iconOf = (key, letter, cls) => { const url = key && S.icons[key]; return h('span', { class: cls || 'p-ico', 'aria-hidden': 'true' }, url ? h('img', { src: url, alt: '' }) : letter); };
  const card = (cls, hue, tag, children, go) => h(tag, Object.assign({ class: 'p-card ' + cls, [MOVE]: '1', 'data-k': cls.slice(2), style: { background: 'color-mix(in srgb, var(' + hue + ') 20%, var(--Bg-Card))' } }, go ? { onClick: go, type: 'button' } : { }), children);
  const title = (ic, text) => h('div', { class: 'p-card-t' }, T.icon(ic, 24), text);
  const words = (w) => h('div', { class: 'p-words' }, w.big ? h('span', { class: 'p-big' }, w.big) : null, w.mid ? h('span', { class: 'p-mid' }, w.mid) : null, h('span', { class: 'p-sm' }, w.sm || ''));

  const ringEl = (v) => {
    const s = svg('svg', { role: 'img', 'aria-label': v.ring.label, viewBox: '0 0 320 320', fill: 'none', 'stroke-width': 36, 'stroke-linecap': 'round' });
    const track = svg('circle', { cx: 160, cy: 160, r: 130 }); track.style.stroke = 'var(--track)'; s.appendChild(track);
    v.segs.forEach((x) => { const c = svg('circle', { cx: 160, cy: 160, r: 130, 'stroke-dasharray': x.dash, 'stroke-dashoffset': x.off, class: 'p-rt' }); c.style.stroke = x.hue ? 'var(' + x.hue + ')' : 'var(--track)'; c.style.opacity = String(x.op); s.appendChild(c); });
    return s;
  };

  const rowEl = (r, i) => {
    const b = h('button', { class: 'p-row', 'aria-pressed': r.on ? 'true' : 'false', onClick: () => { S.sel = S.sel === i ? -1 : i; T.changed(); } },
      h('span', { class: 'p-fill', 'aria-hidden': 'true', style: { width: (r.w * 100) + '%', background: 'color-mix(in srgb, var(' + r.hue + ') ' + (r.on ? 60 : 34) + '%, var(--Bg-Elevated))' } }),
      iconOf(r.key, r.letter), h('span', { class: 'p-name' }, r.label), h('span', { class: 'p-time' }, T.fmt(r.m)));
    return b;
  };

  H.nowEl = (v) => {
    if (!v.now) return null;
    const mins = () => T.fmt(H.sinceSec(v.now.since));
    return h('div', { class: 'p-now' }, h('button', { type: 'button', onClick: () => T.openApp(v.now.key, v.now.name) }, iconOf(v.now.key, (v.now.name || '?')[0].toUpperCase(), 'p-nic'),
      h('span', { class: 'p-nname' }, h('span', {}, W('Things_NowUsing')), h('span', {}, v.now.name)),
      h('span', { class: 'p-ntime' }, h('span', { id: 'now-time' }, mins()), h('span', { class: 'p-ndot', 'aria-hidden': 'true' }))));
  };

  H.render = (v) => {
    const out = [];
    // header
    const stopped = v.ban ? h('div', { class: 'x-ban', role: 'alert' }, h('span', {}, h('b', {}, W('Things_StoppedAt', [T.clockOf(v.ban)])), W('Things_RestartText')), h('button', { class: 'p-pill', type: 'button', onClick: () => g.ThingsFrame.restart() }, W('Things_RestartPulse'))) : null;
    out.push(h('header', { class: 'p-head', [MOVE]: '1', 'data-k': 'head' }, h('img', { class: 'p-hlogo', src: 'logo.png', alt: '' }), h('div', {}, h('h1', {}, v.title), h('div', { class: 'p-sub' }, v.sub)),
      H.dateEl(), g.ThingsFrame.themeButton(), H.nowEl(v), stopped));
    // hero: ring and list
    const ring = h('div', { class: 'p-ring', [MOVE]: '2', 'data-k': 'ring' }, ringEl(v), h('div', { class: 'p-ringin', 'aria-live': 'polite' },
      h('div', { class: 'p-ringbig' }, v.ring.big), v.ring.small ? h('div', { class: 'p-ringsm' }, v.ring.small) : null,
      v.ring.diff ? h('div', { class: 'p-diff' }, small('M12 5v14M6 13l6 6 6-6', 16, { 'stroke-width': 2.8, class: v.ring.up ? 'p-up' : '' }), v.ring.diff) : null,
      v.ring.open ? h('button', { class: 'p-open', type: 'button', onClick: () => T.openApp(v.ring.openKey, v.ring.open) }, W('Things_OpenApp', [v.ring.open])) : null));
    const list = h('div', { class: 'p-list', [MOVE]: '2', 'data-k': 'list' });
    if (v.day1) list.appendChild(h('div', { class: 'x-none' }, h('b', {}, W('Things_NoneYet')), W('Things_NoneYetText')));
    else {
      list.appendChild(h('div', { class: 'p-seg' }, h('button', { class: 'p-all', type: 'button', onClick: () => H.go('allapps') }, v.allName),
        h('div', { class: 'p-segbox', role: 'group' }, ['Things_Apps', 'Things_Types'].map((k) => h('button', { type: 'button', 'aria-pressed': v.view === k ? 'true' : 'false', onClick: () => { S.view = k; S.sel = -1; T.changed(); } }, W(k))))));
      v.data.forEach((r, i) => { list.appendChild(rowEl(r, i)); if (r.sites) list.appendChild(h('div', { class: 'p-sites' }, r.sites.map((s) => h('span', {}, s.host, h('b', {}, s.time))))); });
    }
    out.push(h('section', { class: 'p-hero', 'aria-label': 'Things_ScreenTime2', [MOVE]: '1', 'data-k': 'hero' }, ring, list));
    // the four cards
    out.push(card('p-c1', '--Section-ScreenTime', 'button', [title('coffee', W('Things_Breaks')), T.pic('home-screen-breaks', 'p-pic'), words(v.breaks)], () => H.go('health')));
    out.push(card('p-c2', '--Section-Sound', 'button', [title('headphones', W('Things_Hearing')), (() => { const p = T.pic('home-hearing', 'p-pic'); if (v.hearing.off) p.classList.add('x-grey'); return p; })(),
      v.hearing.off ? h('div', { class: 'p-words' }, h('span', { class: 'p-mid' }, W('Things_NotOnThisPc'))) : words(v.hearing)], () => H.go('health')));
    out.push(card('p-c3', '--Section-Weekly', 'button', [title('goal', v.week.name), g.ThingsPictures.plant(v.week.under, v.week.over, 'p-pic'), words(v.week)], () => H.go('insights')));
    out.push(H.focusEl(v));
    return out;
  };

  H.focusEl = (v) => {
    const f = v.focus, c = card('p-c4', '--Section-Focus', 'section', [title('target', W('Things_Focus'))]);
    c.setAttribute('aria-label', W('Things_Focus'));
    if (f.mode === 'idle') {
      c.appendChild(h('div', { class: 'p-fidle' }, h('div', { class: 'p-fnum' }, h('b', {}, String(f.mins)), h('span', {}, W('Things_Min'))),
        h('button', { class: 'p-play', type: 'button', 'aria-label': W('Things_StartFocus'), onClick: () => H.startFocus() }, small('M8 5.5v13l10-6.5z', 24, { fill: 'currentColor', 'stroke-width': 2.5, width: '42%', height: '42%' }))));
      c.appendChild(h('div', { class: 'p-lens' }, [15, 25, 45, 60].map((n) => h('button', { type: 'button', 'aria-label': W('Things_Minutes', [n]), 'aria-pressed': f.mins === n ? 'true' : 'false', onClick: () => { S.mins = n; T.changed(); } }, String(n)))));
    } else if (f.mode === 'run') {
      const ring = svg('svg', { 'aria-hidden': 'true', viewBox: '0 0 80 80', fill: 'none', 'stroke-width': 12, 'stroke-linecap': 'round' });
      const t1 = svg('circle', { cx: 40, cy: 40, r: 32 }); t1.style.stroke = 'color-mix(in srgb, var(--Section-Focus) 30%, var(--Bg-Card))'; const t2 = svg('circle', { cx: 40, cy: 40, r: 32, id: 'f-dash' }); t2.style.stroke = 'var(--Section-Focus)';
      ring.appendChild(t1); ring.appendChild(t2);
      c.appendChild(h('div', { class: 'f-run' }, h('b', { role: 'timer', id: 'f-left' }, ''), ring));
      const stop = h('button', { class: 'f-stop', type: 'button', onClick: () => H.stopFocus() }, (() => { const s = svg('svg', { 'aria-hidden': 'true', width: 14, height: 14, viewBox: '0 0 14 14' }); s.appendChild(svg('rect', { width: 14, height: 14, rx: 3, fill: 'currentColor' })); return s; })(), W('Things_Stop'));
      c.appendChild(h('div', { class: 'f-until' }, h('span', {}, f.until), stop));
      H.tickFocus(f);
    } else {
      c.querySelector('.p-card-t').style.fontSize = '18px';
      c.appendChild(T.pic('home-focus', 'p-pic'));
      if (f.has) c.appendChild(words(f)); else c.appendChild(h('div', { class: 'p-words' }));
    }
    return c;
  };

  // The running focus: the time left counts down on the page without a new read; the door says the rest (session.changed).
  H.tickFocus = (f) => {
    const left = Math.max(0, Math.round(f.left0 - (Date.now() - S.focusAt) / 1000)), el = g.document.getElementById('f-left'), dash = g.document.getElementById('f-dash');
    if (el) el.textContent = Math.floor(left / 60) + ':' + String(left % 60).padStart(2, '0');
    if (dash) dash.setAttribute('stroke-dasharray', (201 * left / Math.max(1, f.total)).toFixed(1) + ' 300');
    return left;
  };
  H.tick = (v) => {
    if (v && v.focus.mode === 'run' && H.tickFocus(v.focus) === 0 && !H.endAsked) { H.endAsked = true; g.setTimeout(() => { H.endAsked = false; T.refreshToday(); }, 1500); }
    const el = g.document.getElementById('now-time'); if (el && v && v.now) el.textContent = T.fmt(H.sinceSec(v.now.since));
  };
  // Seconds since a moment, on the clock of the service: the time of the last answer plus what passed here since.
  H.sinceSec = (since) => Math.max(0, (S.today.as_of.utc_ms - since) / 1000 + (Date.now() - S.todayAt) / 1000);
  H.startFocus = async () => { try { const r = await T.change('focus.start', { minutes: S.mins }); S.focus = r.session; S.focusAt = Date.now(); T.changed(); } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); } };
  H.stopFocus = async () => { try { await T.change('focus.stop'); S.focus = null; T.changed(); } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); } };
  H.go = (page) => g.ThingsFrame.go(page);

  // ---- the date button and the calendar (dates.md) ----
  // weekly: the page always shows a whole week (Insights): the button shows the week and its arrows move a week.
  H.dateEl = (weekly) => {
    const wk = weekly ? D.week(D.b) : null, a = weekly ? wk.a : D.a, b = weekly ? wk.b : D.b;
    const label = h('button', { class: 't-lab', type: 'button', 'aria-haspopup': 'dialog', 'aria-expanded': S.cal ? 'true' : 'false', onClick: (e) => H.openCal(e.currentTarget, weekly) }, T.icon('calendar-days', 20), D.label(a, b));
    const prev = h('button', { type: 'button', 'aria-label': W('Things_Earlier'), title: W('Things_Earlier'), disabled: !D.canBack(weekly), onClick: () => D.move(1, weekly) }, chevron(-1));
    const next = h('button', { type: 'button', 'aria-label': W('Things_LaterDay'), title: W('Things_LaterDay'), disabled: !D.canForward(weekly), onClick: () => D.move(-1, weekly) }, chevron(1));
    return h('div', { class: 't-when', role: 'group', 'aria-label': W('Things_WhichDays'), 'data-on': (weekly ? b !== 0 : !D.isToday()) ? 'true' : 'false' }, prev, label, next);
  };
  H.openCal = (btn, weekly) => {
    if (S.cal) { H.closeCal(); return; }
    const app = g.document.querySelector('.p-app'), r = btn.parentElement.getBoundingClientRect(), f = app.getBoundingClientRect(), w = app.offsetWidth;
    S.menu = false; S.calFrom = btn;
    S.cal = { weekly: !!weekly, pick: null, mon: monthDelta(D.b), pos: { left: Math.max(16, Math.min(w - 412, (r.left + r.right) / 2 - f.left - 198)), top: r.bottom - f.top + 8 } };
    H.loadMonth(); T.changed();
    g.setTimeout(() => { const p = g.document.querySelector('.t-pop'); if (p) p.focus(); }, 0);
  };
  const monthDelta = (offset) => { const t = new Date(D.todayN * 864e5), x = new Date(D.nOf(offset) * 864e5); return (x.getUTCFullYear() - t.getUTCFullYear()) * 12 + x.getUTCMonth() - t.getUTCMonth(); };
  H.closeCal = () => { S.cal = null; T.changed(); if (S.calFrom && S.calFrom.isConnected) S.calFrom.focus(); else { const b = g.document.querySelector('.t-lab'); if (b) b.focus(); } };
  H.loadMonth = async () => {
    const c = S.cal; if (!c) return;
    const t = new Date(D.todayN * 864e5), first = Date.UTC(t.getUTCFullYear(), t.getUTCMonth() + c.mon, 1) / 864e5, last = Math.min(D.todayN, Date.UTC(t.getUTCFullYear(), t.getUTCMonth() + c.mon + 1, 0) / 864e5);
    if (last < first) return;
    const key = c.mon; if (H.month[key]) return;
    const r = await T.quiet(T.call('usage.range', { from: D.str(first), to: D.str(last) }));
    if (r) { H.month[key] = r.days || []; if (r.earliest_day !== undefined) D.setEarliest(r.earliest_day); T.changed(); }
  };
  H.calEl = () => {
    const c = S.cal; if (!c) return null;
    const wkc = c.weekly ? D.week(D.b) : null, a = wkc ? wkc.a : D.a, b = wkc ? wkc.b : D.b, q = (name, x, y) => h('button', { type: 'button', 'aria-pressed': a === x && b === y ? 'true' : 'false', disabled: y > D.maxBack(), onClick: () => { c.pick = null; D.set(x, y); S.cal = null; T.changed(); } }, name);
    const W0 = D.week(0), M0 = D.month(0), M1 = D.month(1), lw = D.week(D.week(0).a + 7);
    const quick = c.weekly ? [q(W('Things_ThisWeek'), W0.a, W0.b), q(W('Things_LastWeek'), lw.a, lw.b)] : [q(W('Things_Today'), 0, 0), q(W('Things_Yesterday'), 1, 1), q(W('Things_ThisWeek'), W0.a, W0.b), q(W('Things_LastWeek'), lw.a, lw.b), q(W('Things_ThisMonth'), M0.a, M0.b), q(W('Things_LastMonth'), M1.a, M1.b)];
    const t = new Date(D.todayN * 864e5), firstN = Date.UTC(t.getUTCFullYear(), t.getUTCMonth() + c.mon, 1) / 864e5, firstD = new Date(firstN * 864e5);
    const count = new Date(Date.UTC(firstD.getUTCFullYear(), firstD.getUTCMonth() + 1, 0)).getUTCDate(), lead = (firstD.getUTCDay() + 6) % 7;
    const days = {}; (H.month[c.mon] || []).forEach((e) => { days[e.day] = e; });
    const cells = [];
    for (let i = 0; i < count; i++) {
      const n = firstN + i, off = D.todayN - n, outOf = off < 0 || off > D.maxBack(), inn = off <= a && off >= b;
      const e = days[D.str(n)], gm = e ? goalOf(e, off === 0) : null, over = !outOf && e && gm && e.screen_seconds > gm * 60;
      const k = outOf ? 'off' : !inn ? '' : a === b && !c.weekly ? 'one' : off === a ? 'first' : off === b ? 'last' : 'in';
      const nm = (outOf ? W('Things_NoData') : '') + D.name(off, true) + (over ? W('Things_OverGoal') : '');
      const cell = h('button', { type: 'button', 'aria-label': nm, 'aria-pressed': inn ? 'true' : 'false', 'data-k': k, 'data-over': over ? 'true' : 'false',
        onClick: () => { if (outOf) return; if (c.weekly) { const w = D.week(off); D.set(w.a, w.b); S.cal = c; T.changed(); return; } if (c.pick === null) { c.pick = off; D.set(off, off); S.cal = c; } else { const x = c.pick; c.pick = null; D.set(Math.max(off, x), Math.min(off, x)); } T.changed(); } }, String(i + 1));
      if (i === 0 && lead) cell.style.gridColumnStart = String(lead + 1);
      cells.push(cell);
    }
    const monthName = firstD.toLocaleDateString(D.locale, { month: 'long', year: 'numeric', timeZone: 'UTC' });
    const back = h('button', { type: 'button', 'aria-label': W('Things_MonthBefore'), disabled: monthEnd(c.mon - 1) > D.maxBack(), onClick: () => { c.mon -= 1; H.loadMonth(); T.changed(); } }, chevron(-1));
    const fwd = h('button', { type: 'button', 'aria-label': W('Things_MonthAfter'), disabled: c.mon >= 0, onClick: () => { c.mon += 1; H.loadMonth(); T.changed(); } }, chevron(1));
    const pop = h('div', { class: 't-pop', role: 'dialog', 'aria-label': W('Things_ChooseDays'), tabindex: '-1', onKeyDown: (e) => { if (e.key === 'Escape') { e.stopPropagation(); H.closeCal(); } } },
      h('div', { class: 't-quick' }, quick),
      h('div', { class: 't-mon' }, back, h('b', { 'aria-live': 'polite' }, monthName), fwd),
      h('div', { class: 't-grid', 'aria-hidden': 'true' }, ['M', 'T', 'W', 'T', 'F', 'S', 'S'].map((x) => h('span', {}, x))),
      h('div', { class: 't-grid' }, cells),
      h('div', { class: 't-foot' }, h('span', {}, c.weekly ? W('Things_TapAnyDayToSeeIts') : c.pick !== null ? W('Things_HintSecond') : W('Things_HintTap')), h('button', { class: 'p-pill', type: 'button', onClick: H.closeCal }, W('Things_Done'))));
    pop.style.left = c.pos.left + 'px'; pop.style.top = c.pos.top + 'px';
    return [h('button', { class: 'p-mb t-mb', 'aria-label': W('Things_CloseCalendar'), tabindex: '-1', onClick: H.closeCal }), pop];
  };
  // The newest day of a month, as "days before today", for the arrow that goes one month further back.
  const monthEnd = (mon) => { const t = new Date(D.todayN * 864e5), last = Date.UTC(t.getUTCFullYear(), t.getUTCMonth() + mon + 1, 0) / 864e5; return D.todayN - last; };

  // The icons come after the first picture (apps.icon is asked when the list is drawn), so the ones that have arrived are part of the signature:
  // without them the rows kept their letters until something else changed (found on a test machine, where the shot of a fresh start showed letters).
  H.sig = () => JSON.stringify([H.view(), D.a, D.b, D.maxBack(), Object.keys(S.icons).filter((k) => S.icons[k]).join()]);
  H.pageRender = () => { const v = H.view(); g.ThingsFrame.vm = v; return v ? h('main', { class: 'p-main' }, H.render(v)) : h('main', { class: 'p-main' }); };
  g.ThingsHome = H;
  g.ThingsPages = g.ThingsPages || {};
  g.ThingsPages.home = { load: H.load, sig: H.sig, render: H.pageRender, tick: () => H.tick(g.ThingsFrame.vm) };
})(window);
