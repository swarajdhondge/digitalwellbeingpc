//! The read side: the usage view for the rule engines, and the answers of the read calls (door E.2).
//!
//! The counting core and the engines never read the store. This module builds `UsageView` from the closed rows (the
//! daily totals of the store) and the open rows (`Core::open_rows`), as an earlier step asked, and gives the reports of
//! the rows they need.

use super::linking::PcScope;
use super::{stamp, Brain, User};
use pulse_core::counting::{Moment, RowTable, TrackingState};
use pulse_core::live::{today_so_far, LiveRow, PersistedApp, TodayView};
use pulse_core::reports::{
    focus_vs_leisure, live_app_days, range_report, today_facts, usage_apps_with, usage_today_with, week_report_with, AppDay, CategoryLookup, CategoryRow, DayTotals,
    TodayScreen,
};
use pulse_core::reports::days::{day_calc, format_goal_history, goal_on, parse_goal_history, with_goal_change};
use pulse_core::reports::metrics::AppSpan;
use pulse_core::joint::{joint_screen_day, Aliases, AliasRow, AliasState as JointAliasState, ImpDay, PcSelect, Seg};
use pulse_core::rules::UsageView;
use pulse_core::time::{local_day, parse_day, MS_PER_DAY};
use pulse_store::{Store, StoreError, UsageTable};
use pulse_types::model::*;
use pulse_types::read::*;
use std::collections::BTreeMap;

type R<T> = Result<T, StoreError>;

/// The setting that holds the goal in force on each day: `day=minutes;day=minutes` (data-format 3.5).
pub(crate) const GOAL_HISTORY_KEY: &str = "device.goal.history";

/// The usage of the day, as the rule engines read it.
pub struct Snap {
    pub today: TodayView,
    pub counting: bool,
    pub current: Option<(AppKey, String)>,
    /// The time of each app today on the other PCs of the same person: the closed day totals of their devices.
    pub others: Vec<(AppKey, i64)>,
    /// The alias groups of the person, read only while another PC is linked (a limit counts one app across PCs).
    pub aliases: Aliases,
    /// A store read failed: the numbers are zero for this step. The caller logs it.
    pub error: Option<String>,
}

impl Snap {
    pub fn empty() -> Snap {
        Snap { today: TodayView { screen_ms: 0, apps: Vec::new(), app_ms: 0 }, counting: false, current: None, others: Vec::new(), aliases: Aliases::default(), error: None }
    }
}

impl UsageView for Snap {
    fn screen_ms_today(&self) -> i64 {
        self.today.screen_ms
    }
    fn screen_counting(&self) -> bool {
        self.counting
    }
    fn app_ms_today(&self, app: &AppKey) -> i64 {
        self.today.apps.iter().filter(|a| a.app.key.as_str().eq_ignore_ascii_case(app.as_str())).map(|a| a.ms).sum()
    }
    fn current_app(&self) -> Option<(AppKey, String)> {
        self.current.clone()
    }
    fn apps_ms_today(&self) -> Vec<(AppKey, i64)> {
        self.today.apps.iter().map(|a| (a.app.key.clone(), a.ms)).collect()
    }
    fn other_pcs_apps_ms_today(&self) -> Vec<(AppKey, i64)> {
        self.others.clone()
    }
    fn aliases(&self) -> Aliases {
        self.aliases.clone()
    }
}

fn live_rows(user: &User) -> Vec<LiveRow> {
    user.core.open_rows().iter().map(Into::into).collect()
}

fn link_to_store(e: pulse_link::LinkError) -> StoreError {
    match e {
        pulse_link::LinkError::Store(s) => s,
        other => StoreError::BadArgument(other.to_string()),
    }
}

fn persisted_apps(store: &Store, uid: i64, day: i64, devs: &[i64]) -> R<Vec<PersistedApp>> {
    let mut out = Vec::new();
    for r in store.day_apps(uid, day, day)?.into_iter().filter(|r| devs.contains(&r.dev)) {
        if let Ok(key) = AppKey::new(&r.app_key) {
            out.push(PersistedApp { app: pulse_core::counting::AppInfo { key, name: r.app_name, path: None }, ms: r.ms });
        }
    }
    Ok(out)
}

