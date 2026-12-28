//! Group 2: read calls.

use crate::model::*;

pub use crate::envelope::Empty;

// usage.today (its result is also the payload of the `usage.changed` event)
// `pcs` (an addition): which linked PCs the numbers cover. `["all"]` or the uuids of devices. No `pcs`: this PC,
// as before.
req_struct! { pub struct UsageTodayParams { ; pcs: Vec<String> } }
params_struct! {
    pub struct UsageTodayResult {
        pub day: LocalDate,
        pub as_of: Stamp,
        pub screen_seconds: u32,
        pub goal: Option<GoalProgress>,
        pub top_apps: Vec<AppUsage>,
        pub categories: CategorySplit,
        /// Gaps of 15 minutes or more between the screen rows of today (2.x `BreakCount`).
        pub breaks_taken: u32,
        /// The stretches of one app today, minus one (2.x `SwitchCount`).
        pub app_switches: u32,
        /// The mean length of a stretch of one app today, in seconds, not rounded.
        pub average_focus_seconds: f64,
        /// The longest stretch of one app today, in whole seconds (cut).
        pub longest_focus_seconds: u32,
        /// The app in front now and since when; null when nothing is counted (idle, locked, no helper) and for the
        /// numbers of other PCs. No window title.
        pub front_app: Option<FrontAppNow>,
        /// The screen sessions of today: screen rows less than 5 minutes apart are one session (2.x `SessionCount`).
        #[serde(default)]
        pub screen_sessions: u32,
        /// The longest session of today in whole seconds, the time of the rows only (not the gaps), at most `screen_seconds`.
        #[serde(default)]
        pub longest_session_seconds: u32,
        /// When the last break of today ended: the start of the screen row after the last gap of 15 minutes or more,
        /// in UTC ms. null when no break was taken today. A face counts the time since.
        #[serde(default)]
        pub last_break_ms: Option<i64>,
    }
}

// usage.range
req_struct! { pub struct UsageRangeParams { from: LocalDate, to: LocalDate ; pcs: Vec<String> } }
params_struct! {
    pub struct UsageRangeResult {
        pub from: LocalDate,
        pub to: LocalDate,
        pub days: Vec<DayTotal>,
        pub total_seconds: u64,
        /// The first local day that holds any time of this person's PCs of the scope (2.x `EarliestWeekStart` is the week
        /// of it); null when there is none.
        pub earliest_day: Option<LocalDate>,
    }
}

// usage.days
req_struct! { pub struct UsageDaysParams { from: LocalDate, to: LocalDate ; pcs: Vec<String> } }
params_struct! {
    /// One local day of `usage.days`.
    pub struct DayFacts {
        pub day: LocalDate,
        pub screen_seconds: u32,
        /// The goal in force on that day (as in `usage.range`); null for no goal.
        pub goal_minutes: Option<u32>,
        /// The start of the first screen row of the day; null for a day with no screen time.
        pub first_screen: Option<Stamp>,
        /// The end of the last screen row of the day; null for a day with no screen time.
        pub last_screen: Option<Stamp>,
        /// Gaps of 15 minutes or more between the screen rows of the day (as `breaks_taken` of `usage.today`).
        pub breaks_taken: u32,
        /// The longest screen session of the day in whole seconds (rows less than 5 minutes apart are one session; the time of
        /// the rows only), and when it began; 0 and null for a day with no screen time.
        pub longest_stretch_seconds: u32,
        pub longest_stretch_start: Option<Stamp>,
        /// The screen seconds in each of the 24 local hours, hour 0 first (a day with a clock change still has 24 entries: an
        /// hour that did not happen holds 0).
        pub hours: Vec<u32>,
        /// The stretches of one app minus one (as `app_switches` of `usage.today`).
        pub app_switches: u32,
    }
}
params_struct! {
    pub struct UsageDaysResult {
        pub from: LocalDate,
        pub to: LocalDate,
        /// One entry for every day of the range, in order; a day with no data has zeros.
        pub days: Vec<DayFacts>,
    }
}

