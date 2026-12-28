//! Events, commands and errors of the system part contract.

use crate::caps::{CapabilityList, SysItem};
use pulse_types::helper::{
    CommandOutcome, DoCloseApp, DoClearAlert, DoMinimizeApp, DoPlaySound, DoScreenAction, DoShowAlert, DoTrayState, TrayAction,
};
use pulse_types::model::{AlertKind, AppKey, ClickTarget, DeviceKind, Stamp};

/// The two times of rule 2: the wall clock (UTC milliseconds plus the local offset in minutes) and a
/// monotonic time in milliseconds on a clock that never jumps. The core counts with `mono_ms` and stores `wall`.
#[derive(Debug, Clone, PartialEq)]
pub struct EventTimes {
    pub wall: Stamp,
    pub mono_ms: u64,
}

/// What is in front. `Nothing` means that nothing trackable is in front (desktop, lock screen).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrontApp {
    Nothing,
    App { app: AppKey, name: String, fullscreen: bool, path: Option<String> },
}

/// The kinds of session event (section 2.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionKind {
    Locked,
    Unlocked,
    GoingToSleep,
    WokeUp,
    SigningOut,
    /// The clock was set. `delta_ms` is the jump when the system part knows it.
    ClockChanged { delta_ms: Option<i64> },
    TimeZoneChanged,
    RemoteConnected,
    RemoteDisconnected,
}

/// One sound reading (section 2.7).
#[derive(Debug, Clone, PartialEq)]
pub struct SoundSample {
    /// 0 to 1
    pub level: f64,
    pub playing: bool,
    pub device_name: String,
    pub device_kind: DeviceKind,
    pub playing_apps: Vec<AppKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SysEventKind {
    FrontAppChanged(FrontApp),
    /// The user has been idle for `seconds`. The time of the last input is `at.mono_ms - seconds * 1000`.
    IdleThresholdPassed { seconds: u32 },
    InputReturned,
    Session(SessionKind),
    /// The system's own focus mode (Windows Focus) went on (`true`) or off (2.13; door `sys.os_focus`).
    OsFocus { active: bool },
    /// The host of the site in the front tab of a browser, read from its address bar (website time, Windows only; door
    /// `sys.site`). `browser` is the app key of the browser; `host` is `None` for "no site now".
    Site { browser: String, host: Option<String> },
    Sound(SoundSample),
    /// A click on a toast. The toast carries the alert id, the kind and the click target as its argument, so the
    /// click works after a restart of the service (door E.5, `sys.alert_clicked`).
    /// `button` is the id of the button that was pressed; `None` for a click on the alert itself.
    AlertClicked { alert_id: String, kind: AlertKind, click: ClickTarget, button: Option<String> },
    /// A click on an item of the tray menu (door E.6, `sys.tray_action`). `confirm_id` is set for the two confirm words.
    TrayAction { action: TrayAction, confirm_id: Option<String> },
    /// "Open Pulse" in the tray menu, or a double click on the icon. It is not a door call: the helper starts the
    /// screen shell itself, as for a click on an alert.
    TrayOpen,
    /// An item of the tray menu that opens the screen shell on one page ("Open Dashboard", "Focus", "Reports", "Settings"). Not a
    /// door call: the helper starts the shell with this click target.
    TrayOpenAt(ClickTarget),
    /// The late answer to a command that had a `command_id`.
    CommandResult { command_id: u64, outcome: CommandOutcome, detail: String },
    /// A thing that was listed as `yes` failed (rule 7).
    Error { item: SysItem, text: String },
    CapabilitiesChanged(CapabilityList),
}

/// The names of the kinds, for the "lose an event" switch of the fake and for scripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    FrontApp,
    IdleThreshold,
    InputReturned,
    Session,
    OsFocus,
    Site,
    Sound,
    AlertClicked,
    TrayAction,
    TrayOpen,
    CommandResult,
    Error,
    CapabilitiesChanged,
}

/// One event, with its two times.
#[derive(Debug, Clone, PartialEq)]
pub struct SysEvent {
    pub at: EventTimes,
    pub kind: SysEventKind,
}

impl SysEvent {
    pub fn event_kind(&self) -> EventKind {
        match self.kind {
            SysEventKind::FrontAppChanged(_) => EventKind::FrontApp,
            SysEventKind::IdleThresholdPassed { .. } => EventKind::IdleThreshold,
            SysEventKind::InputReturned => EventKind::InputReturned,
            SysEventKind::Session(_) => EventKind::Session,
            SysEventKind::OsFocus { .. } => EventKind::OsFocus,
            SysEventKind::Site { .. } => EventKind::Site,
            SysEventKind::Sound(_) => EventKind::Sound,
            SysEventKind::AlertClicked { .. } => EventKind::AlertClicked,
            SysEventKind::TrayAction { .. } => EventKind::TrayAction,
            SysEventKind::TrayOpen | SysEventKind::TrayOpenAt(_) => EventKind::TrayOpen,
            SysEventKind::CommandResult { .. } => EventKind::CommandResult,
            SysEventKind::Error { .. } => EventKind::Error,
            SysEventKind::CapabilitiesChanged(_) => EventKind::CapabilitiesChanged,
        }
    }
}

/// The answer to a query, with the two times of the moment the system part looked.
#[derive(Debug, Clone, PartialEq)]
pub struct Timed<T> {
    pub at: EventTimes,
    pub value: T,
}

/// A command that the core sends. The trait has one method for each. A system part may record them.
#[derive(Debug, Clone, PartialEq)]
pub enum SysCommand {
    RegisterIdleThresholds(Vec<u32>),
    FrontAppNow,
    LocalOffset { utc_ms: i64 },
    IdleSecondsNow,
    ShowAlert(DoShowAlert),
    ClearAlert(DoClearAlert),
    PlaySound(DoPlaySound),
    MinimizeApp(DoMinimizeApp),
    CloseApp(DoCloseApp),
    SetTray(DoTrayState),
    ScreenAction(DoScreenAction),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SysError {
    /// A query got no answer in time. The core falls back on events alone (spec section 2.2).
    Timeout,
    /// The item is `no` in the capability list.
    NotSupported(SysItem),
    Failed(String),
}

impl std::fmt::Display for SysError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SysError::Timeout => write!(f, "the system did not answer in time"),
            SysError::NotSupported(i) => write!(f, "{} is not supported on this system", i.name()),
            SysError::Failed(t) => write!(f, "{t}"),
        }
    }
}

impl std::error::Error for SysError {}
