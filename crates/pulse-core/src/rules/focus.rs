//! Focus sessions (port of `Services/FocusSessionService.cs`, `Models/FocusSession.cs`). The Windows focus link is
//! stage 2 and is not here.
//!
//! A session is a countdown with a planned length. It ends at `start + planned` (the engine asks to be woken then;
//! 2.x checks every second). While it runs, an app in front is distracting when its category is Entertainment and
//! `block_entertainment` is on, unless it is a system app (the exclusion list), is Work with `allow_work_apps` on, or
//! was allowed for this session. 2.x looks at the front window every 2 s. Pulse 3 looks when the front app changes
//! (and at the start), and at the due moment of the cooldown while the same app stays in front.
//!
//! - Warn: count a warning and raise the `focus` alert. The same app warns again after 30 s.
//! - Block and Hide: ask the helper to minimize the app (unless it is in the "failed to minimize" set), count a
//!   warning, and raise the alert. The same app is hit again after 5 s.
//! - "Back to work": the cooldown of that app is cleared, so it warns again at once if it is still in front.
//! - "Continue anyway" (`allow_app`): one override is counted and the app is allowed for the rest of the session.
//! - The row is opened at the start and noted every 60 s ("last seen"). A start while a session runs ends the old
//!   one as not completed. The row is never cut at midnight (data-format 4.4).
//! - A crash leaves an open row: [`recover_orphans`] closes it at its last seen time, or at start plus planned
//!   for a legacy row with none, never before its start, as not completed.
//!
//! Kept odd rules of 2.x: the cooldown and the action follow the enforcement of the session (2.x reads the service
//! setting, which is the same value unless the setting changes meanwhile); the click on a `focus` alert opens the
//! overlay while `distraction_active` is set, and the session end does not clear it (only the two buttons do).

use super::{
    AlertDraft, AlertOp, ButtonDraft, Cmd, CmdSource, Ctx, FocusStats, Out, RowCall, RowDetail, RuleRow, RuleTable, RulesError,
    SoundCue,
};
use crate::rules::alerts::args;
use crate::time::{format_day, local_day};
use pulse_types::model::{
    AlertClearReason, AlertKind, AppKey, Category, ClickTarget, Enforcement, FocusNow, FocusSessionRow, FocusSettings,
    LocalDate, Stamp,
};
use std::collections::{HashMap, HashSet};

/// `WarnCooldown`: 30 s (FS:29).
pub const WARN_COOLDOWN_MS: u64 = 30_000;
/// `BlockCooldown`: 5 s (FS:30).
pub const BLOCK_COOLDOWN_MS: u64 = 5_000;
/// `HeartbeatInterval`: 60 s (FS:34).
pub const HEARTBEAT_INTERVAL_MS: u64 = 60_000;
/// The custom length of a session: 1 to 240 minutes (FocusView.xaml.cs:196).
pub const MIN_MINUTES: u32 = 1;
pub const MAX_MINUTES: u32 = 240;

/// The defaults of 2.x: Warn, 25 minutes, entertainment is distracting, work is allowed, sound on completion, the
/// Windows link on.
pub fn default_settings() -> FocusSettings {
    FocusSettings {
        enforcement: Enforcement::Warn,
        default_minutes: 25,
        block_entertainment: true,
        allow_work_apps: true,
        sound_on_complete: true,
        os_focus_integration: true,
    }
}

/// `SystemExclusionList` (FS:40-59), in lower case. The own app of 2.x is in it. The last four are the program ids of
/// Pulse 3 (the screen shell, the helper, the service and the `pulse` command), so Pulse never counts as a
/// distraction.
pub const SYSTEM_EXCLUSION_LIST: [&str; 20] = [
    "digitalwellbeing",
    "digital-wellbeing-app",
    "explorer",
    "shellexperiencehost",
    "startmenuexperiencehost",
    "searchhost",
    "searchui",
    "lockapp",
    "systemsettings",
    "applicationframehost",
    "textinputhost",
    "runtimebroker",
    "dwm",
    "csrss",
    "svchost",
    "taskmgr",
    "pulse-shell",
    "pulse-helper",
    "pulse-service",
    "pulse",
];

fn level_of(e: Enforcement) -> u8 {
    match e {
        Enforcement::Block => 1,
        Enforcement::Hide => 2,
        _ => 0,
    }
}

#[derive(Debug, Clone)]
struct Session {
    row: RuleRow,
    start_mono: u64,
    start_utc: i64,
    off_min: i32,
    planned_min: u32,
    enforcement: Enforcement,
    warnings: u32,
    overrides: u32,
    last_heartbeat_mono: u64,
}

