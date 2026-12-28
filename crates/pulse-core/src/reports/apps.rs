//! Per app: the top apps of a period, today's app list, and the split by category.
//!
//! Port of `ReportService.GetTopAppsForPeriod`, `GetFocusVsLeisureTime` and `LiveUsageProvider.GroupAppEntries`.
//! The caller gives the rows of `day_app` of the range (joined with `app`) plus the open rows of the live part
//! ([`live_app_days`]); nothing here reads a file.

use std::collections::HashMap;

use pulse_types::model::{AppKey, AppUsage, Category, CategorySplit};
use pulse_types::read::UsageAppsResult;

use super::categories::CategoryLookup;
use super::metrics::{calculate, AppSpan};
use super::names::{display_name, upper_one};
use super::{door_seconds, local_date, whole_seconds};
use crate::counting::RowTable;
use crate::identity::normalize_key_pair;
use crate::live::{live_app_rows_for_range, LiveRow};
use crate::time::local_day;

/// One app on one local day: a row of `day_app` joined with its `app` row (`spec/data-format.md` 3.4).
///
/// The rows of a range are given in the order of the store: by day, and inside a day in the order of `app.id` (the
/// order in which the apps were first seen). That is the "first-seen order" that keeps a tie in seconds stable. (2.x
/// orders by the row id of the single usage rows, so a tie of two apps on one day can come out the other way round.
/// See the report of.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDay {
    /// The local day number of the rows.
    pub day: i64,
    /// The normalized key. `None` is the empty key: 2.x keeps such rows but hides them from the top list.
    pub key: Option<AppKey>,
    /// `app.name`.
    pub name: String,
    /// `app.path`, empty when unknown.
    pub path: String,
    /// `app.flags` bit 1: the name is still the raw 2.x process name, so the display name rules apply to it. A name
    /// that the helper gave is shown as it is.
    pub name_is_raw: bool,
    /// `day_app.ms`.
    pub ms: i64,
}

impl AppDay {
    /// A row as the import of a 2.x row makes it: the key is `NormalizeKey(path, name)`, the name is raw.
    pub fn new(day: i64, executable_path: &str, app_name: &str, ms: i64) -> AppDay {
        AppDay::with_key(day, &normalize_key_pair(Some(executable_path), Some(app_name)), app_name, executable_path, true, ms)
    }

    /// A row with the key as the store holds it. An empty key (or one with a space at an end, which the store never
    /// writes) is the empty key.
    pub fn with_key(day: i64, key: &str, name: &str, path: &str, name_is_raw: bool, ms: i64) -> AppDay {
        AppDay { day, key: AppKey::new(key).ok(), name: name.to_string(), path: path.to_string(), name_is_raw, ms }
    }

    /// The text to show for the app: the display name rules for a raw name, the name itself otherwise.
    pub fn shown_name(&self) -> String {
        if self.name_is_raw { display_name(&self.name) } else { self.name.clone() }
    }
}

/// The open app rows of the live part, cut to the days `first_day..=last_day`, as rows of one day each. The cut is
/// that of [`live_app_rows_for_range`]. `names_are_raw` says whether the name of the open app is a raw process name
/// (the system part names it; see [`AppDay::name_is_raw`]).
pub fn live_app_days(
    live: &[LiveRow],
    now_mono_ms: u64,
    first_day: i64,
    last_day: i64,
    off_min: i32,
    names_are_raw: bool,
) -> Vec<AppDay> {
    live_app_rows_for_range(live, now_mono_ms, first_day, last_day, off_min)
        .into_iter()
        .filter_map(|r| {
            // The row came from an open app row with this key, so the search always finds it.
            let app = live
                .iter()
                .filter(|l| !l.closed && l.table == RowTable::AppUse)
                .filter_map(|l| l.app.as_ref())
                .find(|a| a.key == r.key)?;
            Some(AppDay {
                day: local_day(r.start_ms, off_min),
                key: Some(r.key),
                name: app.name.clone(),
                path: app.path.clone().unwrap_or_default(),
                name_is_raw: names_are_raw,
                ms: r.end_ms - r.start_ms,
            })
        })
        .collect()
}

/// One group of rows with one key.
struct Group {
    key: AppKey,
    name: String,
    path: String,
    name_is_raw: bool,
    ms: i64,
}

