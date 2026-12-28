//! insight candidates on real data. A probe, not product code. It is included by the example
//! `insights_probe` and by the test `crates/pulse-service/tests/insights_probe.rs` (`#[path]`), so it uses only the public
//! API of `pulse_store`.
//!
//! It reads a format 2 file that the importer made from a 2.x data copy and, for every week of the history, evaluates the
//! candidates of `CANDIDATES`. Every sentence is built here from the numbers of the data; none is written by hand.
//! Two kinds of output:
//!   * PRIVATE (the project notes, real app names and numbers, one text file per week): stays where the tool ran.
//!   * SUMMARY (`summary.md`): the candidate texts with `<placeholders>`, the action, and how many weeks each one fired.
//!     No app name, no date, no row. This is the only part that may leave the machine.
//! A candidate uses only what Pulse collects: the day totals, the time per app, the app rows, the screen segments, the
//! sound rows, the focus rows, the goal, the wind-down time, the break interval and the app limits.

use pulse_store::{DAY_MS, Reader, Result, UsageRow, UsageTable, day_text};
use std::collections::BTreeMap;
use std::path::Path;

pub const BREAK_GAP_MS: i64 = 5 * 60_000;
pub const MIN_DAYS_IN_WEEK: usize = 3;

/// The one control (of the five) that a candidate offers, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    TimeLimit,
    Block,
    Bedtime,
    FocusSession,
    Break,
    NoAction,
}

impl Action {
    pub fn text(self) -> &'static str {
        match self {
            Action::TimeLimit => "time limit",
            Action::Block => "block",
            Action::Bedtime => "bedtime",
            Action::FocusSession => "focus session",
            Action::Break => "break",
            Action::NoAction => "no action",
        }
    }
}

pub struct Candidate {
    pub id: &'static str,
    pub action: Action,
    /// The sentence with `<placeholders>` (no real value).
    pub template: &'static str,
    /// What the rule needs and the firing line, for the notes.
    pub rule: &'static str,
}

pub const CANDIDATES: [Candidate; 10] = [
    Candidate {
        id: "app_grew",
        action: Action::TimeLimit,
        template: "<app> took <minutes> min this week, <minutes> min more than last week.",
        rule: "the app with the biggest growth over last week, at least 30 min and 25 % more (needs a week before with 3 days of data)",
    },
    Candidate {
        id: "busy_hour",
        action: Action::FocusSession,
        template: "Most app switches, <n> of <total> (<percent> %), came between <hour>:00 and <hour>:59.",
        rule: "the local hour with the most app rows; fires when it holds 12 % or more of at least 50 switches",
    },
    Candidate {
        id: "late_night",
        action: Action::Bedtime,
        template: "On <n> days the screen was on <minutes> min or more after the wind-down time of <time>.",
        rule: "days with 30 min or more of screen time inside the wind-down window; fires on 2 or more days of the week",
    },
    Candidate {
        id: "goal_streak",
        action: Action::TimeLimit,
        template: "The screen-time goal of <minutes> min was passed on <n> days in a row.",
        rule: "the longest run of days with screen time over the goal inside the week; fires at 3 or more (needs a goal)",
    },
    Candidate {
        id: "no_break",
        action: Action::Break,
        template: "The longest stretch with no break of 5 min was <minutes> min, on <weekday>.",
        rule: "screen segments joined when the gap is under 5 min; fires at 90 min or more",
    },
    Candidate {
        id: "loud_days",
        action: Action::NoAction,
        template: "Listening passed the hearing threshold on <n> days, <minutes> min in all.",
        rule: "days with 5 min or more of harmful listening; fires on 2 or more days",
    },
    Candidate {
        id: "top_app_share",
        action: Action::TimeLimit,
        template: "<app> was <percent> % of the app time this week (<hours> h).",
        rule: "one app holds 40 % or more of at least 2 h of app time",
    },
    Candidate {
        id: "limit_passed",
        action: Action::Block,
        template: "<app> went over its limit of <minutes> min on <n> days.",
        rule: "an enabled app limit that was passed on 2 or more days of the week (the schedule of the limit is not used)",
    },
    Candidate {
        id: "late_app",
        action: Action::Block,
        template: "<app> had <minutes> min after <time>, the most of any app, on <n> days.",
        rule: "the app with the most time inside the wind-down window; fires at 30 min or more",
    },
    Candidate {
        id: "no_focus",
        action: Action::FocusSession,
        template: "No focus session was started on <n> of the <k> days with 6 h or more of screen time.",
        rule: "days with 6 h or more of screen time and no focus session; fires on 3 or more days",
    },
];