impl Session {
    fn end_utc(&self, mono: u64) -> i64 {
        self.start_utc + mono.saturating_sub(self.start_mono) as i64
    }

    fn stats(&self, completed: bool) -> FocusStats {
        FocusStats { completed, warnings: self.warnings, overrides: self.overrides }
    }

    fn due_mono(&self) -> u64 {
        self.start_mono + u64::from(self.planned_min) * 60_000
    }
}

/// The session that runs, for the door (`focus.current`, `focus.start`).
#[derive(Debug, Clone, PartialEq)]
pub struct FocusSnapshot {
    pub row: RuleRow,
    pub start: Stamp,
    pub planned_minutes: u32,
    pub enforcement: Enforcement,
    pub remaining_seconds: u32,
    pub warnings: u32,
    pub overrides: u32,
    pub allowed_apps: Vec<AppKey>,
}

impl FocusSnapshot {
    /// The door's type. `id` is the row id of the store as text (`<dev>:<seq>`); the core does not know it.
    pub fn to_door(&self, id: String) -> FocusNow {
        FocusNow {
            id,
            start: self.start.clone(),
            planned_minutes: self.planned_minutes,
            enforcement: self.enforcement,
            remaining_seconds: self.remaining_seconds,
            warnings: self.warnings,
            overrides: self.overrides,
            allowed_apps: self.allowed_apps.clone(),
        }
    }
}

/// A session that has ended, for the door (`focus.stop`).
#[derive(Debug, Clone, PartialEq)]
pub struct FocusDone {
    pub row: RuleRow,
    pub day: i64,
    pub start: Stamp,
    pub end: Stamp,
    pub planned_minutes: u32,
    pub enforcement: Enforcement,
    pub completed: bool,
    pub warnings: u32,
    pub overrides: u32,
}

impl FocusDone {
    pub fn to_door(&self, id: String) -> FocusSessionRow {
        FocusSessionRow {
            id,
            day: LocalDate::new(&format_day(self.day)).expect("a day number gives a date"),
            start: self.start.clone(),
            end: Some(self.end.clone()),
            planned_minutes: self.planned_minutes,
            enforcement: self.enforcement,
            completed: self.completed,
            warnings: self.warnings,
            overrides: self.overrides,
        }
    }
}

#[derive(Debug)]
pub struct Focus {
    settings: FocusSettings,
    /// The category of each app, by lower case key.
    categories: HashMap<String, Category>,
    session: Option<Session>,
    failed: HashSet<String>,
    /// Apps allowed for the rest of the session, in the order of the calls.
    allowed: Vec<AppKey>,
    /// When each app was last warned or hit (monotonic).
    last_action: HashMap<String, u64>,
    front: Option<(AppKey, String)>,
    /// `_currentDistractingApp` is set: the click on the alert opens the overlay.
    distraction_active: bool,
    next_row: u64,
}

fn key_of(app: &AppKey) -> String {
    app.as_str().to_lowercase()
}

impl Focus {
    pub fn new(settings: FocusSettings, categories: Vec<(AppKey, Category)>) -> Focus {
        Focus {
            settings,
            categories: categories.into_iter().map(|(a, c)| (key_of(&a), c)).collect(),
            session: None,
            failed: HashSet::new(),
            allowed: Vec::new(),
            last_action: HashMap::new(),
            front: None,
            distraction_active: false,
            next_row: 1,
        }
    }