/// Today's usage for the engines: `UsageView` from `Core::open_rows`, `Core::state` and `live::today_so_far`.
pub fn snapshot(store: &Store, user: &User, m: Moment) -> Snap {
    let day = local_day(m.utc_ms, m.offset_min);
    let mut error = None;
    // The devices that mean this PC (flag 1 or 2); the rows of another PC of the person are not this PC's time (spec/linking.md 3.4).
    let devs = pulse_link::own_devs(store).unwrap_or_else(|e| {
        error = Some(e.to_string());
        Vec::new()
    });
    let screen = match store.day_totals(user.store_id, day, day) {
        Ok(rows) => rows.iter().find(|r| devs.contains(&r.dev)).map_or(0, |r| r.screen_ms),
        Err(e) => {
            error = Some(e.to_string());
            0
        }
    };
    let persisted = persisted_apps(store, user.store_id, day, &devs).unwrap_or_else(|e| {
        error = Some(e.to_string());
        Vec::new()
    });
    let others = other_pcs_apps(store, user.store_id, day).unwrap_or_else(|e| {
        error = Some(e.to_string());
        Vec::new()
    });
    let aliases = if others.is_empty() {
        Aliases::default()
    } else {
        alias_rows(store, user.store_id).unwrap_or_else(|e| {
            error = Some(e.to_string());
            Aliases::default()
        })
    };
    let live = if user.counting_on { live_rows(user) } else { Vec::new() };
    let today = today_so_far(day, m.offset_min, m.mono_ms, screen, &persisted, &live);
    let current = if user.counting_on {
        user.core.open_rows().into_iter().find(|r| r.table == RowTable::AppUse).and_then(|r| r.app).map(|a| (a.key, a.name))
    } else {
        None
    };
    Snap { today, counting: user.counting_on && user.core.state() == TrackingState::Active, current, others, aliases, error }
}

/// The alias groups of a person as the limits read them.
fn alias_rows(store: &Store, uid: i64) -> R<Aliases> {
    let mut rows = Vec::new();
    for g in pulse_link::alias_groups(store, uid).map_err(link_to_store)? {
        let state = match g.state {
            pulse_link::ALIAS_CONFIRMED => JointAliasState::Confirmed,
            pulse_link::ALIAS_REFUSED => JointAliasState::Refused,
            _ => JointAliasState::Proposed,
        };
        rows.extend(g.apps.into_iter().map(|a| AliasRow { app_key: a.key, group_key: g.group.clone(), state }));
    }
    Ok(Aliases::new(&rows))
}

/// The closed time of each app today on the other PCs of the same person (their `day_app` rows), for the limits.
fn other_pcs_apps(store: &Store, uid: i64, day: i64) -> R<Vec<(AppKey, i64)>> {
    let others: Vec<i64> = pulse_link::self_pcs(store).map_err(link_to_store)?.into_iter().map(|(_, d)| d).collect();
    if others.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_key: BTreeMap<String, i64> = BTreeMap::new();
    for r in store.day_apps(uid, day, day)?.into_iter().filter(|r| others.contains(&r.dev)) {
        *by_key.entry(r.app_key).or_insert(0) += r.ms;
    }
    Ok(by_key.into_iter().filter_map(|(k, ms)| AppKey::new(&k).ok().map(|k| (k, ms))).collect())
}

fn to_day_totals(r: &pulse_store::DayTotalRow) -> DayTotals {
    DayTotals {
        day: r.day,
        screen_ms: r.screen_ms,
        listen_ms: r.listen_ms,
        harm_ms: r.harm_ms,
        focus_n: r.focus_n.max(0) as u32,
        focus_ms: r.focus_ms,
    }
}

fn device_kind_of(audio_type: Option<i64>) -> DeviceKind {
    match audio_type {
        Some(1) => DeviceKind::Headphones,
        Some(2) => DeviceKind::Earphones,
        Some(3) => DeviceKind::Headsets,
        Some(4) => DeviceKind::Speakers,
        _ => DeviceKind::Other,
    }
}

pub fn day_number(d: &LocalDate) -> i64 {
    // A `LocalDate` is checked when it is read, so this always works.
    parse_day(d.as_str()).unwrap_or(0)
}

impl Brain {
    fn uid(&self) -> i64 {
        self.user.store_id
    }

    fn categories_lookup(&self) -> R<CategoryLookup> {
        let apps = self.store.apps()?;
        let mut rows = Vec::new();
        for c in self.store.categories(self.uid())? {
            if let Some(a) = apps.iter().find(|a| a.id == c.app_id) {
                rows.push(CategoryRow { identifier: a.key.clone(), category: super::rulesdb::category_of(c.category) });
            }
        }
        Ok(CategoryLookup::new(&rows))
    }

