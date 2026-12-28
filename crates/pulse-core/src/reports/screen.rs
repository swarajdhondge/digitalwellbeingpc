//! Screen time per day, for a range and for a week; the focus and sound totals. Port of
//! `ReportService.GetDailyScreenTimeTrend`, `GetWeekOverWeekComparison`, `GetWeeklyReport` (the totals),
//! `LiveUsageProvider.GetTodaySoundTotals` and the "same as last week" rule of `pulse week` (2.6.0).
//!
//! The input is the rows of `day_total` (`spec/data-format.md` 3.4), one for each local day of this PC.

use std::collections::BTreeMap;

use pulse_types::model::{CategorySplit, DayTotal, SoundTotals};
use pulse_types::read::{UsageRangeResult, UsageWeekResult};

use super::calendar::{add_days, week_end, week_start};
use super::{door_seconds, local_date, whole_seconds};
use crate::live::combine_today_active_time;

/// One row of `day_total`, the fields that reports use.
///
/// Only one row of a day counts: when a caller gives two rows for one day, the FIRST one is used for every field and
/// the others are ignored. (2.x takes the first `ScreenTimePeriod` row for a day of the trend, but counts a second
/// row twice in the sum of last week. Pulse 3 counts the first row only:. The store cannot
/// hold two rows for a day of one PC; a second row can only come from an import, and it goes to quarantine there.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DayTotals {
    pub day: i64,
    /// `screen_ms`: the screen time of the day that every face shows.
    pub screen_ms: i64,
    /// `listen_ms` and `harm_ms`: the sound totals of the day.
    pub listen_ms: i64,
    pub harm_ms: i64,
    /// `focus_n` and `focus_ms`: completed focus sessions of the day, with their time.
    pub focus_n: u32,
    pub focus_ms: i64,
}

fn first_row_per_day(rows: &[DayTotals]) -> BTreeMap<i64, &DayTotals> {
    let mut map = BTreeMap::new();
    for row in rows {
        map.entry(row.day).or_insert(row);
    }
    map
}

/// "Today" and its live value: the bucket of this day in a trend is the live value, not the saved row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TodayScreen {
    /// The local day number of today.
    pub day: i64,
    /// Today's screen time including the open row, in ms (`live::today_so_far.screen_ms`). `None`: no live
    /// source (as in a report with no running tracker): the saved row of today, or 0.
    pub live_ms: Option<i64>,
}

/// One day of a trend (`DailyScreenTime`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DayScreen {
    pub day: i64,
    /// A whole number of seconds.
    pub seconds: i64,
    /// `seconds / 3600`.
    pub hours: f64,
}

impl DayScreen {
    /// The entry of `days` in `usage.range` and `usage.week`.
    pub fn to_door(&self) -> DayTotal {
        DayTotal { day: local_date(self.day), screen_seconds: door_seconds(self.seconds), goal_minutes: None }
    }
}

/// `GetDailyScreenTimeTrend`: one entry for every day `from..=to`, also a day with no row (0). The seconds of a day
/// are the saved `screen_ms` cut to whole seconds; for today they are the live value (cut to whole seconds). Empty
/// when `from` is after `to`.
pub fn daily_trend(rows: &[DayTotals], from: i64, to: i64, today: Option<TodayScreen>) -> Vec<DayScreen> {
    let by_day = first_row_per_day(rows);
    (from..=to)
        .map(|day| {
            let saved_ms = by_day.get(&day).map_or(0, |r| r.screen_ms);
            let ms = match today {
                Some(t) if t.day == day => combine_today_active_time(t.live_ms, saved_ms),
                _ => saved_ms,
            };
            let seconds = whole_seconds(ms);
            DayScreen { day, seconds, hours: seconds as f64 / 3600.0 }
        })
        .collect()
}

/// The answer of `usage.range`: the trend of `from..=to` and its total. (The check of the range, `from` not after
/// `to` and at most `MAX_RANGE_DAYS`, is the job of the door.)
pub fn range_report(rows: &[DayTotals], from: i64, to: i64, today: Option<TodayScreen>) -> UsageRangeResult {
    let days = daily_trend(rows, from, to, today);
    let total: i64 = days.iter().map(|d| d.seconds).sum();
    UsageRangeResult {
        from: local_date(from),
        to: local_date(to),
        days: days.iter().map(DayScreen::to_door).collect(),
        total_seconds: total.max(0) as u64,
        earliest_day: None,
    }
}

/// The week report: the answer of `usage.week` and the last week's focus numbers that the door does not carry.
#[derive(Debug, Clone, PartialEq)]
pub struct WeekReport {
    pub result: UsageWeekResult,
    /// Completed focus sessions and their time (whole seconds) of the week before.
    pub last_week_focus_sessions: u32,
    pub last_week_focus_seconds: u32,
}

