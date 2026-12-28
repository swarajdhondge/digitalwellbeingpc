// Health (design: health/HealthLive, health.md): listening (ring and rows), four cards (loudest, loud alert, screen breaks, longest stretch) and
// three more below (volume, safe days, app jumping). Reads usage.sound, usage.days, usage.apps and rules.get for the days that the date button chose.
(function (g) {
  'use strict';
  const T = g.Things, S = T.S, D = T.D, W = T.W, h = T.h, fmt = T.fmtMin;
  const P = { data: null, sel: -1, all: false };
  const MOVE = 'data-move';
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
  const ck = (stamp) => T.clockOf(stamp);
  const kindIcon = (k) => (k === 'speakers' || k === 'other' ? 'speaker' : 'headphones');

  P.load = async () => {
    if (!S.today) return;
    const from = D.dayText(D.a), to = D.dayText(D.b), wk = D.week(D.b), single = D.a === D.b, wkFrom = D.dayText(wk.a), wkTo = single ? to : null;
    const c = T.call, q = T.quiet, sound = T.capState('sound_level') !== 'no';
    const [snd, days, apps, wsnd, rules] = await Promise.all([q(c('usage.sound', { from, to })), q(c('usage.days', { from, to })), q(c('usage.apps', { from, to, top: 1 })),
      single && sound ? q(c('usage.sound', { from: wkFrom, to: wkTo })) : Promise.resolve(null), q(c('rules.get'))]);
    if (rules) { S.rules = rules; }
    P.data = { snd, days: days ? days.days : null, apps, wsnd, single, from, to, wkFrom };
  };

  const view = () => {
    const d = P.data; if (!d || !d.snd) return null;
    const single = d.single, snd = d.snd, off = T.capState('sound_level') === 'no';
    const dn = (offset) => (offset === 0 ? W('Things_Today') : D.a - D.b + 1 > 7 ? D.name(offset) : D.weekdayName(offset));
    // rows: one for each time of listening (one day), or for each day
    let rows;
    if (single) rows = snd.sessions.map((s) => ({ name: s.device_name, icon: kindIcon(s.device_kind), when: W('Things_To', [ck(s.start), ck(s.end)]), m: Math.round(s.listening_seconds / 60), loud: s.harmful && !off, day: false }));
    else rows = snd.days.filter((x) => x.listening_seconds).map((x) => { const off2 = D.todayN - D.num(x.day), lm = Math.round(x.harmful_seconds / 60); return { name: dn(off2), icon: 'headphones', when: lm ? fmt(lm) + ' ' + W('Things_TooLoud') : W('Things_AllSafe'), m: Math.round(x.listening_seconds / 60), loud: x.harmful_seconds > 0 && !off, day: true }; });
    const total = Math.round(snd.totals.listening_seconds / 60), loud = off ? 0 : Math.round(snd.totals.harmful_seconds / 60);
    const sel = P.sel >= 0 && P.sel < rows.length ? P.sel : -1;
    const dayList = d.days || [];
    const breaks = dayList.reduce((t, x) => t + (x.breaks_taken || 0), 0), lg = dayList.reduce((m, x) => (x.longest_stretch_seconds > (m ? m.longest_stretch_seconds : -1) ? x : m), null);
    const ld = snd.days.reduce((m, x) => (x.est_max_db > (m ? m.est_max_db : 0) ? x : m), null);
    const ls = single ? (snd.sessions.find((s) => s.harmful) || snd.sessions.reduce((m, s) => (s.est_max_db > (m ? m.est_max_db : 0) ? s : m), null)) : null;
    const hr = (S.rules && S.rules.hearing) || {};
    const wk = D.week(D.b), wsnd = d.wsnd, today = S.today;
    // safe days: days of the week so far (one day) or of the chosen days with no harmful session
    const harmDays = {}; ((wsnd || snd).days || []).forEach((x) => { if (x.harmful_seconds > 0) harmDays[x.day] = 1; });
    const spanDays = single ? wk.a - D.a + 1 : D.a - D.b + 1;
    const safe = Math.max(0, spanDays - Object.keys(harmDays).length);
    const vol = snd.days.reduce((t, x) => t + x.avg_volume * x.listening_seconds, 0), lis = snd.days.reduce((t, x) => t + x.listening_seconds, 0);
    const kinds = [...new Set(snd.sessions.map((s) => (s.device_kind === 'speakers' ? 'speakers' : s.device_kind === 'other' ? 'speakers' : 'headphones')))];
    const screenSec = dayList.reduce((t, x) => t + x.screen_seconds, 0), switches = d.apps ? d.apps.app_switches : 0;
    return { off, single, rows, total, loud, sel, hr, ring: { few: single && rows.length <= 5 },
      loudest: { big: ld ? Math.round(ld.est_max_db) + ' dB' : W('Things_Quiet'), mid: !ld ? W('Things_NoListening') : ld.est_max_db >= 85 ? W('Things_LikeAVacuumCleaner') : W('Things_BelowTooLoud'),
        sm: !ld ? '' : single && ls ? ck(ls.start) + ' ' + W('Things_OnDevice', [ls.device_name]) : dn(D.todayN - D.num(ld.day)) },
      alert: { on: !!hr.alerts_enabled, db: hr.threshold_db, min: hr.threshold_min_db || 60, max: hr.threshold_max_db || 95, kind: hr.device_kind_override || 'auto', parent: hr.set_by === 'parent' },
      brk: { big: breaks === 1 ? W('Things_1Break') : breaks ? W('Things_Breaks2', [breaks]) : W('Things_NoBreaks'), mid: W('Things_Of15mOrMore'), sm: D.isToday() && today.last_break_ms ? W('Things_SinceTheLastOne', [T.fmt((today.as_of.utc_ms - today.last_break_ms) / 1000)]) : single ? '' : dayList.length ? W('Things_AboutADay', [Math.round(breaks / dayList.length)]) : '' },
      long: lg && lg.longest_stretch_seconds ? { big: T.fmt(lg.longest_stretch_seconds), mid: W('Things_WithoutABreak'), sm: (single ? '' : dn(D.todayN - D.num(lg.day)) + ', ') + W('Things_To', [ck(lg.longest_stretch_start), ck({ utc_ms: lg.longest_stretch_start.utc_ms + lg.longest_stretch_seconds * 1000, offset_min: lg.longest_stretch_start.offset_min })]) } : { big: W('Things_None'), mid: W('Things_WithoutABreak'), sm: '' },
      vol: { big: lis ? Math.round(vol / lis * 100) + '%' : W('Things_None'), mid: W('Things_OnAverage'), sm: kinds.length ? kinds.map((k) => W(k === 'speakers' ? 'Things_Speakers' : 'Things_Headphones')).join(' ' + W('Things_And') + ' ') : '' },
      safeDays: { big: safe === 1 ? W('Things_1Day') : W('Things_Days', [safe]), mid: W('Things_WithNoLoudSound'), sm: single ? (wk.k ? W('Things_ThatWeekUpToHere') : W('Things_ThisWeekSoFar')) : W('Things_OutOf', [spanDays]) },
      jump: { big: switches === 1 ? W('Things_1Time') : W('Things_Times', [switches]), mid: W('Things_YouChangedApp'), sm: screenSec >= 1800 ? W('Things_AboutAnHour', [Math.round(switches / (screenSec / 3600))]) : '' } };
  };

  const hueOf = (a) => (a.loud ? '--Status-Danger' : '--Section-Sound');
  const card = (cls, key, title, ic, hue, pic, body, extra) => h('section', { class: 'p-card ' + cls, [MOVE]: '1', 'data-k': key, 'aria-label': title, style: { '--hue': 'var(' + hue + ')', background: 'color-mix(in srgb, var(' + hue + ') 20%, var(--Bg-Card))' } }, h('div', { class: 'p-ch' }, h('div', { style: { display: 'flex', alignItems: 'center', gap: '10px', fontSize: '20px', fontWeight: '600' } }, T.icon(ic, 24), title), extra || null), pic, body);
  const words = (big, mid, sm, step) => h('div', { class: 'p-words' }, h('div', { class: 'p-set' }, h('span', { class: 'p-big', 'aria-live': 'polite' }, big), step || null), h('span', { class: 'p-mid' }, mid), h('span', { class: 'p-sm' }, sm || ''));
  const notHere = (pic) => { pic.classList.add('x-grey'); return pic; };
  const NS = 'http://www.w3.org/2000/svg';

  P.render = () => {
    const v = view(), main = h('main', { class: 'p-main' }), roomy = S.mode === 'full' || S.mode === 'window';
    main.appendChild(h('header', { class: 'p-head', [MOVE]: '1', 'data-k': 'head' }, h('img', { class: 'p-hlogo', src: 'logo.png', alt: '' }), h('div', {}, h('h1', {}, W('Things_Health')), h('div', { class: 'p-sub' }, W('Things_YourEarsAndEyes'))), g.ThingsHome.dateEl(), T.frame().themeButton()));
    if (!v) return main;
    // ring
    const one = 816.8 / Math.max(1, v.total), parts = v.ring.few ? v.rows : [{ m: v.total - v.loud }, { m: v.loud, loud: true }].filter((a) => a.m), picked = v.rows[v.sel];
    const svg = g.document.createElementNS(NS, 'svg'); [['role', 'img'], ['aria-label', W('Things_OfListeningOfItTooLoud', [fmt(v.total), fmt(v.loud)])], ['viewBox', '0 0 320 320'], ['fill', 'none'], ['stroke-width', 36], ['stroke-linecap', 'round']].forEach(([k, x]) => svg.setAttribute(k, x));
    const circle = (dash, offs, hue, op) => { const c = g.document.createElementNS(NS, 'circle'); [['cx', 160], ['cy', 160], ['r', 130]].forEach(([k, x]) => c.setAttribute(k, x)); if (dash) { c.setAttribute('stroke-dasharray', dash); c.setAttribute('stroke-dashoffset', offs); } c.style.stroke = hue; if (op !== undefined) c.style.opacity = op; svg.appendChild(c); };
    circle(null, null, 'var(--track)');
    let at = 0;
    for (let i = 0; i < 5; i++) { const a = parts[i], len = a ? a.m * one : 0; if (a) circle(Math.max(len - 40, 0.1).toFixed(1) + ' 900', (-(at + 20)).toFixed(1), 'var(' + hueOf(a) + ')', !picked || (v.ring.few ? v.sel === i : !!a.loud === !!picked.loud) ? 1 : 0.25); at += len; }
    const cur = picked, bigText = fmt(cur ? cur.m : v.total), small = cur ? (cur.day ? W('Things_On2', [cur.name]) : W('Things_OnDevice', [cur.name])) : W('Things_OfListening');
    const pill = cur ? (cur.day ? cur.when : cur.loud ? W('Things_TooLoud2') : W('Things_Safe')) : !v.total ? W('Things_NoListening2') : v.loud ? W('Things_TooLoud3', [fmt(v.loud)]) : W('Things_AllSafe');
    const ring = h('div', { class: 'p-ring', [MOVE]: '2', 'data-k': 'ring' }, svg, h('div', { class: 'p-ringin', 'aria-live': 'polite' }, h('div', { class: 'p-ringbig' }, bigText), h('div', { class: 'p-ringsm' }, small), h('div', { class: 'p-diff' }, pill)));
    const max = Math.max(1, ...v.rows.map((a) => a.m)), rows = h('div', { class: 'p-scroll' });
    v.rows.forEach((a, i) => { const on = v.sel === i;
      rows.appendChild(h('button', { type: 'button', class: 'p-row', 'aria-pressed': on ? 'true' : 'false', style: { display: roomy || P.all || i < 4 || on ? 'flex' : 'none' }, onClick: () => { P.sel = on ? -1 : i; T.changed(); } },
        h('span', { 'aria-hidden': 'true', style: { position: 'absolute', left: '0', top: '0', bottom: '0', minWidth: '72px', borderRadius: '36px', width: (a.m / max * 100) + '%', background: 'color-mix(in srgb, var(' + hueOf(a) + ') ' + (on ? 45 : 34) + '%, var(' + (on ? '--Text-Primary' : '--Bg-Elevated') + '))' } }),
        h('span', { 'aria-hidden': 'true', class: 'p-ico' }, T.icon(a.icon, 24)), h('span', { class: 'p-nm' }, h('b', {}, a.name), h('span', {}, a.when)), h('b', { style: { position: 'relative' } }, fmt(a.m) + (a.day ? '' : a.loud ? ' ' + W('Things_TooLoud') : ' ' + W('Things_Safe2')))));
    });
    const times = v.single ? (v.rows.length === 1 ? W('Things_Once') : W('Things_Times', [v.rows.length])) : W('Things_DayByDay');
    const fold = !roomy && v.rows.length > 4 ? h('button', { type: 'button', class: 'p-txt', onClick: () => { P.all = !P.all; T.changed(); } }, P.all ? W('Things_ShowFewer') : W('Things_ShowAll', [v.rows.length])) : null;
    const list = h('div', { class: 'p-list', [MOVE]: '2', 'data-k': 'list' }, h('div', { class: 'p-ch p-lh' }, h('div', { style: { display: 'flex', alignItems: 'center', gap: '10px', fontSize: '20px', fontWeight: '600' } }, T.icon('headphones', 24), W('Things_Listening') + ' ', h('span', { style: { color: 'var(--Text-Secondary)' } }, times))), rows, fold);
    main.appendChild(h('section', { class: 'p-hero', 'aria-label': W('Things_Listening'), [MOVE]: '1', 'data-k': 'hero' }, ring, list));
    // cards
    const lo = v.loudest, al = v.alert, pc = (n) => T.pic(n, 'p-pic');
    main.appendChild(card('p-c1', 'c1', W('Things_Loudest'), 'volume-2', '--Section-Sound', v.off ? notHere(pc('health-loudest')) : pc('health-loudest'), v.off ? h('div', { class: 'p-words' }, h('span', { class: 'p-mid' }, W('Things_NotOnThisPC'))) : words(lo.big, lo.mid, lo.sm)));
    const setHearing = async (x) => { try { const r = await T.change('hearing.set', x); Object.assign(S.rules.hearing, r); T.changed(); } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); } };
    const alertBody = v.off ? h('div', { class: 'p-words' }, h('span', { class: 'p-mid' }, W('Things_NotOnThisPC'))) : h('div', { class: 'p-words' }, h('div', { class: 'p-set' }, h('span', { class: 'p-big', 'aria-live': 'polite' }, al.on ? Math.round(al.db) + ' dB' : W('Things_Off')), T.stepper(() => setHearing({ threshold_db: clamp(al.db - 5, al.min, al.max) }), () => setHearing({ threshold_db: clamp(al.db + 5, al.min, al.max) }))), h('span', { class: 'p-mid' }, al.on ? W('Things_CountsAsTooLoud') : W('Things_NoAlerts')),
      h('div', { class: 'x-foot' }, h('span', { class: 'p-sm' }, al.parent ? W('Things_SetByAParent2') : al.on ? W('Things_AlertsYouAfter30mOfIt') : W('Things_TurnOnToProtectYourEars')), h('button', { type: 'button', class: 'x-more', 'aria-label': W('Things_MoreForLoudAlert'), onClick: () => T.frame().sheet(alertSheet) }, W('Things_More'))));
    const c2 = card('p-c2', 'c2', W('Things_LoudAlert'), 'bell', '--Section-Focus', v.off ? notHere(pc('health-loud-alert')) : pc('health-loud-alert'), alertBody, v.off ? null : T.sw(al.on, W('Things_LoudAlert'), () => setHearing({ alerts_enabled: !al.on })));
    c2.setAttribute('data-on', al.on || v.off ? 'true' : 'false'); main.appendChild(c2);
    main.appendChild(card('p-c3', 'c3', W('Things_ScreenBreaks'), 'coffee', '--Section-ScreenTime', pc('health-screen-breaks'), words(v.brk.big, v.brk.mid, v.brk.sm)));
    main.appendChild(card('p-c4', 'c4', W('Things_LongestStretch'), 'eye', '--Accent-Primary', pc('health-longest-stretch'), words(v.long.big, v.long.mid, v.long.sm)));
    // more
    const more = h('section', { class: 'p-more', 'aria-label': W('Things_More') }, h('button', { type: 'button', class: 'p-mh', onClick: () => { const e = g.document.querySelector('.p-mg'); if (e) e.scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth', block: 'start' }); } }, h('span', {}, W('Things_MoreAboutYourHealth')), (() => { const s = T.mark('M4 10l6 6l6 -6'); s.setAttribute('width', 20); s.setAttribute('height', 20); s.setAttribute('viewBox', '0 0 20 20'); s.firstChild.setAttribute('d', 'M4 7l6 6l6 -6'); return s; })()),
      h('div', { class: 'p-mg' },
        card('p-cm p-mc', 'm1', W('Things_Volume'), 'volume-2', '--Section-ScreenTime', pc('health-volume'), words(v.vol.big, v.vol.mid, v.vol.sm)),
        card('p-cm p-mc', 'm2', W('Things_SafeDays'), 'headphones', '--Section-Sound', v.off ? notHere(pc('health-safe-days')) : pc('health-safe-days'), v.off ? h('div', { class: 'p-words' }, h('span', { class: 'p-mid' }, W('Things_NotOnThisPC'))) : words(v.safeDays.big, v.safeDays.mid, v.safeDays.sm)),
        card('p-cm p-mc', 'm3', W('Things_AppJumping'), 'layout-grid', '--Section-Weekly', pc('health-app-jumping'), words(v.jump.big, v.jump.mid, v.jump.sm))));
    main.appendChild(more);
    return main;
  };
  const alertSheet = () => {
    const al = (S.rules && S.rules.hearing) || {}, kinds = [['auto', 'Let Pulse decide'], ['headphones', 'Things_Headphones2'], ['earphones', 'Earphones'], ['headsets', 'Headset'], ['speakers', 'Speakers']];
    return { title: W('Things_LoudAlert'), hue: '--Section-Focus', rows: [{ name: W('Things_WhatYouListenWith'), sub: W('Things_ItChangesWhatCountsAsToo'), seg: kinds.map(([id, n]) => ({ name: W(n), on: (al.device_kind_override || 'auto') === id, pick: async () => { try { const r = await T.change('hearing.set', { device_kind_override: id }); Object.assign(S.rules.hearing, r); T.changed(); } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); } } })) }] };
  };
  P.sig = () => { const v = view(); return JSON.stringify([v, P.sel, P.all, D.a, D.b, D.maxBack()]); };
  g.ThingsPages = g.ThingsPages || {};
  g.ThingsPages.health = { load: P.load, sig: P.sig, render: P.render, enter: () => { P.sel = -1; P.all = false; } };
})(window);