    /// The alias groups that a person answered, for the joint app time (spec/linking.md 10).
    fn aliases(&self) -> R<Aliases> {
        let mut rows = Vec::new();
        for g in pulse_link::alias_groups(&self.store, self.uid()).map_err(link_to_store)? {
            let state = match g.state {
                pulse_link::ALIAS_CONFIRMED => JointAliasState::Confirmed,
                pulse_link::ALIAS_REFUSED => JointAliasState::Refused,
                _ => JointAliasState::Proposed,
            };
            rows.extend(g.apps.into_iter().map(|a| AliasRow { app_key: a.key, group_key: g.group.clone(), state }));
        }
        Ok(Aliases::new(&rows))
    }

    /// The rows of `day_app` of the days `from..=to` with the open app row of the core, as the reports take them. Only the
    /// PCs of the scope count; with more than one PC the keys of one confirmed alias group are one app.
    fn app_days(&self, from: i64, to: i64, m: Moment, scope: &PcScope) -> R<Vec<AppDay>> {
        let paths: BTreeMap<i64, String> = self.store.apps()?.into_iter().map(|a| (a.id, a.path)).collect();
        let aliases = if scope.joint { Some(self.aliases()?) } else { None };
        let mut rows: Vec<AppDay> = self
            .store
            .day_apps(self.uid(), from, to)?
            .into_iter()
            .filter(|r| scope.devs.contains(&r.dev))
            .map(|r| {
                let key = match &aliases {
                    Some(a) if a.app_of(&r.app_key) != r.app_key.to_lowercase() => a.app_of(&r.app_key),
                    _ => r.app_key.clone(),
                };
                AppDay::with_key(r.day, &key, &r.app_name, paths.get(&r.app_id).map_or("", String::as_str), false, r.ms)
            })
            .collect();
        if scope.own && self.user.counting_on {
            let live = live_rows(&self.user);
            rows.extend(live_app_days(&live, m.mono_ms, from, to, m.offset_min, false));
        }
        Ok(rows)
    }

    /// The day totals of the PCs of the scope, one row for each day. One PC: its row. Several PCs: the screen time is the union
    /// of their intervals cut to the local day of this PC, plus the largest 2.x number of a day (`joint`, spec/linking.md 8.2);
    /// the sound and focus numbers are sums.
    fn day_total_rows(&self, from: i64, to: i64, scope: &PcScope, m: Moment) -> R<Vec<DayTotals>> {
        let rows: Vec<pulse_store::DayTotalRow> = self.store.day_totals(self.uid(), from, to)?.into_iter().filter(|r| scope.devs.contains(&r.dev)).collect();
        if !scope.joint {
            return Ok(rows.iter().map(to_day_totals).collect());
        }
        let segs: Vec<Seg> = self
            .store
            .rows_for_range(UsageTable::ScreenSeg, self.uid(), from - 1, to + 1)?
            .into_iter()
            .filter(|r| scope.devs.contains(&r.id.dev) && !r.is_open())
            .map(|r| Seg { pc: r.id.dev, start_ms: r.start_ms, end_ms: r.end_ms, imported: r.flags & pulse_store::flags::IMPORTED != 0 })
            .collect();
        let imps: Vec<ImpDay> = rows.iter().map(|r| ImpDay { pc: r.dev, day: r.day, imp_ms: r.imp_ms }).collect();
        let select = PcSelect::Some(scope.devs.clone());
        let this = scope.devs.first().copied().unwrap_or(0);
        let mut by_day: BTreeMap<i64, DayTotals> = BTreeMap::new();
        for r in &rows {
            let e = by_day.entry(r.day).or_insert(DayTotals { day: r.day, ..DayTotals::default() });
            e.listen_ms += r.listen_ms;
            e.harm_ms += r.harm_ms;
            e.focus_n += r.focus_n.max(0) as u32;
            e.focus_ms += r.focus_ms;
        }
        for (day, e) in by_day.iter_mut() {
            e.screen_ms = joint_screen_day(*day, m.offset_min, &segs, &imps, &select, this).screen_ms;
        }
        Ok(by_day.into_values().collect())
    }

    /// Today's screen time with the open row counted (`live::today_so_far`), in ms.
    pub(crate) fn live_screen_ms(&self, m: Moment) -> R<i64> {
        let snap = snapshot(&self.store, &self.user, m);
        if let Some(e) = snap.error {
            return Err(StoreError::BadArgument(e));
        }
        Ok(snap.today.screen_ms)
    }