/// One finding: the candidate, the week, and the sentence with the real values.
#[derive(Debug, Clone)]
pub struct Finding {
    pub id: &'static str,
    pub action: Action,
    pub sentence: String,
}

pub struct WeekResult {
    /// Local day number of the Monday.
    pub monday: i64,
    pub days_with_data: usize,
    pub findings: Vec<Finding>,
}

pub struct Report {
    pub weeks: Vec<WeekResult>,
    /// Weeks that had fewer than `MIN_DAYS_IN_WEEK` days of data and were skipped.
    pub weeks_skipped: usize,
    pub goal_minutes: Option<i64>,
    pub winddown: (i64, i64, i64, i64),
    pub winddown_enabled: bool,
    pub break_interval_min: i64,
}

fn mins(ms: i64) -> i64 {
    (ms + 30_000) / 60_000
}

fn weekday(day: i64) -> usize {
    // 1970-01-01 was a Thursday; Monday is 0.
    (day + 3).rem_euclid(7) as usize
}

const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

fn clock(h: i64, m: i64) -> String {
    format!("{h:02}:{m:02}")
}

/// Local milliseconds after the local midnight of `row.day` (a row that crosses midnight gets more than a day).
fn local_start(r: &UsageRow) -> i64 {
    r.start_ms + r.off_min as i64 * 60_000 - r.day * DAY_MS
}

/// Milliseconds of [a, b) inside the wind-down windows (local ms of the day of `a`'s row).
fn inside_windows(windows: &[(i64, i64)], a: i64, b: i64) -> i64 {
    windows.iter().map(|&(x, y)| (b.min(y) - a.max(x)).max(0)).sum()
}