    pub fn settings(&self) -> &FocusSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, s: FocusSettings) {
        self.settings = s;
    }

    /// `focus.set`: change the given fields of the focus settings and answer with the settings that are kept.
    /// `default_minutes` is cut to 1 to 240, as a start does. A session that runs keeps its own length and level.
    pub fn set(&mut self, p: &pulse_types::change::FocusSetParams) -> FocusSettings {
        if let Some(v) = p.enforcement {
            self.settings.enforcement = if v == Enforcement::Unknown { Enforcement::Warn } else { v };
        }
        if let Some(v) = p.default_minutes {
            self.settings.default_minutes = v.clamp(MIN_MINUTES, MAX_MINUTES);
        }
        if let Some(v) = p.block_entertainment {
            self.settings.block_entertainment = v;
        }
        if let Some(v) = p.allow_work_apps {
            self.settings.allow_work_apps = v;
        }
        if let Some(v) = p.sound_on_complete {
            self.settings.sound_on_complete = v;
        }
        if let Some(v) = p.os_focus_integration {
            self.settings.os_focus_integration = v;
        }
        self.settings.clone()
    }

    /// `OnWindowsFocusActiveChanged` (`sys.os_focus`): the system's own focus mode went on or off. Only "on" does
    /// anything, only when the setting is on, and never over a session that runs (a start would end it as not completed).
    /// The session that starts has the length and the level of the settings. `None`: nothing happened.
    pub fn os_focus_changed(&mut self, active: bool, ctx: &Ctx) -> Option<(FocusSnapshot, Out)> {
        if !active || !self.settings.os_focus_integration || self.is_in_focus_mode() {
            return None;
        }
        Some(self.start(None, None, ctx))
    }

    /// `IsInFocusMode`.
    pub fn is_in_focus_mode(&self) -> bool {
        self.session.is_some()
    }

    /// The click on a `focus` alert opens the overlay (NotificationRouting `distractionActive`).
    pub fn distraction_active(&self) -> bool {
        self.distraction_active
    }

    /// `SetAppCategory`: the category of an app (the store keeps it; `category.set`).
    pub fn set_category(&mut self, app: &AppKey, category: Category) {
        self.categories.insert(key_of(app), category);
    }

    /// `GetAppCategory`: Uncategorized when there is none.
    pub fn category(&self, app: &AppKey) -> Category {
        self.categories.get(&key_of(app)).copied().unwrap_or(Category::Uncategorized)
    }

    /// `IsDistractingApp`.
    pub fn is_distracting(&self, app: &AppKey) -> bool {
        let key = key_of(app);
        if key.is_empty() || SYSTEM_EXCLUSION_LIST.contains(&key.as_str()) {
            return false;
        }
        if self.allowed.iter().any(|a| key_of(a) == key) {
            return false;
        }
        match self.categories.get(&key) {
            Some(Category::Work) if self.settings.allow_work_apps => false,
            Some(Category::Entertainment) if self.settings.block_entertainment => true,
            _ => false,
        }
    }

    /// `IsAppOverriddenForSession`.
    pub fn is_allowed_for_session(&self, app: &AppKey) -> bool {
        self.allowed.iter().any(|a| key_of(a) == key_of(app))
    }

    /// `TimeRemaining`, in ms.
    pub fn time_remaining_ms(&self, ctx: &Ctx) -> u64 {
        self.session.as_ref().map_or(0, |s| s.due_mono().saturating_sub(ctx.now.mono_ms))
    }

    /// `Progress`: 0 to 100.
    pub fn progress(&self, ctx: &Ctx) -> f64 {
        self.session.as_ref().map_or(0.0, |s| {
            let elapsed_min = ctx.now.mono_ms.saturating_sub(s.start_mono) as f64 / 60_000.0;
            (elapsed_min / f64::from(s.planned_min) * 100.0).min(100.0)
        })
    }

    /// The session that runs.
    pub fn current(&self, ctx: &Ctx) -> Option<FocusSnapshot> {
        let s = self.session.as_ref()?;
        Some(FocusSnapshot {
            row: s.row,
            start: Stamp { utc_ms: s.start_utc, offset_min: s.off_min },
            planned_minutes: s.planned_min,
            enforcement: s.enforcement,
            remaining_seconds: (self.time_remaining_ms(ctx) / 1000) as u32,
            warnings: s.warnings,
            overrides: s.overrides,
            allowed_apps: self.allowed.clone(),
        })
    }

    /// `StartSession` (`focus.start`). A session that runs ends as not completed. `minutes` is cut to 1 to 240 and
    /// defaults to the setting; `enforcement` defaults to the setting.
    pub fn start(&mut self, minutes: Option<u32>, enforcement: Option<Enforcement>, ctx: &Ctx) -> (FocusSnapshot, Out) {
        let mut out = Out::default();
        if self.session.is_some() {
            self.end(ctx, false, &mut out);
        }
        let planned = minutes.unwrap_or(self.settings.default_minutes).clamp(MIN_MINUTES, MAX_MINUTES);
        let level = enforcement.unwrap_or(self.settings.enforcement);
        let level = if level == Enforcement::Unknown { Enforcement::Warn } else { level };
        let now = ctx.now;
        let row = RuleRow { table: RuleTable::FocusSession, n: self.next_row };
        self.next_row += 1;
        self.session = Some(Session {
            row,
            start_mono: now.mono_ms,
            start_utc: now.utc_ms,
            off_min: now.offset_min,
            planned_min: planned,
            enforcement: level,
            warnings: 0,
            overrides: 0,
            last_heartbeat_mono: now.mono_ms,
        });
        self.allowed.clear();
        self.failed.clear();
        self.last_action.clear();
        out.rows.push(RowCall::Open {
            row,
            start_ms: now.utc_ms,
            off_min: now.offset_min,
            day: local_day(now.utc_ms, now.offset_min),
            detail: RowDetail::Focus { planned_min: planned, level: level_of(level) },
        });
        out.merge(self.evaluate(ctx));
        let snap = self.current(ctx).expect("the session was just started");
        (snap, out)
    }

    /// `EndSession(false)` by a person (`focus.stop`).
    pub fn stop(&mut self, ctx: &Ctx) -> Result<(FocusDone, Out), RulesError> {
        let s = self.session.clone().ok_or(RulesError::NoFocusSession)?;
        let mut out = Out::default();
        self.end(ctx, false, &mut out);
        Ok((self.done_of(&s, ctx, false), out))
    }

    fn done_of(&self, s: &Session, ctx: &Ctx, completed: bool) -> FocusDone {
        FocusDone {
            row: s.row,
            day: local_day(s.start_utc, s.off_min),
            start: Stamp { utc_ms: s.start_utc, offset_min: s.off_min },
            end: Stamp { utc_ms: s.end_utc(ctx.now.mono_ms), offset_min: ctx.now.offset_min },
            planned_minutes: s.planned_min,
            enforcement: s.enforcement,
            completed,
            warnings: s.warnings,
            overrides: s.overrides,
        }
    }

    /// `EndSession(completed)`.
    fn end(&mut self, ctx: &Ctx, completed: bool, out: &mut Out) {
        let Some(s) = self.session.take() else { return };
        out.rows.push(RowCall::Close {
            row: s.row,
            end_ms: s.end_utc(ctx.now.mono_ms),
            flags: 0,
            sound: None,
            focus: Some(s.stats(completed)),
        });
        out.alerts.push(AlertOp::Clear { kind: AlertKind::Focus, reason: AlertClearReason::RuleEnded });
        if completed && self.settings.sound_on_complete {
            out.sounds.push(SoundCue::FocusCompleted);
        }
    }

    /// The front app changed (an event of the system part, or the answer of the safety check). None: nothing
    /// trackable is in front.
    pub fn on_front(&mut self, front: Option<(AppKey, String)>, ctx: &Ctx) -> Out {
        self.front = front;
        self.evaluate(ctx)
    }

    /// `AllowAppForSession` and `RecordDistractionOverride`: "Continue anyway". It counts one override.
    pub fn allow_app(&mut self, app: &AppKey, ctx: &Ctx) -> Result<(Vec<AppKey>, Out), RulesError> {
        let s = self.session.as_mut().ok_or(RulesError::NoFocusSession)?;
        s.overrides += 1;
        if !self.allowed.iter().any(|a| key_of(a) == key_of(app)) {
            self.allowed.push(app.clone());
        }
        self.last_action.remove(&key_of(app));
        self.distraction_active = false;
        let mut out = Out { alerts: vec![clear_alert()], ..Out::default() };
        out.merge(self.evaluate(ctx));
        Ok((self.allowed.clone(), out))
    }

    /// `DismissWarning`: "Back to work". The cooldown of the app is cleared, so it warns again at once if it is
    /// still in front. It counts no override and allows nothing.
    pub fn back_to_work(&mut self, app: &AppKey, ctx: &Ctx) -> Result<Out, RulesError> {
        if self.session.is_none() {
            return Err(RulesError::NoFocusSession);
        }
        self.last_action.remove(&key_of(app));
        self.distraction_active = false;
        let mut out = Out { alerts: vec![clear_alert()], ..Out::default() };
        out.merge(self.evaluate(ctx));
        Ok(out)
    }

    /// The answer of a minimize command: a failure puts the app in the "failed to minimize" set.
    pub fn minimize_failed(&mut self, app: &AppKey) {
        self.failed.insert(key_of(app));
    }

    /// The end of the session, the heartbeat and the check of the front app; then the next due moment. Call it at
    /// every step of the service.
    pub fn evaluate(&mut self, ctx: &Ctx) -> Out {
        let mut out = Out::default();
        let now = ctx.now.mono_ms;
        let Some(s) = &self.session else { return out };
        if now >= s.due_mono() {
            self.end(ctx, true, &mut out);
            return out;
        }
        if now.saturating_sub(s.last_heartbeat_mono) >= HEARTBEAT_INTERVAL_MS {
            let s = self.session.as_mut().expect("a session runs");
            s.last_heartbeat_mono = now;
            out.rows.push(RowCall::Note {
                row: s.row,
                end_ms: s.end_utc(now),
                sound: None,
                focus: Some(s.stats(false)),
            });
        }
        self.check_front(ctx, &mut out);
        out.next_wake_mono_ms = self.next_wake(ctx);
        out
    }

    /// `OnFocusCheck`.
    fn check_front(&mut self, ctx: &Ctx, out: &mut Out) {
        let now = ctx.now.mono_ms;
        let Some((app, name)) = self.front.clone() else { return };
        if !self.is_distracting(&app) {
            return;
        }
        let key = key_of(&app);
        let enforcement = self.session.as_ref().map_or(Enforcement::Warn, |s| s.enforcement);
        let cooldown = if enforcement == Enforcement::Warn { WARN_COOLDOWN_MS } else { BLOCK_COOLDOWN_MS };
        if self.last_action.get(&key).is_some_and(|last| now.saturating_sub(*last) < cooldown) {
            return;
        }
        self.last_action.insert(key.clone(), now);
        if enforcement != Enforcement::Warn && !self.failed.contains(&key) {
            out.commands.push(Cmd::Minimize { app: app.clone(), from: CmdSource::Focus });
        }
        let remaining = self.time_remaining_ms(ctx);
        if let Some(s) = self.session.as_mut() {
            s.warnings += 1;
        }
        self.distraction_active = true;
        out.alerts.push(AlertOp::Raise(AlertDraft {
            kind: AlertKind::Focus,
            title_key: "Notify_DistractingAppTitle",
            body_key: "Notify_DistractingAppBody",
            args: args(&[
                ("app", name),
                // `{(int)remaining.TotalMinutes}:{remaining.Seconds:D2}`
                ("time", format!("{}:{:02}", remaining / 60_000, remaining / 1000 % 60)),
            ]),
            click: ClickTarget::FocusOverlay,
            toast: true,
            sound: true,
            // "Back to work": the door call `focus.back_to_work` for this app.
            buttons: vec![ButtonDraft { id: "back_to_work", text_key: "Shell_BackWork", target: Some(app.as_str().to_string()) }],
        }));
    }

    fn next_wake(&self, ctx: &Ctx) -> Option<u64> {
        let s = self.session.as_ref()?;
        let mut due = s.due_mono().min(s.last_heartbeat_mono + HEARTBEAT_INTERVAL_MS);
        if let Some((app, _)) = &self.front {
            if self.is_distracting(app) {
                let cooldown = if s.enforcement == Enforcement::Warn { WARN_COOLDOWN_MS } else { BLOCK_COOLDOWN_MS };
                if let Some(last) = self.last_action.get(&key_of(app)) {
                    due = due.min(last + cooldown);
                }
            }
        }
        Some(due.max(ctx.now.mono_ms + 1))
    }
}

