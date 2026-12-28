// First start (design: first-start/StartLive, first-start.md): a page with no menu. Welcome in three steps (hello, what Pulse sees and never sees,
// the daily goal); copying the data of Pulse 2 (a jar that fills with the real progress of import.state); what came over; and the questions about
// the old data. It is drawn instead of the pages when the door says the first start is not finished (settings.first_run_completed false) or an
// import runs or has a result that the person did not close yet (import_notice_closed false).
(function (g) {
  'use strict';
  const T = g.Things, S = T.S, W = T.W, h = T.h, fmt = T.fmtMin;
  const P = { imp: null, step: 0, goal: 360, ask: '', deleted: false, busy: false };
  const MOVE = 'data-move';
  P.load = async () => {
    const [settings, imp] = await Promise.all([T.quiet(T.call('settings.get')), T.quiet(T.call('import.state'))]);
    if (settings) S.settings = settings; P.imp = imp;
  };
  // The moment: 0 to 2 welcome, 3 copying, 4 copied, 5 copied with a folder skipped, 6 could not copy, 7 delete the old data?, 8 Pulse 2 is open.
  const moment = () => {
    const st = S.settings, imp = P.imp;
    if (!st) return null;
    if (P.ask === 'delete') return 7; if (P.ask === 'open') return 8;
    if (imp && imp.state === 'running') return 3;
    if (imp && imp.state === 'failed' && !st.import_notice_closed) return 6;
    if (imp && imp.state === 'done' && !st.import_notice_closed) return imp.skipped && imp.skipped.length ? 5 : 4;
    if (st.first_run_completed === false) return P.step;
    return null;
  };
  P.active = () => moment() !== null;
  const finish = async (second) => { try { const x = { import_notice_closed: true }; if (S.settings && S.settings.first_run_completed === false) x.first_run_completed = true; const r = await T.change('settings.set', x); S.settings = r || Object.assign({}, S.settings, x); P.step = 0; P.ask = ''; if (second) await second(); T.frame().go('home'); } catch (e) { if (!(e && e.name === 'cancelled')) T.fail(e); } };
  const openPulse = async () => { try { if (S.settings.first_run_completed === false && P.step === 2) await T.change('goal.set', { minutes: P.goal }); } catch (e) { if (!(e && e.name === 'cancelled')) { T.fail(e); return; } } finish(); };
  const tryDelete = async () => { try { await T.change('data.delete_pulse_2', {}); P.deleted = true; P.ask = ''; T.changed(); } catch (e) { if (e && e.name === 'cancelled') return; if (e && e.data && e.data.reason === 'pulse2_running') { P.ask = 'open'; T.changed(); } else T.fail(e); } };
  P.render = () => {
    const m = moment(), main = h('main', { class: 'p-main' });
    if (m === null) return main;
    const set = (x) => () => { Object.assign(P, x); T.changed(); }, main2 = (name, f) => ({ name, go: f, cls: 'p-pill' }), soft = (name, f) => ({ name, go: f, cls: 'f-soft' });
    const prog = P.imp && P.imp.progress && P.imp.progress.total_rows ? Math.min(100, Math.floor(P.imp.progress.done_rows / P.imp.progress.total_rows * 100)) : 0;
    const A = '--Accent-Primary', Sd = '--Section-Sound', Wk = '--Section-Weekly', Ts = '--Section-ScreenTime', R = '--Status-Danger';
    const delBtn = P.deleted ? [] : [soft(W('Things_DeleteOldData'), set({ ask: 'delete' }))];
    const X = [
      { hue: A, pic: 'pv', title: 'Things_WelcomeToPulse2', text: 'Things_SeeWhereYourTimeGoesChange2', btns: [main2(W('Things_GetStarted'), set({ step: 1 }))], dots: W('Things_StepOf3', [1]) },
      { hue: Sd, pic: 'shield', title: 'It all stays on this PC', text: 'Things_NoAccountAndNoCloud2', points: [['app-window', 'Pulse counts', 'Which app is open, and for how long.'], ['headphones', 'Pulse measures', 'How loud it is. Never what you hear or say.'], ['eye-off', 'Pulse never sees', 'Your screen, or anything you type.']], btns: [main2(W('Things_Next'), set({ step: 2 })), soft(W('Things_Back'), set({ step: 0 }))], dots: W('Things_StepOf3', [2]) },
      { hue: Wk, pic: 'glass', title: 'How much screen time feels right?', text: 'Pulse tells you when you pass it. You can change it or turn it off any time.', goal: true, btns: [soft(W('Things_Back'), set({ step: 1 }))], link: W('Things_OpenPulse'), dots: W('Things_StepOf3', [3]) },
      { hue: Ts, pic: 'jar', title: 'Things_BringingYourOldTimeOver2', text: 'Things_EverythingFromPulse2ComesWith2', count: prog + '%', btns: [] },
      { hue: Ts, pic: 'tick', title: 'Things_AllYourTimeIsHere2', text: 'Things_YourDaysLimitsAndSettingsCame2', btns: delBtn, link: W('Things_OpenPulse') },
      { hue: Ts, pic: 'parcel', title: 'Things_AlmostEverythingCameOver2', text: 'Things_PulseCouldNotReadOne', args: [P.imp && P.imp.skipped && P.imp.skipped[0] ? String(P.imp.skipped[0]).split(/[\\/]/).pop() : '-'], btns: [], link: W('Things_OpenPulse') },
      { hue: R, pic: 'full', title: 'Things_PulseCouldNotReadYourOld2', text: 'Things_TheOldFilesWereNotChanged2', btns: [], link: W('Things_OpenPulse') },
      { hue: Wk, pic: 'bin', title: 'Delete the old Pulse 2 data?', text: 'It is already copied. Deleting the old files can\u2019t be undone.', btns: [main2(W('Things_KeepIt'), set({ ask: '' })), { name: W('Things_DeleteIt'), go: tryDelete, cls: 'f-red' }] },
      { hue: Wk, pic: 'parcel', title: 'Close Pulse 2 first', text: 'It is still open, so its old files can\u2019t be deleted yet.', btns: [main2(W('Things_TryAgain'), tryDelete), soft(W('Things_KeepIt'), set({ ask: '' }))] }
    ][m];
    const pic = T.pic('start-' + X.pic); if (X.pic === 'jar') { const f = pic.querySelector('[data-role=fill]'); if (f) { f.style.transform = 'translateY(' + (110 - prog * 1.02).toFixed(1) + 'px)'; f.style.transition = 'transform .1s linear'; } }
    const pts = X.points ? h('div', { class: 'f-pts' }, X.points.map(([ic, b, t]) => h('div', { class: 'p-pt' }, h('span', { class: 'p-pi', 'aria-hidden': 'true' }, T.icon(ic, 24)), h('span', { class: 'p-lt' }, h('b', {}, W(b)), h('span', {}, W(t)))))) : null;
    const goal = X.goal ? h('div', { class: 'f-goal' }, h('b', {}, fmt(P.goal)), h('span', {}, W('Things_ADay')), T.stepper(() => { P.goal = Math.max(30, P.goal - 30); T.changed(); }, () => { P.goal = Math.min(1440, P.goal + 30); T.changed(); })) : null;
    const count = X.count ? h('div', { class: 'f-goal', role: 'progressbar', 'aria-label': W('Things_Copied'), 'aria-valuenow': String(prog) }, h('b', {}, X.count), h('span', {}, W('Things_Copied2'))) : null;
    main.appendChild(h('section', { class: 'f-box', [MOVE]: '1', 'data-k': 'box', 'aria-label': W(X.title), style: { '--hue': 'var(' + X.hue + ')' } }, h('div', { class: 'f-art' }, pic),
      h('div', { class: 'f-in' }, h('div', { class: 'f-logo' }, h('img', { src: 'logo.png', alt: '' }), 'Pulse'), h('div', { class: 'f-tx', 'aria-live': 'polite' }, h('h1', {}, W(X.title)), h('p', {}, W(X.text, X.args))), pts, goal, count,
        h('div', { class: 'f-btns' }, X.btns.map((b) => h('button', { type: 'button', class: b.cls, onClick: b.go }, b.name)), X.link ? h('button', { type: 'button', class: 'p-pill', onClick: openPulse }, X.link) : null), X.dots ? h('div', { class: 'f-dots' }, X.dots) : null)));
    return main;
  };
  P.sig = () => JSON.stringify([moment(), P.imp, P.goal, P.deleted, S.settings && S.settings.first_run_completed]);
  g.ThingsPages = g.ThingsPages || {};
  g.ThingsPages.start = { load: P.load, sig: P.sig, render: P.render, active: P.active, enter: () => {} };
})(window);