    /// Today's screen time of the scope with the open row of this PC counted. Several PCs: the saved joint time plus what this
    /// PC's open row adds to its own saved time (the open row may overlap another PC for a few minutes: "about").
    fn today_live_ms(&self, m: Moment, scope: &PcScope) -> R<Option<i64>> {
        if !scope.own {
            return Ok(None);
        }
        let own_live = self.live_screen_ms(m)?;
        if !scope.joint {
            return Ok(Some(own_live));
        }
        let day = local_day(m.utc_ms, m.offset_min);
        let own = self.scope_this_pc()?;
        let own_saved: i64 = self.day_total_rows(day, day, &own, m)?.first().map_or(0, |r| r.screen_ms);
        let joint_saved: i64 = self.day_total_rows(day, day, scope, m)?.first().map_or(0, |r| r.screen_ms);
        Ok(Some(joint_saved + (own_live - own_saved).max(0)))
    }

    fn today_screen(&self, m: Moment, scope: &PcScope) -> R<TodayScreen> {
        Ok(TodayScreen { day: local_day(m.utc_ms, m.offset_min), live_ms: self.today_live_ms(m, scope)? })
    }

    pub(crate) fn usage_today_at(&self, m: Moment) -> R<UsageTodayResult> {
        let scope = self.scope_this_pc()?;
        self.usage_today_in(m, &scope)
    }

    pub(crate) fn usage_today_in(&self, m: Moment, scope: &PcScope) -> R<UsageTodayResult> {
        let day = local_day(m.utc_ms, m.offset_min);
        let live = self.today_live_ms(m, scope)?;
        let facts = self.today_facts_at(day, m, scope)?;
        let mut result = usage_today_with(
            stamp(m),
            live,
            &self.day_total_rows(day, day, scope, m)?,
            &self.app_days(day, day, m, scope)?,
            &self.categories_lookup()?,
            self.user.engines.goal.rule().minutes,
            facts,
        );
        result.front_app = self.front_app_now(scope);
        Ok(result)
    }

    /// The rows of one table for the days `from..=to` as `(row, end_ms)`: an open row ends at its time so far, as in the timeline. Only the
    /// PCs of the scope count (an open row is this PC's).
    fn rows_with_end(&self, table: UsageTable, rt: RowTable, from: i64, to: i64, m: Moment, scope: &PcScope) -> R<Vec<(pulse_store::UsageRow, i64)>> {
        let open = self.user.core.open_rows().into_iter().find(|r| r.table == rt);
        let mut out = Vec::new();
        for r in self.store.rows_for_range(table, self.uid(), from, to)?.into_iter().filter(|r| scope.devs.contains(&r.id.dev)) {
            let mut end = r.end_ms;
            if r.is_open() && self.user.counting_on {
                if let Some(o) = open.as_ref().filter(|o| o.start_ms == r.start_ms) {
                    end = end.max(o.start_ms + m.mono_ms.saturating_sub(o.start_mono_ms) as i64);
                }
            }
            out.push((r, end));
        }
        Ok(out)
    }

    /// Breaks taken, app switches, average and longest focus of the day (2.6.0 rules, `reports::today_facts`).
    fn today_facts_at(&self, day: i64, m: Moment, scope: &PcScope) -> R<pulse_core::reports::TodayFacts> {
        let screen: Vec<(i64, i64)> =
            self.rows_with_end(UsageTable::ScreenSeg, RowTable::ScreenSeg, day, day, m, scope)?.into_iter().map(|(r, e)| (r.start_ms, e)).collect();
        Ok(today_facts(&screen, &self.app_spans(day, day, m, scope)?))
    }

    /// The app rows of the days `from..=to` as spans for `AppUsageMetrics.Calculate` (the open row ends at its time so far).
    fn app_spans(&self, from: i64, to: i64, m: Moment, scope: &PcScope) -> R<Vec<AppSpan>> {
        Ok(self
            .rows_with_end(UsageTable::AppUse, RowTable::AppUse, from, to, m, scope)?
            .into_iter()
            .map(|(r, e)| AppSpan {
                executable_path: r.app_key.clone().unwrap_or_default(),
                app_name: r.app_name.clone().unwrap_or_default(),
                start_ms: r.start_ms,
                end_ms: e,
            })
            .collect())
    }