fn clear_alert() -> AlertOp {
    AlertOp::Clear { kind: AlertKind::Focus, reason: AlertClearReason::RuleEnded }
}

/// A focus row that a crash left open, as the store reads it at the next start.
#[derive(Debug, Clone, PartialEq)]
pub struct OrphanFocus {
    pub row: RuleRow,
    pub start_ms: i64,
    pub planned_min: u32,
    /// The stored "last seen" time, or None for a legacy row that has none (`LastSeenUtc` is `MinValue`).
    pub last_seen_ms: Option<i64>,
    pub warnings: u32,
    pub overrides: u32,
}

/// `RecoverOrphanedSessions`: close each row at its last seen time, or at start plus planned for a legacy row, never
/// before its start, with `completed` false. Unlike 2.x (today's rows only) it repairs every open row, whatever its
/// day (data-format 4.3).
pub fn recover_orphans(rows: &[OrphanFocus]) -> Vec<RowCall> {
    rows.iter()
        .map(|r| {
            let end = r.last_seen_ms.unwrap_or(r.start_ms + i64::from(r.planned_min) * 60_000).max(r.start_ms);
            RowCall::Close {
                row: r.row,
                end_ms: end,
                flags: crate::counting::flags::CRASH,
                sound: None,
                focus: Some(FocusStats { completed: false, warnings: r.warnings, overrides: r.overrides }),
            }
        })
        .collect()
}
