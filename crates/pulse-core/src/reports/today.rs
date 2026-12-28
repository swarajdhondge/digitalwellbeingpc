//! The answer of `usage.today`: the live screen time, the goal, the top 5 apps and the split by category.
//! Port of the numbers that the Dashboard and `pulse today` show (`LiveUsageProvider`, `GoalService`,
//! `ReportService.GetTopAppsForPeriod` and `GetFocusVsLeisureTime` for one day).

use pulse_types::model::Stamp;
use pulse_types::read::UsageTodayResult;

use super::apps::{focus_vs_leisure, top_apps, AppDay, TopApp};
use super::categories::CategoryLookup;
use super::goal::goal_view;
use super::metrics::{break_gaps, calculate, screen_sessions, AppSpan};
use super::screen::DayTotals;
use super::{door_seconds, local_date, whole_seconds};
use crate::live::combine_today_active_time;
use crate::time::local_day;

/// The number of apps in `usage.today` (the default top of `GetTopAppsForPeriod`).
pub const TODAY_TOP_APPS: usize = 5;

/// The four numbers of the facts card that need the rows of the day (not the totals): see [`today_facts`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TodayFacts {
    pub breaks_taken: u32,
    pub app_switches: u32,
    pub average_focus_seconds: f64,
    pub longest_focus_seconds: u32,
    /// The screen sessions of the day and the longest (in whole seconds, cut): see [`screen_sessions`].
    pub screen_sessions: u32,
    pub longest_session_seconds: u32,
    /// When the last break of the day ended (UTC ms); `None` when none was taken.
    pub last_break_ms: Option<i64>,
}

/// Port of the facts of 2.6.0: `AppUsageMetrics.Calculate` over the app rows of the day (switches, average and
/// longest stretch; the longest is cut to whole seconds) and the breaks of `ScreenViewModel.UpdateQuickStats`
/// over the screen rows of the day.
///
/// `screen` are `(start_ms, end_ms)` of the screen rows. `apps` are the app rows (closed rows and the open row cut at
/// `now_ms`).
pub fn today_facts(screen: &[(i64, i64)], apps: &[AppSpan]) -> TodayFacts {
    let m = calculate(apps, None, 0);
    let (sessions, longest_session_ms) = screen_sessions(screen);
    TodayFacts {
        screen_sessions: sessions,
        longest_session_seconds: door_seconds(longest_session_ms / 1000),
        breaks_taken: break_gaps(screen).len() as u32,
        last_break_ms: break_gaps(screen).last().map(|g| g.1),
        app_switches: m.switch_count,
        average_focus_seconds: m.average_focus_seconds,
        longest_focus_seconds: door_seconds(m.longest_focus_ms / 1000),
    }
}

/// `usage.today` for `now`, with the four facts at 0.
///
/// - `live_screen_ms` is today's screen time with the open row counted (`live::today_so_far.screen_ms`);
///   `None` gives the saved row of today, or 0 (`CombineTodayActiveTime`).
/// - `day_rows` are the rows of `day_total`; `app_rows` are the rows of `day_app` of today plus the open rows of
///   [`super::live_app_days`]; `goal_minutes` is the goal setting (`None`: no goal).
/// - `screen_seconds` is the live value cut to whole seconds; the goal is worked out from the live value in ms (as
///   2.x does with its `TimeSpan`).
pub fn usage_today(
    now: Stamp,
    live_screen_ms: Option<i64>,
    day_rows: &[DayTotals],
    app_rows: &[AppDay],
    categories: &CategoryLookup,
    goal_minutes: Option<u32>,
) -> UsageTodayResult {
    usage_today_with(now, live_screen_ms, day_rows, app_rows, categories, goal_minutes, TodayFacts::default())
}

/// `usage.today` for `now` with the facts of [`today_facts`].
pub fn usage_today_with(
    now: Stamp,
    live_screen_ms: Option<i64>,
    day_rows: &[DayTotals],
    app_rows: &[AppDay],
    categories: &CategoryLookup,
    goal_minutes: Option<u32>,
    facts: TodayFacts,
) -> UsageTodayResult {
    let today = local_day(now.utc_ms, now.offset_min);
    let saved_ms = day_rows.iter().find(|r| r.day == today).map_or(0, |r| r.screen_ms);
    let current_ms = combine_today_active_time(live_screen_ms, saved_ms);
    let screen_seconds = door_seconds(whole_seconds(current_ms));
    UsageTodayResult {
        day: local_date(today),
        as_of: now,
        screen_seconds,
        goal: goal_view(goal_minutes, current_ms).map(|g| g.to_door()),
        top_apps: top_apps(app_rows, today, today, categories, TODAY_TOP_APPS).iter().map(TopApp::to_door).collect(),
        categories: focus_vs_leisure(app_rows, today, today, categories).to_door(),
        breaks_taken: facts.breaks_taken,
        app_switches: facts.app_switches,
        average_focus_seconds: facts.average_focus_seconds,
        longest_focus_seconds: facts.longest_focus_seconds,
        front_app: None,
        screen_sessions: facts.screen_sessions,
        // 2.x: the longest session can never be more than the total of the day.
        longest_session_seconds: facts.longest_session_seconds.min(screen_seconds),
        last_break_ms: facts.last_break_ms,
    }
}
