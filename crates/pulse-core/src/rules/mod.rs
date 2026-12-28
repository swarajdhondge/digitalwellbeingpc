//! The rule engines: goal, app limits, break reminders, wind-down, focus sessions, hearing alert and
//! sound rows. Pure logic, as the counting core is: no clock, no timer, no thread, no system call.
//!
//! One shape for every engine: the caller gives the moment (`Ctx`), the change or the event, and the engine
//! answers with an [`Out`]: the alerts to raise or clear, the commands for the helper, the rows for the sink, the
//! values to save, and the next moment at which it must be woken (`next_wake_mono_ms`). An engine asks for a wake
//! only for a real due moment (the goal is passed, a break is due, a window starts, a session ends). It never
//! polls. 2.x checks every 30 s or 60 s; Pulse 3 fires at the due moment (table A, A5 and A6).
//!
//! - [`goal`], [`limits`], [`breaks`], [`winddown`], [`focus`], [`sound`]: the engines.
//! - [`alerts`]: the 8 alert kinds and their click targets as data (`NotificationRouting`), and the book that
//!   makes the random ids, replaces, expires and clears alerts in the door's shapes.
//! - [`zone`]: the time of day of a local zone with no date library.
//! - [`engine`]: all engines in one value, for the service.
//!
//! What the caller must supply, because the core holds no store: today's screen time and an app's time today
//! (including the open row), the app of the open app row, and whether screen time counts now: [`UsageView`].

pub mod alerts;
pub mod breaks;
pub mod engine;
pub mod focus;
pub mod goal;
pub mod keeper;
pub mod limits;
pub mod sound;
pub mod winddown;
pub mod zone;

use crate::counting::Moment;
use pulse_types::model::{AlertClearReason, AlertKind, AppKey, ClickTarget};
use std::collections::BTreeMap;

/// What an engine needs to know about the moment and about the usage of the day.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub now: Moment,
    /// The offsets of the PC's zone for moments other than now (a future window start across a clock change).
    pub zone: &'a dyn zone::ZoneRules,
    pub usage: &'a dyn UsageView,
}

/// The numbers that the rules read and that the counting core and the store own. The caller builds this view from
/// `counting::Core::open_rows`, the daily totals and `live::today_so_far`.
pub trait UsageView {
    /// Screen time of the local day of `now`, in ms, with the open screen row counted up to now.
    fn screen_ms_today(&self) -> i64;
    /// Screen time counts now (the counting state is Active, not Idle and not Paused).
    fn screen_counting(&self) -> bool;
    /// One app's time today in ms, with the open app row counted up to now (`GetSessionsForRange(today, today)`).
    fn app_ms_today(&self, app: &AppKey) -> i64;
    /// The app of the open app row, with its display name: `AppTracker.CurrentSession`. None while the user is
    /// away, locked or asleep, or when nothing trackable is in front.
    fn current_app(&self) -> Option<(AppKey, String)>;
    /// The time of every app today in ms, with the open app row counted up to now. A limit adds up the apps of its
    /// alias group. A view that holds no such list gives none.
    fn apps_ms_today(&self) -> Vec<(AppKey, i64)> {
        Vec::new()
    }
    /// The time of apps today on the OTHER linked PCs in ms (`joint::limit_used_ms` makes it: the closed
    /// totals and the fresh live notes, keys already named by their confirmed alias group). A limit adds it to its
    /// own PC's time, so "one hour of games" is one hour in total. A view with no linked PC gives none, and every
    /// single-PC number stays as it was.
    fn other_pcs_apps_ms_today(&self) -> Vec<(AppKey, i64)> {
        Vec::new()
    }
    /// The alias groups that the person confirmed (spec/linking.md 10): the keys of one group are one app for a limit, so `discord` on
    /// Windows and `com.hnc.discord` on macOS count together. No group by default: each key is its own app.
    fn aliases(&self) -> crate::joint::Aliases {
        crate::joint::Aliases::default()
    }
}

