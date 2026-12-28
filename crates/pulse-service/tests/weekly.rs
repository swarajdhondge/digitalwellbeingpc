//! The weekly summary : one alert of the kind `weekly` at the first active minute after Monday 09:00
//! local time, once for each week, also after a restart of the service. The test clock and a fake helper play the day.

mod common;

use common::bridge::Bridge;
use common::seed::{Seed, HOUR};
use common::*;
use serde_json::{json, Value};

/// Local midnight (UTC+1) of a local day number.
fn midnight(day: i64) -> i64 {
    day * 86_400_000 - 3_600_000
}

/// 2026-12-14 is a Monday: local day 20801. The week before it is 20794 to 20800, the week before that 20787 to 20793.
const MONDAY: i64 = 20_801;

/// Usage of the two weeks before the Monday: 31800 s (8h 50m, the longest day Tuesday with 21000 s) against 36000 s.
fn seed(dir: &std::path::Path) {
    let mut s = Seed::open(dir, T0_UTC);
    s.screen(midnight(MONDAY - 7) + 8 * HOUR, 3_600);
    s.screen(midnight(MONDAY - 6) + 8 * HOUR, 21_000);
    s.screen(midnight(MONDAY - 5) + 8 * HOUR, 7_200);
    s.screen(midnight(MONDAY - 14) + 8 * HOUR, 36_000);
    s.close();
}

/// A person who works from `from_utc` for ten minutes (a front app and some input every two minutes).
fn active(from_utc: i64) -> String {
    let mut text = String::new();
    for k in 0..6 {
        let t = from_utc + k * 120_000;
        text.push_str(&format!("at {} wall {} off 60 input\n", mono_of(t), t));
        if k == 0 {
            text.push_str(&format!("at {} wall {} off 60 front code \"Visual Studio Code\"\n", mono_of(t), t));
        }
    }
    text
}

fn weekly_toasts(b: &Bridge) -> Vec<Value> {
    b.commands("do.show_alert").into_iter().filter(|n| n["params"]["kind"] == "weekly").cloned().collect()
}

fn weekly_alerts(rig: &Rig) -> Vec<Value> {
    let mut t = rig.local();
    t.hello(rig.svc(), "tray");
    let r = t.call(rig.svc(), "alerts.recent", json!({ "limit": 50 }));
    result_of(&r)["alerts"].as_array().expect("alerts").iter().filter(|a| a["kind"] == "weekly").cloned().collect()
}

#[test]
fn the_summary_comes_at_the_first_active_minute_after_monday_0900_and_only_once() {
    let dir = test_dir("weekly-monday");
    seed(&dir);
    // The service starts at 08:58 on Monday; the person is active from 08:59 on.
    let start = midnight(MONDAY) + 8 * HOUR + 58 * 60_000;
    let rig = Rig::start_in(&dir, start, |_| {});
    let mut b = Bridge::connect(&rig, &active(start + 60_000), "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    rig.run_to(&mut b, midnight(MONDAY) + 8 * HOUR + 59 * 60_000 + 30_000);
    assert!(weekly_toasts(&b).is_empty(), "nothing before 09:00");
    rig.run_to(&mut b, midnight(MONDAY) + 9 * HOUR + 5 * 60_000);
    let toasts = weekly_toasts(&b);
    assert_eq!(toasts.len(), 1, "one summary after 09:00: {toasts:?}");
    let p = &toasts[0]["params"];
    assert_eq!(p["title"], "Your week: 8h 50m");
    assert_eq!(p["body"], "Down 12% from last week. Your longest day was Tuesday, 5h 50m.");
    assert_eq!(p["click"], "week");
    let alerts = weekly_alerts(&rig);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["click"], "week");
    assert_eq!(alerts[0]["title_key"], "Notify_WeeklyTitle");
    // A later step on the same Monday does not raise it again.
    rig.run_to(&mut b, midnight(MONDAY) + 14 * HOUR);
    assert_eq!(weekly_toasts(&b).len(), 1);
    rig.stop();
    // The week is kept in the data file.
    let s = Seed::open(&dir, T0_UTC);
    assert_eq!(s.store.setting_int(s.user, "device.weekly.last_shown_week").expect("read the key"), Some(MONDAY), "the Monday of the week is saved");
    s.close();
    // A restart of the service on the same Monday does not show it a second time.
    let later = midnight(MONDAY) + 15 * HOUR;
    let rig = Rig::start_in(&dir, later, |_| {});
    let mut b = Bridge::connect(&rig, &active(later + 60_000), "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    rig.run_to(&mut b, later + 20 * 60_000);
    assert!(weekly_toasts(&b).is_empty(), "no second summary after a restart in the same week");
    assert!(weekly_alerts(&rig).is_empty());
    rig.stop();
}

#[test]
fn a_pc_not_used_on_monday_gets_the_summary_at_its_first_active_minute_later_in_the_week() {
    let dir = test_dir("weekly-tuesday");
    seed(&dir);
    // Nobody is active on Monday. The service runs all day, and the person comes on Tuesday at 10:00.
    let start = midnight(MONDAY) + 8 * HOUR;
    let rig = Rig::start_in(&dir, start, |_| {});
    let tuesday = midnight(MONDAY + 1) + 10 * HOUR;
    // The PC is locked from 08:01 on Monday (nobody uses it), and unlocked on Tuesday at 10:00 by the person.
    let lock = start + 60_000;
    let script = format!("at {} wall {} off 60 session locked\nat {} wall {} off 60 session unlocked\n{}", mono_of(lock), lock, mono_of(tuesday), tuesday, active(tuesday));
    let mut b = Bridge::connect(&rig, &script, "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    rig.run_to(&mut b, tuesday - 60_000);
    let early: Vec<i64> = weekly_alerts(&rig).iter().map(|a| a["raised_at"]["utc_ms"].as_i64().unwrap_or(0) - midnight(MONDAY)).collect();
    assert!(weekly_toasts(&b).is_empty(), "no summary while nobody is active; raised at (ms after Monday 00:00 local) {early:?}; idle notices seen: {}", b.seen.len());
    rig.run_to(&mut b, tuesday + 5 * 60_000);
    assert_eq!(weekly_toasts(&b).len(), 1, "the summary comes at the first active minute");
    rig.stop();
}

#[test]
fn a_week_with_no_recorded_time_gives_no_summary() {
    let dir = test_dir("weekly-empty");
    Seed::open(&dir, T0_UTC).close();
    let start = midnight(MONDAY) + 9 * HOUR + 10 * 60_000;
    let rig = Rig::start_in(&dir, start, |_| {});
    let mut b = Bridge::connect(&rig, &active(start + 60_000), "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    rig.run_to(&mut b, start + 20 * 60_000);
    assert!(weekly_toasts(&b).is_empty(), "nothing to say about an empty week");
    rig.stop();
}
