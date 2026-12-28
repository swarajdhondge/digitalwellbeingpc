//! Insights: a few plain findings about a week, each with one action. `spec/insights.md` is the written form
//! of this module: the ten rules, their numbers, their text keys, their order and their actions.
//!
//! Pure logic: the functions read plain values that the caller gives (the daily totals and the rows of two weeks,
//! the goal, the wind-down window, the limits) and give back findings. Nothing here reads the file, the clock or the system,
//! and nothing runs on a timer: the service calls [`evaluate_week`] when a face asks.
//!
//! The rules are the ten rules of the earlier check (the project notes), with the same numbers. The probe
//! stays a probe; a test of the service holds the two to the same sentences on the same rows.

mod rules;

use std::collections::BTreeMap;

use pulse_types::insights::InsightControl;

use crate::reports::DayTotals;

pub use rules::{evaluate_week, week_to_show};

/// How many insights are given at a time (`spec/insights.md` section 2).
pub const MAX_SHOWN: usize = 3;
/// A dismissed insight comes back after this many days.
pub const DISMISS_DAYS: i64 = 7;
/// A week needs this many days with screen time to give an insight.
pub const MIN_DAYS_IN_WEEK: usize = 3;

/// One insight of the list: its id, the key of its sentence and the control of its action. The order of this table is the
/// order in which insights are given (`spec/insights.md` section 4).
pub struct Def {
    pub id: &'static str,
    pub text_key: &'static str,
    pub control: Option<InsightControl>,
}

pub const INSIGHTS: [Def; 10] = [
    Def { id: "limit_passed", text_key: "Insight_LimitPassed", control: Some(InsightControl::Block) },
    Def { id: "goal_streak", text_key: "Insight_GoalStreak", control: Some(InsightControl::TimeLimit) },
    Def { id: "late_night", text_key: "Insight_LateNight", control: Some(InsightControl::Bedtime) },
    Def { id: "late_app", text_key: "Insight_LateApp", control: Some(InsightControl::Block) },
    Def { id: "no_break", text_key: "Insight_NoBreak", control: Some(InsightControl::Break) },
    Def { id: "app_grew", text_key: "Insight_AppGrew", control: Some(InsightControl::TimeLimit) },
    Def { id: "top_app_share", text_key: "Insight_TopAppShare", control: Some(InsightControl::TimeLimit) },
    Def { id: "no_focus", text_key: "Insight_NoFocus", control: Some(InsightControl::FocusSession) },
    Def { id: "busy_hour", text_key: "Insight_BusyHour", control: Some(InsightControl::FocusSession) },
    Def { id: "loud_days", text_key: "Insight_LoudDays", control: None },
];

/// The place of an id in the order of the list; an id that is not on the list comes last.
pub fn rank(id: &str) -> usize {
    INSIGHTS.iter().position(|d| d.id == id).unwrap_or(INSIGHTS.len())
}

/// The definition of an id.
pub fn def(id: &str) -> Option<&'static Def> {
    INSIGHTS.iter().find(|d| d.id == id)
}

/// What the action of a finding is, in the terms of the data. The service turns it into one change call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// `limit.put` for the app: a daily cap of `daily_minutes`, enforcement `warn`.
    TimeLimit { app: String, daily_minutes: u32 },
    /// `limit.put` for the app: the limit that the person has, with the enforcement `block`.
    BlockLimit { app: String },
    /// `limit.put` for the app: a block inside the wind-down window.
    BlockWindow { app: String },
    /// `winddown.set` with `enabled` true.
    Bedtime,
    /// `focus.start` with no parameters.
    FocusSession,
    /// `break.set` with `enabled` true.
    Break,
    /// The insight has no action.
    NoAction,
}