/// A usage view that says nothing counts: for tests and for a service that has no counting yet.
pub struct NoUsage;

impl UsageView for NoUsage {
    fn screen_ms_today(&self) -> i64 {
        0
    }
    fn screen_counting(&self) -> bool {
        false
    }
    fn app_ms_today(&self, _app: &AppKey) -> i64 {
        0
    }
    fn current_app(&self) -> Option<(AppKey, String)> {
        None
    }
}

/// The text of an alert that an engine wants. The service gives it an id and a time (`alerts::AlertBook`).
#[derive(Debug, Clone, PartialEq)]
pub struct AlertDraft {
    pub kind: AlertKind,
    /// Text keys of 2.x. A face or the service turns them into words.
    pub title_key: &'static str,
    pub body_key: &'static str,
    pub args: BTreeMap<String, String>,
    pub click: ClickTarget,
    /// Send `do.show_alert` to the helper. False for a visual cue that has no toast (the wind-down border).
    pub toast: bool,
    pub sound: bool,
    /// The buttons of the alert, at most 3. Empty for an alert with none.
    pub buttons: Vec<ButtonDraft>,
}

/// One button of an alert (door E.5): a word of the door, the text key of its label, and what it acts on.
#[derive(Debug, Clone, PartialEq)]
pub struct ButtonDraft {
    /// `more_time`, `start_focus`, `back_to_work` or `restart_now`.
    pub id: &'static str,
    pub text_key: &'static str,
    /// The app that the button acts on (`more_time`, `back_to_work`). The service keeps it; the door never shows it.
    pub target: Option<String>,
}

/// What an engine asks of the alert book.
#[derive(Debug, Clone, PartialEq)]
pub enum AlertOp {
    /// Raise an alert. An alert of the same kind that is still raised is replaced.
    Raise(AlertDraft),
    /// Raise it only when no alert of that kind is raised now.
    Ensure(AlertDraft),
    /// Clear the raised alert of this kind, if there is one.
    Clear { kind: AlertKind, reason: AlertClearReason },
}

/// A command for the helper that an engine needs. The service gives it a command id (`engine::Engines`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// Ask the helper to minimize the front window of this app (`do.minimize_app`). The answer comes later as a
    /// `CommandResult`: a failure puts the app in the "failed to minimize" set of the engine that asked.
    Minimize { app: AppKey, from: CmdSource },
}

/// Which engine sent a command, so that the answer finds its way back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CmdSource {
    Limits,
    Focus,
}

/// A value that the service must save in the data file (the settings table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Save {
    /// `device.goal.last_reminder_ms`: UTC ms, or None to delete the row.
    GoalLastReminder(Option<i64>),
    /// `device.limits.more_time`: the text of `Limits::more_time_text` (the limits that took "more time" today).
    LimitMoreTime(String),
}

/// A short sound for the user that is no alert (2.x plays a system sound).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundCue {
    /// A focus session ran to its end and `sound_on_complete` is on (`SystemSounds.Asterisk`).
    FocusCompleted,
}

/// The two usage tables that the rule engines write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuleTable {
    SoundUse,
    FocusSession,
}

/// The name of a row inside one run of the service. The engine makes it; the store maps it to its own id when it
/// opens the row (as `counting::RowRef` does for the counting rows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RuleRow {
    pub table: RuleTable,
    pub n: u64,
}

/// The numbers of a sound row (`sound_use`, data-format 3.4).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SoundStats {
    pub avg_vol: f64,
    pub max_spl: f64,
    pub listen_ms: i64,
    pub harm_ms: i64,
    pub was_harmful: bool,
}

/// The numbers of a focus row (`focus_session`). `level` is 0 Warn, 1 Block, 2 Hide (the 2.x values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FocusStats {
    pub completed: bool,
    pub warnings: u32,
    pub overrides: u32,
}