    /// The app in front now: the open app row of the core (door E.2 `usage.today`). Only this PC has one, and only while the
    /// core counts. The name is the display name of the app, never a window title.
    fn front_app_now(&self, scope: &PcScope) -> Option<FrontAppNow> {
        if !scope.own || !self.user.counting_on {
            return None;
        }
        let row = self.user.core.open_rows().into_iter().find(|r| r.table == RowTable::AppUse)?;
        let app = row.app?;
        Some(FrontAppNow { app: app.key, name: app.name, since: Stamp { utc_ms: row.start_ms, offset_min: row.off_min } })
    }

    /// What the screen time counter does now; `None` while the core does not count (no helper).
    pub(crate) fn tracking_now(&self) -> Option<TrackingNow> {
        if !self.user.counting_on {
            return None;
        }
        Some(match self.user.core.state() {
            TrackingState::Active => TrackingNow::Active,
            TrackingState::Idle => TrackingNow::Idle,
            TrackingState::Paused => TrackingNow::Paused,
        })
    }

    pub(crate) fn usage_range_in(&self, from: i64, to: i64, m: Moment, scope: &PcScope) -> R<UsageRangeResult> {
        let mut result = range_report(&self.day_total_rows(from, to, scope, m)?, from, to, Some(self.today_screen(m, scope)?));
        result.earliest_day = self.earliest_day(m, scope)?;
        self.fill_goals(&mut result.days)?;
        Ok(result)
    }

    /// The text of the goal history after the goal went from `old` to `new` today.
    pub(crate) fn goal_history_after(&self, old: Option<u32>, new: Option<u32>, m: Moment) -> R<String> {
        let history = parse_goal_history(&self.store.setting_text(self.uid(), GOAL_HISTORY_KEY)?.unwrap_or_default());
        Ok(format_goal_history(&with_goal_change(&history, local_day(m.utc_ms, m.offset_min), old, new)))
    }

    /// Give each day the goal that was in force on it. Pulse 2 days have the 2.x goal: the goal setting that the import
    /// wrote, until a change of the goal makes the history.
    pub(crate) fn fill_goals(&self, days: &mut [DayTotal]) -> R<()> {
        let history = parse_goal_history(&self.store.setting_text(self.uid(), GOAL_HISTORY_KEY)?.unwrap_or_default());
        let current = self.user.engines.goal.rule().minutes;
        for d in days {
            d.goal_minutes = goal_on(&history, day_number(&d.day), current);
        }
        Ok(())
    }

    /// The first day with any time on the PCs of the scope: the saved totals, or today when only the open row counts.
    fn earliest_day(&self, m: Moment, scope: &PcScope) -> R<Option<LocalDate>> {
        let saved = self.store.first_days(self.uid())?.into_iter().filter(|(dev, _)| scope.devs.contains(dev)).map(|(_, day)| day).min();
        let live = (scope.own && self.user.counting_on && !self.user.core.open_rows().is_empty()).then(|| local_day(m.utc_ms, m.offset_min));
        Ok(saved.into_iter().chain(live).min().map(local_date_of))
    }

    /// `usage.days`: the facts of each local day of `from..=to`. The screen rows of the PCs of the scope are joined
    /// (a minute that two PCs show counts once); a Pulse 2 day with a total and no rows has zeros for the facts.
    pub(crate) fn usage_days_in(&self, from: i64, to: i64, m: Moment, scope: &PcScope) -> R<UsageDaysResult> {
        let range = self.usage_range_in(from, to, m, scope)?;
        let mut screen: BTreeMap<i64, Vec<(i64, i64, i32)>> = BTreeMap::new();
        for (r, end) in self.rows_with_end(UsageTable::ScreenSeg, RowTable::ScreenSeg, from, to, m, scope)? {
            screen.entry(r.day).or_default().push((r.start_ms, end, r.off_min));
        }
        let mut apps: BTreeMap<i64, Vec<AppSpan>> = BTreeMap::new();
        for (r, end) in self.rows_with_end(UsageTable::AppUse, RowTable::AppUse, from, to, m, scope)? {
            apps.entry(r.day).or_default().push(AppSpan {
                executable_path: r.app_key.clone().unwrap_or_default(),
                app_name: r.app_name.clone().unwrap_or_default(),
                start_ms: r.start_ms,
                end_ms: end,
            });
        }
        let stamp_of = |ms: Option<i64>, off: i32| ms.map(|utc_ms| Stamp { utc_ms, offset_min: off });
        let days = range
            .days
            .into_iter()
            .map(|d| {
                let day = day_number(&d.day);
                let c = day_calc(day, screen.get(&day).map_or(&[][..], Vec::as_slice), apps.get(&day).map_or(&[][..], Vec::as_slice));
                DayFacts {
                    day: d.day,
                    screen_seconds: d.screen_seconds,
                    goal_minutes: d.goal_minutes,
                    first_screen: stamp_of(c.first_start_ms, c.first_off_min),
                    last_screen: stamp_of(c.last_end_ms, c.last_off_min),
                    breaks_taken: c.breaks_taken,
                    longest_stretch_seconds: (c.longest_ms / 1000).clamp(0, i64::from(u32::MAX)) as u32,
                    longest_stretch_start: stamp_of(c.longest_start_ms, c.longest_off_min),
                    hours: c.hours_ms.iter().map(|ms| (ms / 1000) as u32).collect(),
                    app_switches: c.app_switches,
                }
            })
            .collect();
        Ok(UsageDaysResult { from: range.from, to: range.to, days })
    }

