// The overlays of the main screen: the break overlay, the focus overlay and the wind-down cue.
//
// A plain script with no framework. The main page loads it and calls `PulseOverlays.mount({...})` once:
//   root     the element the overlays are added to (the body of the main page)
//   call     (method, params) -> Promise, the forwarder of the shell (`invoke('door',...)`); a refused call rejects
//   onEvent  (handler) -> void, registers a handler that gets (method, params) of every door event
//   t        (key,...args) -> text, the text of a key of texts/ in the language of the person
//   inFront  -> boolean, true while the Pulse window is open and in front (default: the document has the focus)
// It returns { open(target), refresh }. The page calls `open` with each click target that the shell hands over.
//
// The rules (spec/door.md E.5):
// - The break overlay shows only while a `break` alert is raised, the focus overlay only while a `focus` alert is raised.
//   A click on a toast that is no longer due opens the main screen and nothing more.
// - They show only over the Pulse window, and only while it is in front. When it is not, the toast is the notice.
// - The wind-down cue is a coloured edge, shown while a `winddown` alert is raised AND the rule `show_visual_cue` is on.
//   It never blocks anything.
// - The page computes no number: the countdown starts at `remaining_seconds` of `focus.current`.
(function () {
  'use strict';

  const SNOOZES = 3; // 2.x: snooze up to 3 times (rules-and-shell.md, break overlay).

  function el(tag, props, children) {
    const node = document.createElement(tag);
    Object.assign(node, props || {});
    (children || []).forEach((c) => node.appendChild(c));
    return node;
  }

  // The 2.x title of the focus toast starts with a warning sign; the designed overlay shows the words only.
  function plainTitle(text) {
    return text.replace(/^[^\p{L}\p{N}]+/u, '');
  }

  function mmss(total) {
    const s = Math.max(0, Math.floor(total));
    return Math.floor(s / 60) + ':' + String(s % 60).padStart(2, '0');
  }

  function mount(opts) {
    const root = opts.root || document.body;
    const t = opts.t;
    const call = opts.call;
    const inFront = opts.inFront || (() => document.hasFocus());
    const state = { breakAlert: null, focusAlert: null, windAlert: null, snoozesLeft: SNOOZES, rule: null, tick: null, keys: {} };

    const breakScrim = el('div', { className: 'pulse-overlay-scrim', id: 'overlay-break', hidden: true });
    const focusScrim = el('div', { className: 'pulse-overlay-scrim', id: 'overlay-focus', hidden: true });
    const cue = el('div', { className: 'pulse-cue', id: 'overlay-winddown', hidden: true });
    cue.setAttribute('aria-hidden', 'true');
    root.append(breakScrim, focusScrim, cue);

    function fail(what, e) {
      // The name of the call and of the error only: a log line never holds usage data (door section G).
      console.error('overlay: ' + what + ' failed: ' + ((e && (e.name || e.message)) || 'unknown'));
    }

    function dialog(scrim, title, children) {
      const box = el('div', { className: 'pulse-overlay-dialog' }, [el('h4', { textContent: title })].concat(children));
      box.setAttribute('role', 'dialog');
      box.setAttribute('aria-modal', 'true');
      scrim.replaceChildren(box);
      scrim.hidden = false;
      const first = box.querySelector('button.primary');
      if (first) first.focus();
      scrim.onkeydown = (ev) => { if (ev.key === 'Escape') hideAll(); };
    }

    function hideBreak() { breakScrim.hidden = true; breakScrim.replaceChildren(); }
    function hideFocus() {
      focusScrim.hidden = true;
      focusScrim.replaceChildren();
      if (state.tick) { clearInterval(state.tick); state.tick = null; }
    }
    function hideAll() { hideBreak(); hideFocus(); }

    async function breakRule() {
      const rules = await call('rules.get', {});
      return rules.break_reminder;
    }

    function showBreak() {
      const n = state.snoozesLeft;
      const dismiss = el('button', { className: 'btn primary', textContent: t('Shell_Dismiss') });
      const snooze = el('button', { className: 'btn', textContent: n > 0 ? t('Break_SnoozeLeft', n) : t('Break_NoSnoozesLeft'), disabled: n <= 0 });
      const off = el('button', { className: 'link', textContent: t('Shell_TurnOffReminders') });
      dismiss.dataset.action = 'dismiss';
      snooze.dataset.action = 'snooze';
      off.dataset.action = 'turn-off';
      dismiss.onclick = async () => {
        hideBreak();
        state.snoozesLeft = SNOOZES;
        try { await call('break.dismiss', {}); } catch (e) { fail('break.dismiss', e); }
      };
      snooze.onclick = async () => {
        hideBreak();
        try {
          const r = await call('break.snooze', {});
          state.snoozesLeft = r.snoozes_left;
        } catch (e) { fail('break.snooze', e); }
      };
      off.onclick = async () => {
        hideBreak();
        try {
          const rule = await breakRule();
          await call('break.set', { enabled: false, interval_minutes: rule.interval_minutes, sound: rule.sound });
        } catch (e) { fail('break.set', e); }
      };
      dialog(breakScrim, t('Shell_TimeBreak'), [
        el('p', { textContent: t('Break_FollowRule') }),
        el('div', { className: 'btns' }, [dismiss, snooze]),
        off,
      ]);
    }

    async function showFocus() {
      let remaining = 0;
      try {
        const cur = await call('focus.current', {});
        remaining = cur.session ? cur.session.remaining_seconds : 0;
      } catch (e) { fail('focus.current', e); }
      // The alert has the display name of the app only; the key comes from the front-app events seen so far, else from the
      // apps of today (`usage.today`).
      const appName = state.focusAlert && state.focusAlert.args ? state.focusAlert.args.app : null;
      let app = appName ? state.keys[appName] || null : null;
      if (appName && !app) {
        try {
          const today = await call('usage.today', {});
          const hit = today.top_apps.find((a) => a.name === appName);
          app = hit ? hit.app : null;
        } catch (e) { fail('usage.today', e); }
      }
      const count = el('div', { className: 'countdown num', textContent: mmss(remaining) });
      const back = el('button', { className: 'btn primary', textContent: t('Shell_BackWork') });
      const stay = el('button', { className: 'btn', textContent: t('Shell_ContinueAnyway') });
      back.dataset.action = 'back-to-work';
      stay.dataset.action = 'continue-anyway';
      back.onclick = async () => {
        hideFocus();
        if (!app) return;
        try { await call('focus.back_to_work', { app }); } catch (e) { fail('focus.back_to_work', e); }
      };
      stay.onclick = async () => {
        hideFocus();
        if (!app) return;
        try { await call('focus.allow_app', { app }); } catch (e) { fail('focus.allow_app', e); }
      };
      dialog(focusScrim, plainTitle(t('Notify_DistractingAppTitle')), [
        el('p', { textContent: t('Shell_AppMarkedAsEntertainmentStay') }),
        count,
        el('p', { className: 'muted', textContent: t('Shell_FocusTimeRemaining', '').replace(/^\s+/, '') }),
        el('div', { className: 'btns' }, [back, stay]),
      ]);
      const end = Date.now() + remaining * 1000;
      state.tick = setInterval(() => { count.textContent = mmss((end - Date.now()) / 1000); }, 1000);
    }

    async function showCue() {
      if (!state.windAlert) { cue.hidden = true; return; }
      try {
        if (!state.rule) state.rule = (await call('rules.get', {})).winddown;
      } catch (e) { fail('rules.get', e); return; }
      if (!state.rule.show_visual_cue) { cue.hidden = true; return; }
      cue.className = 'pulse-cue ' + state.rule.visual_style;
      // The designed look is for the opacity 0.3 of 2.x; a person cannot change it.
      cue.style.setProperty('opacity', String(Math.min(1, state.rule.visual_opacity / 0.3)));
      cue.hidden = false;
    }

    function raised(alert) {
      if (alert.kind === 'break') {
        state.breakAlert = alert;
        if (inFront()) showBreak();
      } else if (alert.kind === 'focus') {
        state.focusAlert = alert;
        if (inFront()) showFocus();
      } else if (alert.kind === 'winddown') {
        state.windAlert = alert;
        showCue();
      }
    }

    function cleared(id) {
      if (state.breakAlert && state.breakAlert.id === id) { state.breakAlert = null; hideBreak(); }
      if (state.focusAlert && state.focusAlert.id === id) { state.focusAlert = null; hideFocus(); }
      if (state.windAlert && state.windAlert.id === id) { state.windAlert = null; cue.hidden = true; }
    }

    // The alerts that are raised now: `alerts.recent` is newest first.
    async function current() {
      const found = { break: null, focus: null, winddown: null };
      const r = await call('alerts.recent', { limit: 50 });
      for (const a of r.alerts) {
        if (a.state === 'raised' && found[a.kind] === null) found[a.kind] = a;
      }
      return found;
    }

    async function refresh() {
      try {
        const now = await current();
        state.breakAlert = now.break;
        state.focusAlert = now.focus;
        state.windAlert = now.winddown;
        if (!now.break) hideBreak();
        if (!now.focus) hideFocus();
        await showCue();
        if (inFront()) {
          if (now.break && breakScrim.hidden) showBreak();
          if (now.focus && focusScrim.hidden) await showFocus();
        }
      } catch (e) { fail('alerts.recent', e); }
    }

    // A click target of the shell. Only the two overlay targets are for this file; the page handles the others.
    // The overlay opens only while its alert is still raised: a click on an old toast opens the main screen and no more.
    async function open(target) {
      if (target !== 'break_overlay' && target !== 'focus_overlay') return false;
      try {
        const now = await current();
        if (target === 'break_overlay' && now.break) { state.breakAlert = now.break; showBreak(); return true; }
        if (target === 'focus_overlay' && now.focus) { state.focusAlert = now.focus; await showFocus(); return true; }
      } catch (e) { fail('alerts.recent', e); }
      return false;
    }

    opts.onEvent((method, params) => {
      if (method === 'alert.raised') raised(params.alert);
      else if (method === 'alert.cleared') cleared(params.id);
      else if (method === 'front_app.changed') { if (params.app && params.name) state.keys[params.name] = params.app; }
      else if (method === 'rules.changed') { state.rule = null; showCue(); }
    });
    refresh();
    return { open, refresh };
  }

  window.PulseOverlays = { mount };
})();