/// `GetWeeklyReport` and `GetWeekOverWeekComparison` for the week that holds `date`.
///
/// - The week runs Monday to Sunday; `days` always has 7 entries.
/// - `total_seconds` is the sum of the 7 day values (each cut to whole seconds, today live).
/// - `average_seconds` is the total divided by 7 (always 7, also for a week that is not over), not rounded.
/// - `last_week_seconds` is the sum of the saved day values of the 7 days before; it does not use the live value.
/// - `change_percent` is `(this - last) / last * 100`, and 0 when last week is 0.
/// - `improved` is true when this week is less than last week.
/// - The focus numbers are the completed sessions of the week (by the day of their start) and their time, cut to
///   whole seconds.
pub fn week_report(date: i64, rows: &[DayTotals], today: Option<TodayScreen>) -> WeekReport {
    week_report_with(date, rows, today, CategorySplit { work_seconds: 0, entertainment_seconds: 0, other_seconds: 0 })
}

/// [`week_report`] with the split of the week by category (`focus_vs_leisure` of the week, `.to_door`).
pub fn week_report_with(date: i64, rows: &[DayTotals], today: Option<TodayScreen>, categories: CategorySplit) -> WeekReport {
    let start = week_start(date);
    let end = week_end(date);
    let last_start = add_days(start, -7);
    let last_end = add_days(start, -1);
    let by_day = first_row_per_day(rows);

    let days = daily_trend(rows, start, end, today);
    let total: i64 = days.iter().map(|d| d.seconds).sum();
    let last_week: i64 = (last_start..=last_end).filter_map(|d| by_day.get(&d)).map(|r| whole_seconds(r.screen_ms)).sum();

    let focus = |from: i64, to: i64| -> (u32, i64) {
        let mut n = 0u32;
        let mut ms = 0i64;
        for row in (from..=to).filter_map(|d| by_day.get(&d)) {
            n += row.focus_n;
            ms += row.focus_ms;
        }
        (n, ms)
    };
    let (focus_n, focus_ms) = focus(start, end);
    let (last_focus_n, last_focus_ms) = focus(last_start, last_end);

    let change_percent = if last_week > 0 { ((total - last_week) as f64 / last_week as f64) * 100.0 } else { 0.0 };
    WeekReport {
        result: UsageWeekResult {
            week_start: local_date(start),
            week_end: local_date(end),
            days: days.iter().map(DayScreen::to_door).collect(),
            total_seconds: door_seconds(total),
            average_seconds: total as f64 / 7.0,
            last_week_seconds: door_seconds(last_week),
            change_percent,
            improved: total < last_week,
            focus_sessions_completed: focus_n,
            focus_seconds: door_seconds(whole_seconds(focus_ms)),
            categories,
        },
        last_week_focus_sessions: last_focus_n,
        last_week_focus_seconds: door_seconds(whole_seconds(last_focus_ms)),
    }
}

/// What `pulse week` prints under the totals.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WeekChangeLine {
    /// Nothing recorded last week: no comparison line.
    NoComparison,
    /// `Dashboard_SameAsLastWeek`: the change is less than 1 percent either way.
    SameAsLastWeek,
    /// `Dashboard_WeeklyChange`: an arrow (down when improved) and the percent without its sign. 2.x writes the
    /// number with `ToString("F0")`; the face rounds it.
    Changed { improved: bool, percent_abs: f64 },
}

/// The rule of `pulse week` (`CliApp.Week`): the comparison shows only when last week is above 0, and reads "same as
/// last week" when `|change| < 1`.
pub fn week_change_line(last_week_seconds: u32, change_percent: f64, improved: bool) -> WeekChangeLine {
    if last_week_seconds == 0 {
        WeekChangeLine::NoComparison
    } else if change_percent.abs() < 1.0 {
        WeekChangeLine::SameAsLastWeek
    } else {
        WeekChangeLine::Changed { improved, percent_abs: change_percent.abs() }
    }
}

/// The sound session that is open now (the live one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveSound {
    /// The local day number of its start.
    pub start_day: i64,
    pub listen_ms: i64,
    pub harm_ms: i64,
}

/// Sound time in ms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SoundMs {
    pub listening_ms: i64,
    pub harmful_ms: i64,
}

impl SoundMs {
    /// The `totals` of `usage.sound`: whole seconds, cut.
    pub fn to_door(&self) -> SoundTotals {
        SoundTotals {
            listening_seconds: door_seconds(whole_seconds(self.listening_ms)),
            harmful_seconds: door_seconds(whole_seconds(self.harmful_ms)),
        }
    }
}

/// `GetTodaySoundTotals`: the sum of the sound rows that started today (the row `day_total` of today) plus the live
/// session when it started today.
pub fn today_sound_totals(today: i64, rows: &[DayTotals], live: Option<LiveSound>) -> SoundMs {
    let by_day = first_row_per_day(rows);
    let mut totals = by_day
        .get(&today)
        .map_or(SoundMs::default(), |r| SoundMs { listening_ms: r.listen_ms, harmful_ms: r.harm_ms });
    if let Some(live) = live.filter(|l| l.start_day == today) {
        totals.listening_ms += live.listen_ms;
        totals.harmful_ms += live.harm_ms;
    }
    totals
}
