//! The live view: "today so far" with the open rows counted up to the asked moment.
//!
//! Port of `Services/LiveUsageProvider.cs` and of `AppUsageTracker.GetSessionsForRange` (2.6.0). The closed rows
//! come from the daily totals of the store (`day_total.screen_ms`, `day_app`); the open rows come from
//! `Core::open_rows`. An open row counts from its start (or from local midnight, when it started yesterday) to the
//! asked moment, which is its start plus the monotonic time that passed.

use crate::counting::{AppInfo, OpenRowView, RowTable};
use crate::time::local_midnight_utc;
use pulse_types::model::AppKey;

/// What the store holds for one app and one day: `day_app.ms`, with the name of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedApp {
    pub app: AppInfo,
    pub ms: i64,
}

/// An open row, as a face holds it. `closed` is true when a save closed the row after the face took it (the
/// row is then in the persisted totals, and must not count twice: test
/// `SegmentSavedDuringRefresh_IsNotCountedTwice`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveRow {
    pub table: RowTable,
    pub app: Option<AppInfo>,
    pub start_mono_ms: u64,
    pub start_ms: i64,
    pub closed: bool,
}

impl From<&OpenRowView> for LiveRow {
    fn from(v: &OpenRowView) -> LiveRow {
        LiveRow { table: v.table, app: v.app.clone(), start_mono_ms: v.start_mono_ms, start_ms: v.start_ms, closed: false }
    }
}

impl LiveRow {
    /// The end of the row now: its start plus the monotonic time that passed.
    fn end_ms(&self, now_mono_ms: u64) -> i64 {
        self.start_ms + now_mono_ms.saturating_sub(self.start_mono_ms) as i64
    }

    /// The part of the row inside `[from_ms, to_ms)`, if it is not empty.
    fn clipped(&self, now_mono_ms: u64, from_ms: i64, to_ms: i64) -> Option<(i64, i64)> {
        let start = self.start_ms.max(from_ms);
        let end = self.end_ms(now_mono_ms).min(to_ms);
        (end > start).then_some((start, end))
    }
}

/// The time of one app today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppTime {
    pub app: AppInfo,
    pub ms: i64,
}

/// "Today so far".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodayView {
    pub screen_ms: i64,
    /// Longest first (2.x `OrderByDescending`, stable).
    pub apps: Vec<AppTime>,
    /// The sum of `apps`. It is not the screen time (as in 2.x).
    pub app_ms: i64,
}

/// `CombineTodayActiveTime`: the live value when there is one, else the saved one. (The live value of 2.x holds the
/// saved time already.)
pub fn combine_today_active_time(live_ms: Option<i64>, persisted_ms: i64) -> i64 {
    live_ms.unwrap_or(persisted_ms)
}

/// `CombineTodayAppEntries`: the saved time per app plus the open app rows, grouped by the key of the app, longest
/// first. Entries with an empty key are dropped (2.x drops the group with the empty key). The name and path of a
/// group come from its first entry, saved rows first.
pub fn combine_today_app_entries(
    day: i64,
    off_min: i32,
    now_mono_ms: u64,
    persisted: &[PersistedApp],
    live: &[LiveRow],
) -> Vec<AppTime> {
    let from = local_midnight_utc(day, off_min);
    let to = local_midnight_utc(day + 1, off_min);
    let mut groups: Vec<AppTime> = Vec::new();
    let mut add = |app: &AppInfo, ms: i64| {
        let key = app.key.as_str();
        if key.is_empty() {
            return;
        }
        match groups.iter_mut().find(|g| g.app.key.as_str().eq_ignore_ascii_case(key)) {
            Some(g) => g.ms += ms,
            None => groups.push(AppTime { app: app.clone(), ms }),
        }
    };
    for p in persisted {
        add(&p.app, p.ms);
    }
    for row in live {
        if row.closed || row.table != RowTable::AppUse {
            continue;
        }
        if let (Some(app), Some((s, e))) = (&row.app, row.clipped(now_mono_ms, from, to)) {
            add(app, e - s);
        }
    }
    groups.sort_by(|a, b| b.ms.cmp(&a.ms));
    groups
}

/// Today's screen time and app time. `persisted_screen_ms` is `day_total.screen_ms` of the closed rows;
/// `persisted_apps` is `day_app` of today.
pub fn today_so_far(
    day: i64,
    off_min: i32,
    now_mono_ms: u64,
    persisted_screen_ms: i64,
    persisted_apps: &[PersistedApp],
    live: &[LiveRow],
) -> TodayView {
    let from = local_midnight_utc(day, off_min);
    let to = local_midnight_utc(day + 1, off_min);
    let live_screen: i64 = live
        .iter()
        .filter(|r| !r.closed && r.table == RowTable::ScreenSeg)
        .filter_map(|r| r.clipped(now_mono_ms, from, to))
        .map(|(s, e)| e - s)
        .sum();
    let apps = combine_today_app_entries(day, off_min, now_mono_ms, persisted_apps, live);
    let app_ms = apps.iter().map(|a| a.ms).sum();
    TodayView {
        screen_ms: combine_today_active_time(Some(persisted_screen_ms + live_screen), persisted_screen_ms),
        apps,
        app_ms,
    }
}

/// One open app row cut to a range of days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeRow {
    pub key: AppKey,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// `AppUsageTracker.GetSessionsForRange`, the live part: the open app row cut to the local days
/// `first_day..=last_day`, or nothing when the cut is empty. The row is cut at both ends: at the start of the first
/// day and at the end of the last day.
pub fn live_app_rows_for_range(
    live: &[LiveRow],
    now_mono_ms: u64,
    first_day: i64,
    last_day: i64,
    off_min: i32,
) -> Vec<RangeRow> {
    let from = local_midnight_utc(first_day, off_min);
    let to = local_midnight_utc(last_day + 1, off_min);
    live.iter()
        .filter(|r| !r.closed && r.table == RowTable::AppUse)
        .filter_map(|r| {
            let app = r.app.as_ref()?;
            let (s, e) = r.clipped(now_mono_ms, from, to)?;
            Some(RangeRow { key: app.key.clone(), start_ms: s, end_ms: e })
        })
        .collect()
}