    pub(crate) fn usage_week_at(&self, date: i64, m: Moment) -> R<UsageWeekResult> {
        self.usage_week_in(date, m, &self.scope_this_pc()?)
    }

    pub(crate) fn usage_week_in(&self, date: i64, m: Moment, scope: &PcScope) -> R<UsageWeekResult> {
        use pulse_core::reports::calendar::{add_days, week_end, week_start};
        let start = week_start(date);
        let rows = self.day_total_rows(add_days(start, -7), week_end(date), scope, m)?;
        let split = focus_vs_leisure(&self.app_days(start, week_end(date), m, scope)?, start, week_end(date), &self.categories_lookup()?);
        let mut result = week_report_with(date, &rows, Some(self.today_screen(m, scope)?), split.to_door()).result;
        self.fill_goals(&mut result.days)?;
        Ok(result)
    }

    pub(crate) fn usage_apps_in(&self, from: i64, to: i64, top: usize, m: Moment, scope: &PcScope) -> R<UsageAppsResult> {
        Ok(usage_apps_with(&self.app_days(from, to, m, scope)?, from, to, &self.categories_lookup()?, top, &self.app_spans(from, to, m, scope)?))
    }

    pub(crate) fn usage_sites_at(&self, from: i64, to: i64, top: usize) -> R<UsageSitesResult> {
        let enabled = super::rulesdb::load_settings(&self.store, self.uid(), &*self.zone)?.website_tracking;
        if !enabled {
            return Ok(UsageSitesResult { enabled: false, sites: Vec::new() });
        }
        // The rows as they stand (data-format 3.4 `web_use`).
        let mut sums: Vec<(String, String, i64)> = Vec::new();
        let own = self.scope_this_pc()?;
        for r in self.store.rows_for_range(UsageTable::WebUse, self.uid(), from, to)?.into_iter().filter(|r| own.devs.contains(&r.id.dev)) {
            let (host, browser) = (r.site_host.clone().unwrap_or_default(), r.app_key.clone().unwrap_or_default());
            let ms = r.duration_ms();
            match sums.iter_mut().find(|(h, b, _)| *h == host && *b == browser) {
                Some(s) => s.2 += ms,
                None => sums.push((host, browser, ms)),
            }
        }
        sums.sort_by(|a, b| b.2.cmp(&a.2));
        let total: i64 = sums.iter().map(|s| s.2 / 1000).sum();
        let sites = sums
            .into_iter()
            .filter(|(_, _, ms)| ms / 1000 > 0)
            .take(top)
            .map(|(hostname, browser, ms)| SiteUsage {
                hostname,
                browser,
                seconds: (ms / 1000) as u32,
                percent: if total > 0 { (ms / 1000) as f64 / total as f64 * 100.0 } else { 0.0 },
            })
            .collect();
        Ok(UsageSitesResult { enabled: true, sites })
    }

