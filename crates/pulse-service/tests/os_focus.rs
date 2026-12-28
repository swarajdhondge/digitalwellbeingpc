//!: the focus mode of the system (`sys.os_focus`, system part 2.13) and the focus settings (`focus.set`).
//!
//! Rows 154 to 156 of the checklist (the three tests of `OnWindowsFocusActiveChanged` in 2.x) are the first three tests
//! here, through the door: the helper reports, the service decides.

mod common;

use common::*;
use serde_json::{json, Value};

fn start(name: &str) -> (Rig, Bridge) {
    let rig = Rig::start(name);
    let mut b = Bridge::connect(&rig, "", "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    (rig, b)
}

fn tray_client(rig: &Rig) -> Loc {
    let mut c = rig.local();
    c.hello(rig.svc(), "tray");
    c
}

fn os_focus(rig: &Rig, b: &mut Bridge, active: bool) -> Value {
    let r = b.conn.call(
        rig.svc(),
        "sys.os_focus",
        json!({ "active": active, "at": { "utc_ms": rig.utc(), "offset_min": 60 }, "mono_ms": rig.mono() }),
    );
    b.pump(rig.svc());
    r
}

fn running(tray: &mut Loc, rig: &Rig) -> Option<Value> {
    let r = tray.call(rig.svc(), "focus.current", json!({}));
    let s = &r["result"]["session"];
    if s.is_object() { Some(s.clone()) } else { None }
}

/// Row 154: `OnWindowsFocusActiveChanged_True_StartsASession`.
#[test]
fn on_windows_focus_active_changed_true_starts_a_session() {
    let (rig, mut b) = start("os_focus_on");
    let mut tray = tray_client(&rig);
    assert!(running(&mut tray, &rig).is_none());
    let r = os_focus(&rig, &mut b, true);
    assert_eq!(r["result"], json!({}), "{r}");
    let s = running(&mut tray, &rig).expect("a session runs");
    // The session has the length and the level of the focus settings (25 minutes, warn).
    assert_eq!(s["planned_minutes"], json!(25));
    assert_eq!(s["enforcement"], json!("warn"));
    rig.stop();
}

/// Row 155: `OnWindowsFocusActiveChanged_False_DoesNothing`.
#[test]
fn on_windows_focus_active_changed_false_does_nothing() {
    let (rig, mut b) = start("os_focus_off");
    let mut tray = tray_client(&rig);
    let r = os_focus(&rig, &mut b, false);
    assert_eq!(r["result"], json!({}), "{r}");
    assert!(running(&mut tray, &rig).is_none());
    // "Off" does not end a session that runs either (2.x ignores the "focus ended" signal).
    tray.call(rig.svc(), "focus.start", json!({ "minutes": 30 }));
    os_focus(&rig, &mut b, false);
    assert!(running(&mut tray, &rig).is_some());
    rig.stop();
}

/// Row 156: `OnWindowsFocusActiveChanged_True_DoesNotClobberAnInProgressSession`.
#[test]
fn on_windows_focus_active_changed_true_does_not_clobber_a_session_in_progress() {
    let (rig, mut b) = start("os_focus_clobber");
    let mut tray = tray_client(&rig);
    let first = tray.call(rig.svc(), "focus.start", json!({ "minutes": 30, "enforcement": "block" }));
    let start = first["result"]["session"]["start"].clone();
    os_focus(&rig, &mut b, true);
    let s = running(&mut tray, &rig).expect("the session still runs");
    assert_eq!(s["start"], start, "the session is the same one");
    assert_eq!(s["planned_minutes"], json!(30));
    assert_eq!(s["enforcement"], json!("block"));
    // No second session was written: the list holds the one that runs, and nothing else.
    let list = tray.call(rig.svc(), "focus.list", json!({ "from": "2026-12-13", "to": "2026-12-13" }));
    assert_eq!(list["result"]["sessions"].as_array().map(Vec::len), Some(1), "{list}");
    rig.stop();
}

/// The setting of the link (the Focus control, "More"): off, the system's focus mode starts nothing.
#[test]
fn the_setting_off_means_the_system_focus_mode_starts_nothing() {
    let (rig, mut b) = start("os_focus_setting");
    let mut tray = tray_client(&rig);
    let r = tray.call(rig.svc(), "focus.set", json!({ "os_focus_integration": false }));
    assert_eq!(r["result"]["os_focus_integration"], json!(false), "{r}");
    os_focus(&rig, &mut b, true);
    assert!(running(&mut tray, &rig).is_none(), "the link is off");
    tray.call(rig.svc(), "focus.set", json!({ "os_focus_integration": true, "default_minutes": 45, "enforcement": "block" }));
    os_focus(&rig, &mut b, true);
    let s = running(&mut tray, &rig).expect("the link is on again");
    assert_eq!(s["planned_minutes"], json!(45));
    assert_eq!(s["enforcement"], json!("block"));
    rig.stop();
}

/// The helper reads the focus mode of the system only while the setting is on (`do.os_focus_watch`): Windows has no event
/// for it, so the watch costs CPU on a timer.
#[test]
fn the_helper_watches_the_system_focus_mode_only_while_the_setting_is_on() {
    let (rig, mut b) = start("os_focus_watch");
    let mut tray = tray_client(&rig);
    assert_eq!(b.os_focus_watch, Some(true), "the watch is on at the start (the setting is on by default)");
    tray.call(rig.svc(), "focus.set", json!({ "os_focus_integration": false }));
    b.pump(rig.svc());
    assert_eq!(b.os_focus_watch, Some(false), "the setting went off");
    tray.call(rig.svc(), "focus.set", json!({ "default_minutes": 30 }));
    b.pump(rig.svc());
    assert_eq!(b.count("do.os_focus_watch"), 2, "a change of another field sends nothing");
    tray.call(rig.svc(), "focus.set", json!({ "os_focus_integration": true }));
    b.pump(rig.svc());
    assert_eq!(b.os_focus_watch, Some(true), "the setting went on again");
    // The PC sleeps: the watch stops. It starts again at the wake.
    for (event, want) in [("sleep", false), ("wake", true)] {
        b.conn.call(rig.svc(), "sys.session", json!({ "event": event, "at": { "utc_ms": rig.utc(), "offset_min": 60 }, "mono_ms": rig.mono() }));
        b.pump(rig.svc());
        assert_eq!(b.os_focus_watch, Some(want), "after {event}");
    }
    rig.stop();
}

/// `focus.set`: each field changes alone, the answer and `rules.get` agree, bad values are refused, and nothing else moves.
#[test]
fn focus_set_changes_the_given_fields_only_and_checks_them() {
    let (rig, _b) = start("focus_set");
    let svc = rig.svc();
    let mut tray = tray_client(&rig);
    let before = tray.call(svc, "rules.get", json!({}))["result"].clone();
    let r = tray.call(svc, "focus.set", json!({ "block_entertainment": false, "sound_on_complete": false }));
    let want = json!({ "enforcement": "warn", "default_minutes": 25, "block_entertainment": false, "allow_work_apps": true,
        "sound_on_complete": false, "os_focus_integration": true });
    assert_eq!(r["result"], want, "{r}");
    let after = tray.call(svc, "rules.get", json!({}))["result"].clone();
    assert_eq!(after["focus"], want);
    for part in ["goal", "limits", "break", "winddown", "hearing"] {
        assert_eq!(after[part], before[part], "{part} did not change");
    }
    // A call with no field changes nothing and answers with the settings.
    assert_eq!(tray.call(svc, "focus.set", json!({}))["result"], want);
    for bad in [json!({ "default_minutes": 0 }), json!({ "default_minutes": 241 }), json!({ "enforcement": "closed" })] {
        let r = tray.call(svc, "focus.set", bad.clone());
        assert_eq!(error_name(&r), "bad_params", "{bad}: {r}");
    }
    assert_eq!(tray.call(svc, "rules.get", json!({}))["result"]["focus"], want, "a refused call changed nothing");
    rig.stop();
}

/// The settings are saved: a new start of the service reads them again.
#[test]
fn the_focus_settings_survive_a_restart() {
    let rig = Rig::start("focus_set_restart");
    let mut tray = tray_client(&rig);
    tray.call(rig.svc(), "focus.set", json!({ "default_minutes": 60, "os_focus_integration": false, "allow_work_apps": false }));
    let dir = rig.dir.clone();
    rig.stop();
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let mut tray = tray_client(&rig);
    let f = tray.call(rig.svc(), "rules.get", json!({}))["result"]["focus"].clone();
    assert_eq!(f["default_minutes"], json!(60));
    assert_eq!(f["os_focus_integration"], json!(false));
    assert_eq!(f["allow_work_apps"], json!(false));
    rig.stop();
}