/// The groups of the rows of `from..=to`, in the order in which the keys first appear. The name, the path and the
/// flag come from the first row of a group. Rows with the empty key are dropped (2.x `Where(g => g.Key.Length > 0)`).
fn groups_in_range(rows: &[AppDay], from: i64, to: i64) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for row in rows.iter().filter(|r| r.day >= from && r.day <= to) {
        let Some(key) = &row.key else { continue };
        match index.get(key.as_str()) {
            Some(&i) => groups[i].ms += row.ms,
            None => {
                index.insert(key.as_str().to_string(), groups.len());
                groups.push(Group {
                    key: key.clone(),
                    name: row.name.clone(),
                    path: row.path.clone(),
                    name_is_raw: row.name_is_raw,
                    ms: row.ms,
                });
            }
        }
    }
    groups
}

/// One line of the top list.
#[derive(Debug, Clone, PartialEq)]
pub struct TopApp {
    pub key: AppKey,
    /// The display name.
    pub name: String,
    /// The path of the program (for the icon), empty when unknown.
    pub path: String,
    /// The time of the range, cut to whole seconds once.
    pub seconds: i64,
    pub category: Category,
    /// `seconds` against the sum of the apps shown, 0 to 100.
    pub percent: f64,
    /// `seconds` against the largest app shown, 0 to 100.
    pub percent_of_max: f64,
}

impl TopApp {
    /// The line as the door shows it (`usage.apps`, `usage.today`).
    pub fn to_door(&self) -> AppUsage {
        AppUsage {
            app: self.key.clone(),
            name: self.name.clone(),
            seconds: door_seconds(self.seconds),
            category: self.category,
            percent: self.percent,
            percent_of_max: self.percent_of_max,
        }
    }
}

/// `GetTopAppsForPeriod`: the apps of the days `from..=to`, longest first, at most `top`.
///
/// - Group by key; drop the empty key. The seconds of a group are the sum of its `ms` cut to whole seconds (once).
/// - Drop a group with 0 seconds. Sort by seconds from high to low; the sort is stable, so a tie keeps the order in
///   which the apps first appear. Keep `top` (2.x default 5).
/// - `percent` is `seconds / (sum of the shown) * 100`; `percent_of_max` is `seconds / (the first, largest) * 100`.
///   Neither is rounded. The percents of the shown apps do not add to 100 when apps were cut off, and are only
///   near 100 by chance otherwise.
/// - The category comes from the lookup by the group key (an app with no row is uncategorized).
pub fn top_apps(rows: &[AppDay], from: i64, to: i64, categories: &CategoryLookup, top: usize) -> Vec<TopApp> {
    let mut apps: Vec<TopApp> = groups_in_range(rows, from, to)
        .into_iter()
        .map(|g| TopApp {
            seconds: whole_seconds(g.ms),
            category: categories.get(g.key.as_str()),
            name: if g.name_is_raw { display_name(&g.name) } else { g.name },
            path: g.path,
            key: g.key,
            percent: 0.0,
            percent_of_max: 0.0,
        })
        .filter(|a| a.seconds > 0)
        .collect();
    apps.sort_by(|a, b| b.seconds.cmp(&a.seconds));
    apps.truncate(top);

    let total_top: i64 = apps.iter().map(|a| a.seconds).sum();
    let max_seconds = apps.first().map(|a| a.seconds).unwrap_or(1);
    for app in &mut apps {
        app.percent = if total_top > 0 { (app.seconds as f64 / total_top as f64) * 100.0 } else { 0.0 };
        app.percent_of_max = if max_seconds > 0 { (app.seconds as f64 / max_seconds as f64) * 100.0 } else { 0.0 };
    }
    apps
}

/// The answer of `usage.apps` for the days `from..=to`.
pub fn usage_apps(rows: &[AppDay], from: i64, to: i64, categories: &CategoryLookup, top: usize) -> UsageAppsResult {
    let apps = top_apps(rows, from, to, categories, top);
    let total: i64 = apps.iter().map(|a| a.seconds).sum();
    UsageAppsResult {
        from: local_date(from),
        to: local_date(to),
        total_seconds: door_seconds(total),
        apps: apps.iter().map(TopApp::to_door).collect(),
        app_switches: 0,
        average_focus_seconds: 0.0,
        longest_focus_seconds: 0,
    }
}

