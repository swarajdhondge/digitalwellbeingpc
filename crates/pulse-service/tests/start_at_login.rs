//!: the start-at-login entry follows the setting `launch_at_startup`, and a sign-out closes the open rows.
//! The Windows Run value itself is checked in a Windows test machine (the test script).

mod common;

use common::bridge::Bridge;
use common::*;
use pulse_service::startup::LoginEntry;
use serde_json::json;
use std::sync::{Arc, Mutex};

/// A login entry that only writes down what the service asked for.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<bool>>>);

impl LoginEntry for Recorder {
    fn set(&mut self, enabled: bool) -> std::io::Result<()> {
        self.0.lock().expect("lock").push(enabled);
        Ok(())
    }
}

fn client(rig: &Rig) -> Loc {
    let mut c = rig.local();
    c.hello(rig.svc(), "tray");
    c
}

#[test]
fn the_login_entry_follows_the_setting() {
    let rec = Recorder::default();
    let r2 = rec.clone();
    let rig = Rig::start_with("login_entry", move |cfg| cfg.login_entry = Some(Box::new(r2)));
    let svc = rig.svc();
    // At the start the entry follows the saved setting (off by default): it is written, so a left-over entry goes.
    assert_eq!(*rec.0.lock().expect("lock"), [false]);
    let mut c = client(&rig);
    assert!(c.call(svc, "settings.set", json!({ "launch_at_startup": true }))["result"].is_object());
    assert_eq!(*rec.0.lock().expect("lock"), [false, true]);
    // A call that does not change the setting does not touch the entry.
    c.call(svc, "settings.set", json!({ "launch_at_startup": true, "theme": "light" }));
    c.call(svc, "settings.set", json!({ "close_to_tray": false }));
    assert_eq!(*rec.0.lock().expect("lock"), [false, true]);
    assert!(c.call(svc, "settings.set", json!({ "launch_at_startup": false }))["result"].is_object());
    assert_eq!(*rec.0.lock().expect("lock"), [false, true, false]);
    // On: a restart writes the entry again from the saved file.
    c.call(svc, "settings.set", json!({ "launch_at_startup": true }));
    let (dir, utc) = (rig.dir.clone(), rig.utc());
    rig.stop();
    let rec2 = Recorder::default();
    let r3 = rec2.clone();
    let rig = Rig::start_in(&dir, utc + 1000, move |cfg| cfg.login_entry = Some(Box::new(r3)));
    assert_eq!(*rec2.0.lock().expect("lock"), [true], "the start repairs the entry from the setting");
    rig.stop();
}

/// Row 203 to 205 of the checklist, on the door: close to tray is on by default, and both flags round-trip.
#[test]
fn close_to_tray_defaults_to_true_and_round_trips() {
    let rig = Rig::start("close_to_tray");
    let svc = rig.svc();
    let mut c = client(&rig);
    let s = c.call(svc, "settings.get", json!({}));
    assert_eq!(result_of(&s)["close_to_tray"], json!(true), "{s}");
    assert_eq!(result_of(&s)["close_to_tray_hint_shown"], json!(false), "{s}");
    c.call(svc, "settings.set", json!({ "close_to_tray": false }));
    assert_eq!(result_of(&c.call(svc, "settings.get", json!({})))["close_to_tray"], json!(false));
    c.call(svc, "settings.set", json!({ "close_to_tray": true }));
    assert_eq!(result_of(&c.call(svc, "settings.get", json!({})))["close_to_tray"], json!(true));
    c.call(svc, "settings.set", json!({ "close_to_tray_hint_shown": true }));
    assert_eq!(result_of(&c.call(svc, "settings.get", json!({})))["close_to_tray_hint_shown"], json!(true));
    rig.stop();
}

fn min(n: i64) -> i64 {
    T0_UTC + n * 60_000
}

/// R2 decision 11: when Windows ends the session, the helper reports it and the service closes the rows that run. The
/// minutes after the sign-out are not counted, and a sign-in does not start with a repair of open rows.
#[test]
fn a_sign_out_closes_the_open_rows() {
    let text: String = [(0, "front code \"Visual Studio Code\""), (10, "session signout")]
        .iter()
        .map(|(m, what)| format!("at {} wall {} off 60 {what}\n", mono_of(min(*m)), min(*m)))
        .collect();
    let rig = Rig::start("signout");
    let mut b = Bridge::connect(&rig, &text, "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    rig.run_to(&mut b, min(30));
    let mut c = client(&rig);
    let secs = result_of(&c.call(rig.svc(), "usage.today", json!({})))["screen_seconds"].as_u64().unwrap_or(0);
    assert!((10 * 60 - 5..=10 * 60 + 15).contains(&secs), "only the 10 minutes before the sign-out count: {secs} s");
    let dir = rig.dir.clone();
    rig.stop();
    // The file holds closed rows only: a new start finds no open row to repair.
    let store = pulse_store::Store::open(&dir, &pulse_store::OpenParams::new(min(31), 1, "test").with_fixed_key(TEST_KEY)).expect("open");
    let user = store.user_ids().expect("users")[0];
    let rows = store.rows_for_range(pulse_store::UsageTable::ScreenSeg, user, 20_800, 20_800).expect("rows");
    assert_eq!(rows.len(), 1, "one screen row");
    assert!(rows[0].duration_ms() <= 10 * 60_000 + 15_000, "the row ends at the sign-out: {} ms", rows[0].duration_ms());
}