// usage.week
req_struct! { pub struct UsageWeekParams { ; date: LocalDate, pcs: Vec<String> } }
params_struct! {
    pub struct UsageWeekResult {
        /// The Monday.
        pub week_start: LocalDate,
        /// The Sunday.
        pub week_end: LocalDate,
        /// Always 7 days, Monday first. A day that has not come yet counts 0.
        pub days: Vec<DayTotal>,
        pub total_seconds: u32,
        /// The total divided by 7 (always 7), not rounded.
        pub average_seconds: f64,
        pub last_week_seconds: u32,
        /// (this - last) / last * 100, and 0 if last week is 0.
        pub change_percent: f64,
        /// True when this week is less than last week.
        pub improved: bool,
        pub focus_sessions_completed: u32,
        pub focus_seconds: u32,
        /// The time of the week by category of the app, in whole seconds (cut): work, entertainment, other.
        pub categories: CategorySplit,
    }
}

// usage.apps
req_struct! { pub struct UsageAppsParams { from: LocalDate, to: LocalDate ; top: u32, pcs: Vec<String> } }
params_struct! {
    pub struct UsageAppsResult {
        pub from: LocalDate,
        pub to: LocalDate,
        /// The sum of the apps shown.
        pub total_seconds: u32,
        pub apps: Vec<AppUsage>,
        /// App switches, average focus and longest focus over the rows of the whole range (2.x `AppUsageMetrics.Calculate`
        /// on the selected week). They do not depend on `top`. Rules as in `usage.today`.
        #[serde(default)]
        pub app_switches: u32,
        #[serde(default)]
        pub average_focus_seconds: f64,
        #[serde(default)]
        pub longest_focus_seconds: u32,
    }
}

// backup.inspect: what a backup says about itself, without restoring it (2.x `ReadManifest`, shown before a restore)
req_struct! { pub struct BackupInspectParams { path: String ; } }
params_struct! {
    pub struct BackupInspectResult {
        /// The path that was looked at.
        pub path: String,
        /// The manifest of the backup can be read and its format is not newer than this Pulse knows. This is not the full
        /// check of a restore (a damaged file is found there).
        pub valid: bool,
        /// Why `valid` is false: `backup_missing`, `backup_not_a_backup` or `backup_newer_format`. null when valid.
        pub reason: Option<String>,
        /// When the backup was made (from its manifest); null when no manifest can be read.
        pub created_at: Option<Stamp>,
        /// The version of Pulse that made it; null when no manifest can be read.
        pub app_version: Option<String>,
        /// True when Pulse 2.x made it.
        pub from_pulse_2: bool,
        /// The size in bytes: the zip file, or the files of the backup folder. 0 when the path is not there.
        pub size_bytes: u64,
    }
}

// usage.sites
req_struct! { pub struct UsageSitesParams { from: LocalDate, to: LocalDate ; top: u32 } }
params_struct! {
    pub struct UsageSitesResult {
        /// False when website tracking is off. Then `sites` is empty.
        pub enabled: bool,
        pub sites: Vec<SiteUsage>,
    }
}

// usage.sound
req_struct! { pub struct UsageSoundParams { from: LocalDate, to: LocalDate ; } }
params_struct! {
    pub struct UsageSoundResult {
        pub threshold_db: f64,
        pub totals: SoundTotals,
        pub sessions: Vec<SoundSessionRow>,
        /// The totals of each local day that has a session in the range, oldest first.
        #[serde(default)]
        pub days: Vec<SoundDay>,
    }
}

// usage.timeline
req_struct! { pub struct UsageTimelineParams { day: LocalDate ; } }
params_struct! {
    pub struct UsageTimelineResult {
        pub day: LocalDate,
        pub segments: Vec<Segment>,
        pub tracking_off: Vec<Segment>,
    }
}

// focus.current
params_struct! {
    pub struct FocusCurrentResult {
        pub session: Option<FocusNow>,
    }
}

// focus.list
req_struct! { pub struct FocusListParams { from: LocalDate, to: LocalDate ; } }
params_struct! {
    pub struct FocusListResult {
        pub sessions: Vec<FocusSessionRow>,
    }
}

// rules.get: the result is `Rules`. settings.get: the result is `Settings`.

// categories.get
params_struct! {
    pub struct CategoriesResult {
        pub categories: Vec<CategoryEntry>,
    }
}

// alerts.recent
req_struct! { pub struct AlertsRecentParams { ; limit: u32 } }
params_struct! {
    pub struct AlertsRecentResult {
        /// Newest first.
        pub alerts: Vec<Alert>,
    }
}