    pub(crate) fn usage_sound_at(&self, from: i64, to: i64) -> R<UsageSoundResult> {
        let mut sessions = Vec::new();
        let (mut listen_ms, mut harm_ms) = (0i64, 0i64);
        // The totals of each local day: listening, harmful, the loudest level, the volume weighted by listening time.
        #[derive(Default)]
        struct Acc {
            listen_ms: i64,
            harm_ms: i64,
            max_db: f64,
            weight: f64,
            weighted_vol: f64,
            plain_vol: f64,
            n: u32,
        }
        let mut by_day: BTreeMap<i64, Acc> = BTreeMap::new();
        let own = self.scope_this_pc()?;
        for r in self.store.rows_for_range(UsageTable::SoundUse, self.uid(), from, to)?.into_iter().filter(|r| own.devs.contains(&r.id.dev)) {
            let Some(s) = r.sound else { continue };
            listen_ms += s.listen_ms;
            harm_ms += s.harm_ms;
            let a = by_day.entry(r.day).or_default();
            a.listen_ms += s.listen_ms;
            a.harm_ms += s.harm_ms;
            a.max_db = if a.n == 0 { s.max_spl } else { a.max_db.max(s.max_spl) };
            let w = s.listen_ms.max(0) as f64;
            a.weight += w;
            a.weighted_vol += s.avg_vol * w;
            a.plain_vol += s.avg_vol;
            a.n += 1;
            sessions.push(SoundSessionRow {
                start: Stamp { utc_ms: r.start_ms, offset_min: r.off_min },
                end: Stamp { utc_ms: r.end_ms, offset_min: r.off_min },
                listening_seconds: (s.listen_ms / 1000).max(0) as u32,
                harmful_seconds: (s.harm_ms / 1000).max(0) as u32,
                avg_volume: s.avg_vol,
                est_max_db: s.max_spl,
                device_name: r.audio_name.clone().unwrap_or_default(),
                device_kind: device_kind_of(r.audio_type),
                harmful: s.was_harmful,
            });
        }
        let days = by_day
            .into_iter()
            .map(|(day, a)| SoundDay {
                day: local_date_of(day),
                listening_seconds: (a.listen_ms / 1000).max(0) as u32,
                harmful_seconds: (a.harm_ms / 1000).max(0) as u32,
                est_max_db: a.max_db,
                avg_volume: if a.weight > 0.0 { a.weighted_vol / a.weight } else { a.plain_vol / f64::from(a.n.max(1)) },
            })
            .collect();
        Ok(UsageSoundResult {
            threshold_db: self.user.engines.sound.settings().threshold_db,
            totals: SoundTotals { listening_seconds: (listen_ms / 1000).max(0) as u32, harmful_seconds: (harm_ms / 1000).max(0) as u32 },
            sessions,
            days,
        })
    }

    pub(crate) fn usage_timeline_at(&self, day: i64, m: Moment) -> R<UsageTimelineResult> {
        let open = self.user.core.open_rows().into_iter().find(|r| r.table == RowTable::ScreenSeg);
        let mut segments = Vec::new();
        let own = self.scope_this_pc()?;
        for r in self.store.rows_for_day(UsageTable::ScreenSeg, self.uid(), day)?.into_iter().filter(|r| own.devs.contains(&r.id.dev)) {
            let mut end = r.end_ms;
            if r.is_open() && self.user.counting_on {
                if let Some(o) = open.as_ref().filter(|o| o.start_ms == r.start_ms) {
                    end = end.max(o.start_ms + m.mono_ms.saturating_sub(o.start_mono_ms) as i64);
                }
            }
            let ms = (end - r.start_ms).min(MS_PER_DAY);
            if ms >= 30_000 {
                segments.push(Segment { start: Stamp { utc_ms: r.start_ms, offset_min: r.off_min }, seconds: (ms / 1000) as u32 });
            }
        }
        // The time that the P2 rule wrote while no helper was heard: the rows of apps with a Block limit share one span.
        let mut off: Vec<(i64, i64, i32)> = Vec::new();
        let mut rows = self.store.rows_for_day(UsageTable::AppUse, self.uid(), day)?;
        rows.retain(|r| r.flags & pulse_store::flags::TRACKING_OFF != 0 && own.devs.contains(&r.id.dev));
        rows.sort_by_key(|r| (r.start_ms, r.end_ms));
        for r in rows {
            match off.last_mut() {
                Some(last) if r.start_ms <= last.1 => last.1 = last.1.max(r.end_ms),
                _ => off.push((r.start_ms, r.end_ms, r.off_min)),
            }
        }
        let tracking_off = off.into_iter().filter(|(s, e, _)| e - s >= 1_000).map(|(s, e, o)| Segment { start: Stamp { utc_ms: s, offset_min: o }, seconds: ((e - s).min(MS_PER_DAY) / 1000) as u32 }).collect();
        Ok(UsageTimelineResult { day: local_date_of(day), segments, tracking_off })
    }

