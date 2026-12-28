//! All the engines in one value, for the service.
//!
//! The service gives each event and each wake to [`Engines`] with the moment and a view of the usage. Every call
//! answers with an [`EngineOut`]: the alert events of the door, the commands for the helper, the rows and values for
//! the store, and ONE next wake for the service's one timer. After every call all engines look at the state
//! again, because a change in one place (the app in front, the user idle, a lock) can move the due moment of
//! another. An engine asks for a wake only for a real due moment; with nothing due, the answer holds no wake.

use super::alerts::{AlertBook, AlertEvent, HelperAlert, IdSource};
use super::breaks::{self, Breaks};
use super::focus::{self, Focus, FocusDone, FocusSnapshot};
use super::goal::{self, Goal};
use super::limits::Limits;
use super::sound::Sound;
use super::winddown::{self, WindDown};
use super::{earliest, wake_at_utc, AlertDraft, AlertOp, Cmd, CmdSource, Ctx, Out, RowCall, Save, SoundCue, RulesError};
use pulse_sys::{FrontApp, SessionKind, SysEvent, SysEventKind, Timed};
use pulse_types::change::*;
use pulse_types::helper::{CommandOutcome, DoClearAlert, DoMinimizeApp};
use pulse_types::model::*;
use std::collections::HashMap;

/// The idle threshold that the break rule needs, in seconds (`IdleThresholdMinutes` 5; the same as the one of
/// screen time and app time, so the service registers one).
pub const IDLE_THRESHOLD_S: u32 = 300;

/// A command for the helper, with its command id.
#[derive(Debug, Clone, PartialEq)]
pub enum HelperCmd {
    /// `do.show_alert`. The service adds the words of the title and the body (the keys and `args` are in `alert`).
    ShowAlert { command_id: u64, alert: Alert, sound: bool },
    /// `do.clear_alert`.
    ClearAlert(DoClearAlert),
    /// `do.minimize_app`.
    MinimizeApp(DoMinimizeApp),
}

/// What the engines say for one call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EngineOut {
    pub alert_events: Vec<AlertEvent>,
    pub helper: Vec<HelperCmd>,
    pub rows: Vec<RowCall>,
    pub saves: Vec<Save>,
    pub sounds: Vec<SoundCue>,
    /// The next monotonic moment at which the service must call `on_wake`, or None.
    pub next_wake_mono_ms: Option<u64>,
    /// The apps that must stay closed now. None in the light version: nothing is held.
    pub hold: Option<Vec<super::keeper::Held>>,
    /// The bedtime window is open now. The service acts on a change: lock (full) or grey (light).
    pub bedtime_active: Option<bool>,
    /// The bedtime lock switch (`rule.winddown.lock`): off for a bedtime that came from 2.x. The service acts only when it is on.
    pub bedtime_lock: bool,
}

pub struct Engines {
    pub goal: Goal,
    pub limits: Limits,
    pub breaks: Breaks,
    pub winddown: WindDown,
    pub focus: Focus,
    pub sound: Sound,
    pub book: AlertBook,
    ids: Box<dyn IdSource>,
    next_command: u64,
    minimize: HashMap<u64, (CmdSource, AppKey)>,
    close_limits: bool,
}

impl Engines {
    /// Full version: a reached Block limit holds the app closed ([`EngineOut::hold`]) in place of a minimize.
    /// Set it before a call; the service sets it from the run mode.
    pub fn set_close_limits(&mut self, on: bool) {
        self.close_limits = on;
        self.limits.close = on;
    }

    /// Build the engines from the saved rules. `last_goal_reminder_ms` is the saved `device.goal.last_reminder_ms`.
    pub fn new(
        rules: &Rules,
        last_goal_reminder_ms: Option<i64>,
        categories: Vec<(AppKey, Category)>,
        ids: Box<dyn IdSource>,
        ctx: &Ctx,
    ) -> Engines {
        let limits = Limits::new(rules.limits.clone());
        Engines {
            goal: Goal::new(rules.goal.clone(), last_goal_reminder_ms),
            limits,
            breaks: Breaks::new(rules.break_reminder.clone(), ctx),
            winddown: WindDown::new(rules.winddown.clone()),
            focus: Focus::new(rules.focus.clone(), categories),
            sound: Sound::new(rules.hearing.clone()),
            book: AlertBook::new(),
            ids,
            next_command: 1,
            minimize: HashMap::new(),
            close_limits: false,
        }
    }

