// Settings (design: settings/SettingsLive, settings.md): five sections (Look, General, Your data, Family mode, Your AI), each with a picture, one
// line and a few choices, and Help as a row of the list. Full screen and Window: list and open section side by side. Small window and Narrow:
// the list first, a tap opens one, "All settings" goes back. Sheets hold the parts with more to say. Every change is a door call.
(function (g) {
  'use strict';
  const T = g.Things, S = T.S, D = T.D, W = T.W, h = T.h;
  const P = { at: 'look', in: false, upd: null, users: null, pending: [], keepAt: 0, size: 0, sure: '', note: '', noAdmin: false, from: '', to: '', sureR: false, kid: '', pin: '', copied: false, logged: false, backed: false, helped: false };
  const MOVE = 'data-move';
  const KEEP = [[3, '3 months'], [6, '6 months'], [12, 'Things_1Year2'], [24, '2 years'], [0, 'Forever']];
  const MODES = [['download_and_ask', 'Ask me first', 'Gets the update, then asks'], ['automatic', 'By itself', 'Updates without asking'], ['manual', 'Only when I check', 'Never looks on its own']];
  const LANGS = [['English', 'en'], ['Deutsch', 'de'], ['Español', 'es'], ['Français', 'fr'], ['हिन्दी', 'hi'], ['Bahasa Indonesia', 'id'], ['Italiano', 'it'], ['日本語', 'ja'], ['한국어', 'ko'], ['Português', 'pt-BR'], ['Русский', 'ru'], ['Türkçe', 'tr'], ['简体中文', 'zh-Hans'], ['繁體中文', 'zh-Hant']];
  const STAYS = [[5, '5 min'], [10, '10 min'], [30, '30 min'], [0, 'Until I lock it']];
  const stampText = (st) => { if (!st) return ''; const d = new Date(st.utc_ms + st.offset_min * 60000); return d.toLocaleDateString(D.locale, { day: 'numeric', month: 'long', timeZone: 'UTC' }); };
  const st = () => S.settings || {}, fam = () => (S.status && S.status.family) || {};
  const light = () => !!fam().light, full = () => fam().light === false, linux = () => !!(S.status && S.status.data_folder && S.status.data_folder[0] === '/' && S.status.data_folder.indexOf('/Users/') !== 0) || (P.upd && P.upd.reason === 'system_updater');

  P.load = async () => {
    const c = T.call, q = T.quiet;
    const [settings, status, upd, users, pend, size] = await Promise.all([q(c('settings.get')), q(c('status.get')), q(c('update.status')), q(c('family.users')), q(c('confirm.pending')), T.B.dataSize ? q(T.B.dataSize()) : Promise.resolve(0)]);
    if (settings) { S.settings = settings; } if (status) S.status = status;
    P.upd = upd; P.users = users ? users.users : null; P.pending = pend ? pend.requests : []; P.size = size || 0;
    const m = KEEP.findIndex((k) => k[0] === st().retention_months); P.keepAt = m < 0 ? 2 : m;
    if (!P.from) { P.to = D.today || ''; P.from = P.to ? D.str(D.num(P.to) - 2) : ''; }
  };
  P.enter = () => { P.in = false; };

  // ---- changes ----
  const set = async (x) => {
    try { const r = await T.change('settings.set', x); S.settings = r || Object.assign({}, st(), x); if (x.theme) { S.theme = x.theme; T.applyTheme(); } T.changed(); }
    catch (e) { if (e && e.name === 'cancelled') return; if (e && e.name === 'not_allowed' && e.data && e.data.reason === 'admin_needed') { P.noAdmin = true; T.changed(); } else T.fail(e); }
  };
  const call = async (method, params) => { try { return await T.change(method, params); } catch (e) { if (!(e && e.name === 'cancelled')) { P.note = (e && e.message) || String(e); T.changed(); } return null; } };
  const dataAction = async (word, title, done) => {
    try { const r = await T.B.dataAction(word, title); if (r && !r.cancelled) { P.note = done; if (word === 'backup_create') { P.backed = true; } } }
    catch (e) { if (e && e.name === 'pin_required') { P.note = W('Things_TheParentSPINIsNeeded'); } else P.note = (e && e.message) || String(e); }
    T.changed();
  };

  // ---- the sheets ----
  const row = (name, sub, pick, on, end, red) => ({ name: W(name), sub: sub ? W(sub) : '', pick, on: !!on, end: end || '', red });
  const sheetFor = {
    update: () => ({ title: W('Things_Updates'), text: P.upd && P.upd.state === 'checking' ? W('Things_CheckingForANewVersion') : W('Things_YouHavePulse', [(P.upd && P.upd.current_version) || '3.0']), ok: W('Things_CheckNow'), go: async () => { const r = await T.quiet(T.call('update.check')); if (r) P.upd = r; T.changed(); }, rows: P.noAdmin ? null : MODES.map(([id, n, t]) => row(n, t, () => set({ update_mode: id }), st().update_mode === id, st().update_mode === id ? W('Things_On3') : '')), note: P.noAdmin ? W('Things_OnlyAnAdministratorCanChangeHow') : '' }),
    lang: () => ({ title: W('Things_Language'), rows: [row('Same as my PC', '', () => set({ language: '' }), !st().language)].concat(LANGS.map(([n, tag]) => row(n, '', () => set({ language: tag }), st().language === tag))) }),
    data: () => ({ title: W('Things_YourData'), text: W('Things_ItStaysOnThisPCYour'), note: P.note, rows: [
      row('Save a copy', 'Files that open in Excel', () => dataAction('export', W('Things_SaveACopy'), W('Things_Saved'))), ...(full() ? [] : [row('Restore a backup', 'Go back to an older copy', () => { P.note = ''; T.frame().sheet(sheetFor.restore); })]),
      row('Save a copy for Pulse 2', 'If you go back to the old Pulse', () => dataAction('export_pulse2', W('Things_SaveACopyForPulse2'), W('Things_SavedInYourPulse2Data'))), row('Delete some days', 'You choose which', () => { P.sureR = false; P.note = ''; T.frame().sheet(sheetFor.range); }),
      wipe('today', 'Delete today', 'Only today goes', 'data.forget_today', null, W('Things_TodayIsDeleted')), wipe('all', 'Delete everything', 'All your screen time goes', 'data.delete_all', null, W('Things_AllYourScreenTimeIsDeleted'))] }),
    restore: () => ({ title: W('Things_RestoreABackup'), text: W('Things_ThisReplacesAllTheTimeAnd'), note: P.note, ok: W('Things_ChooseABackupFile'), go: () => dataAction('backup_restore', W('Things_RestoreABackup'), W('Things_PulseWillAskOnceMoreBefore')) }),
    range: () => { const n = Math.round((D.num(P.to) - D.num(P.from))) + 1, nice = (d) => new Date(D.num(d) * 864e5).toLocaleDateString(D.locale, { day: 'numeric', month: 'long', timeZone: 'UTC' });
      return { title: W('Things_DeleteSomeDays'), hue: '--Section-ScreenTime', text: W('Things_TheTimeOfTheseDaysGoes'), rows: [{ name: W('Things_From'), day: P.from, min: D.earliestN !== null ? D.str(D.earliestN) : undefined, max: D.today, set: (v) => { P.from = v; P.sureR = false; } }, { name: W('Things_ToLabel'), day: P.to, max: D.today, set: (v) => { P.to = v; P.sureR = false; } }],
        note: !(n > 0) ? W('Things_TheFirstDayMustComeBefore') : P.sureR ? W('Things_ThisCanTBeUndone') : P.note, red: true, ready: n > 0, ok: n > 0 ? (P.sureR ? W('Things_YesDelete') : W('Things_Delete')) + (n === 1 ? nice(P.from) : W('Things_Days', [n])) : W('Things_Delete2'),
        go: async () => { if (!P.sureR) { P.sureR = true; P.note = ''; T.changed(); return; } const r = await call('data.delete_range', { from: P.from, to: P.to, confirmed: true }); P.sureR = false; if (r) P.note = n === 1 ? W('Things_DeletedOneDay', [nice(P.from)]) : W('Things_DeletedDays', [n]); T.changed(); } }; },
    kids: () => ({ title: W('Things_WhoIsItFor'), hue: '--Section-Weekly', text: W('Things_PickTheAccountYourChildUses'), note: P.note, rows: (P.users || []).map((u) => ({ name: u.name, sub: u.on ? W('Things_FamilyModeIsOn') : '', act: u.on ? W('Things_NewPIN') : W('Things_Choose'), go: () => { P.kid = u; P.pin = ''; P.note = ''; T.frame().sheet(sheetFor.pin); } })) }),
    pin: () => { const on = fam().on, easy = P.pin.length === 6 && isEasy(P.pin);
      return { title: on ? W('Things_ChooseANewPIN') : W('Things_APINFor', [P.kid ? P.kid.name : W('Things_YourChild')]), hue: '--Section-Weekly', text: on ? W('Things_YouNeedItToChangeLimits') : W('Things_AfterThisNeedsThePINTo', [P.kid ? P.kid.name : W('Things_YourChild')]), pin: true, pinValue: P.pin, setPin: (v) => { P.pin = v; P.note = ''; },
        ok: W('Things_TurnOn'), ready: P.pin.length === 6 && !easy, note: easy ? W('Things_ThatPINIsTooEasyTo') : P.note, go: async () => { const p = { on: true, pin: P.pin }; if (P.kid && !on) p.user = P.kid.user; const r = await call('family.set', p); if (r !== null) { await P.load(); T.frame().closeSheet(); } } }; },
    ai: () => ({ title: W('Things_ConnectYourAI'), text: W('Things_AddThisCommandToYourAI'), code: 'pulse mcp', ok: P.copied ? W('Things_Copied') : W('Things_CopyTheCommand'), go: () => { try { g.navigator.clipboard.writeText('pulse mcp').catch(() => {}); } catch (e) { /* the command stays on the page */ } P.copied = true; T.changed(); } }),
    aioff: () => ({ title: W('Things_DisconnectYourAI'), text: W('Things_TakePulseOutOfTheList') }),
    linux: () => ({ title: W('Things_RemovePulseOnLinux'), hue: '--Section-ScreenTime', text: W('Things_RemovePulseTheWayYouInstalled'), code: (S.status && S.status.data_folder) || '', note: P.note, rows: [{ name: W('Things_DataFolder'), sub: W('Things_YourTimeLimitsAndSettings'), act: W('Things_Open2'), go: () => { T.B.openFolder('data'); P.note = W('Things_TheFolderIsOpen'); T.changed(); } }] })
  };
  const wipe = (id, name, sub, method, params, done) => ({ name: P.sure === id ? W('Things_TapAgainToDelete') : W(name), sub: P.sure === id ? W('Things_ThisCannotBeUndone') : W(sub), pick: async () => { if (P.sure !== id) { P.sure = id; P.note = ''; return; } P.sure = ''; const r = await call(method, params || {}); if (r) P.note = done; }, on: false, end: '', red: true });
  // The door refuses these: one digit, a straight run, 121212, 123123, 112233.
  const isEasy = (p) => { const run = (a, k) => a.every((x, i) => !i || (x - a[i - 1] + 10) % 10 === k), n = [...p].map(Number), pairs = [n[0], n[2], n[4]]; return /^(\d)\1{5}$|^(\d\d)\2\2$|^(\d{3})\3$/.test(p) || run(n, 1) || run(n, 9) || (/^(\d)\1(\d)\2(\d)\3$/.test(p) && (run(pairs, 1) || run(pairs, 9))); };
  const open = (id) => () => { P.note = ''; P.sure = ''; T.frame().sheet(sheetFor[id]); };

  // ---- drawing ----
  const lines = (...x) => h('div', { class: 'p-lns' }, x);
  const ln = (name, sub, ctl) => h('div', { class: 'p-ln' }, h('span', { class: 'p-lt' }, h('b', {}, name), sub ? h('span', {}, sub) : null), ctl || null);
  const soft = (text, fn, extra) => h('button', { class: 'p-soft', type: 'button', onClick: fn }, text);
  const pane = (id, title, hue, line, pic, body) => h('section', { class: 'p-pane', [MOVE]: '1', 'data-k': 'pane', 'aria-label': title, style: { '--hue': 'var(' + hue + ')', background: 'color-mix(in srgb, var(' + hue + ') 16%, var(--Bg-Card))' } },
    drill() ? h('button', { class: 'p-back', type: 'button', onClick: () => { P.in = false; T.changed(); } }, T.arrow(false), W('Things_AllSettings')) : null,
    h('div', { class: 'p-top' }, pic, h('div', { class: 'p-tt' }, h('h2', {}, title), h('p', { 'aria-live': 'polite' }, line))), body);
  const drill = () => S.mode === 'small' || S.mode === 'narrow';
  const th3 = (label, items) => h('div', { class: 'p-sg' }, h('b', {}, label), h('div', { class: 'p-th3', role: 'group', 'aria-label': label }, items));
  const THEMES = [['light', 'Things_Light', 'sun'], ['dark', 'Things_Dark', 'moon'], ['auto', 'Things_System', 'monitor']];

  P.render = () => {
    const main = h('main', { class: 'p-main' }), dr = drill();
    main.appendChild(h('header', { class: 'p-head', [MOVE]: '1', 'data-k': 'head' }, h('img', { class: 'p-hlogo', src: 'logo.png', alt: '' }), h('div', {}, h('h1', {}, W('Things_Settings')), h('div', { class: 'p-sub' }, W('Things_ChangesSaveByThemselves'))), T.frame().themeButton()));
    const f = fam(), gen = st(), upd = P.upd || {}, lin = linux(), lt = light(), sysUpd = upd.reason === 'store', news = lin && upd.state === 'available';
    const ready = upd.state === 'ready', failed = upd.state === 'failed';
    const groups = [['look', 'Things_Look', 'Things_DarkOrLightStyle2', 'palette', '--Accent-Primary'], ['gen', 'Things_General', ready ? 'Things_AnUpdateIsReady2' : 'Things_StartingLanguageUpdates2', 'power', '--Section-Focus'], ['data', 'Things_YourData', 'Things_KeepBackUpDelete2', 'database', '--Section-ScreenTime'], ['fam', 'Things_FamilyMode', 'Things_LockPulseWithAPIN2', 'lock', '--Section-Weekly'], ['ai', 'Things_YourAI', 'Things_ConnectAnAssistant2', 'sparkles', '--Accent-Primary']];
    if (!dr || !P.in) {
      const nav = h('nav', { class: 'p-hero p-menu', 'aria-label': W('Things_Settings'), [MOVE]: '1', 'data-k': 'menu' });
      groups.forEach(([id, name, sub, ic, hue]) => { const on = !dr && P.at === id, d = h('span', { class: 'p-ico', 'aria-hidden': 'true' }, T.icon(ic, 24)); d.style.background = 'color-mix(in srgb, var(' + hue + ') ' + (on ? 60 : 30) + '%, var(--Bg-Card))';
        const go = T.arrow(true); go.setAttribute('class', 'p-go'); go.setAttribute('width', 20); go.setAttribute('height', 20);
        nav.appendChild(h('button', { type: 'button', class: 'p-row', 'aria-pressed': on ? 'true' : 'false', onClick: () => { P.at = id; P.in = true; T.changed(); const m = g.document.querySelector('.p-main'); if (m) m.scrollTop = 0; } }, d, h('span', { class: 'p-nm' }, h('b', {}, W(name)), h('span', {}, W(sub))), go)); });
      const hd = h('span', { class: 'p-ico', 'aria-hidden': 'true' }, T.icon('circle-help', 24)); hd.style.background = 'color-mix(in srgb, var(--Section-Sound) 30%, var(--Bg-Card))';
      const go2 = T.arrow(true); go2.setAttribute('class', 'p-go'); go2.setAttribute('width', 20); go2.setAttribute('height', 20);
      nav.appendChild(h('button', { type: 'button', class: 'p-row p-hrow', onClick: () => T.frame().go('help') }, hd, h('span', { class: 'p-nm' }, h('b', {}, W('Things_Help')), h('span', {}, W('Things_ShortAnswers'))), go2));
      main.appendChild(nav);
    }
    const show = (id) => (!dr ? P.at === id : P.in && P.at === id), pic = (n) => T.pic(n, 'p-pic');
    if (show('look')) main.appendChild(pane('look', W('Things_Look'), '--Accent-Primary', S.theme === 'auto' ? W('Things_SameColoursAsYourPC') : S.theme === 'dark' ? W('Things_DarkColours') : W('Things_LightColours'), h('div', { class: 'p-look' }, pic('settings-look')),
      lines(th3(W('Things_Colours'), THEMES.map(([id, name, ic]) => h('button', { type: 'button', 'aria-pressed': S.theme === id ? 'true' : 'false', onClick: () => set({ theme: id }) }, T.icon(ic, 20), W(name)))))));
    if (show('gen')) main.appendChild(pane('gen', W('Things_General'), '--Section-Focus', gen.launch_at_startup ? W('Things_PulseStartsWithYourPC') : W('Things_YouOpenPulseYourself'), pic('settings-general'), lines(
      ln(W('Things_StartWithMyPC'), W('Things_PulseOpensByItself'), T.sw(!!gen.launch_at_startup, W('Things_StartWithMyPC'), () => set({ launch_at_startup: !gen.launch_at_startup }))),
      ln(W('Things_StayInTheTray'), W('Things_WhenYouCloseTheWindow'), T.sw(!!gen.close_to_tray, W('Things_StayInTheTray'), () => set({ close_to_tray: !gen.close_to_tray }))),
      ln(W('Things_Language'), !gen.language ? W('Things_SameAsYourPC') : (LANGS.find((x) => x[1] === gen.language) || [gen.language])[0], soft(W('Things_Change'), open('lang'))),
      ln(W('Things_Updates'), sysUpd ? W('Things_YourSystemUpdatesPulse') : news ? W('Settings_UpdateAvailableStatus', [upd.available_version]) : lin && !failed ? W('Things_UpToDate') : ready ? W('Things_PulseIsReady', [upd.available_version]) : failed ? (upd.message || W('Things_TheLastUpdateDidNotWork')) : W('Things_UpToDate') + ' ' + W({ download_and_ask: 'Things_AsksBeforeItUpdates2', automatic: 'Updates by itself', manual: 'Only when you check' }[gen.update_mode] || 'Things_AsksBeforeItUpdates2'),
        sysUpd ? null : news ? h('button', { class: 'p-pill', type: 'button', onClick: () => T.B.openLink('releases') }, W('Dash_LinkGo')) /* Linux: the packages are files on the release page */ : ready ? h('button', { class: 'p-pill', type: 'button', onClick: async () => { await call('update.install'); } }, W('Things_RestartNow')) : failed ? h('button', { class: 'p-pill', type: 'button', onClick: async () => { const r = await T.quiet(T.call('update.check')); if (r) { P.upd = r; T.changed(); } } }, W('Things_TryAgain')) : soft(W('Things_Change'), open('update'))),
      lt ? ln(W('Things_YouHaveTheLightVersion'), W('Things_AnyoneWhoUsesThisPCCan'), soft(W('Things_SeeMore'), () => { if (upd.reason === 'store') T.B.openLink('download'); /* the Store build: the full version is a download (it may not run an installer); other builds: Pulse's own window (P10) */ })) : null,
      ln(W('Things_LogFiles'), P.logged ? W('Things_SavedJustNow') : W('Things_ForWhenYouReportAProblem'), soft(P.logged ? W('Things_Saved2') : W('Things_Save'), async () => { try { const r = await T.B.dataAction('logs_export', W('Things_SaveLogFiles')); if (r && !r.cancelled) P.logged = true; } catch (e) { P.note = (e && e.message) || ''; } T.changed(); })))));
    if (show('data')) { const k = KEEP[P.keepAt], webOK = T.capState('websites') !== 'no' && !lin;
      main.appendChild(pane('data', W('Things_YourData'), '--Section-ScreenTime', k[0] ? W('Things_KeptForOnlyOnThisPC', [W(k[1])]) : W('Things_KeptForeverOnlyOnThisPC'), pic('settings-your-data'), lines(
        ln(W('Things_KeepMyTimeFor'), W(k[1]) + (P.noAdmin ? '. ' + W('Things_OnlyAnAdministratorCanChangeIt') : ''), P.noAdmin ? null : T.stepper(() => set({ retention_months: KEEP[Math.max(0, P.keepAt - 1)][0] }), () => set({ retention_months: KEEP[Math.min(4, P.keepAt + 1)][0] }))),
        ln(W('Things_CountWebsitesToo'), webOK ? W('Things_WindowsOnly') : W('Things_NotOnThisPC'), webOK ? T.sw(!!gen.website_tracking, W('Things_CountWebsitesToo'), () => set({ website_tracking: !gen.website_tracking })) : null),
        full() ? null : ln(W('Things_Backup'), gen.last_backup ? W('Things_LastOne', [stampText(gen.last_backup)]) : P.backed ? W('Things_SavedJustNow') : W('Things_NoBackupYet'), soft(W('Things_BackUp'), () => dataAction('backup_create', W('Things_BackUp'), W('Things_Saved')))),
        ln(W('Things_CopyRestoreOrDelete'), W('Things_EverythingElseAboutYourData'), soft(W('Things_Open2'), open('data'))),
        lin ? ln(W('Things_RemovingPulse'), W('Things_OnLinuxYourDataStaysOn'), soft(W('Things_Open2'), open('linux'))) : null))); }
    if (show('fam')) { const on = !!f.on, kids = P.users || [], kidOn = kids.find((u) => u.on);
      main.appendChild(pane('fam', W('Things_FamilyMode'), '--Section-Weekly', on ? W('Things_OnChangesNeedThePINOf') : kidOn ? W('Things_OnFor', [kidOn.name]) : W('Things_OffTurnItOnForA'), pic('settings-family-mode'), lines(
        !on && !lt ? ln(kidOn ? kidOn.name : W('Things_YourChild2'), kidOn ? W('Things_FamilyModeIsOn') : W('Things_PickTheirAccountThenChooseA'), soft(kidOn ? W('Things_Change') : W('Things_SetUp'), open('kids'))) : null,
        !on && lt ? ln(W('Things_ItNeedsTheFullVersion'), W('Things_InTheLightVersionAChild'), null) : null,
        f.child_is_admin ? ln(W('Things_AnAdministratorCanTBeThe'), W('Things_MakeAStandardAccountForYour'), null) : null,
        on ? ln(W('Things_PIN'), W('Things_6Digits'), soft(W('Things_Change'), () => { P.kid = null; P.pin = ''; P.note = ''; T.frame().sheet(sheetFor.pin); })) : null,
        on ? th3(W('Things_AfterThePINStayUnlockedFor'), STAYS.map(([v, n]) => h('button', { type: 'button', 'aria-pressed': (f.unlock_minutes === undefined ? 10 : f.unlock_minutes) === v ? 'true' : 'false', onClick: async () => { const r = await call('family.set', { on: true, unlock_minutes: v }); if (r !== null) { await P.load(); T.changed(); } } }, W(n)))) : null,
        on ? ln(W('Things_TurnOffFamilyMode'), W('Things_YourLimitsStayAsTheyAre'), soft(W('Things_TurnOff'), async () => { const r = await call('family.set', { on: false }); if (r !== null) { await P.load(); T.changed(); } })) : null))); }
    if (show('ai')) { const pend = P.pending[0], used = gen.ai_last_used, connected = !!used;
      const usedText = !connected ? '' : Math.floor((used.utc_ms + used.offset_min * 60000) / 864e5) === D.todayN ? W('Things_UsedTodayAt', [T.clockOf(used)]) : W('Things_UsedOn', [stampText(used)]);
      main.appendChild(pane('ai', W('Things_YourAI'), '--Accent-Primary', W('Things_ItCanReadYourTimeAnd'), pic('settings-your-ai'), lines(
        connected ? ln(W('Things_Connected'), usedText, soft(W('Things_Disconnect'), open('aioff'))) : ln(W('Things_Connection'), W('Things_NotConnected'), soft(W('Things_Connect'), () => { P.copied = false; open('ai')(); })),
        pend ? ln(W('Things_ItAsks', [pend.summary]), W('Things_NothingChangesUntilYouSayYes'), h('span', { class: 'x-two' }, soft(W('Things_Allow'), async () => { await call('confirm.answer', { confirm_id: pend.confirm_id, answer: 'yes', input: 'click' }); await P.load(); T.changed(); }), soft(W('Things_DonTAllow'), async () => { await call('confirm.answer', { confirm_id: pend.confirm_id, answer: 'no', input: 'click' }); await P.load(); T.changed(); }))) : null))); }
    return main;
  };
  P.sig = () => JSON.stringify([P.at, P.in, S.settings, S.status && S.status.family, S.status && S.status.data_folder, P.upd, P.users, P.pending, P.keepAt, P.noAdmin, P.logged, P.backed, S.theme, S.caps]);
  g.ThingsPages = g.ThingsPages || {};
  g.ThingsPages.settings = { load: P.load, sig: P.sig, render: P.render, enter: P.enter };
})(window);