/// [`usage_apps`] with the focus numbers of the whole range: `spans` are the app rows of `from..=to` (the open row cut at
/// now), and `AppUsageMetrics.Calculate` gives the switches, the average and the longest stretch (rules of
/// [`super::metrics::calculate`]; the longest is cut to whole seconds). They do not depend on `top`.
pub fn usage_apps_with(rows: &[AppDay], from: i64, to: i64, categories: &CategoryLookup, top: usize, spans: &[AppSpan]) -> UsageAppsResult {
    let mut result = usage_apps(rows, from, to, categories, top);
    let m = calculate(spans, None, 0);
    result.app_switches = m.switch_count;
    result.average_focus_seconds = m.average_focus_seconds;
    result.longest_focus_seconds = door_seconds(m.longest_focus_ms / 1000);
    result
}

/// One app's time today (`TodayAppEntry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodayAppEntry {
    pub key: AppKey,
    /// `app.name`; use [`TodayAppEntry::shown_name`] to show it.
    pub name: String,
    pub path: String,
    pub name_is_raw: bool,
    /// The exact time in ms (not cut to seconds).
    pub ms: i64,
}

impl TodayAppEntry {
    pub fn shown_name(&self) -> String {
        if self.name_is_raw { display_name(&self.name) } else { self.name.clone() }
    }
}

/// `LiveUsageProvider.GroupAppEntries` for the rows of the day `day`: group by key (ignoring case), drop the empty
/// key, name and path of the first row, the sum in ms, the longest first (stable). A group of 0 ms stays in the list
/// (unlike the top list).
pub fn today_app_entries(rows: &[AppDay], day: i64) -> Vec<TodayAppEntry> {
    let mut entries: Vec<TodayAppEntry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for row in rows.iter().filter(|r| r.day == day) {
        let Some(key) = &row.key else { continue };
        let folded: String = key.as_str().chars().map(upper_one).collect();
        match index.get(&folded) {
            Some(&i) => entries[i].ms += row.ms,
            None => {
                index.insert(folded, entries.len());
                entries.push(TodayAppEntry {
                    key: key.clone(),
                    name: row.name.clone(),
                    path: row.path.clone(),
                    name_is_raw: row.name_is_raw,
                    ms: row.ms,
                });
            }
        }
    }
    entries.sort_by(|a, b| b.ms.cmp(&a.ms));
    entries
}

/// The time of a range by category (`FocusLeisureComparison`): work (2.x "focus"), entertainment ("leisure"), other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CategoryTimes {
    pub work_ms: i64,
    pub entertainment_ms: i64,
    pub other_ms: i64,
}

impl CategoryTimes {
    pub fn total_ms(&self) -> i64 {
        self.work_ms + self.entertainment_ms + self.other_ms
    }

    fn percent(&self, part_ms: i64) -> f64 {
        let total = self.total_ms() as f64 / 1000.0;
        if total > 0.0 { (part_ms as f64 / 1000.0 / total) * 100.0 } else { 0.0 }
    }

    /// `FocusPercentage`: work against the total, 0 when the total is 0.
    pub fn work_percent(&self) -> f64 {
        self.percent(self.work_ms)
    }

    pub fn entertainment_percent(&self) -> f64 {
        self.percent(self.entertainment_ms)
    }

    pub fn other_percent(&self) -> f64 {
        self.percent(self.other_ms)
    }

    /// The split as the door shows it (`usage.today`): whole seconds, cut.
    pub fn to_door(&self) -> CategorySplit {
        CategorySplit {
            work_seconds: door_seconds(whole_seconds(self.work_ms)),
            entertainment_seconds: door_seconds(whole_seconds(self.entertainment_ms)),
            other_seconds: door_seconds(whole_seconds(self.other_ms)),
        }
    }
}

/// `GetFocusVsLeisureTime`: each row goes to the category of its key; work to `work`, entertainment to
/// `entertainment`, every other case (also no row, also an uncategorized row) to `other`. Unlike the top list, a row
/// with the empty key is not dropped: its time goes to `other`.
pub fn focus_vs_leisure(rows: &[AppDay], from: i64, to: i64, categories: &CategoryLookup) -> CategoryTimes {
    let mut times = CategoryTimes::default();
    for row in rows.iter().filter(|r| r.day >= from && r.day <= to) {
        let category = row.key.as_ref().map(|k| categories.get(k.as_str())).unwrap_or(Category::Uncategorized);
        match category {
            Category::Work => times.work_ms += row.ms,
            Category::Entertainment => times.entertainment_ms += row.ms,
            _ => times.other_ms += row.ms,
        }
    }
    times
}
