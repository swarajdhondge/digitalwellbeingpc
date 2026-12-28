//! The ten rules of `spec/insights.md` section 4. Each is a port of the rule of the earlier probe, with the same numbers.

use std::collections::BTreeMap;

use super::{def, rank, Finding, Input, LimitIn, Plan, Span, MIN_DAYS_IN_WEEK};
use crate::reports::calendar::{week_start, weekday_from_monday};
use crate::rules::alerts::args;
use crate::time::{MS_PER_DAY, MS_PER_MINUTE};

const BREAK_GAP_MS: i64 = 5 * MS_PER_MINUTE;
const HOUR_MS: i64 = 60 * MS_PER_MINUTE;

/// Minutes of a number of milliseconds, to the nearest minute.
fn mins(ms: i64) -> i64 {
    (ms + 30_000) / MS_PER_MINUTE
}

fn clock(minute_of_day: i64) -> String {
    format!("{:02}:{:02}", minute_of_day / 60, minute_of_day % 60)
}

/// Local milliseconds after the local midnight of `row.day` (a row that crosses midnight gets more than a day).
fn local_start(r: &Span) -> i64 {
    r.start_ms + r.off_min * MS_PER_MINUTE - r.day * MS_PER_DAY
}

/// Milliseconds of [a, b) inside the wind-down windows (local ms of the day of the row).
fn inside_windows(windows: &[(i64, i64)], a: i64, b: i64) -> i64 {
    windows.iter().map(|&(x, y)| (b.min(y) - a.max(x)).max(0)).sum()
}

/// A daily cap that holds a number of minutes rounded up to a multiple of 5 (at least 5, at most a day).
fn minutes_up(m: i64) -> u32 {
    ((m + 4) / 5 * 5).clamp(5, 1440) as u32
}

/// A daily cap of 75 % of a number of minutes, cut down to a multiple of 5 (at least 5, at most a day).
fn minutes_three_quarters(m: i64) -> u32 {
    (m * 3 / 4 / 5 * 5).clamp(5, 1440) as u32
}

/// The app with the most time; a tie goes to the key that sorts first.
fn biggest(map: &BTreeMap<String, i64>) -> Option<(&str, i64)> {
    let mut best: Option<(&str, i64)> = None;
    for (key, &ms) in map {
        if best.is_none_or(|b| ms > b.1) {
            best = Some((key.as_str(), ms));
        }
    }
    best
}

fn make(id: &'static str, pairs: &[(&str, String)], plan: Plan) -> Finding {
    let text_key = def(id).map_or("", |d| d.text_key);
    Finding { id, text_key, args: args(pairs), plan }
}

/// Day -> (screen ms, harmful listening ms), summed over the rows of the day.
fn totals_of(input: &Input) -> BTreeMap<i64, (i64, i64)> {
    let mut map: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    for t in input.days {
        let e = map.entry(t.day).or_default();
        e.0 += t.screen_ms;
        e.1 += t.harm_ms;
    }
    map
}

/// The days of the week (Monday `monday`) that have screen time.
fn days_with_data(totals: &BTreeMap<i64, (i64, i64)>, monday: i64) -> Vec<i64> {
    (monday..monday + 7).filter(|d| totals.get(d).is_some_and(|v| v.0 > 0)).collect()
}

/// The Monday of the week that a face shows on `today`: this week, or the week before when this week has fewer than
/// [`MIN_DAYS_IN_WEEK`] days with screen time (on a Monday, for example).
pub fn week_to_show(input: &Input, today: i64) -> i64 {
    let monday = week_start(today);
    if days_with_data(&totals_of(input), monday).len() >= MIN_DAYS_IN_WEEK { monday } else { monday - 7 }
}