    /// The defaults of 2.x for every rule.
    pub fn default_rules() -> Rules {
        Rules {
            goal: goal::default_rule(),
            limits: Vec::new(),
            break_reminder: breaks::default_rule(),
            winddown: winddown::default_rule(),
            focus: focus::default_settings(),
            hearing: super::sound::default_settings(),
        }
    }

    /// The idle thresholds that the rules need, in seconds.
    pub fn idle_thresholds(&self) -> &'static [u32] {
        &[IDLE_THRESHOLD_S]
    }

    /// A sound session exists now (the passive-use rule of screen time, `SoundExposureMgr.CurrentSession != null`).
    pub fn sound_session_exists(&self) -> bool {
        self.sound.has_session()
    }

    /// Where a click on an alert of this kind goes now (`NotificationRouting.Resolve`).
    pub fn click_target(&self, kind: AlertKind) -> ClickTarget {
        let action = super::alerts::info(kind).map(|k| k.action);
        super::alerts::resolve_click(action, self.breaks.is_pending(), self.focus.distraction_active())
    }

    /// `rules.get`.
    pub fn rules_get(&self, ctx: &Ctx) -> Rules {
        let mut limits = self.limits.all();
        for l in &mut limits {
            l.used_seconds_today = (self.limits.used_ms(&l.app, ctx) / 1000) as u32;
        }
        Rules {
            goal: self.goal.rule().clone(),
            limits,
            break_reminder: self.breaks.rule().clone(),
            winddown: self.winddown.rule().clone(),
            focus: self.focus.settings().clone(),
            hearing: self.sound.settings().clone(),
        }
    }

    // ---- start, events, wakes -------------------------------------------------------------------------------

    /// The service starts.
    pub fn start(&mut self, ctx: &Ctx) -> EngineOut {
        let mut acc = Out::default();
        acc.merge(self.breaks.start(ctx));
        acc.merge(self.winddown.start(ctx));
        self.sound.start(ctx);
        self.finish(ctx, acc)
    }

    /// The service stops: a focus session and a sound session end.
    pub fn stop(&mut self, ctx: &Ctx) -> EngineOut {
        let mut acc = Out::default();
        if self.focus.is_in_focus_mode() {
            if let Ok((_, o)) = self.focus.stop(ctx) {
                acc.merge(o);
            }
        }
        acc.merge(self.sound.stop(ctx));
        self.finish(ctx, acc)
    }

    /// One event of the system part. `ctx.now` is the moment of the event.
    pub fn on_event(&mut self, ctx: &Ctx, ev: &SysEvent) -> EngineOut {
        let mut acc = Out::default();
        let mut clicked: Option<String> = None;
        match &ev.kind {
            SysEventKind::FrontAppChanged(f) => acc.merge(self.focus.on_front(front_of(f), ctx)),
            SysEventKind::IdleThresholdPassed { seconds } => {
                if *seconds == IDLE_THRESHOLD_S {
                    acc.merge(self.breaks.idle_notice(ctx));
                }
            }
            SysEventKind::InputReturned => acc.merge(self.breaks.input_returned(ctx)),
            SysEventKind::Session(kind) => match kind {
                SessionKind::Locked | SessionKind::GoingToSleep | SessionKind::SigningOut | SessionKind::RemoteDisconnected => {
                    acc.merge(self.breaks.pause(ctx));
                    acc.merge(self.winddown.pause(ctx));
                }
                SessionKind::Unlocked | SessionKind::WokeUp | SessionKind::RemoteConnected => {
                    acc.merge(self.breaks.resume(ctx));
                    acc.merge(self.winddown.resume(ctx));
                }
                SessionKind::ClockChanged { .. } | SessionKind::TimeZoneChanged => {
                    acc.merge(self.sound.flush_current_session(ctx));
                }
            },
            SysEventKind::Sound(s) => acc.merge(self.sound.on_sample(ctx, s)),
            SysEventKind::AlertClicked { alert_id, .. } => clicked = Some(alert_id.clone()),
            SysEventKind::CommandResult { command_id, outcome, .. } => {
                if *outcome == CommandOutcome::Failed {
                    self.minimize_failed(*command_id);
                }
            }
            SysEventKind::Error { .. }
            | SysEventKind::CapabilitiesChanged(_)
            | SysEventKind::OsFocus { .. }
            | SysEventKind::Site { .. }
            | SysEventKind::TrayAction { .. }
            | SysEventKind::TrayOpen
            | SysEventKind::TrayOpenAt(_) => {}
        }
        let mut out = self.finish(ctx, acc);
        if let Some(id) = clicked {
            let b = self.book.clicked(&id, ctx.now);
            self.add_book(b, &mut out);
        }
        out
    }

    /// Raise an alert that no rule asks for: the weekly summary (raised by the service). It is replaced by a newer
    /// alert of the kind, and it expires, as any alert.
    pub fn raise_alert(&mut self, ctx: &Ctx, draft: AlertDraft) -> EngineOut {
        let mut acc = Out::default();
        acc.alerts.push(AlertOp::Raise(draft));
        self.finish(ctx, acc)
    }

    /// The answer of the safety check: the app in front now.
    pub fn on_front_answer(&mut self, ctx: &Ctx, answer: &Timed<FrontApp>) -> EngineOut {
        let acc = self.focus.on_front(front_of(&answer.value), ctx);
        self.finish(ctx, acc)
    }

    /// The timer that the last answer asked for fired. It is also safe to call at any other step.
    pub fn on_wake(&mut self, ctx: &Ctx) -> EngineOut {
        self.finish(ctx, Out::default())
    }

    fn minimize_failed(&mut self, command_id: u64) {
        if let Some((from, app)) = self.minimize.remove(&command_id) {
            match from {
                CmdSource::Limits => self.limits.minimize_failed(&app),
                CmdSource::Focus => self.focus.minimize_failed(&app),
            }
        }
    }

    // ---- the change calls of the door -----------------------------------------------------------------------

    pub fn goal_set(&mut self, ctx: &Ctx, p: &GoalSetParams) -> (GoalRule, EngineOut) {
        let (rule, acc) = self.goal.set(p, ctx);
        (rule, self.finish(ctx, acc))
    }

    /// `default_name`: the display name of the app, when the call gives no `name`.
    pub fn limit_put(&mut self, ctx: &Ctx, p: &LimitPutParams, default_name: &str) -> Result<(LimitRule, EngineOut), RulesError> {
        let (mut rule, acc) = self.limits.put(p, default_name, ctx)?;
        rule.used_seconds_today = (self.limits.used_ms(&rule.app, ctx) / 1000) as u32;
        Ok((rule, self.finish(ctx, acc)))
    }

    pub fn limit_delete(&mut self, ctx: &Ctx, app: &AppKey) -> (bool, EngineOut) {
        let (had, acc) = self.limits.delete(app, ctx);
        (had, self.finish(ctx, acc))
    }

    /// `limit.more_time`: 5 more minutes for a reached limit, up to 1 hour in all a day. Answers the UTC moment where they end.
    pub fn limit_more_time(&mut self, ctx: &Ctx, app: &AppKey) -> Result<(i64, EngineOut), RulesError> {
        let (until, acc) = self.limits.more_time(app, ctx)?;
        Ok((until, self.finish(ctx, acc)))
    }

    pub fn break_set(&mut self, ctx: &Ctx, p: &BreakSetParams) -> (BreakRule, EngineOut) {
        let (rule, acc) = self.breaks.set(p, ctx);
        (rule, self.finish(ctx, acc))
    }

    /// Errors with `NoBreakPending` when no reminder waits (door `break.snooze`).
    pub fn break_snooze(&mut self, ctx: &Ctx) -> Result<(BreakSnoozeResult, EngineOut), RulesError> {
        if !self.breaks.is_pending() {
            return Err(RulesError::NoBreakPending);
        }
        let (r, acc) = self.breaks.snooze(ctx);
        Ok((r, self.finish(ctx, acc)))
    }

    /// Errors with `NoBreakPending` when no reminder waits (door `break.dismiss`).
    pub fn break_dismiss(&mut self, ctx: &Ctx) -> Result<EngineOut, RulesError> {
        if !self.breaks.is_pending() {
            return Err(RulesError::NoBreakPending);
        }
        let acc = self.breaks.dismiss(ctx);
        Ok(self.finish(ctx, acc))
    }

    pub fn winddown_set(&mut self, ctx: &Ctx, p: &WindDownSetParams) -> (WindDownRule, EngineOut) {
        let (rule, acc) = self.winddown.set(p, ctx);
        (rule, self.finish(ctx, acc))
    }

    pub fn focus_start(&mut self, ctx: &Ctx, p: &FocusStartParams) -> (FocusSnapshot, EngineOut) {
        let (snap, acc) = self.focus.start(p.minutes, p.enforcement, ctx);
        (snap, self.finish(ctx, acc))
    }

    pub fn focus_stop(&mut self, ctx: &Ctx) -> Result<(FocusDone, EngineOut), RulesError> {
        let (done, acc) = self.focus.stop(ctx)?;
        Ok((done, self.finish(ctx, acc)))
    }

    pub fn focus_allow_app(&mut self, ctx: &Ctx, app: &AppKey) -> Result<(Vec<AppKey>, EngineOut), RulesError> {
        let (allowed, acc) = self.focus.allow_app(app, ctx)?;
        Ok((allowed, self.finish(ctx, acc)))
    }

    pub fn focus_back_to_work(&mut self, ctx: &Ctx, app: &AppKey) -> Result<EngineOut, RulesError> {
        let acc = self.focus.back_to_work(app, ctx)?;
        Ok(self.finish(ctx, acc))
    }

    /// `focus.set`: the settings after the change.
    pub fn focus_set(&mut self, ctx: &Ctx, p: &FocusSetParams) -> (FocusSettings, EngineOut) {
        let s = self.focus.set(p);
        (s, self.finish(ctx, Out::default()))
    }

    /// `sys.os_focus`: the system's focus mode went on or off. `None`: no session started.
    pub fn focus_os_changed(&mut self, ctx: &Ctx, active: bool) -> Option<(FocusSnapshot, EngineOut)> {
        let (snap, acc) = self.focus.os_focus_changed(active, ctx)?;
        Some((snap, self.finish(ctx, acc)))
    }

    pub fn hearing_set(&mut self, ctx: &Ctx, p: &HearingSetParams) -> (HearingSettings, EngineOut) {
        let s = self.sound.set(p);
        (s, self.finish(ctx, Out::default()))
    }

    /// `category.set`: the engine keeps the category for the focus rule. The store keeps it for good.
    pub fn category_set(&mut self, ctx: &Ctx, app: &AppKey, category: Category) -> EngineOut {
        self.focus.set_category(app, category);
        self.finish(ctx, Out::default())
    }

    // ---- the common end of every call -----------------------------------------------------------------------

    /// Look at every engine again, give the alert ops to the book, and answer.
    fn finish(&mut self, ctx: &Ctx, mut acc: Out) -> EngineOut {
        acc.next_wake_mono_ms = None;
        let mut wake = None;
        for o in [
            self.goal.evaluate(ctx),
            self.limits.evaluate(ctx),
            self.breaks.evaluate(ctx),
            self.winddown.evaluate(ctx),
            self.focus.evaluate(ctx),
            self.sound.evaluate(ctx),
        ] {
            wake = earliest(wake, o.next_wake_mono_ms);
            acc.merge(Out { next_wake_mono_ms: None, ..o });
        }
        let expired = self.book.expire(ctx.now);
        let mut out = EngineOut { rows: acc.rows, saves: acc.saves, sounds: acc.sounds, ..EngineOut::default() };
        let book = self.book.apply(acc.alerts, ctx.now, self.ids.as_mut());
        self.add_book(expired, &mut out);
        self.add_book(book, &mut out);
        for c in acc.commands {
            let Cmd::Minimize { app, from } = c;
            let command_id = self.take_command_id();
            self.minimize.insert(command_id, (from, app.clone()));
            out.helper.push(HelperCmd::MinimizeApp(DoMinimizeApp { command_id, app }));
        }
        out.bedtime_active = Some(self.winddown.is_active(ctx));
        out.bedtime_lock = self.winddown.rule().lock;
        if self.close_limits {
            out.hold = Some(self.limits.held_apps(ctx));
            if let Some(t) = self.limits.next_hold_change(ctx) {
                wake = earliest(wake, Some(wake_at_utc(ctx.now, t)));
            }
        }
        out.next_wake_mono_ms = earliest(wake, self.book.next_expiry_mono_ms());
        out
    }

    fn add_book(&mut self, b: super::alerts::BookOut, out: &mut EngineOut) {
        out.alert_events.extend(b.events);
        for h in b.helper {
            match h {
                HelperAlert::Show { alert, sound } => {
                    let command_id = self.take_command_id();
                    out.helper.push(HelperCmd::ShowAlert { command_id, alert, sound });
                }
                HelperAlert::Clear { id } => {
                    let command_id = self.take_command_id();
                    out.helper.push(HelperCmd::ClearAlert(DoClearAlert { command_id, alert_id: id }));
                }
            }
        }
    }

    fn take_command_id(&mut self) -> u64 {
        let id = self.next_command;
        self.next_command += 1;
        id
    }
}

fn front_of(f: &FrontApp) -> Option<(AppKey, String)> {
    match f {
        FrontApp::Nothing => None,
        FrontApp::App { app, name, .. } => Some((app.clone(), name.clone())),
    }
}
