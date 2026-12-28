//! The service with a fake system part: counting, the one timer, the rules, the commands to the helper, the loss of a
//! helper, the rate of `usage.changed`. The test clock moves by hand; the helper bridge plays the helper program.

mod common;

use common::bridge::Bridge;
use common::*;
use pulse_sys::SoundSample;
use pulse_types::model::DeviceKind;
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

/// the service has one timer. It asks for the earliest of the wake of the counting core, the wake of the rule
/// engines and the moments of its own. In a quiet hour nothing else wakes it.
#[test]
fn a_quiet_hour_has_one_timer_and_only_the_wakes_that_p6_names() {
    let (rig, mut b) = started("quiet", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut stops = 0u32;
    let mut earliest_engine: Option<u64> = None;
    let mut worst_counting_ahead = 0u64;
    let end = min(60);
    let mut samples = 0;
    rig.run_to_with(&mut b, end, &mut || {
        stops += 1;
        let i = svc.info().expect("info");
        let (c, e, s) = (i.wake.counting, i.wake.engines, i.wake.service);
        // One timer: the earliest of the three sources.
        assert_eq!(i.wake.timer, [c, e, s].into_iter().flatten().min(), "the timer is the earliest of the three");
        let now = rig.mono();
        if let Some(c) = c {
            worst_counting_ahead = worst_counting_ahead.max(c.saturating_sub(now));
        }
        if let Some(e) = e {
            earliest_engine = Some(earliest_engine.map_or(e, |x| x.min(e)));
        }
        samples += 1;
    });
    println!("stops in the hour: {stops}, the counting core asked at most {worst_counting_ahead} ms ahead");
    // The counting core asks for a look at the front app every 5 s while a session is active and for "last seen" every
    // 10 s (P6, P7): never further ahead than that, and one stop for each 5 s at most.
    assert!(worst_counting_ahead <= 10_000, "{worst_counting_ahead}");
    assert!(stops <= 3600 / 5 + 12, "{stops} stops in one hour");
    assert!(stops >= 3600 / 10, "{stops} stops in one hour");
    // With the default rules the engines have no due moment in this hour: only the end of the day (the sound rows) and
    // the end of an alert.
    let hour_end = mono_of(end);
    assert!(earliest_engine.is_none_or(|e| e > hour_end), "the engines asked for a wake inside a quiet hour: {earliest_engine:?}");
    assert!(samples > 100);
    // One stretch is one row: the hour gives one screen row and one app row, not one for each wake.
    let dir = rig.dir.clone();
    rig.stop();
    let store = pulse_store::Store::open(&dir, &pulse_store::OpenParams::new(end, 1, "test").with_fixed_key(TEST_KEY)).expect("open");
    let user = store.user_ids().expect("users")[0];
    let (s, a) = (
        store.rows_for_range(pulse_store::UsageTable::ScreenSeg, user, 20_800, 20_800).expect("rows"),
        store.rows_for_range(pulse_store::UsageTable::AppUse, user, 20_800, 20_800).expect("rows"),
    );
    assert_eq!((s.len(), a.len()), (1, 1), "one stretch is one row");
    assert!(s[0].duration_ms() >= 3_590_000, "the screen row holds the hour: {}", s[0].duration_ms());
}

/// The words of the toasts: the engines give the keys of 2.x; the service gives the helper the words.
#[test]
fn the_toasts_have_words() {
    let (rig, mut b) = started("words", &script(&[(0, "front discord \"Discord\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    t.call(svc, "goal.set", json!({ "minutes": 2 }));
    t.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 1, "name": "Discord", "enforcement": "warn" }));
    t.call(svc, "settings.set", json!({ "close_to_tray_hint_shown": true }));
    rig.run_to(&mut b, min(4));
    let shown: Vec<(String, String, String)> = b
        .commands("do.show_alert")
        .iter()
        .map(|n| (n["params"]["kind"].as_str().unwrap_or("").to_string(), n["params"]["title"].as_str().unwrap_or("").to_string(), n["params"]["body"].as_str().unwrap_or("").to_string()))
        .collect();
    println!("{shown:?}");
    let find = |kind: &str| shown.iter().find(|s| s.0 == kind).unwrap_or_else(|| panic!("no {kind} toast in {shown:?}")).clone();
    assert_eq!(find("limit").1, "App limit reached");
    assert_eq!(find("limit").2, "Discord has hit its limit for today.");
    assert_eq!(find("goal").1, "Screen Time Goal Reached");
    assert_eq!(find("goal").2, "You've used your PC for 2m, exceeding your 2m goal. Consider taking a break.");
    assert_eq!(find("hint").1, "Pulse is still running");
    // The same alerts are in the list of the door, with the keys and the values for a face that has its own words.
    let a = t.call(svc, "alerts.recent", json!({ "limit": 10 }));
    let limit = result_of(&a)["alerts"].as_array().expect("alerts").iter().find(|x| x["kind"] == "limit").expect("a limit alert").clone();
    assert_eq!(limit["title_key"], "Notify_AppLimitTitle");
    assert_eq!(limit["args"]["app"], "Discord");
    // The ids are random, 16 hex digits, and different for each alert.
    let ids: Vec<&str> = result_of(&a)["alerts"].as_array().expect("alerts").iter().map(|x| x["id"].as_str().unwrap_or("")).collect();
    assert!(ids.iter().all(|i| i.len() == 16 && i.chars().all(|c| c.is_ascii_hexdigit())), "{ids:?}");
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len());
    rig.stop();
}

/// `SoundCue::FocusCompleted`: an earlier step added the command `do.play_sound`, so the service sends it to the helper and counts
/// no unplayed cue (stage 1 had no command and kept the cue in its count).
#[test]
fn the_focus_sound_is_sent_as_do_play_sound() {
    let (rig, mut b) = started("focus", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    let r = t.call(svc, "focus.start", json!({ "minutes": 1, "enforcement": "warn" }));
    assert!(r.get("result").is_some(), "{r}");
    rig.run_to(&mut b, min(3));
    let i = svc.info().expect("info");
    assert_eq!(i.unplayed_focus_sounds, 0, "the cue of a session that ran to its end reached the helper");
    let played: Vec<&Value> = b.seen.iter().filter(|n| n["method"] == "do.play_sound").collect();
    assert_eq!(played.len(), 1, "one command plays the sound of the session that ended");
    assert_eq!(played[0]["params"]["cue"], "focus_completed");
    let list = t.call(svc, "focus.list", json!({ "from": "2026-12-13", "to": "2026-12-13" }));
    let s = &result_of(&list)["sessions"][0];
    assert_eq!(s["completed"], true);
    assert!(s["end"].is_object());
    assert_eq!(result_of(&t.call(svc, "focus.current", json!({})))["session"], Value::Null);
    rig.stop();
}

/// The hearing alert: loud sound for 30 minutes. The sound poll gives the samples; the rows are written.
#[test]
fn loud_sound_raises_the_hearing_alert_and_writes_a_row() {
    let (rig, mut b) = started("sound", &script(&[(0, "front spotify \"Spotify\"")]));
    let svc = rig.svc();
    b.sound = Some(SoundSample {
        level: 1.0,
        playing: true,
        device_name: "Headphones".to_string(),
        device_kind: DeviceKind::Headphones,
        playing_apps: vec![pulse_types::model::AppKey::new("spotify").expect("key")],
    });
    let mut t = tray(&rig);
    rig.run_to(&mut b, min(40));
    let a = t.call(svc, "alerts.recent", json!({ "limit": 10 }));
    assert!(result_of(&a)["alerts"].as_array().expect("alerts").iter().any(|x| x["kind"] == "hearing" && x["click"] == "sound"), "{a}");
    let s = t.call(svc, "usage.sound", json!({ "from": "2026-12-13", "to": "2026-12-13" }));
    let totals = &result_of(&s)["totals"];
    assert!(totals["listening_seconds"].as_u64().unwrap_or(0) >= 2300, "{s}");
    assert!(totals["harmful_seconds"].as_u64().unwrap_or(0) >= 1800, "{s}");
    assert_eq!(result_of(&s)["sessions"][0]["device_kind"], "headphones");
    let st = t.call(svc, "status.get", json!({}));
    let sound = result_of(&st)["trackers"].as_array().expect("trackers").iter().find(|x| x["tracker"] == "sound").expect("sound").clone();
    assert_eq!(sound["state"], "ok");
    rig.stop();
}

/// The safety check is not polled while the session is locked or asleep (door E.6). The sound poll keeps running while locked
/// (2.x does not pause sound monitoring on lock) and stops only while asleep. The polls start again at the unlock.
#[test]
fn nothing_is_polled_while_the_session_is_locked() {
    let (rig, mut b) = started(
        "lock",
        &script(&[(0, "front code \"Visual Studio Code\""), (10, "session locked"), (20, "session unlocked"), (25, "session sleep"), (30, "session wake")]),
    );
    let svc = rig.svc();
    let mut t = tray(&rig);
    t.call(svc, "events.subscribe", json!({ "topics": ["session.changed"] }));
    rig.run_to(&mut b, min(10));
    let (s0, d0) = (b.safety_polls, b.sound_polls);
    rig.run_to(&mut b, min(19));
    assert_eq!(b.safety_polls, s0, "safety polls while locked: {}", b.safety_polls - s0);
    assert!(b.sound_polls >= d0 + 50, "the sound poll keeps running while locked: {} polls in 9 minutes", b.sound_polls - d0);
    rig.run_to(&mut b, min(21));
    assert!(b.safety_polls > s0 && b.sound_polls > d0, "the polls start again after the unlock");
    rig.run_to(&mut b, min(25));
    let (s1, d1) = (b.safety_polls, b.sound_polls);
    rig.run_to(&mut b, min(29));
    assert_eq!((b.safety_polls, b.sound_polls), (s1, d1), "no polls while asleep");
    rig.run_to(&mut b, min(31));
    let states: Vec<String> = t.notes().iter().filter(|n| n["method"] == "session.changed").map(|n| n["params"]["state"].as_str().unwrap_or("").to_string()).collect();
    assert_eq!(states, ["locked", "active", "asleep", "active"]);
    // The screen time of the locked minutes is not counted: 10 + 5 + (the rest) minutes of 31, minus 10 and 5 minutes.
    let today = t.call(svc, "usage.today", json!({}));
    let secs = result_of(&today)["screen_seconds"].as_u64().unwrap_or(0);
    assert!((15 * 60..=16 * 60 + 5).contains(&secs), "screen time {secs} s");
    rig.stop();
}

/// The helper goes away and comes back: `helper.missing`, `helper.back`, counting that stops and starts, the list of
/// capabilities, and a new helper for a session that replaces the old one.
#[test]
fn a_helper_that_leaves_and_comes_back() {
    let (rig, mut b) = started("away", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    t.call(svc, "events.subscribe", json!({ "topics": ["helper.missing", "helper.back", "capabilities.changed"] }));
    rig.run_to(&mut b, min(5));
    let caps = result_of(&t.call(svc, "capabilities.get", json!({}))).clone();
    assert_eq!(caps["items"].as_array().map(Vec::len), Some(20), "every item of the contract is listed (the 19 of the system part and websites, which the service answers)");
    let item = |c: &Value, name: &str| c["items"].as_array().expect("items").iter().find(|i| i["item"] == name).expect("item").clone();
    assert_eq!(item(&caps, "front_app_events")["state"], "yes");
    assert_eq!(item(&caps, "close_app")["state"], "no");
    // The connection of the helper ends.
    b.conn.close();
    svc.sync();
    let notes = t.notes();
    assert!(notes.iter().any(|n| n["method"] == "helper.missing"), "{notes:?}");
    let caps = result_of(&t.call(svc, "capabilities.get", json!({}))).clone();
    assert_eq!(item(&caps, "front_app_events")["state"], "no");
    assert_eq!(item(&caps, "front_app_events")["reason"], "No helper in this session.");
    assert_eq!(item(&caps, "local_offset")["state"], "yes", "the service answers the offset itself");
    let st = result_of(&t.call(svc, "status.get", json!({}))).clone();
    assert_eq!(st["helpers"][0]["present"], false);
    // Counting stopped: the rows are closed and the numbers do not grow with no helper.
    rig.set_utc(min(10));
    let a = result_of(&t.call(svc, "usage.today", json!({})))["screen_seconds"].as_u64().unwrap_or(0);
    rig.set_utc(min(20));
    let b2 = result_of(&t.call(svc, "usage.today", json!({})))["screen_seconds"].as_u64().unwrap_or(0);
    assert_eq!(a, b2, "no helper, no counting");
    assert!((299..=301).contains(&a), "five minutes were counted before the helper left: {a}");
    // A new helper for the same session: `helper.back`, counting again.
    let mut b2 = Bridge::connect(&rig, &script(&[(20, "front code \"Visual Studio Code\"")]), "1", Bridge::stage1_caps());
    b2.pump(svc);
    let notes = t.notes();
    assert!(notes.iter().any(|n| n["method"] == "helper.back" && n["params"]["missing_ms"] == json!(min(20) - min(5))), "{notes:?}");
    rig.run_to(&mut b2, min(25));
    let c = result_of(&t.call(svc, "usage.today", json!({})))["screen_seconds"].as_u64().unwrap_or(0);
    assert!((a + 299..=a + 301).contains(&c), "five more minutes: {a} then {c}");
    // A helper that says hello for a session that has a helper replaces it. No `helper.missing` for the old one.
    let mut b3 = Bridge::connect(&rig, "", "1", Bridge::stage1_caps());
    b3.pump(svc);
    let notes = t.notes();
    assert!(!notes.iter().any(|n| n["method"] == "helper.missing"), "a replaced helper is not missing: {notes:?}");
    let st = result_of(&t.call(svc, "status.get", json!({}))).clone();
    assert_eq!(st["helpers"].as_array().map(Vec::len), Some(1));
    rig.stop();
}

/// Gate: a helper that hangs (its pipe open, no answer) does not keep the count running. After the third
/// poll with no answer the count stops; the next data call of the helper starts it again with `helper.back`. Ten minutes of silence add at most 20 s.
#[test]
fn a_helper_that_hangs_does_not_keep_the_count_running() {
    let (rig, mut b) = started("hang", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    t.call(svc, "events.subscribe", json!({ "topics": ["helper.missing", "helper.back"] }));
    let secs = |t: &mut Loc| result_of(&t.call(svc, "usage.today", json!({})))["screen_seconds"].as_u64().unwrap_or(0);
    rig.run_to_with(&mut b, min(1), &mut || {});
    // A hung helper answers nothing: no poll and no command.
    b.answer_safety = false;
    b.answer_commands = false;
    let at_hang = secs(&mut t);
    let mut heard = Vec::new();
    rig.run_to_with(&mut b, min(11), &mut || heard.extend(t.notes()));
    let after = secs(&mut t);
    assert!(heard.iter().any(|n| n["method"] == "helper.missing"), "{heard:?}");
    assert!(after - at_hang <= 20, "ten minutes of silence added {} s (at most 20 s): {at_hang} then {after}", after - at_hang);
    // The helper answers again: `helper.back`, and the count runs.
    b.answer_safety = true;
    b.answer_commands = true;
    rig.run_to_with(&mut b, min(13), &mut || heard.extend(t.notes()));
    let back = secs(&mut t);
    assert!(heard.iter().any(|n| n["method"] == "helper.back"), "{heard:?}");
    assert!(back - after >= 100, "two more minutes with a helper that answers: {after} then {back}");
    rig.stop();
}

/// (door E.6 `sys.safety_check`): the idle time of the safety check repairs a lost idle notice and a lost
/// return. The script has no `input` line, so the fake sends no notice at all: the person's last input is at minute 0,
/// and only the idle time of the checks tells it.
#[test]
fn a_lost_idle_notice_is_repaired_by_the_safety_check() {
    let (rig, mut b) = started("idle-repair", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    t.call(svc, "events.subscribe", json!({ "topics": ["session.changed"] }));
    let secs = |t: &mut Loc| result_of(&t.call(svc, "usage.today", json!({})))["screen_seconds"].as_u64().unwrap_or(0);
    b.last_input_mono = Some(mono_of(min(0)));
    // Table 1: the person stops at minute 0; the notice of 300 s is lost. At minute 10 the screen time is 300 s (the
    // row ends at the moment the threshold passed), and the session is `idle`.
    let mut heard = Vec::new();
    rig.run_to_with(&mut b, min(10), &mut || heard.extend(t.notes()));
    let idle = secs(&mut t);
    assert!((299..=301).contains(&idle), "5 minutes of screen time, then idle: {idle}");
    assert!(heard.iter().any(|n| n["method"] == "session.changed" && n["params"]["state"] == "idle"), "{heard:?}");
    // Table 2: input returns at minute 10 and the notice of the return is lost. The next check (idle under the
    // threshold, state `idle`) starts the count again: at most 5 s late.
    b.last_input_mono = Some(mono_of(min(10)));
    rig.run_to_with(&mut b, min(12), &mut || heard.extend(t.notes()));
    let back = secs(&mut t);
    assert!((idle + 114..=idle + 121).contains(&back), "two more minutes, at most 5 s late: {idle} then {back}");
    assert!(heard.iter().any(|n| n["method"] == "session.changed" && n["params"]["state"] == "active"), "{heard:?}");
    rig.stop();
}

/// (door E.5): a safety check that finds another app in front than the last event said makes
/// `front_app.changed`. Finding 17: the offset of the event is the offset of the service's zone, not the helper's.
#[test]
fn a_safety_check_that_finds_another_app_sends_front_app_changed() {
    let (rig, mut b) = started("front-repair", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    t.call(svc, "events.subscribe", json!({ "topics": ["front_app.changed", "session.changed"] }));
    rig.run_to(&mut b, min(1));
    let _ = t.notes();
    // The helper missed the event: the check finds Discord. One event, with the zone of the service (60), not the 0 that
    // the helper wrote.
    b.front_override = Some(pulse_sys::FrontApp::App {
        app: pulse_types::model::AppKey::new("discord").expect("a key"),
        name: "Discord".to_string(),
        fullscreen: false,
        path: None,
    });
    rig.run_to(&mut b, min(2));
    let notes: Vec<Value> = t.notes().into_iter().filter(|n| n["method"] == "front_app.changed").collect();
    assert_eq!(notes.len(), 1, "one event for the repair, none for the next checks: {notes:?}");
    assert_eq!(notes[0]["params"]["app"], "discord");
    // The helper writes offset 0 in its own events; the event of the service has the zone of the service.
    let at = min(3);
    let r = b.conn.call(
        svc,
        "sys.front_app",
        json!({ "at": { "utc_ms": at, "offset_min": 0 }, "mono_ms": mono_of(at), "front_app": { "app": "code", "name": "Code", "path": null, "fullscreen": false } }),
    );
    assert!(r.get("result").is_some(), "{r}");
    let r = b.conn.call(svc, "sys.session", json!({ "event": "lock", "at": { "utc_ms": at + 1000, "offset_min": 0 }, "mono_ms": mono_of(at + 1000) }));
    assert!(r.get("result").is_some(), "{r}");
    svc.sync();
    let notes = t.notes();
    for method in ["front_app.changed", "session.changed"] {
        let n = notes.iter().find(|n| n["method"] == method).unwrap_or_else(|| panic!("no {method}: {notes:?}"));
        assert_eq!(n["params"]["at"]["offset_min"], 60, "{n}");
    }
    rig.stop();
}

/// A command that fails, and a command that nobody answers: the engine puts the app in its failed set (2.x), so the service
/// does not ask again. `not_supported` makes the item `no` and tells the faces.
#[test]
fn a_command_that_fails_is_not_sent_again() {
    let (rig, mut b) = started("fail", &script(&[(0, "front discord \"Discord\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    b.commands_work = false;
    t.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 0, "schedule": { "start_minute": 0, "end_minute": 1439 }, "name": "Discord", "enforcement": "block" }));
    rig.run_to(&mut b, min(3));
    assert_eq!(b.count("do.minimize_app"), 1, "the app is minimized once; the failure puts it in the failed set");
    // The alert still came (2.x: the toast shows although the minimize failed).
    assert!(b.count("do.show_alert") >= 1);
    rig.stop();

    // No answer at all: the command counts as failed after 5 s.
    let (rig, mut b) = started("fail2", &script(&[(0, "front discord \"Discord\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    t.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 0, "schedule": { "start_minute": 0, "end_minute": 1439 }, "name": "Discord", "enforcement": "block" }));
    // The helper takes the commands and never answers them. The engine would send the minimize again every 30 s; after 5 s
    // with no answer the command counts as failed, and the app is in the failed set.
    b.answer_commands = false;
    rig.run_to(&mut b, min(3));
    assert_eq!(b.count("do.minimize_app"), 1, "a command with no answer is failed after 5 s and not sent again");
    rig.stop();

    // not_supported: the capability becomes `no` and `capabilities.changed` is sent.
    let (rig, mut b) = started("fail3", &script(&[(0, "front discord \"Discord\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    t.call(svc, "events.subscribe", json!({ "topics": ["capabilities.changed"] }));
    rig.run_to(&mut b, min(1));
    t.notes();
    let mut l = pulse_sys::CapabilityList::all_yes();
    l.set(pulse_sys::SysItem::MinimizeApp, pulse_sys::Capability::No);
    b.fake.set_capabilities(l);
    t.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 0, "schedule": { "start_minute": 0, "end_minute": 1439 }, "name": "Discord", "enforcement": "block" }));
    rig.run_to(&mut b, min(3));
    let notes = t.notes();
    let changed = notes.iter().filter(|n| n["method"] == "capabilities.changed").count();
    assert!(changed >= 1, "{notes:?}");
    let caps = result_of(&t.call(svc, "capabilities.get", json!({}))).clone();
    assert_eq!(caps["items"].as_array().expect("items").iter().find(|i| i["item"] == "minimize_app").expect("item")["state"], "no");
    rig.stop();
}

/// `usage.changed`: at most once in 5 s, only when a number changed, and at local midnight at once for the new day.
#[test]
fn usage_changed_follows_its_rate_and_the_midnight() {
    // 23:50 local on 2026-12-13 to 00:10 on 2026-12-14.
    let utc0 = min(15 * 60 + 50);
    let dir = test_dir("midnight");
    let rig = Rig::start_in(&dir, utc0, |_| {});
    let svc = rig.svc();
    let line = |m: i64, what: &str| format!("at {} wall {} off 60 {what}\n", mono_of(utc0 + m * 60_000), utc0 + m * 60_000);
    let mut b = Bridge::connect(&rig, &(line(0, "front code \"Visual Studio Code\"") + &line(20, "session locked")), "1", Bridge::stage1_caps());
    b.pump(svc);
    let mut t = tray(&rig);
    t.call(svc, "events.subscribe", json!({ "topics": ["usage.changed"] }));
    let mut heard: Vec<Value> = Vec::new();
    rig.run_to_with(&mut b, utc0 + 25 * 60_000, &mut || heard.extend(t.notes()));
    let events: Vec<(String, i64, u64)> = heard
        .iter()
        .filter(|n| n["method"] == "usage.changed")
        .map(|n| (n["params"]["day"].as_str().unwrap_or("").to_string(), n["params"]["as_of"]["utc_ms"].as_i64().unwrap_or(0), n["params"]["screen_seconds"].as_u64().unwrap_or(0)))
        .collect();
    println!("{} usage.changed events", events.len());
    // Never two events less than 5 s apart, except the one at midnight.
    let midnight = 20_801i64 * 86_400_000 - 3_600_000;
    for w in events.windows(2) {
        if w[1].1 != midnight {
            assert!(w[1].1 - w[0].1 >= 5_000, "two events {} ms apart: {w:?}", w[1].1 - w[0].1);
        }
    }
    // The first event of the new day comes at midnight itself, with the day of the new date and the time of the new day.
    let first_new = events.iter().find(|e| e.0 == "2026-12-14").expect("an event for the new day");
    assert_eq!(first_new.1, midnight, "at once at local midnight");
    assert!(first_new.2 <= 1, "the new day starts at zero: {first_new:?}");
    // The last events come before the lock (10 minutes after midnight): a locked PC changes no number, so no event follows.
    let last = events.last().expect("events").1;
    assert!(last <= utc0 + 20 * 60_000 + 5_000, "an event came after the lock: {last}");
    rig.stop();
}

/// After a restart the rules are as they were, and a goal reminder that fired is not repeated (`device.goal.last_reminder_ms`).
#[test]
fn rules_and_settings_survive_a_restart() {
    let (rig, mut b) = started("restart", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    t.call(svc, "goal.set", json!({ "minutes": 1, "notify": true, "remind_every_minutes": 0 }));
    t.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 45, "name": "Discord", "enforcement": "hide", "remind_every_minutes": 30 }));
    t.call(svc, "limit.put", json!({ "app": "slack", "daily_minutes": 0, "schedule": { "start_minute": 540, "end_minute": 1020 } }));
    t.call(svc, "break.set", json!({ "enabled": true, "interval_minutes": 45, "sound": false }));
    t.call(svc, "winddown.set", json!({ "enabled": true, "start_minute": 1320, "end_minute": 390, "visual_style": "purple", "visual_opacity": 0.5 }));
    t.call(svc, "hearing.set", json!({ "alerts_enabled": false, "threshold_db": 82.5, "device_kind_override": "speakers" }));
    t.call(svc, "category.set", json!({ "app": "discord", "category": "entertainment" }));
    t.call(svc, "settings.set", json!({ "theme": "auto", "language": "zh-Hans", "update_mode": "manual", "retention_months": 24, "website_tracking": true }));
    rig.run_to(&mut b, min(3));
    let goal_alerts = |rig: &Rig| {
        let mut t = tray(rig);
        result_of(&t.call(rig.svc(), "alerts.recent", json!({ "limit": 50 })))["alerts"].as_array().expect("alerts").iter().filter(|a| a["kind"] == "goal").count()
    };
    assert_eq!(goal_alerts(&rig), 1, "the goal reminder fired once");
    let rules = result_of(&t.call(svc, "rules.get", json!({}))).clone();
    let settings = result_of(&t.call(svc, "settings.get", json!({}))).clone();
    let cats = result_of(&t.call(svc, "categories.get", json!({}))).clone();
    let dir = rig.dir.clone();
    rig.stop();

    let rig = Rig::start_in(&dir, min(3), |_| {});
    let svc = rig.svc();
    let mut t = tray(&rig);
    // `updated` of a limit is the time that the data file holds: the link clock of spec/linking.md 9 rule 3 makes it a little higher
    // than the moment of the call when changes follow each other in one millisecond. The rest must be the same.
    let without_updated = |mut r: Value| {
        for l in r["limits"].as_array_mut().expect("limits") {
            l.as_object_mut().expect("limit").remove("updated");
        }
        r
    };
    assert_eq!(without_updated(result_of(&t.call(svc, "rules.get", json!({}))).clone()), without_updated(rules.clone()), "the rules are as they were");
    assert_eq!(result_of(&t.call(svc, "settings.get", json!({}))), &settings);
    // The start of the service suggests a category for a known app that was seen (2.x `ApplyRulesToUncategorized`): the
    // editor of this run. The category that the person chose stays as it was.
    let after = result_of(&t.call(svc, "categories.get", json!({}))).clone();
    let after = after["categories"].as_array().expect("categories").clone();
    assert_eq!(after.len(), 2, "{after:?}");
    assert!(after.contains(&cats["categories"][0]), "the manual category stays: {after:?}");
    assert!(after.iter().any(|c| c["app"] == "code" && c["source"] == "auto_suggested" && c["category"] == "work"), "{after:?}");
    // A new helper, a minute later: the goal is over, and its reminder (once a day) does not come again.
    let mut b = Bridge::connect(&rig, &script(&[(3, "front code \"Visual Studio Code\"")]), "1", Bridge::stage1_caps());
    b.pump(svc);
    rig.run_to(&mut b, min(8));
    assert_eq!(goal_alerts(&rig), 0, "the saved last reminder keeps the goal quiet after a restart");
    rig.stop();
}

/// The rows that a crash left open are closed at their last seen time when the service starts (data-format 4.3).
#[test]
fn a_crash_loses_ten_seconds_at_most() {
    let dir = test_dir("crash");
    {
        let mut s = common::seed::Seed::open(&dir, T0_UTC - 3_600_000);
        let user = s.user;
        // An app row that started at 07:00 and was last noted at 07:05, and a screen row the same. The store is dropped with
        // no clean stop, as a kill does.
        s.store
            .transaction(|t| {
                let app_id = t.app_id("code", "Visual Studio Code", "")?;
                let a = t.open_row(&pulse_store::NewRow { user, start_ms: T0_UTC - 3_600_000, off_min: OFF, detail: pulse_store::NewDetail::App { app_id } })?;
                t.set_last_seen(&a, T0_UTC - 3_600_000 + 300_000)?;
                let sr = t.open_row(&pulse_store::NewRow { user, start_ms: T0_UTC - 3_600_000, off_min: OFF, detail: pulse_store::NewDetail::Screen })?;
                t.set_last_seen(&sr, T0_UTC - 3_600_000 + 300_000)?;
                Ok(())
            })
            .expect("open rows");
        drop(s); // no close
    }
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let mut t = tray(&rig);
    let today = t.call(rig.svc(), "usage.today", json!({}));
    assert_eq!(result_of(&today)["screen_seconds"], 300, "the five minutes that were noted are kept: {today}");
    assert_eq!(result_of(&today)["top_apps"][0]["app"], "code");
    let logs: String = std::fs::read_dir(dir.join("logs")).expect("logs").flatten().map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect();
    assert!(logs.contains("the last run did not stop cleanly; 2 open rows were closed"), "{logs}");
    rig.stop();
}

/// Door calls and system events at the same time (plan R1, stage 1): four clients on the real socket call the door in a loop
/// while the main thread drives the clock and the events of the helper. One thread owns the state, so every call is
/// answered once, in order, and the rules and the counting come out as if the calls had come one by one.
#[test]
fn door_calls_and_system_events_at_the_same_time() {
    let (rig, mut b) = started("together", &script(&[(0, "front code \"Visual Studio Code\""), (4, "session locked"), (6, "session unlocked")]));
    let address = rig.svc().door_address().to_string();
    let workers: Vec<_> = (0..4)
        .map(|n| {
            let address = address.clone();
            std::thread::spawn(move || {
                let mut c = Sock::connect(&address);
                let hello = c.req("hello", json!({ "door_version": 1, "client": "tray", "client_version": "3.0.0" }));
                assert!(hello.get("result").is_some(), "hello: {hello}");
                let mut limits = 0;
                for i in 0..60 {
                    let r = match i % 3 {
                        0 => c.req("usage.today", json!({})),
                        1 => c.req("rules.get", json!({})),
                        _ => {
                            limits += 1;
                            c.req("limit.put", json!({ "app": format!("app{n}x{limits}"), "daily_minutes": 30 + n }))
                        }
                    };
                    assert!(r.get("result").is_some(), "worker {n} call {i}: {r}");
                }
                limits
            })
        })
        .collect();
    rig.run_to(&mut b, min(10));
    let mut total = 0;
    for w in workers {
        total += w.join().expect("a worker panicked");
    }
    let mut t = tray(&rig);
    let rules = result_of(&t.call(rig.svc(), "rules.get", json!({}))).clone();
    let n = rules["limits"].as_array().expect("limits").len();
    assert_eq!(n, total, "every limit that was put is there once: {rules}");
    // Counting did not lose or double time: 10 minutes, 2 of them locked.
    let secs = result_of(&t.call(rig.svc(), "usage.today", json!({})))["screen_seconds"].as_u64().unwrap_or(0);
    assert!((478..=482).contains(&secs), "8 minutes of screen time, got {secs}");
    rig.stop();
}

/// The P2 rule: the helper is killed while the session is active. For 60 s nothing is counted. Then the
/// time counts as use of the app of a Block limit, so the limit keeps running out, and the history marks the span "tracking was off".
/// Other apps and the screen time do not grow. When a helper is heard again, it stops.
#[test]
fn no_helper_for_a_minute_counts_as_use_of_the_apps_that_have_a_block_limit() {
    let (rig, mut b) = started("p2", &script(&[(0, "front code \"Visual Studio Code\"")]));
    let svc = rig.svc();
    let mut t = tray(&rig);
    let r = t.call(svc, "limit.put", json!({ "app": "other_app", "daily_minutes": 10, "enforcement": "block" }));
    assert!(r.get("result").is_some(), "{r}");
    let r = t.call(svc, "limit.put", json!({ "app": "code", "daily_minutes": 10, "enforcement": "warn" }));
    assert!(r.get("result").is_some(), "{r}");
    let used = |t: &mut Loc, app: &str| {
        let rules = result_of(&t.call(svc, "rules.get", json!({}))).clone();
        let l = rules["limits"].as_array().expect("limits").iter().find(|l| l["app"] == app).cloned().expect("the limit");
        l["used_seconds_today"].as_u64().unwrap_or(0)
    };
    let screen = |t: &mut Loc| result_of(&t.call(svc, "usage.today", json!({})))["screen_seconds"].as_u64().unwrap_or(0);
    rig.run_to(&mut b, min(2));
    // The child ends the helper.
    b.conn.close();
    svc.sync();
    let (screen_then, other_then) = (screen(&mut t), used(&mut t, "other_app"));
    // Inside the first 60 s nothing is counted.
    rig.set_utc(min(2) + 40_000);
    assert_eq!(used(&mut t, "other_app"), other_then, "the first 60 s are not counted");
    // Past 60 s the time counts for the app of the Block limit, and only for it (a Warn limit is no hold).
    rig.set_utc(min(8));
    let grown = used(&mut t, "other_app");
    assert!((5 * 60..=6 * 60 + 5).contains(&(grown - other_then)), "the app with the Block limit got the time after 60 s: {other_then} then {grown}");
    assert_eq!(screen(&mut t), screen_then, "screen time does not grow with no helper");
    assert!(used(&mut t, "code") < 3 * 60 + 5, "an app with only a Warn limit is not counted");
    // The history marks the span.
    let day = result_of(&t.call(svc, "usage.timeline", json!({ "day": "2026-12-13" }))).clone();
    let off = day["tracking_off"].as_array().expect("tracking_off");
    assert_eq!(off.len(), 1, "{day}");
    assert!(off[0]["seconds"].as_u64().unwrap_or(0) >= 5 * 60, "{day}");
    // The limit keeps running out: after 10 minutes in all it holds.
    rig.set_utc(min(14));
    let rules = result_of(&t.call(svc, "rules.get", json!({}))).clone();
    let l = rules["limits"].as_array().expect("limits").iter().find(|l| l["app"] == "other_app").cloned().expect("limit");
    assert!(l["used_seconds_today"].as_u64().unwrap_or(0) >= 600, "{l}");
    // A helper is heard again: the time stops growing.
    let mut b2 = Bridge::connect(&rig, &script(&[(14, "front code \"Visual Studio Code\"")]), "1", Bridge::stage1_caps());
    b2.pump(svc);
    let before = used(&mut t, "other_app");
    rig.run_to(&mut b2, min(20));
    assert_eq!(used(&mut t, "other_app"), before, "with a helper the rule writes nothing");
    rig.stop();
}

/// The P2 rule for a session that never gets a helper: the silence begins with the session. After 60 s the time counts for the app of
/// a Block limit, and the history marks it.
#[test]
fn a_session_that_never_gets_a_helper_counts_for_the_block_limits_too() {
    let rig = Rig::start("p2-never");
    let svc = rig.svc();
    let mut t = tray(&rig);
    let r = t.call(svc, "limit.put", json!({ "app": "other_app", "daily_minutes": 10, "enforcement": "block" }));
    assert!(r.get("result").is_some(), "{r}");
    let used = |t: &mut Loc| {
        let rules = result_of(&t.call(svc, "rules.get", json!({}))).clone();
        rules["limits"][0]["used_seconds_today"].as_u64().unwrap_or(0)
    };
    rig.set_utc(T0_UTC + 40_000);
    assert_eq!(used(&mut t), 0, "the first 60 s are not counted");
    rig.set_utc(min(8));
    let grown = used(&mut t);
    assert!((6 * 60..=7 * 60 + 5).contains(&grown), "about seven minutes after the first 60 s: {grown}");
    let day = result_of(&t.call(svc, "usage.timeline", json!({ "day": "2026-12-13" }))).clone();
    assert_eq!(day["tracking_off"].as_array().map(Vec::len), Some(1), "{day}");
    rig.stop();
}
