//! Reports: today, the week, the top apps, the category split, the focus and sound totals, goal progress and the
//! compact time text. Pure logic: the caller gives plain values in the shapes of `spec/data-format.md`
//! (the rows of `day_total` and `day_app`, the category rows, the goal setting and "now"), and the functions give
//! back the shapes of the door answers (`usage.today`, `usage.range`, `usage.week`, `usage.apps`). Nothing here
//! reads the file, the clock or the system.
//!
//! Port of `Services/ReportService.cs`, `LiveUsageProvider.cs`, `GoalService.cs` (progress part),
//! `CategoryRuleService.cs`, `AppNameService.cs`, `Helpers/TimeFormatHelper.cs`, `Helpers/AppUsageMetrics.cs` and
//! `Helpers/WeekNavigationHelper.cs` of Pulse 2.6.0. The rule of the card is: port the behaviour, do not improve it.
//! Where a number looks odd (truncation, the average over 7, a sort that keeps the first-seen order, a category key
//! that is cut a second time) the code says so, and a test keeps it.
//!
//! What is NOT here, on purpose:
//! - The part of `AppNameService.GetDisplayName` that reads the description of a program file. It is a system part
//!   item (the helper gives the display name at the time of use). See [`names`].
//! - Translated text. A function gives a key and numbers (see [`goal::GoalText`]); the only text made here is the
//!   English compact time of [`format`], which 2.x builds from three fixed strings.
//! - The goal reminder rule (`IsReminderDue`):.
//!
//! Units: the store keeps milliseconds; 2.x kept `TimeSpan` ticks and whole seconds. A day of screen time is cut to
//! whole seconds (2.x `AccumulatedActiveSeconds` is a whole number), an app total is cut to whole seconds once, after
//! the sum of the range (data-format 3.6, "why ms and not seconds").

pub mod apps;
pub mod calendar;
pub mod categories;
pub mod days;
pub mod format;
pub mod goal;
pub mod metrics;
pub mod names;
pub mod screen;
pub mod today;

pub use apps::{
    focus_vs_leisure, live_app_days, today_app_entries, top_apps, usage_apps, usage_apps_with, AppDay, CategoryTimes, TodayAppEntry,
    TopApp,
};
pub use categories::{
    apply_rules_to_uncategorized, suggested_category, CategoryLookup, CategoryRow, CategorySuggestion, CATEGORY_RULES,
};
pub use goal::{goal_progress, goal_text, goal_view, GoalText, GoalView};
pub use screen::{
    daily_trend, range_report, today_sound_totals, week_change_line, week_report, week_report_with, DayScreen, DayTotals, LiveSound,
    SoundMs, TodayScreen, WeekChangeLine, WeekReport,
};
pub use today::{today_facts, usage_today, usage_today_with, TodayFacts};

/// Whole seconds of a number of milliseconds, cut towards zero (2.x `(int)` of a number of seconds).
pub(crate) fn whole_seconds(ms: i64) -> i64 {
    ms / 1000
}

/// A number of seconds for a door field of type `u32`. A negative number gives 0; a number too big for `u32` gives
/// the biggest value (no real total comes near it: 366 days are 31.6 million seconds).
pub(crate) fn door_seconds(seconds: i64) -> u32 {
    u32::try_from(seconds.max(0)).unwrap_or(u32::MAX)
}

/// A local date for a door field. A day number outside the years 0000 to 9999 is cut to the nearest one (a real day
/// number is never there), so that the date always has the shape the door asks for.
pub(crate) fn local_date(day: i64) -> pulse_types::model::LocalDate {
    let first = crate::time::days_from_civil(0, 1, 1);
    let last = crate::time::days_from_civil(9999, 12, 31);
    pulse_types::model::LocalDate::new(&crate::time::format_day(day.clamp(first, last)))
        .expect("a day between 0000-01-01 and 9999-12-31 is a valid local date")
}
