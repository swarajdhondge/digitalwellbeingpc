//!: the tests of the insight probe (the project notes) on synthetic data: every rule fires on rows made to
//! fire it and stays quiet on a quiet week; the summary holds no app name; a full run on a 2.x fixture folder leaves the old
//! folder unchanged.

mod common;

use common::*;
use pulse_store::{Close, LimitRow, NewDetail, NewRow, OpenParams, SettingValue, SoundStats, Store, DAY_MS};

#[allow(dead_code)]
#[path = "insights_reference/insights.rs"]
mod insights;

const H: i64 = 3_600_000;
/// Monday of the first week (2026-11-30) and of the second (2026-12-07).
const WEEK_A: i64 = 20_787;
const WEEK_B: i64 = 20_794;

fn store(name: &str) -> (Store, i64) {
    let dir = test_dir(name);
    let mut s = Store::open(&dir, &OpenParams::new(T0_UTC, 1, "insights-test").with_fixed_key(TEST_KEY)).expect("open");
    let user = s.user_for_system(1, "S-1-test", T0_UTC).expect("user").id;
    (s, user)
}

fn app_row(t: &mut pulse_store::Tx<'_>, user: i64, app: i64, start: i64, len: i64) {
    let r = t.open_row(&NewRow { user, start_ms: start, off_min: 0, detail: NewDetail::App { app_id: app } }).expect("open");
    t.close_row(&r, &Close::at(start + len)).expect("close");
}

fn seg_row(t: &mut pulse_store::Tx<'_>, user: i64, start: i64, len: i64) {
    let r = t.open_row(&NewRow { user, start_ms: start, off_min: 0, detail: NewDetail::Screen }).expect("open");
    t.close_row(&r, &Close::at(start + len)).expect("close");
}

/// Two weeks. Week A is quiet (2 h a day, Alpha and Beta 1 h each). Week B: Beta 4 h a day, a screen segment of 5 h, three
/// evenings with Gamma at 22:00, a burst of 60 short rows on Monday at 15:00, two loud-listening days, a limit and a goal.
fn make_two_weeks(s: &mut Store, user: i64) {
    let alpha = s.app_id("alpha", "Alpha", "").expect("app");
    let beta = s.app_id("beta", "Beta", "").expect("app");
    let gamma = s.app_id("gamma", "Gamma", "").expect("app");
    let audio = s.audio_id("Phones", 1).expect("audio");
    s.transaction(|t| {
        t.set_setting(user, "goal.minutes", Some(SettingValue::Int(240)), T0_UTC)?;
        t.set_limit(&LimitRow::new(user, beta, 180), T0_UTC)?;
        for d in 0..7 {
            let day = (WEEK_A + d) * DAY_MS;
            app_row(t, user, alpha, day + 9 * H, H);
            app_row(t, user, beta, day + 10 * H, H);
            seg_row(t, user, day + 9 * H, H);
        }
        for d in 0..7 {
            let day = (WEEK_B + d) * DAY_MS;
            app_row(t, user, alpha, day + 9 * H, H);
            for h in 10..14 {
                app_row(t, user, beta, day + h * H, H);
            }
            seg_row(t, user, day + 9 * H, 5 * H);
            if d < 3 {
                app_row(t, user, gamma, day + 22 * H, H);
                seg_row(t, user, day + 22 * H, H);
            }
            if d == 0 {
                for i in 0..60 {
                    app_row(t, user, alpha, day + 15 * H + i * 30_000, 30_000);
                }
            }
            if d == 3 || d == 4 {
                let r = t.open_row(&NewRow { user, start_ms: day + 20 * H, off_min: 0, detail: NewDetail::Sound { audio_id: audio } })?;
                let stats = SoundStats { avg_vol: 0.5, max_spl: 90.0, listen_ms: H, harm_ms: 10 * 60_000, was_harmful: true };
                t.close_row(&r, &Close { sound: Some(stats), ..Close::at(day + 21 * H) })?;
            }
        }
        Ok(())
    })
    .expect("rows");
}

fn ids(w: &insights::WeekResult) -> Vec<&'static str> {
    w.findings.iter().map(|f| f.id).collect()
}

