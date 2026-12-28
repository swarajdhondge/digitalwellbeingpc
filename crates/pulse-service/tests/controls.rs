//! through the door: the five simple controls act with no face open. Each test sets one control with
//! `controls.set`, then closes the connection (the service has no face and no shell: only the helper stays, which is a
//! part of the service) and lets the clock run. The action must come on its own. A limit on a category, "5 more minutes",
//! and the keeping of a limit that came from Pulse 2 are checked too.

mod common;

use common::bridge::Bridge;
use common::*;
use serde_json::{json, Value};

fn min(n: i64) -> i64 {
    T0_UTC + n * 60_000
}

fn script(lines: &[(i64, &str)]) -> String {
    lines.iter().map(|(m, what)| format!("at {} wall {} off 60 {what}\n", mono_of(min(*m)), min(*m))).collect()
}

fn started(name: &str, script_text: &str) -> (Rig, Bridge) {
    let rig = Rig::start(name);
    let mut b = Bridge::connect(&rig, script_text, "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    (rig, b)
}

fn tray(rig: &Rig) -> Loc {
    let mut t = rig.local();
    t.hello(rig.svc(), "tray");
    t
}

fn ok(r: &Value) -> &Value {
    assert!(r.get("result").is_some(), "{r}");
    &r["result"]
}

fn alerts_of(rig: &Rig, kind: &str) -> usize {
    let mut t = tray(rig);
    let r = t.call(rig.svc(), "alerts.recent", json!({ "limit": 50 }));
    let n = result_of(&r)["alerts"].as_array().expect("alerts").iter().filter(|a| a["kind"] == kind).count();
    t.close();
    n
}

/// A time limit: one number. The face is closed; the warning comes at the number.
#[test]
fn controls_a_time_limit_warns_with_every_face_closed() {
    let (rig, mut b) = started("controls-time", &script(&[(0, "front discord \"Discord\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    let r = t.call(svc, "controls.set", json!({ "control": "time_limit", "target": "discord", "number": 5 }));
    let c = ok(&r);
    assert_eq!(c["time_limits"][0]["target"], "discord");
    assert_eq!(c["time_limits"][0]["minutes"], 5);
    assert_eq!(c["time_limits"][0]["enabled"], true);
    assert_eq!(c["time_limits"][0]["reached"], false);
    assert!(c["blocks"].as_array().expect("blocks").is_empty());
    t.close();
    rig.run_to(&mut b, min(4));
    assert_eq!(b.count("do.show_alert"), 0, "nothing before the number");
    rig.run_to(&mut b, min(7));
    assert!(b.count("do.show_alert") >= 1, "the warning came with no face open");
    assert_eq!(b.count("do.minimize_app"), 0, "a time limit warns; it does not minimize");
    assert_eq!(alerts_of(&rig, "limit"), 1);
    // A face that opens later sees it as reached, with "more time" free.
    let mut t = tray(&rig);
    let c = result_of(&t.call(svc, "controls.get", json!({}))).clone();
    assert_eq!(c["time_limits"][0]["reached"], true);
    assert_eq!(c["time_limits"][0]["more_time_available"], true);
    rig.stop();
}

/// A block, and "more time": the app is minimized again and again; "more time" stops it for 5 minutes, and can be asked again
/// (up to 1 hour in all a day; the cap itself is proved in `pulse-core/tests/controls.rs`).
#[test]
fn controls_a_block_minimizes_and_more_time_gives_five_minutes_a_step() {
    let (rig, mut b) = started("controls-block", &script(&[(0, "front discord \"Discord\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    let r = t.call(svc, "controls.set", json!({ "control": "block", "target": "discord", "number": 3 }));
    assert_eq!(ok(&r)["blocks"][0]["minutes"], 3);
    t.close();
    rig.run_to(&mut b, min(6));
    let before = b.count("do.minimize_app");
    assert!(before >= 1, "the app was minimized with no face open");
    // A face comes back and takes 5 more minutes.
    let mut t = tray(&rig);
    let now = rig.utc();
    let r = t.call(svc, "limit.more_time", json!({ "app": "discord" }));
    let until = ok(&r)["until"]["utc_ms"].as_i64().expect("until");
    assert_eq!(until, now + 5 * 60_000);
    let c = result_of(&t.call(svc, "controls.get", json!({}))).clone();
    assert_eq!((c["blocks"][0]["reached"].clone(), c["blocks"][0]["more_time_available"].clone()), (json!(false), json!(false)));
    t.close();
    rig.run_to(&mut b, min(10));
    let during = b.count("do.minimize_app");
    assert_eq!(during, before, "no minimize during the 5 minutes");
    rig.run_to(&mut b, min(13));
    assert!(b.count("do.minimize_app") > before, "the block acts again after the 5 minutes");
    // A second step is allowed: the hour is not used up.
    let mut t = tray(&rig);
    let r = t.call(svc, "limit.more_time", json!({ "app": "discord" }));
    ok(&r);
    // A key with no limit.
    let r = t.call(svc, "limit.more_time", json!({ "app": "nothing" }));
    assert_eq!(r["error"]["data"]["reason"], "no_limit", "{r}");
    rig.stop();
}

/// "More time" is kept across a restart of the service for the same day.
#[test]
fn controls_more_time_survives_a_restart() {
    let (rig, mut b) = started("controls-more-restart", &script(&[(0, "front discord \"Discord\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    ok(&t.call(svc, "controls.set", json!({ "control": "block", "target": "discord", "number": 2 })));
    rig.run_to(&mut b, min(4));
    ok(&t.call(svc, "limit.more_time", json!({ "app": "discord" })));
    rig.run_to(&mut b, min(5));
    let dir = rig.dir.clone();
    rig.stop();
    let rig = Rig::start_in(&dir, min(5), |_| {});
    let svc = rig.svc();
    let mut b = Bridge::connect(&rig, &script(&[(5, "front discord \"Discord\"")]), "1", Bridge::stage1_caps());
    b.pump(svc);
    rig.run_to(&mut b, min(11));
    let mut t = tray(&rig);
    let c = result_of(&t.call(svc, "controls.get", json!({}))).clone();
    assert_eq!(c["blocks"][0]["reached"], true, "{c}");
    assert_eq!(c["blocks"][0]["more_time_available"], true, "one step of the hour is taken, more is left: {c}");
    rig.stop();
}

/// Limits are on apps only: a key of a category or a site is refused by every call that makes a limit.
#[test]
fn controls_a_limit_on_a_category_or_a_site_is_refused() {
    let (rig, _b) = started("controls-category-refused", &script(&[(0, "front discord \"Discord\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    for (key, reason) in [("category:entertainment", "unknown_category"), ("category:games", "unknown_category"), ("site:news.example.com", "unknown_site")] {
        let r = t.call(svc, "controls.set", json!({ "control": "block", "target": key, "number": 5 }));
        assert_eq!(r["error"]["data"]["reason"], reason, "{r}");
        let r = t.call(svc, "limit.put", json!({ "app": key, "daily_minutes": 5 }));
        assert_eq!(r["error"]["data"]["reason"], reason, "{r}");
    }
    let rules = result_of(&t.call(svc, "rules.get", json!({}))).clone();
    assert_eq!(rules["limits"], json!([]), "nothing was saved");
    rig.stop();
}

/// Bedtime: one switch and one time. The wind-down starts at the time, with no face open.
#[test]
fn controls_bedtime_starts_at_its_time_with_every_face_closed() {
    let (rig, mut b) = started("controls-bedtime", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    // T0 is 08:00 local: bedtime at 08:30.
    let r = t.call(svc, "controls.set", json!({ "control": "bedtime", "enabled": true, "number": 510 }));
    assert_eq!(ok(&r)["bedtime"], json!({ "enabled": true, "start_minute": 510, "end_minute": 420, "lock": true }));
    t.close();
    rig.run_to(&mut b, min(25));
    assert_eq!(alerts_of(&rig, "winddown"), 0);
    rig.run_to(&mut b, min(40));
    assert!(alerts_of(&rig, "winddown") >= 1, "the wind-down started with no face open");
    rig.stop();
}

/// A break: one switch and one number of minutes.
#[test]
fn controls_a_break_reminds_with_every_face_closed() {
    let (rig, mut b) = started("controls-break", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    let r = t.call(svc, "controls.set", json!({ "control": "break", "enabled": true, "number": 15 }));
    assert_eq!(ok(&r)["break"], json!({ "enabled": true, "minutes": 15 }));
    t.close();
    rig.run_to(&mut b, min(14));
    assert_eq!(alerts_of(&rig, "break"), 0);
    rig.run_to(&mut b, min(17));
    assert_eq!(alerts_of(&rig, "break"), 1, "the reminder came with no face open");
    rig.stop();
}

/// A focus session: one switch, one number. It ends on its own and is kept.
#[test]
fn controls_a_focus_session_runs_and_ends_with_every_face_closed() {
    let (rig, mut b) = started("controls-focus", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    let r = t.call(svc, "controls.set", json!({ "control": "focus_session", "enabled": true, "number": 2 }));
    assert_eq!(ok(&r)["focus_session"]["enabled"], true);
    t.close();
    rig.run_to(&mut b, min(4));
    let mut t = tray(&rig);
    let list = t.call(svc, "focus.list", json!({ "from": "2026-12-13", "to": "2026-12-13" }));
    let s = &result_of(&list)["sessions"][0];
    assert_eq!(s["completed"], true, "{list}");
    let c = result_of(&t.call(svc, "controls.get", json!({}))).clone();
    assert_eq!(c["focus_session"]["enabled"], false);
    // The switch off with no session is the error of `focus.stop`.
    let r = t.call(svc, "controls.set", json!({ "control": "focus_session", "enabled": false }));
    assert_eq!(r["error"]["data"]["reason"], "no_focus_session", "{r}");
    rig.stop();
}

/// D3 in the service: a limit with a schedule and a reminder (as a file of Pulse 2 holds it) keeps both when a control
/// changes its number or its switch, and it fires at the same moments.
#[test]
fn controls_keep_the_schedule_and_the_reminder_of_an_old_limit() {
    let (rig, mut b) = started("controls-keep", &script(&[(0, "front discord \"Discord\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    ok(&t.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 0, "schedule": { "start_minute": 510, "end_minute": 1020 }, "enforcement": "hide", "remind_every_minutes": 30 })));
    // The control sees a block (level hide) with no number.
    let c = result_of(&t.call(svc, "controls.get", json!({}))).clone();
    assert_eq!(c["blocks"][0]["target"], "discord");
    assert_eq!(c["blocks"][0]["minutes"], 0);
    // The switch off, then on again, then a number: the schedule, the reminder and the level stay.
    ok(&t.call(svc, "controls.set", json!({ "control": "block", "target": "discord", "enabled": false })));
    ok(&t.call(svc, "controls.set", json!({ "control": "block", "target": "discord", "enabled": true, "number": 120 })));
    let rules = result_of(&t.call(svc, "rules.get", json!({}))).clone();
    let l = &rules["limits"][0];
    assert_eq!((l["daily_minutes"].clone(), l["enforcement"].clone(), l["remind_every_minutes"].clone()), (json!(120), json!("hide"), json!(30)));
    assert_eq!(l["schedule"], json!({ "start_minute": 510, "end_minute": 1020 }));
    t.close();
    // The window starts at 08:30: the app is minimized from then on.
    rig.run_to(&mut b, min(25));
    assert_eq!(b.count("do.minimize_app"), 0);
    rig.run_to(&mut b, min(35));
    assert!(b.count("do.minimize_app") >= 1);
    rig.stop();
}

/// A control from an AI waits for a person; a linked device may set a control; nothing else is new.
#[test]
fn controls_set_from_an_ai_needs_a_confirm() {
    let rig = Rig::start("controls-confirm");
    let svc = rig.svc();
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let r = mcp.call(svc, "controls.set", json!({ "control": "break", "enabled": true, "number": 30 }));
    assert_eq!(error_name(&r), "needs_confirm", "{r}");
    let summary = r["error"]["data"]["summary"].as_str().unwrap_or("");
    assert!(summary.contains("break") && summary.contains("30"), "{r}");
    // The AI may read the controls (they hold no more than `rules.get`).
    let r = mcp.call(svc, "controls.get", json!({}));
    assert!(r.get("result").is_some(), "{r}");
    // Nothing changed.
    let mut t = tray(&rig);
    assert_eq!(result_of(&t.call(svc, "controls.get", json!({})))["break"]["enabled"], false);
    rig.stop();
}

fn screen_actions(b: &Bridge) -> Vec<String> {
    b.commands("do.screen_action").iter().map(|n| n["params"]["action"].as_str().unwrap_or("").to_string()).collect()
}

///, light version: bedtime greys the screen at its START, and the grey goes when the window ends.
/// Nothing locks.
#[test]
fn bedtime_greys_the_screen_at_its_start_in_the_light_version() {
    let rig = Rig::start("bedtime-grey");
    let mut b = Bridge::connect(&rig, &script(&[(0, "front code \"Visual Studio Code\"")]), "1", Bridge::all_yes());
    b.screen_works = true;
    b.pump(rig.svc());
    let mut t = tray(&rig);
    // T0 is 08:00 local: bedtime 08:30 to 09:00.
    let r = t.call(rig.svc(), "winddown.set", json!({ "enabled": true, "start_minute": 510, "end_minute": 540 }));
    ok(&r);
    t.close();
    rig.run_to(&mut b, min(25));
    assert!(screen_actions(&b).is_empty());
    rig.run_to(&mut b, min(35));
    assert_eq!(screen_actions(&b), vec!["grey_on"], "grey at the start");
    rig.run_to(&mut b, min(70));
    assert_eq!(screen_actions(&b), vec!["grey_on", "grey_off"], "grey ends with the window; no lock");
    rig.stop();
}

///, full version: bedtime warns at its START, locks the screen 30 s later, and does nothing at its end.
#[test]
fn bedtime_locks_the_screen_at_its_start_in_the_full_version() {
    let rig = Rig::start_with("bedtime-lock", |c| c.run_mode = pulse_types::model::RunMode::System);
    let mut b = Bridge::connect(&rig, &script(&[(0, "front code \"Visual Studio Code\"")]), "1", Bridge::all_yes());
    b.pump(rig.svc());
    let mut t = tray(&rig);
    let r = t.call(rig.svc(), "winddown.set", json!({ "enabled": true, "start_minute": 510, "end_minute": 540 }));
    ok(&r);
    t.close();
    rig.run_to(&mut b, min(25));
    assert!(screen_actions(&b).is_empty());
    rig.run_to(&mut b, min(31));
    assert_eq!(screen_actions(&b), vec!["lock"], "locked after the 30 s warning");
    assert!(alerts_of(&rig, "limit") >= 1, "the warning was raised");
    rig.run_to(&mut b, min(70));
    assert_eq!(screen_actions(&b), vec!["lock"], "nothing at the end of the window");
    rig.stop();
}

///: a bedtime with the lock switch off (the state the 2.x import writes) never warns of a lock and never locks, in the full version; the 2.x notice and cue stay.
/// A new bedtime has the switch on by default (the test above). `rules.get` shows the switch.
#[test]
fn bedtime_with_the_lock_off_never_locks_in_the_full_version() {
    let rig = Rig::start_with("bedtime-nolock", |c| c.run_mode = pulse_types::model::RunMode::System);
    let mut b = Bridge::connect(&rig, &script(&[(0, "front code \"Visual Studio Code\"")]), "1", Bridge::all_yes());
    b.pump(rig.svc());
    let mut t = tray(&rig);
    let r = t.call(rig.svc(), "rules.get", json!({}));
    assert_eq!(ok(&r)["winddown"]["lock"], json!(true), "a new bedtime locks");
    let r = t.call(rig.svc(), "winddown.set", json!({ "enabled": true, "start_minute": 510, "end_minute": 540, "lock": false }));
    assert_eq!(ok(&r)["lock"], json!(false));
    t.close();
    rig.run_to(&mut b, min(35));
    assert!(screen_actions(&b).is_empty(), "no lock with the switch off");
    assert_eq!(alerts_of(&rig, "limit"), 0, "no lock warning either");
    assert!(alerts_of(&rig, "winddown") >= 1, "the 2.x start notice and cue are raised as before");
    rig.run_to(&mut b, min(70));
    assert!(screen_actions(&b).is_empty());
    rig.stop();
}
