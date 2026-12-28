// Help (design: help/HelpLive, help.md): questions on the left, the open answer on the right. Each answer has a picture, one line, three short
// points and one button that opens the right page. "Something is not working" saves the log files. Reads nothing from the door.
(function (g) {
  'use strict';
  const T = g.Things, S = T.S, W = T.W, h = T.h;
  const P = { at: 'time', in: false, sent: false };
  const MOVE = 'data-move';
  // id, short name, question, icon, colour, line, three points [icon, bold, text], button, page (or 'log' for the log files), picture
  const QS = [
    ['time', 'Things_ScreenTime2', 'Things_HowIsMyTimeCounted2', 'clock', '--Accent-Primary', 'Things_OnlyWhileYouUseThePC2', [['mouse-pointer-2', 'Things_YouAreActive2', 'Things_TheAppInFrontGetsThe2'], ['coffee', 'Things_YouWalkAway2', 'Things_After5MinutesWithNoMouse2'], ['film', 'Things_YouWatchOrListen2', 'Things_FullScreenAndSoundKeepIt2']], 'Things_SeeYourDay2', 'home', 'help-how-is-my-time-counted'],
    ['priv', 'Things_Privacy2', 'Things_WhatCanPulseSee2', 'shield-check', '--Section-Sound', 'Things_WhichAppIsOpenAndHow2', [['eye-off', 'Things_NeverYourScreen2', 'Things_NoPicturesNoWindowTitlesNothing2'], ['mic-off', 'Things_NeverYourVoice2', 'Things_ItMeasuresHowLoudNotWhat2'], ['hard-drive', 'Things_StaysOnThisPC2', 'Things_NoAccountAndNoCloud2']], 'Things_YourData', 'settings', 'help-what-can-pulse-see'],
    ['lim', 'Things_AppLimits', 'Things_HowDoILimitAnApp2', 'hourglass', '--Section-Weekly', 'Things_PickTheAppThenPickThe2', [['bell', 'Things_RemindMe', 'Things_YouGetAMessageWhenTime2'], ['circle-x', 'Things_CloseTheApp', 'Things_PulseClosesItAndItStays2'], ['plus', 'Things_NeedMore2', 'Things_Add5MinutesAtATime2']], 'Things_SetALimit2', 'controls', 'help-how-do-i-limit-an-app'],
    ['bed', 'Things_BedtimeAndFocus2', 'Things_WhatHappensAtBedtime2', 'moon', '--Accent-Primary', 'Things_TheScreenGlowsSoftlySoYou2', [['sunset', 'Things_SoftGlow', 'Things_ItStartsAtTheTimeYou2'], ['lock', 'Things_LockThePC2', 'Things_OnlyIfYouTurnThatOn2'], ['target', 'Things_Focus', 'Things_ATimerForWorkPulseHelps2']], 'Things_SetBedtime2', 'controls', 'help-what-happens-at-bedtime'],
    ['brk', 'Things_Breaks', 'Things_WhatIsAScreenBreak2', 'coffee', '--Section-ScreenTime', 'Things_Every20MinutesLookFarAway2', [['eye', 'Things_RestsYourEyes2', 'Things_LookAtSomethingAbout6Metres2'], ['alarm-clock', 'Things_BusyNow2', 'Things_YouCanSnoozeItUpTo2'], ['footprints', 'Things_AlreadyAway2', 'Things_After5MinutesAwayTheTimer2']], 'Things_ChangeBreaks2', 'controls', 'help-what-is-a-screen-break'],
    ['snd', 'Things_Hearing', 'Things_WhatIsTooLoud2', 'headphones', '--Section-Sound', 'Things_75DBOrMoreUnlessYou2', [['gauge', 'Things_ItIsAnEstimate2', 'Things_PulseWorksItOutFromYour2'], ['bell', 'Things_LoudAlert', 'Things_PulseTellsYouWhenItIs2'], ['volume-1', 'Things_WhatToDo2', 'Things_TurnItDownOrTakeA2']], 'Things_SeeYourSound2', 'health', 'help-what-is-too-loud'],
    ['fam', 'Things_FamilyMode', 'Things_CanMyChildChangeIt2', 'lock', '--Section-Weekly', 'Things_NotWithoutYourPIN2', [['user-round', 'Things_TheirOwnAccount2', 'Things_GiveYourChildAStandardAccount2'], ['key-round', 'Things_A6DigitPIN2', 'Things_YouNeedItToChangeLimits'], ['circle-help', 'Things_PinForgotTitle', 'Things_AnAdministratorOfThisPCCan2']], 'Things_SetAPIN2', 'settings', 'help-can-my-child-change-it'],
    ['bug', 'Things_ReportAProblem2', 'Things_SomethingIsNotWorking2', 'life-buoy', '--Section-Focus', 'Things_SaveASmallFileAndSend2', [['file-text', 'Things_WhatIsInIt2', 'Things_WhatPulseDidInTheLast2'], ['shield-check', 'Things_WhatIsNot2', 'Things_NoScreenTimeAndNoApp2'], ['send', 'Things_YouSendIt2', 'Things_PulseNeverSendsItByItself2']], 'Things_SaveTheFile', 'log', 'help-something-is-not-working']
  ];
  const drill = () => S.mode === 'small' || S.mode === 'narrow';
  P.load = async () => {};
  P.render = () => {
    const main = h('main', { class: 'p-main' }), dr = drill();
    main.appendChild(h('header', { class: 'p-head', [MOVE]: '1', 'data-k': 'head' }, h('img', { class: 'p-hlogo', src: 'logo.png', alt: '' }), h('button', { class: 'p-up', type: 'button', onClick: () => T.frame().go('settings') }, T.arrow(false), W('Things_Settings')), h('div', {}, h('h1', {}, W('Things_Help')), h('div', { class: 'p-sub' }, W('Things_ShortAnswersTapAQuestion'))), T.frame().themeButton()));
    if (!dr || !P.in) {
      const nav = h('nav', { class: 'p-hero p-menu', 'aria-label': W('Things_Questions'), [MOVE]: '1', 'data-k': 'menu' });
      QS.forEach(([id, name, q, ic, hue]) => { const on = !dr && P.at === id, d = h('span', { class: 'p-ico', 'aria-hidden': 'true' }, T.icon(ic, 24)); d.style.background = 'color-mix(in srgb, var(' + hue + ') ' + (on ? 60 : 30) + '%, var(--Bg-Card))';
        const go = T.arrow(true); go.setAttribute('class', 'p-go'); go.setAttribute('width', 20); go.setAttribute('height', 20);
        nav.appendChild(h('button', { type: 'button', class: 'p-row', 'aria-pressed': on ? 'true' : 'false', onClick: () => { P.at = id; P.in = true; T.changed(); const m = g.document.querySelector('.p-main'); if (m) m.scrollTop = 0; } }, d, h('span', { class: 'p-nm' }, h('b', {}, W(name)), h('span', {}, W(q))), go)); });
      main.appendChild(nav);
    }
    const q = QS.find((x) => x[0] === P.at);
    if (q && (!dr || P.in)) {
      const [, , title, , hue, line, pts, btn, to, pic] = q;
      main.appendChild(h('section', { class: 'p-pane', [MOVE]: '1', 'data-k': 'pane', 'aria-label': W(title), style: { '--hue': 'var(' + hue + ')', background: 'color-mix(in srgb, var(' + hue + ') 16%, var(--Bg-Card))' } },
        dr ? h('button', { class: 'p-back', type: 'button', onClick: () => { P.in = false; T.changed(); } }, T.arrow(false), W('Things_AllQuestions')) : null,
        h('div', { class: 'p-top' }, T.pic(pic, 'p-pic'), h('div', { class: 'p-tt' }, h('h2', {}, W(title)), h('p', {}, W(line)))),
        h('div', { class: 'p-lns' }, pts.map(([ic, b, t]) => h('div', { class: 'p-pt' }, h('span', { class: 'p-pi', 'aria-hidden': 'true' }, T.icon(ic, 24)), h('span', { class: 'p-lt' }, h('b', {}, W(b)), h('span', {}, W(t)))))),
        h('button', { class: 'p-soft p-goto', type: 'button', onClick: async () => { if (to !== 'log') { T.frame().go(to); return; } try { const r = await T.B.dataAction('logs_export', W('Things_SaveTheFile')); if (r && !r.cancelled) P.sent = true; } catch (e) { T.fail(e); } T.changed(); } }, to === 'log' && P.sent ? W('Things_SavedInDocuments') : W(btn))));
    }
    return main;
  };
  P.sig = () => JSON.stringify([P.at, P.in, P.sent]);
  g.ThingsPages = g.ThingsPages || {};
  g.ThingsPages.help = { load: P.load, sig: P.sig, render: P.render, enter: () => { P.in = false; } };
})(window);