/// What a row is, when it opens.
#[derive(Debug, Clone, PartialEq)]
pub enum RowDetail {
    Sound { device_name: String, device_kind: pulse_types::model::DeviceKind },
    Focus { planned_min: u32, level: u8 },
}

/// One call for the sink, as a value (the rule rows follow the same four steps as the counting rows,
/// data-format 4.1 and 4.2).
#[derive(Debug, Clone, PartialEq)]
pub enum RowCall {
    /// Insert the row now, open, with `end = start`.
    Open { row: RuleRow, start_ms: i64, off_min: i32, day: i64, detail: RowDetail },
    /// Note "last seen" and, for a sound or a focus row, the numbers so far (so that a crash keeps them).
    Note { row: RuleRow, end_ms: i64, sound: Option<SoundStats>, focus: Option<FocusStats> },
    /// Close the row at `end_ms`. `flags` is 0, `counting::flags::CRASH` or `counting::flags::CLOCK`. The totals
    /// of the day change in the store, in the same transaction (data-format 3.6).
    Close { row: RuleRow, end_ms: i64, flags: u32, sound: Option<SoundStats>, focus: Option<FocusStats> },
}

/// What an engine says. See the module text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Out {
    pub alerts: Vec<AlertOp>,
    pub commands: Vec<Cmd>,
    pub rows: Vec<RowCall>,
    pub saves: Vec<Save>,
    pub sounds: Vec<SoundCue>,
    /// The next monotonic moment at which the engine must be woken, or None. It replaces the one from the last
    /// output of the same engine.
    pub next_wake_mono_ms: Option<u64>,
}

impl Out {
    /// Add what `other` says. The wake is the earlier of the two.
    pub fn merge(&mut self, other: Out) {
        self.alerts.extend(other.alerts);
        self.commands.extend(other.commands);
        self.rows.extend(other.rows);
        self.saves.extend(other.saves);
        self.sounds.extend(other.sounds);
        self.next_wake_mono_ms = earliest(self.next_wake_mono_ms, other.next_wake_mono_ms);
    }

    pub fn is_silent(&self) -> bool {
        self.alerts.is_empty()
            && self.commands.is_empty()
            && self.rows.is_empty()
            && self.saves.is_empty()
            && self.sounds.is_empty()
    }
}

/// The earlier of two optional moments.
pub fn earliest(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, None) => x,
        (None, y) => y,
    }
}

/// The monotonic moment of a UTC moment that is `due_utc_ms - now.utc_ms` away. A moment that is not in the future
/// is one millisecond away, so a due moment is never lost.
pub fn wake_at_utc(now: Moment, due_utc_ms: i64) -> u64 {
    now.mono_ms + (due_utc_ms - now.utc_ms).max(1) as u64
}

/// Why a change call of the rules cannot be done. The door turns each into a `bad_params` answer with this reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulesError {
    /// `limit.put` with no daily cap and no schedule.
    NoCapNoSchedule,
    /// `break.snooze` or `break.dismiss` while no break waits.
    NoBreakPending,
    /// `focus.stop`, `focus.allow_app` or `focus.back_to_work` while no session runs.
    NoFocusSession,
    /// `limit.more_time` for a key with no enabled limit.
    NoLimit,
    /// `limit.more_time` while the limit is not reached.
    LimitNotReached,
    /// `limit.more_time` when the limit took "more time" today already.
    MoreTimeUsed,
}

impl RulesError {
    /// The reason word of the door.
    pub fn reason(self) -> &'static str {
        match self {
            RulesError::NoCapNoSchedule => "no_cap_no_schedule",
            RulesError::NoBreakPending => "no_break_pending",
            RulesError::NoFocusSession => "no_focus_session",
            RulesError::NoLimit => "no_limit",
            RulesError::LimitNotReached => "not_reached",
            RulesError::MoreTimeUsed => "more_time_used",
        }
    }
}

impl std::fmt::Display for RulesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.reason())
    }
}

impl std::error::Error for RulesError {}