#[test]
fn every_rule_fires_on_rows_made_for_it_and_the_quiet_week_stays_quiet() {
    let (mut s, user) = store("insights-rules");
    make_two_weeks(&mut s, user);
    let r = insights::analyse(&s, user).expect("analyse");
    assert_eq!(r.weeks.len(), 2);
    assert_eq!(r.weeks[0].monday, WEEK_A);
    assert_eq!(r.weeks[1].monday, WEEK_B);
    // Week A: no growth (nothing before it), no goal run, no late use, no loud days, no hour with a burst, no limit passed.
    let a = ids(&r.weeks[0]);
    for quiet in ["app_grew", "busy_hour", "late_night", "late_app", "goal_streak", "loud_days", "limit_passed", "no_focus", "no_break"] {
        assert!(!a.contains(&quiet), "week A must not fire {quiet}: {a:?}");
    }
    // Week B: all ten.
    let b = &r.weeks[1];
    let find = |id: &str| b.findings.iter().find(|f| f.id == id).unwrap_or_else(|| panic!("week B did not fire {id}: {:?}", ids(b))).sentence.clone();
    assert_eq!(find("app_grew"), "Beta took 1680 min this week, 1260 min more than last week.");
    assert!(find("busy_hour").contains("between 15:00 and 15:59"), "{}", find("busy_hour"));
    assert_eq!(find("late_night"), "On 3 days the screen was on 60 min or more after the wind-down time of 21:00.");
    assert_eq!(find("late_app"), "Gamma had 180 min after 21:00, the most of any app, on 3 days.");
    assert_eq!(find("goal_streak"), "The screen-time goal of 240 min was passed on 7 days in a row.");
    assert_eq!(find("no_break"), "The longest stretch with no break of 5 min was 300 min, on Monday.");
    assert_eq!(find("loud_days"), "Listening passed the hearing threshold on 2 days, 20 min in all.");
    assert!(find("top_app_share").starts_with("Beta was "), "{}", find("top_app_share"));
    assert_eq!(find("limit_passed"), "Beta went over its limit of 180 min on 7 days.");
    assert_eq!(find("no_focus"), "No focus session was started on 3 of the 3 days with 6 h or more of screen time.");
    assert_eq!(b.findings.len(), insights::CANDIDATES.len());
}

#[test]
fn a_week_with_too_few_days_is_skipped_and_no_goal_means_no_goal_candidate() {
    let (mut s, user) = store("insights-skip");
    let alpha = s.app_id("alpha", "Alpha", "").expect("app");
    s.transaction(|t| {
        for d in 0..2 {
            let day = (WEEK_A + d) * DAY_MS;
            app_row(t, user, alpha, day + 9 * H, 3 * H);
            seg_row(t, user, day + 9 * H, 3 * H);
        }
        for d in 0..4 {
            let day = (WEEK_B + d) * DAY_MS;
            app_row(t, user, alpha, day + 9 * H, 7 * H);
            seg_row(t, user, day + 9 * H, 7 * H);
        }
        Ok(())
    })
    .expect("rows");
    let r = insights::analyse(&s, user).expect("analyse");
    assert_eq!(r.weeks.len(), 1, "the week with 2 days is skipped");
    assert_eq!(r.weeks_skipped, 1);
    assert_eq!(r.goal_minutes, None);
    assert!(!ids(&r.weeks[0]).contains(&"goal_streak"));
}

#[test]
fn the_summary_holds_no_app_name_and_no_date_and_the_private_files_hold_the_real_values() {
    let (mut s, user) = store("insights-summary");
    make_two_weeks(&mut s, user);
    let r = insights::analyse(&s, user).expect("analyse");
    let out = test_dir("insights-out");
    insights::write_outputs(&r, &out, "test room").expect("write");
    let summary = std::fs::read_to_string(out.join("summary.md")).expect("summary");
    for secret in ["Alpha", "Beta", "Gamma", "2026", "1680"] {
        assert!(!summary.contains(secret), "the summary must not hold {secret}:\n{summary}");
    }
    assert!(summary.contains("Room: test room") && summary.contains("| late_night | bedtime | 1 of 2 |"), "{summary}");
    let week_b = std::fs::read_to_string(out.join("private/week-2026-12-07.txt")).expect("private week file");
    assert!(week_b.contains("Beta took 1680 min") && week_b.contains("Action: time limit."), "{week_b}");
    assert!(out.join("private/week-2026-11-30.txt").is_file() && out.join("private/all-weeks.txt").is_file());
}

#[test]
fn a_full_run_on_a_2x_folder_imports_reads_and_leaves_the_old_folder_unchanged() {
    let src = test_dir("insights-src");
    let old = src.join("Pulse");
    std::fs::create_dir_all(&old).expect("make the Pulse folder");
    old2x::make_folder(&old, old2x::LAST_DAY, 14);
    let before = pulse_store::import::hash_folder(&old).expect("hash");
    let work = test_dir("insights-work");
    let out = test_dir("insights-run-out");
    let v = insights::run(&src, &work, &out, "test room").expect("run");
    assert_eq!(v["pass"], serde_json::json!(true), "{v}");
    assert_eq!(v["room"], serde_json::json!("test room"));
    assert!(v["weeks_analysed"].as_u64().unwrap_or(0) >= 1, "{v}");
    assert_eq!(v["candidates_defined"], serde_json::json!(10));
    assert_eq!(pulse_store::import::hash_folder(&old).expect("hash"), before);
    assert!(out.join("summary.md").is_file() && out.join("private/all-weeks.txt").is_file());
}