impl Plan {
    /// The control that the plan offers; none for [`Plan::NoAction`].
    pub fn control(&self) -> Option<InsightControl> {
        match self {
            Plan::TimeLimit { .. } => Some(InsightControl::TimeLimit),
            Plan::BlockLimit { .. } | Plan::BlockWindow { .. } => Some(InsightControl::Block),
            Plan::Bedtime => Some(InsightControl::Bedtime),
            Plan::FocusSession => Some(InsightControl::FocusSession),
            Plan::Break => Some(InsightControl::Break),
            Plan::NoAction => None,
        }
    }
}

/// One finding of a week: the values of the sentence and the plan of the action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub id: &'static str,
    pub text_key: &'static str,
    /// The named values of the sentence (`spec/insights.md` section 5).
    pub args: BTreeMap<String, String>,
    pub plan: Plan,
}

/// A stretch of time of a usage row: a screen segment, or an app row (with its app key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// The local day of the row.
    pub day: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    /// The offset of the row, in minutes.
    pub off_min: i64,
    /// The normalized app key of an app row; `None` for a screen segment, or an app row with no app.
    pub app: Option<String>,
}

/// The time of one app on one local day (a row of `day_app`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppMs {
    pub day: i64,
    pub app: String,
    pub ms: i64,
}

/// An app limit of the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitIn {
    pub app: String,
    pub daily_minutes: i64,
    pub enabled: bool,
}

/// Everything that the rules read. The rows may cover more than the week; the rules take what falls in the week.
pub struct Input<'a> {
    /// The rows of `day_total`.
    pub days: &'a [DayTotals],
    /// The rows of `day_app` (an empty key is left out by the caller).
    pub app_days: &'a [AppMs],
    pub app_rows: &'a [Span],
    pub screen_segs: &'a [Span],
    /// The local days that have a focus session row.
    pub focus_days: &'a [i64],
    pub limits: &'a [LimitIn],
    /// The shown name of each app key.
    pub names: &'a BTreeMap<String, String>,
    pub goal_minutes: Option<i64>,
    /// The wind-down window, in minutes after local midnight (the default 21:00 to 07:00 when none is set).
    pub winddown_start_min: i64,
    pub winddown_end_min: i64,
}

/// The insights that a face shows: the findings in the fixed order, the dismissed ones left out, at most [`MAX_SHOWN`].
/// `dismissed` holds the id and the local day of each dismissal.
pub fn visible(mut findings: Vec<Finding>, dismissed: &[(String, i64)], today: i64) -> Vec<Finding> {
    findings.sort_by_key(|f| rank(f.id));
    findings.retain(|f| !is_dismissed(dismissed, f.id, today));
    findings.truncate(MAX_SHOWN);
    findings
}

/// Whether an insight is hidden on `today`: dismissed on day D, hidden through day D + 6.
pub fn is_dismissed(dismissed: &[(String, i64)], id: &str, today: i64) -> bool {
    dismissed.iter().any(|(d, day)| d == id && today < day + DISMISS_DAYS)
}

/// Read the setting `device.insights.dismissed`: `id=day;id=day`. A part that is not of this shape is left out.
pub fn parse_dismissed(text: &str) -> Vec<(String, i64)> {
    text.split(';')
        .filter_map(|part| {
            let (id, day) = part.split_once('=')?;
            let day: i64 = day.trim().parse().ok()?;
            let id = id.trim();
            if id.is_empty() { None } else { Some((id.to_string(), day)) }
        })
        .collect()
}

/// Write the setting text. A dismissal that has ended on `today` is not kept.
pub fn format_dismissed(dismissed: &[(String, i64)], today: i64) -> String {
    dismissed
        .iter()
        .filter(|(_, day)| today < day + DISMISS_DAYS)
        .map(|(id, day)| format!("{id}={day}"))
        .collect::<Vec<_>>()
        .join(";")
}

/// The list with one more dismissal: an older dismissal of the same id is replaced.
pub fn with_dismissal(dismissed: &[(String, i64)], id: &str, today: i64) -> Vec<(String, i64)> {
    let mut list: Vec<(String, i64)> = dismissed.iter().filter(|(d, _)| d != id).cloned().collect();
    list.push((id.to_string(), today));
    list
}
