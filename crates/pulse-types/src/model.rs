//! The data shapes that many calls and events share.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------------------------
// Time, days, users and apps (section F of the spec)
// ---------------------------------------------------------------------------------------------

params_struct! {
    /// A moment: UTC milliseconds plus the local offset in minutes at that moment.
    pub struct Stamp {
        pub utc_ms: i64,
        pub offset_min: i32,
    }
}

/// A local date, "yyyy-mm-dd". It is checked when it is read.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LocalDate(String);

impl LocalDate {
    pub fn new(text: &str) -> Result<Self, String> {
        let b = text.as_bytes();
        let shape_ok = b.len() == 10
            && b[4] == b'-'
            && b[7] == b'-'
            && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
        if !shape_ok {
            return Err(format!("`{text}` is not a date like 2026-12-13"));
        }
        let year: u32 = text[0..4].parse().map_err(|_| "bad year".to_string())?;
        let month: u32 = text[5..7].parse().map_err(|_| "bad month".to_string())?;
        let day: u32 = text[8..10].parse().map_err(|_| "bad day".to_string())?;
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let days_in_month = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if leap {
                    29
                } else {
                    28
                }
            }
            _ => return Err(format!("`{text}` has a month that does not exist")),
        };
        if day == 0 || day > days_in_month {
            return Err(format!("`{text}` has a day that does not exist"));
        }
        Ok(LocalDate(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for LocalDate {
    type Error = String;
    fn try_from(v: String) -> Result<Self, String> {
        LocalDate::new(&v)
    }
}

impl From<LocalDate> for String {
    fn from(v: LocalDate) -> String {
        v.0
    }
}

/// A Pulse user id: a random UUID in lower case. Never a SID or a uid.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct UserId(String);

impl UserId {
    pub fn new(text: &str) -> Result<Self, String> {
        let b = text.as_bytes();
        let ok = b.len() == 36
            && b.iter().enumerate().all(|(i, c)| {
                if i == 8 || i == 13 || i == 18 || i == 23 {
                    *c == b'-'
                } else {
                    c.is_ascii_digit() || (b'a'..=b'f').contains(c)
                }
            });
        if ok {
            Ok(UserId(text.to_string()))
        } else {
            Err(format!("`{text}` is not a lower case UUID"))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for UserId {
    type Error = String;
    fn try_from(v: String) -> Result<Self, String> {
        UserId::new(&v)
    }
}

impl From<UserId> for String {
    fn from(v: UserId) -> String {
        v.0
    }
}

/// The normalized app key of 2.x (data.md section 7): the file name of the program without folder
/// and extension, in lower case. It must not be empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AppKey(String);

impl AppKey {
    pub fn new(text: &str) -> Result<Self, String> {
        if text.is_empty() || text != text.trim() {
            Err("an app key is not empty and has no space at its ends".to_string())
        } else {
            Ok(AppKey(text.to_string()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AppKey {
    type Error = String;
    fn try_from(v: String) -> Result<Self, String> {
        AppKey::new(&v)
    }
}

impl From<AppKey> for String {
    fn from(v: AppKey) -> String {
        v.0
    }
}

// ---------------------------------------------------------------------------------------------
// Words (enums)
// ---------------------------------------------------------------------------------------------

wire_enum! {
    /// Where the service runs (P1).
    pub enum RunMode {
        User => "user",
        System => "system",
    }
}

wire_enum! {
    /// The four kinds of caller, plus the helper (section C).
    pub enum CallerKind {
        OsUser => "os_user",
        PinSession => "pin_session",
        LinkedDevice => "linked_device",
        ReadKey => "read_key",
        Helper => "helper",
    }
}

wire_enum! {
    /// The kind of program that is calling (sent in `hello`).
    pub enum ClientKind {
        Tray => "tray",
        Screen => "screen",
        Cli => "cli",
        Mcp => "mcp",
        Dashboard => "dashboard",
        Helper => "helper",
        Tool => "tool",
    }
}

wire_enum! {
    pub enum Category {
        Uncategorized => "uncategorized",
        Work => "work",
        Entertainment => "entertainment",
    }
}

wire_enum! {
    pub enum CategorySource {
        Manual => "manual",
        AutoSuggested => "auto_suggested",
    }
}

wire_enum! {
    pub enum Enforcement {
        Warn => "warn",
        Block => "block",
        Hide => "hide",
    }
}

wire_enum! {
    /// `other` is a device of unknown kind (the system part contract, section 2.7, calls it unknown).
    pub enum DeviceKind {
        Headphones => "headphones",
        Earphones => "earphones",
        Headsets => "headsets",
        Speakers => "speakers",
        Other => "other",
    }
}

wire_enum! {
    /// The hearing setting for the device type. `auto` means: detect it.
    pub enum DeviceKindOverride {
        Auto => "auto",
        Headphones => "headphones",
        Earphones => "earphones",
        Headsets => "headsets",
        Speakers => "speakers",
    }
}

wire_enum! {
    pub enum VisualStyle {
        Amber => "amber",
        Purple => "purple",
        Dim => "dim",
    }
}

wire_enum! {
    pub enum Theme {
        Light => "light",
        Dark => "dark",
        Auto => "auto",
    }
}

wire_enum! {
    pub enum UpdateMode {
        Automatic => "automatic",
        DownloadAndAsk => "download_and_ask",
        Manual => "manual",
    }
}

wire_enum! {
    /// The 8 alerts of 2.x (rules-and-shell.md section 7), plus `weekly` for stage 2.
    pub enum AlertKind {
        Goal => "goal",
        Limit => "limit",
        Break => "break",
        Winddown => "winddown",
        Focus => "focus",
        Hearing => "hearing",
        Hint => "hint",
        Update => "update",
        Weekly => "weekly",
        LinkedChange => "linked_change",
        LinkedLate => "linked_late",
    }
}

wire_enum! {
    /// What a click on an alert should open. A name, never a page: each face maps it to its own screen.
    pub enum ClickTarget {
        ShowOnly => "show_only",
        Today => "today",
        Week => "week",
        Limits => "limits",
        BreakOverlay => "break_overlay",
        FocusOverlay => "focus_overlay",
        Settings => "settings",
        Sound => "sound",
        /// The place of the focus session (the tray item "Focus").
        Focus => "focus",
    }
}

wire_enum! {
    pub enum AlertState {
        Raised => "raised",
        Cleared => "cleared",
    }
}

wire_enum! {
    pub enum AlertClearReason {
        /// The rule ended it (for example the wind-down window ended).
        RuleEnded => "rule_ended",
        /// A person clicked it.
        Clicked => "clicked",
        /// A newer alert of the same kind replaced it.
        Replaced => "replaced",
        /// It stayed too long.
        Expired => "expired",
    }
}

wire_enum! {
    /// The items of the system part contract (P5, spec/system-part.md section 2). The same list, with the same
    /// names, is `pulse_sys::SysItem` (a test in pulse-sys checks it).
    pub enum CapabilityItem {
        /// 2.1 front app changed (event)
        FrontAppEvents => "front_app_events",
        /// 2.2 front app now (query, the safety check)
        FrontAppName => "front_app_name",
        /// 2.3 idle notices at thresholds, and the return notice. Every system.
        IdleNotice => "idle_notice",
        /// 2.3 seconds since the last input. Not on KDE.
        IdleCounter => "idle_counter",
        /// 2.4 session events
        SessionEvents => "session_events",
        /// 2.5 local offset for a UTC moment
        LocalOffset => "local_offset",
        /// 2.6 full-screen state of the front window
        FullscreenState => "fullscreen_state",
        /// 2.7 sound output level
        SoundLevel => "sound_level",
        /// 2.7 sound output device and its kind
        SoundDevice => "sound_device",
        /// 2.7 which apps play sound
        SoundApp => "sound_app",
        /// 2.8 show and clear alerts
        ShowAlert => "show_alert",
        /// 2.8 click on an alert
        AlertClick => "alert_click",
        /// 2.9 tray or menu bar icon
        Tray => "tray",
        /// 2.10 start at login
        StartAtLogin => "start_at_login",
        /// 2.11 minimize an app
        MinimizeApp => "minimize_app",
        /// 2.11 close an app
        CloseApp => "close_app",
        /// 2.12 lock the screen
        ScreenLock => "screen_lock",
        /// 2.12 grey screen
        ScreenGrey => "screen_grey",
        /// 2.13 the system's focus mode switched on
        OsFocus => "os_focus",
        /// Website time (2.x: the address bar of the front browser, Windows only, opt-in). The service answers it itself from the
        /// platform and the helper; it is not an item of the system part (`pulse-sys` has 19 items, the door lists 20).
        Websites => "websites",
    }
}

wire_enum! {
    pub enum CapabilityState {
        Yes => "yes",
        Limited => "limited",
        No => "no",
    }
}

wire_enum! {
    pub enum TrackerName {
        ScreenTime => "screen_time",
        AppUsage => "app_usage",
        Sound => "sound",
    }
}

wire_enum! {
    pub enum TrackerState {
        Ok => "ok",
        Stale => "stale",
        Error => "error",
        Off => "off",
    }
}

wire_enum! {
    /// What the screen time counter does now (2.x `TrackingState`).
    pub enum TrackingNow {
        /// Counting.
        Active => "active",
        /// Past the idle time, and nothing keeps the screen time running.
        Idle => "idle",
        /// Locked, asleep or signed out.
        Paused => "paused",
    }
}

wire_enum! {
    pub enum SessionState {
        Active => "active",
        Idle => "idle",
        Locked => "locked",
        Asleep => "asleep",
    }
}

wire_enum! {
    pub enum ConfirmOutcome {
        Approved => "approved",
        Declined => "declined",
        Expired => "expired",
    }
}

// ---------------------------------------------------------------------------------------------
// Usage data
// ---------------------------------------------------------------------------------------------

params_struct! {
    pub struct DayTotal {
        pub day: LocalDate,
        pub screen_seconds: u32,
        /// The goal in force on that day in minutes (the goal that was set then; a day of Pulse 2 has the 2.x goal); null when
        /// there was no goal.
        #[serde(default)]
        pub goal_minutes: Option<u32>,
    }
}

params_struct! {
    pub struct AppUsage {
        pub app: AppKey,
        pub name: String,
        pub seconds: u32,
        pub category: Category,
        /// Share of the apps shown, 0 to 100.
        pub percent: f64,
        /// Share of the largest app shown, 0 to 100.
        pub percent_of_max: f64,
    }
}

params_struct! {
    /// The app in front now (2.x `CurrentAppName` and `CurrentAppDuration`). Never a window title (door section G).
    pub struct FrontAppNow {
        pub app: AppKey,
        pub name: String,
        /// When the stretch of this app began; the face counts the time since.
        pub since: Stamp,
    }
}

params_struct! {
    pub struct CategorySplit {
        pub work_seconds: u32,
        pub entertainment_seconds: u32,
        pub other_seconds: u32,
    }
}

params_struct! {
    pub struct GoalProgress {
        pub goal_minutes: u32,
        /// Whole percent, cut (not rounded), as 2.x does.
        pub percent: u32,
        pub over: bool,
        pub over_seconds: u32,
    }
}

params_struct! {
    pub struct SiteUsage {
        pub hostname: String,
        pub browser: String,
        pub seconds: u32,
        pub percent: f64,
    }
}

params_struct! {
    pub struct SoundTotals {
        pub listening_seconds: u32,
        pub harmful_seconds: u32,
    }
}

params_struct! {
    /// The sound of one local day (`usage.sound`): the sums of the sessions that start on that day.
    pub struct SoundDay {
        pub day: LocalDate,
        pub listening_seconds: u32,
        pub harmful_seconds: u32,
        /// The loudest `est_max_db` of the sessions of the day.
        pub est_max_db: f64,
        /// The mean of `avg_volume` of the sessions, each weighted by its listening time (the plain mean when none listened).
        pub avg_volume: f64,
    }
}

params_struct! {
    pub struct SoundSessionRow {
        pub start: Stamp,
        pub end: Stamp,
        pub listening_seconds: u32,
        pub harmful_seconds: u32,
        pub avg_volume: f64,
        pub est_max_db: f64,
        pub device_name: String,
        pub device_kind: DeviceKind,
        pub harmful: bool,
    }
}

params_struct! {
    /// One active stretch of a day (30 s or more).
    pub struct Segment {
        pub start: Stamp,
        pub seconds: u32,
    }
}

params_struct! {
    pub struct FocusSessionRow {
        /// The row id `<dev>:<seq>` as text (spec/data-format.md section 3.2). `dev` is local to the file.
        pub id: String,
        pub day: LocalDate,
        pub start: Stamp,
        pub end: Option<Stamp>,
        pub planned_minutes: u32,
        pub enforcement: Enforcement,
        pub completed: bool,
        pub warnings: u32,
        pub overrides: u32,
    }
}

params_struct! {
    /// The focus session that runs now.
    pub struct FocusNow {
        pub id: String,
        pub start: Stamp,
        pub planned_minutes: u32,
        pub enforcement: Enforcement,
        pub remaining_seconds: u32,
        pub warnings: u32,
        pub overrides: u32,
        pub allowed_apps: Vec<AppKey>,
    }
}

// ---------------------------------------------------------------------------------------------
// Rules and settings
// ---------------------------------------------------------------------------------------------

params_struct! {
    pub struct GoalRule {
        /// null: no goal.
        pub minutes: Option<u32>,
        pub notify: bool,
        /// 0 means once a day.
        pub remind_every_minutes: u32,
    }
}

params_struct! {
    /// A daily window as minutes after local midnight. It may wrap past midnight (end before start).
    pub struct TimeWindow {
        pub start_minute: u32,
        pub end_minute: u32,
    }
}

params_struct! {
    pub struct LimitRule {
        pub app: AppKey,
        pub name: String,
        pub enabled: bool,
        /// 0 means no daily cap.
        pub daily_minutes: u32,
        pub schedule: Option<TimeWindow>,
        pub enforcement: Enforcement,
        /// null means the default of 15.
        pub remind_every_minutes: Option<u32>,
        pub used_seconds_today: u32,
        /// When it last changed (P3 keeps this for every limit).
        pub updated: Stamp,
    }
}

params_struct! {
    pub struct BreakRule {
        pub enabled: bool,
        pub interval_minutes: u32,
        pub sound: bool,
    }
}

params_struct! {
    pub struct WindDownRule {
        pub enabled: bool,
        pub start_minute: u32,
        pub end_minute: u32,
        pub show_notification: bool,
        pub show_visual_cue: bool,
        pub visual_style: VisualStyle,
        pub visual_opacity: f64,
        /// Bedtime acts at its start (warns, then locks or greys the screen). Off for a bedtime that came from 2.x, on for a new one.
        pub lock: bool,
    }
}

params_struct! {
    pub struct FocusSettings {
        pub enforcement: Enforcement,
        pub default_minutes: u32,
        pub block_entertainment: bool,
        pub allow_work_apps: bool,
        pub sound_on_complete: bool,
        /// Start a focus session when the system's own focus mode starts.
        pub os_focus_integration: bool,
    }
}

params_struct! {
    pub struct HearingSettings {
        pub alerts_enabled: bool,
        pub threshold_db: f64,
        pub device_kind_override: DeviceKindOverride,
        /// The lowest `threshold_db` that `hearing.set` takes. The slider and the code agree on it.
        #[serde(default = "hearing_min_db")]
        pub threshold_min_db: f64,
        /// The highest `threshold_db` that `hearing.set` takes.
        #[serde(default = "hearing_max_db")]
        pub threshold_max_db: f64,
    }
}

/// The range of `hearing.set` `threshold_db`.
pub const HEARING_THRESHOLD_MIN_DB: f64 = 60.0;
pub const HEARING_THRESHOLD_MAX_DB: f64 = 95.0;
fn hearing_min_db() -> f64 {
    HEARING_THRESHOLD_MIN_DB
}
fn hearing_max_db() -> f64 {
    HEARING_THRESHOLD_MAX_DB
}

params_struct! {
    /// Everything `rules.get` returns, and what `rules.changed` carries.
    pub struct Rules {
        pub goal: GoalRule,
        pub limits: Vec<LimitRule>,
        #[serde(rename = "break")]
        pub break_reminder: BreakRule,
        pub winddown: WindDownRule,
        pub focus: FocusSettings,
        pub hearing: HearingSettings,
    }
}

params_struct! {
    pub struct Settings {
        pub theme: Theme,
        pub launch_at_startup: bool,
        pub close_to_tray: bool,
        pub close_to_tray_hint_shown: bool,
        /// A language tag such as "zh-Hans". Empty means: follow the system.
        pub language: String,
        pub update_mode: UpdateMode,
        pub website_tracking: bool,
        /// 0 means keep forever.
        pub retention_months: u32,
        pub first_run_completed: bool,
        /// The place and size of the main window, as text of the screen shell (door E.3 `settings.set`). Empty means no
        /// state is saved. The service keeps the text and does not read it.
        pub window_state: String,
        /// The person closed the notice about the import of the old data. It shows once.
        pub import_notice_closed: bool,
        /// When the person last made a backup with `backup.create`; null when never. Not written by `settings.set`.
        #[serde(default)]
        pub last_backup: Option<Stamp>,
        /// When the last daily safety copy was made; null when none was made yet. Not written by `settings.set`.
        #[serde(default)]
        pub last_safety_copy: Option<Stamp>,
        /// When an AI (an `mcp` client) last used the door; null when none ever did. Not written by `settings.set`.
        #[serde(default)]
        pub ai_last_used: Option<Stamp>,
    }
}

params_struct! {
    pub struct CategoryEntry {
        pub app: AppKey,
        pub name: String,
        pub category: Category,
        pub source: CategorySource,
    }
}

// ---------------------------------------------------------------------------------------------
// Status, capabilities, alerts, confirm
// ---------------------------------------------------------------------------------------------

params_struct! {
    pub struct CapabilityEntry {
        pub item: CapabilityItem,
        pub state: CapabilityState,
        /// A reason a person can read. Required when the state is `limited`. The helper sends none for `no`;
        /// the service may add one (for example "No helper in this session.").
        pub reason: Option<String>,
        /// Required when the state is `limited`: the name of what is missing (for example "the Pulse add-on").
        pub missing: Option<String>,
    }
}

params_struct! {
    pub struct TrackerHealth {
        pub tracker: TrackerName,
        pub state: TrackerState,
        pub last_seen: Option<Stamp>,
        pub last_error: Option<String>,
    }
}

params_struct! {
    pub struct HelperPresence {
        pub session_id: String,
        pub user: UserId,
        pub present: bool,
        /// When the helper connected, or when it went missing.
        pub since: Stamp,
    }
}

params_struct! {
    pub struct Alert {
        /// Random text that cannot be guessed. It is not a counter: it stays unique after a restart.
        pub id: String,
        pub kind: AlertKind,
        /// Text keys of 2.x (a face or the service turns them into words).
        pub title_key: String,
        pub body_key: String,
        pub args: BTreeMap<String, String>,
        pub click: ClickTarget,
        pub state: AlertState,
        pub raised_at: Stamp,
        pub cleared_at: Option<Stamp>,
        /// The buttons of the alert; empty for an alert with none.
        #[serde(default)]
        pub buttons: Vec<AlertButton>,
    }
}

params_struct! {
    /// One button of an alert: its id (a word of the door, section E.5) and the text key of its label.
    pub struct AlertButton {
        pub id: String,
        pub text_key: String,
    }
}

params_struct! {
    pub struct ConfirmRequest {
        pub confirm_id: String,
        /// The call that waits, for example `limit.put`.
        pub call: String,
        /// A plain sentence that says what will change.
        pub summary: String,
        pub requested_by: ClientKind,
        pub requested_at: Stamp,
        pub expires_at: Stamp,
    }
}

params_struct! {
    pub struct CallerInfo {
        pub kind: CallerKind,
        /// The Pulse user the caller is bound to. null for a system account (SYSTEM or root) that has no Pulse user.
        pub user: Option<UserId>,
        /// True for an elevated token on Windows, and for uid 0 on macOS and Linux.
        pub admin: bool,
    }
}

params_struct! {
    pub struct DeleteReport {
        pub rows_deleted: u64,
        pub days_affected: u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_checked() {
        assert!(LocalDate::new("2026-12-13").is_ok());
        assert!(LocalDate::new("2028-02-29").is_ok());
        assert!(LocalDate::new("2027-02-29").is_err());
        assert!(LocalDate::new("2026-13-01").is_err());
        assert!(LocalDate::new("2026-1-01").is_err());
        assert!(LocalDate::new("2026/12/13").is_err());
    }

    #[test]
    fn user_ids_are_checked() {
        assert!(UserId::new("4f1c2b7e-9a3d-4e58-8c61-0d2f7a9b3e10").is_ok());
        assert!(UserId::new("S-1-5-21-1").is_err());
        assert!(UserId::new("4F1C2B7E-9A3D-4E58-8C61-0D2F7A9B3E10").is_err());
    }
}