pub fn analyse(store: &Reader, user: i64) -> Result<Report> {
    let goal_minutes = store.setting_int(user, "goal.minutes")?.filter(|g| *g > 0);
    let geti = |k: &str, d: i64| store.setting_int(user, k).map(|v| v.unwrap_or(d));
    let (sh, sm, eh, em) = (
        geti("rule.winddown.start_hour", 21)?,
        geti("rule.winddown.start_minute", 0)?,
        geti("rule.winddown.end_hour", 7)?,
        geti("rule.winddown.end_minute", 0)?,
    );
    let winddown_enabled = geti("rule.winddown.enabled", 0)? != 0;
    let break_interval_min = geti("rule.break.interval_min", 20)?;
    let (ws, we) = ((sh * 60 + sm) * 60_000, (eh * 60 + em) * 60_000);
    let windows: Vec<(i64, i64)> = if ws < we { vec![(ws, we)] } else { vec![(0, we), (ws, i64::MAX / 4)] };

    let (from, to) = (0, 200_000);
    let totals = store.day_totals(user, from, to)?;
    let mut screen: BTreeMap<i64, (i64, i64)> = BTreeMap::new(); // day -> (screen_ms, harm_ms)
    for t in &totals {
        let e = screen.entry(t.day).or_default();
        e.0 += t.screen_ms;
        e.1 += t.harm_ms;
    }
    let day_apps = store.day_apps(user, from, to)?;
    let app_rows = store.rows_for_range(UsageTable::AppUse, user, from, to)?;
    let seg_rows = store.rows_for_range(UsageTable::ScreenSeg, user, from, to)?;
    let focus_rows = store.rows_for_range(UsageTable::FocusSession, user, from, to)?;
    let limits: Vec<_> = store.limits(user)?.into_iter().filter(|l| l.enabled && l.daily_min > 0).collect();
    let app_names: BTreeMap<i64, String> = store.apps()?.into_iter().map(|a| (a.id, a.name)).collect();
    let name_of = |id: i64| app_names.get(&id).cloned().unwrap_or_else(|| "an app".to_string());

    // The weeks: Monday to Sunday, with at least MIN_DAYS_IN_WEEK days that have screen time.
    let mut by_week: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for (&day, v) in &screen {
        if v.0 > 0 {
            by_week.entry(day - weekday(day) as i64).or_default().push(day);
        }
    }
    let mut weeks = Vec::new();
    let mut weeks_skipped = 0;
    for (&monday, days) in &by_week {
        if days.len() < MIN_DAYS_IN_WEEK {
            weeks_skipped += 1;
            continue;
        }
        let in_week = |d: i64| d >= monday && d < monday + 7;
        let app_ms_of = |m: i64| -> BTreeMap<i64, i64> {
            let mut h = BTreeMap::new();
            for a in day_apps.iter().filter(|a| a.day >= m && a.day < m + 7 && !a.app_key.is_empty()) {
                *h.entry(a.app_id).or_insert(0) += a.ms;
            }
            h
        };
        let this = app_ms_of(monday);
        let mut findings = Vec::new();
        let mut push = |id: &'static str, sentence: String| {
            let action = CANDIDATES.iter().find(|c| c.id == id).map(|c| c.action).unwrap_or(Action::NoAction);
            findings.push(Finding { id, action, sentence });
        };

        // app_grew
        if by_week.get(&(monday - 7)).is_some_and(|d| d.len() >= MIN_DAYS_IN_WEEK) {
            let before = app_ms_of(monday - 7);
            let best = this
                .iter()
                .map(|(&id, &ms)| (id, ms, ms - before.get(&id).copied().unwrap_or(0), before.get(&id).copied().unwrap_or(0)))
                .max_by_key(|x| x.2);
            if let Some((id, ms, grew, was)) = best {
                if grew >= 30 * 60_000 && ms * 4 >= was * 5 {
                    push("app_grew", format!("{} took {} min this week, {} min more than last week.", name_of(id), mins(ms), mins(grew)));
                }
            }
        }

        // busy_hour
        let mut per_hour = [0i64; 24];
        for r in app_rows.iter().filter(|r| in_week(r.day)) {
            per_hour[((local_start(r) / 3_600_000).clamp(0, 23)) as usize] += 1;
        }
        let total: i64 = per_hour.iter().sum();
        if let Some((h, &n)) = per_hour.iter().enumerate().max_by_key(|x| *x.1) {
            if total >= 50 && n * 100 >= total * 12 {
                push("busy_hour", format!("Most app switches, {n} of {total} ({} %), came between {h:02}:00 and {h:02}:59.", n * 100 / total));
            }
        }

        // late_night and late_app
        let mut late_days = 0;
        let mut late_min_sum = 0;
        for &d in days {
            let ms: i64 = seg_rows
                .iter()
                .filter(|r| r.day == d)
                .map(|r| inside_windows(&windows, local_start(r), local_start(r) + (r.end_ms - r.start_ms)))
                .sum();
            if ms >= 30 * 60_000 {
                late_days += 1;
                late_min_sum += mins(ms);
            }
        }
        if late_days >= 2 {
            push(
                "late_night",
                format!("On {late_days} days the screen was on {} min or more after the wind-down time of {}.", late_min_sum / late_days, clock(sh, sm)),
            );
        }
        let mut late_app: BTreeMap<i64, (i64, Vec<i64>)> = BTreeMap::new();
        for r in app_rows.iter().filter(|r| in_week(r.day)) {
            let ms = inside_windows(&windows, local_start(r), local_start(r) + (r.end_ms - r.start_ms));
            if ms > 0 {
                let e = late_app.entry(r.app_id.unwrap_or(0)).or_default();
                e.0 += ms;
                if !e.1.contains(&r.day) {
                    e.1.push(r.day);
                }
            }
        }
        if let Some((&id, (ms, ds))) = late_app.iter().max_by_key(|x| x.1.0) {
            if *ms >= 30 * 60_000 && id != 0 {
                push("late_app", format!("{} had {} min after {}, the most of any app, on {} days.", name_of(id), mins(*ms), clock(sh, sm), ds.len()));
            }
        }

        // goal_streak
        if let Some(g) = goal_minutes {
            let (mut run, mut best) = (0, 0);
            for d in monday..monday + 7 {
                if screen.get(&d).is_some_and(|v| v.0 >= g * 60_000) {
                    run += 1;
                    best = best.max(run);
                } else {
                    run = 0;
                }
            }
            if best >= 3 {
                push("goal_streak", format!("The screen-time goal of {g} min was passed on {best} days in a row."));
            }
        }

        // no_break
        let mut longest = (0i64, monday);
        for &d in days {
            let mut segs: Vec<(i64, i64)> = seg_rows.iter().filter(|r| r.day == d).map(|r| (r.start_ms, r.end_ms)).collect();
            segs.sort();
            let mut cur: Option<(i64, i64)> = None;
            for (s, e) in segs {
                cur = match cur {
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
            if let Some((cs, ce)) = cur {
                if ce - cs > longest.0 {
                    longest = (ce - cs, d);
                }
            }
        }
        if longest.0 >= 90 * 60_000 {
            push("no_break", format!("The longest stretch with no break of 5 min was {} min, on {}.", mins(longest.0), WEEKDAYS[weekday(longest.1)]));
        }

        // loud_days
        let loud: Vec<i64> = days.iter().filter_map(|d| screen.get(d)).map(|v| v.1).filter(|h| *h >= 5 * 60_000).collect();
        if loud.len() >= 2 {
            push("loud_days", format!("Listening passed the hearing threshold on {} days, {} min in all.", loud.len(), mins(loud.iter().sum())));
        }

        // top_app_share
        let app_total: i64 = this.values().sum();
        if let Some((&id, &ms)) = this.iter().max_by_key(|x| *x.1) {
            if app_total >= 2 * 3_600_000 && ms * 100 >= app_total * 40 {
                push("top_app_share", format!("{} was {} % of the app time this week ({} h).", name_of(id), ms * 100 / app_total, (ms + 1_800_000) / 3_600_000));
            }
        }

        // limit_passed
        let mut over: Option<(i64, i64, i64)> = None; // app, limit, days
        for l in &limits {
            let n = (monday..monday + 7)
                .filter(|d| day_apps.iter().filter(|a| a.day == *d && a.app_id == l.app_id).map(|a| a.ms).sum::<i64>() > l.daily_min * 60_000)
                .count() as i64;
            if n >= 2 && over.is_none_or(|o| n > o.2) {
                over = Some((l.app_id, l.daily_min, n));
            }
        }
        if let Some((id, lim, n)) = over {
            push("limit_passed", format!("{} went over its limit of {lim} min on {n} days.", name_of(id)));
        }

        // no_focus
        let heavy: Vec<i64> = days.iter().copied().filter(|d| screen.get(d).is_some_and(|v| v.0 >= 6 * 3_600_000)).collect();
        let none = heavy.iter().filter(|d| !focus_rows.iter().any(|f| f.day == **d)).count();
        if none >= 3 {
            push("no_focus", format!("No focus session was started on {none} of the {} days with 6 h or more of screen time.", heavy.len()));
        }

        weeks.push(WeekResult { monday, days_with_data: days.len(), findings });
    }
    Ok(Report { weeks, weeks_skipped, goal_minutes, winddown: (sh, sm, eh, em), winddown_enabled, break_interval_min })
}

/// The private text of one week (real values).
pub fn week_text(w: &WeekResult) -> String {
    let mut s = format!("Week of {} (Monday), {} days with data\n", day_text(w.monday), w.days_with_data);
    if w.findings.is_empty() {
        s.push_str("  no candidate fired\n");
    }
    for f in &w.findings {
        s.push_str(&format!("  [{}] {} Action: {}.\n", f.id, f.sentence, f.action.text()));
    }
    s
}

/// The summary that may leave the machine: no name, no date, no row.
pub fn summary_text(r: &Report, room: &str) -> String {
    let n = r.weeks.len();
    let last: Vec<&WeekResult> = r.weeks.iter().rev().take(8).rev().collect();
    let mut s = String::new();
    s.push_str("# Insight candidates: counts only (card S4-1)\n\n");
    s.push_str(&format!("Room: {room}\n"));
    s.push_str(&format!("Weeks of the history with 3 or more days of data: {n} (skipped for too few days: {})\n", r.weeks_skipped));
    s.push_str(&format!(
        "Goal set: {}. Wind-down time used: {}-{} ({}). Break interval: {} min.\n\n",
        if r.goal_minutes.is_some() { "yes" } else { "no (goal_streak cannot fire)" },
        clock(r.winddown.0, r.winddown.1),
        clock(r.winddown.2, r.winddown.3),
        if r.winddown_enabled { "the rule is on" } else { "the rule is off, so the default time is used" },
        r.break_interval_min,
    ));
    s.push_str("| id | action | weeks fired | of the last 8 weeks | longest run in a row | pattern, oldest to newest (X fired) |\n|---|---|---|---|---|---|\n");
    let mut fired_any = 0;
    for c in &CANDIDATES {
        let hit = |w: &WeekResult| w.findings.iter().any(|f| f.id == c.id);
        let total = r.weeks.iter().filter(|w| hit(w)).count();
        let l8 = last.iter().filter(|w| hit(w)).count();
        let (mut run, mut best) = (0, 0);
        for w in &r.weeks {
            if hit(w) {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
        if total > 0 {
            fired_any += 1;
        }
        let pattern: String = r.weeks.iter().map(|w| if hit(w) { 'X' } else { '.' }).collect();
        s.push_str(&format!("| {} | {} | {total} of {n} | {l8} of {} | {best} | {pattern} |\n", c.id, c.action.text(), last.len()));
    }
    s.push_str(&format!("\nCandidates that fired in at least one week: {fired_any} of {}.\n\n", CANDIDATES.len()));
    s.push_str("## The sentences (placeholders; the real values stay in the private files)\n\n");
    for c in &CANDIDATES {
        s.push_str(&format!("- {}: \"{}\" Action: {}. Rule: {}.\n", c.id, c.template, c.action.text(), c.rule));
    }
    s
}

/// Make the private files and the summary in `out`. Returns the report.
pub fn write_outputs(r: &Report, out: &Path, room: &str) -> std::io::Result<()> {
    let private = out.join("private");
    std::fs::create_dir_all(&private)?;
    let mut all = String::new();
    for w in &r.weeks {
        let t = week_text(w);
        std::fs::write(private.join(format!("week-{}.txt", day_text(w.monday))), &t)?;
        all.push_str(&t);
        all.push('\n');
    }
    std::fs::write(private.join("all-weeks.txt"), all)?;
    std::fs::write(out.join("summary.md"), summary_text(r, room))
}

/// The whole probe: import the 2.x copy under `src` (folders `Pulse` and `Digital Wellbeing`, read only) into a new file in
/// `work`, evaluate the weeks, write the files into `out`. Returns the numbers for `result.json` (no name, no row).
pub fn run(src: &Path, work: &Path, out: &Path, room: &str) -> std::result::Result<serde_json::Value, String> {
    use pulse_store::import::{ImportParams, ImportSource, LABEL_DIGITAL_WELLBEING, LABEL_PULSE, OLD_DB_NAME, hash_folder};
    use pulse_store::{OpenParams, Store};
    use std::time::{SystemTime, UNIX_EPOCH};
    let sources: Vec<ImportSource> = [(LABEL_DIGITAL_WELLBEING, "Digital Wellbeing"), (LABEL_PULSE, "Pulse")]
        .into_iter()
        .map(|(label, sub)| ImportSource { label, dir: src.join(sub) })
        .filter(|s| s.dir.join(OLD_DB_NAME).is_file())
        .collect();
    if sources.is_empty() {
        return Err("no old data folder found under --src".to_string());
    }
    let before: Vec<_> = sources.iter().map(|s| hash_folder(&s.dir).map_err(|e| e.to_string())).collect::<std::result::Result<_, String>>()?;
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let mut store = Store::open(work, &OpenParams::new(now_ms, 1, "insights-probe")).map_err(|e| e.to_string())?;
    let user = store.user_for_system(1, "S-1-5-21-0-0-0-1001", now_ms).map_err(|e| e.to_string())?.id;
    let offset = pulse_service::os::local_offset_min;
    let ip = ImportParams { user, now_ms, offset_at: &offset };
    store.import_2x(&sources, &ip).map_err(|e| e.to_string())?;
    let after: Vec<_> = sources.iter().map(|s| hash_folder(&s.dir).map_err(|e| e.to_string())).collect::<std::result::Result<_, String>>()?;
    let report = analyse(&store, user).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(out).map_err(|e| format!("make the results folder: {e}"))?;
    write_outputs(&report, out, room).map_err(|e| format!("write the results: {e}"))?;
    let fired: Vec<serde_json::Value> = CANDIDATES
        .iter()
        .map(|c| {
            let weeks = report.weeks.iter().filter(|w| w.findings.iter().any(|f| f.id == c.id)).count();
            serde_json::json!({ "id": c.id, "action": c.action.text(), "weeks_fired": weeks })
        })
        .collect();
    let hashes_equal = before == after;
    Ok(serde_json::json!({
        "pass": hashes_equal && !report.weeks.is_empty(),
        "room": room,
        "hashes_of_the_old_folders_equal_before_and_after": hashes_equal,
        "weeks_analysed": report.weeks.len(),
        "weeks_skipped_for_too_few_days": report.weeks_skipped,
        "candidates_defined": CANDIDATES.len(),
        "candidates_fired_at_least_once": fired.iter().filter(|f| f["weeks_fired"].as_u64().unwrap_or(0) > 0).count(),
        "candidates": fired,
    }))
}