    pub(crate) fn focus_list_at(&self, from: i64, to: i64) -> R<FocusListResult> {
        let mut sessions = Vec::new();
        let own = self.scope_this_pc()?;
        for r in self.store.rows_for_range(UsageTable::FocusSession, self.uid(), from, to)?.into_iter().filter(|r| own.devs.contains(&r.id.dev)) {
            let Some(f) = r.focus else { continue };
            sessions.push(FocusSessionRow {
                id: r.id.to_string(),
                day: local_date_of(r.day),
                start: Stamp { utc_ms: r.start_ms, offset_min: r.off_min },
                end: (!r.is_open()).then(|| Stamp { utc_ms: r.end_ms, offset_min: r.off_min }),
                planned_minutes: f.planned_min.max(0) as u32,
                enforcement: super::rulesdb::enforcement_of_level(f.level),
                completed: f.completed,
                warnings: f.warnings.max(0) as u32,
                overrides: f.overrides.max(0) as u32,
            });
        }
        Ok(FocusListResult { sessions })
    }

    pub(crate) fn categories_at(&self) -> R<CategoriesResult> {
        let apps = self.store.apps()?;
        let mut out = Vec::new();
        for c in self.store.categories(self.uid())? {
            let Some(a) = apps.iter().find(|a| a.id == c.app_id) else { continue };
            let Ok(app) = AppKey::new(&a.key) else { continue };
            out.push(CategoryEntry {
                app,
                name: a.name.clone(),
                category: super::rulesdb::category_of(c.category),
                source: if c.source == 1 { CategorySource::AutoSuggested } else { CategorySource::Manual },
            });
        }
        Ok(CategoriesResult { categories: out })
    }

    /// The startup backfill of 2.x (`ApplyRulesToUncategorized`): a known app that was seen in the last 30 days gets a
    /// suggested category when it has none.
    pub(crate) fn suggest_categories(&mut self, m: Moment) {
        let today = local_day(m.utc_ms, m.offset_min);
        let result = (|| -> R<usize> {
            let paths: BTreeMap<i64, String> = self.store.apps()?.into_iter().map(|a| (a.id, a.path)).collect();
            let recent: Vec<AppDay> = self
                .store
                .day_apps(self.uid(), today - pulse_core::reports::categories::LOOKBACK_DAYS, today)?
                .into_iter()
                .map(|r| AppDay::with_key(r.day, &r.app_key, &r.app_name, paths.get(&r.app_id).map_or("", String::as_str), false, r.ms))
                .collect();
            let apps = self.store.apps()?;
            let existing_keys: Vec<String> = self
                .store
                .categories(self.uid())?
                .iter()
                .filter_map(|c| apps.iter().find(|a| a.id == c.app_id).map(|a| a.key.clone()))
                .collect();
            let existing: Vec<&str> = existing_keys.iter().map(String::as_str).collect();
            let suggestions = pulse_core::reports::apply_rules_to_uncategorized(today, &recent, &existing);
            let n = suggestions.len();
            if n > 0 {
                let uid = self.uid();
                self.store.transaction(|t| {
                    for s in &suggestions {
                        let id = t.app_id(&s.key, &s.name, &s.path)?;
                        t.set_category(uid, id, super::rulesdb::category_number(s.category), 1, m.utc_ms)?;
                    }
                    Ok(())
                })?;
            }
            Ok(n)
        })();
        match result {
            Ok(0) => {}
            Ok(n) => {
                self.log.info(&format!("suggested a category for {n} apps"));
                self.reload_categories();
            }
            Err(e) => self.log.error("could not suggest categories", Some(&e)),
        }
    }

    /// Give the focus engine the categories of the store again.
    pub(crate) fn reload_categories(&mut self) {
        let Ok(apps) = self.store.apps() else { return };
        let Ok(cats) = self.store.categories(self.uid()) else { return };
        for c in cats {
            if let Some(a) = apps.iter().find(|a| a.id == c.app_id) {
                if let Ok(key) = AppKey::new(&a.key) {
                    let category = super::rulesdb::category_of(c.category);
                    self.user.engines.focus.set_category(&key, category);
                }
            }
        }
    }
}

pub fn local_date_of(day: i64) -> LocalDate {
    // A day number gives a date; one outside the years 0000 to 9999 never comes from a real clock.
    LocalDate::new(&pulse_core::time::format_day(day)).unwrap_or_else(|_| LocalDate::new("1970-01-01").expect("a fixed date is valid"))
}