/// The findings of the week that starts on `monday`, in the order of `spec/insights.md`. `None` when the week has fewer than
/// [`MIN_DAYS_IN_WEEK`] days with screen time.
pub fn evaluate_week(input: &Input, monday: i64) -> Option<Vec<Finding>> {
    let totals = totals_of(input);
    let days = days_with_data(&totals, monday);
    if days.len() < MIN_DAYS_IN_WEEK {
        return None;
    }
    let in_week = |d: i64| d >= monday && d < monday + 7;
    let name_of = |key: &str| -> String {
        input
            .names
            .get(key)
            .or_else(|| input.names.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v))
            .cloned()
            .unwrap_or_else(|| "an app".to_string())
    };
    let app_ms_of = |from: i64| -> BTreeMap<String, i64> {
        let mut map = BTreeMap::new();
        for a in input.app_days.iter().filter(|a| a.day >= from && a.day < from + 7 && !a.app.is_empty()) {
            *map.entry(a.app.clone()).or_insert(0) += a.ms;
        }
        map
    };
    let this = app_ms_of(monday);
    let days_n = days.len() as i64;
    let mut out: Vec<Finding> = Vec::new();

    // app_grew
    let before_days = days_with_data(&totals, monday - 7);
    if before_days.len() >= MIN_DAYS_IN_WEEK {
        let before = app_ms_of(monday - 7);
        let mut best: Option<(&str, i64, i64, i64)> = None; // app, ms, growth, ms of last week
        for (key, &ms) in &this {
            let was = before.get(key).copied().unwrap_or(0);
            if best.is_none_or(|b| ms - was > b.2) {
                best = Some((key.as_str(), ms, ms - was, was));
            }
        }
        if let Some((key, ms, grew, was)) = best {
            if grew >= 30 * MS_PER_MINUTE && ms * 4 >= was * 5 {
                let per_day = was / before_days.len() as i64 / MS_PER_MINUTE;
                out.push(make(
                    "app_grew",
                    &[("app", name_of(key)), ("minutes", mins(ms).to_string()), ("more", mins(grew).to_string())],
                    Plan::TimeLimit { app: key.to_string(), daily_minutes: minutes_up(per_day) },
                ));
            }
        }
    }

    // busy_hour
    let mut per_hour = [0i64; 24];
    for r in input.app_rows.iter().filter(|r| in_week(r.day)) {
        per_hour[(local_start(r) / HOUR_MS).clamp(0, 23) as usize] += 1;
    }
    let total: i64 = per_hour.iter().sum();
    let mut busiest = (0usize, 0i64);
    for (h, &n) in per_hour.iter().enumerate() {
        // A tie goes to the later hour (as in the probe).
        if n >= busiest.1 {
            busiest = (h, n);
        }
    }
    if total >= 50 && busiest.1 * 100 >= total * 12 {
        out.push(make(
            "busy_hour",
            &[
                ("n", busiest.1.to_string()),
                ("total", total.to_string()),
                ("percent", (busiest.1 * 100 / total).to_string()),
                ("hour", format!("{:02}", busiest.0)),
            ],
            Plan::FocusSession,
        ));
    }

    // late_night and late_app
    let (ws, we) = (input.winddown_start_min * MS_PER_MINUTE, input.winddown_end_min * MS_PER_MINUTE);
    let windows: Vec<(i64, i64)> = if ws < we { vec![(ws, we)] } else { vec![(0, we), (ws, i64::MAX / 4)] };
    let mut late_days = 0i64;
    let mut late_min_sum = 0i64;
    for &d in &days {
        let ms: i64 = input
            .screen_segs
            .iter()
            .filter(|r| r.day == d)
            .map(|r| inside_windows(&windows, local_start(r), local_start(r) + (r.end_ms - r.start_ms)))
            .sum();
        if ms >= 30 * MS_PER_MINUTE {
            late_days += 1;
            late_min_sum += mins(ms);
        }
    }
    if late_days >= 2 {
        out.push(make(
            "late_night",
            &[
                ("days", late_days.to_string()),
                ("minutes", (late_min_sum / late_days).to_string()),
                ("time", clock(input.winddown_start_min)),
            ],
            Plan::Bedtime,
        ));
    }
    let mut late_app: BTreeMap<Option<&str>, (i64, Vec<i64>)> = BTreeMap::new();
    for r in input.app_rows.iter().filter(|r| in_week(r.day)) {
        let ms = inside_windows(&windows, local_start(r), local_start(r) + (r.end_ms - r.start_ms));
        if ms > 0 {
            let e = late_app.entry(r.app.as_deref()).or_default();
            e.0 += ms;
            if !e.1.contains(&r.day) {
                e.1.push(r.day);
            }
        }
    }
    let mut latest: Option<(Option<&str>, i64, usize)> = None;
    for (key, (ms, ds)) in &late_app {
        if latest.is_none_or(|b| *ms > b.1) {
            latest = Some((*key, *ms, ds.len()));
        }
    }
    if let Some((Some(key), ms, n)) = latest {
        if ms >= 30 * MS_PER_MINUTE {
            out.push(make(
                "late_app",
                &[("app", name_of(key)), ("minutes", mins(ms).to_string()), ("time", clock(input.winddown_start_min)), ("days", n.to_string())],
                Plan::BlockWindow { app: key.to_string() },
            ));
        }
    }

    // goal_streak
    if let Some(goal) = input.goal_minutes.filter(|g| *g > 0) {
        let (mut run, mut best) = (0, 0);
        for d in monday..monday + 7 {
            if totals.get(&d).is_some_and(|v| v.0 >= goal * MS_PER_MINUTE) {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
        if best >= 3 {
            let plan = match biggest(&this) {
                Some((key, ms)) => Plan::TimeLimit { app: key.to_string(), daily_minutes: minutes_three_quarters(ms / days_n / MS_PER_MINUTE) },
                None => Plan::NoAction,
            };
            out.push(make("goal_streak", &[("minutes", goal.to_string()), ("days", best.to_string())], plan));
        }
    }

    // no_break
    let mut longest = (0i64, monday);
    for &d in &days {
        let mut segs: Vec<(i64, i64)> = input.screen_segs.iter().filter(|r| r.day == d).map(|r| (r.start_ms, r.end_ms)).collect();
        segs.sort_unstable();
        let mut current: Option<(i64, i64)> = None;
        for (s, e) in segs {
            current = match current {
                Some((cs, ce)) if s - ce < BREAK_GAP_MS => Some((cs, ce.max(e))),
                Some((cs, ce)) => {
                    if ce - cs > longest.0 {
                        longest = (ce - cs, d);
                    }
                    Some((s, e))
                }
                None => Some((s, e)),
            };
        }
        if let Some((cs, ce)) = current {
            if ce - cs > longest.0 {
                longest = (ce - cs, d);
            }
        }
    }
    if longest.0 >= 90 * MS_PER_MINUTE {
        out.push(make(
            "no_break",
            &[("minutes", mins(longest.0).to_string()), ("weekday", weekday_from_monday(longest.1).to_string())],
            Plan::Break,
        ));
    }

    // loud_days
    let loud: Vec<i64> = days.iter().filter_map(|d| totals.get(d)).map(|v| v.1).filter(|h| *h >= 5 * MS_PER_MINUTE).collect();
    if loud.len() >= 2 {
        out.push(make("loud_days", &[("days", loud.len().to_string()), ("minutes", mins(loud.iter().sum()).to_string())], Plan::NoAction));
    }

    // top_app_share
    let app_total: i64 = this.values().sum();
    if let Some((key, ms)) = biggest(&this) {
        if app_total >= 2 * HOUR_MS && ms * 100 >= app_total * 40 {
            out.push(make(
                "top_app_share",
                &[("app", name_of(key)), ("percent", (ms * 100 / app_total).to_string()), ("hours", ((ms + HOUR_MS / 2) / HOUR_MS).to_string())],
                Plan::TimeLimit { app: key.to_string(), daily_minutes: minutes_three_quarters(ms / days_n / MS_PER_MINUTE) },
            ));
        }
    }

    // limit_passed
    let mut limits: Vec<&LimitIn> = input.limits.iter().filter(|l| l.enabled && l.daily_minutes > 0).collect();
    limits.sort_by(|a, b| a.app.cmp(&b.app));
    let mut over: Option<(&LimitIn, i64)> = None;
    for l in limits {
        let n = (monday..monday + 7)
            .filter(|d| {
                input.app_days.iter().filter(|a| a.day == *d && a.app.eq_ignore_ascii_case(&l.app)).map(|a| a.ms).sum::<i64>()
                    > l.daily_minutes * MS_PER_MINUTE
            })
            .count() as i64;
        if n >= 2 && over.is_none_or(|o| n > o.1) {
            over = Some((l, n));
        }
    }
    if let Some((l, n)) = over {
        out.push(make(
            "limit_passed",
            &[("app", name_of(&l.app)), ("minutes", l.daily_minutes.to_string()), ("days", n.to_string())],
            Plan::BlockLimit { app: l.app.clone() },
        ));
    }

    // no_focus
    let heavy: Vec<i64> = days.iter().copied().filter(|d| totals.get(d).is_some_and(|v| v.0 >= 6 * HOUR_MS)).collect();
    let none = heavy.iter().filter(|d| !input.focus_days.contains(d)).count();
    if none >= 3 {
        out.push(make("no_focus", &[("days", none.to_string()), ("of", heavy.len().to_string())], Plan::FocusSession));
    }

    out.sort_by_key(|f| rank(f.id));
    Some(out)
}
