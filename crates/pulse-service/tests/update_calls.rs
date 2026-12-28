//!: the update calls on the door (`update.status`, `update.check`, `update.install`), the event `update.changed`,
//! the schedule (60 s, then 24 h; never in the mode "only when I check"), the notice "update ready" once for each version,
//! the install at the start in the mode "Automatic", and the stop with the reason `update`.
//!
//! The real work (a feed folder, a copy, the SHA-256) is tested in `pulse-update` and in `src/updater.rs`; here a stub stands
//! in for the updater, as the stub importer does for the import. The real hand-over to `Update.exe` runs in a Windows test machine
//! (the test script).

mod common;

use common::updater::StubUpdater;
use common::*;
use pulse_types::update::UpdateState;
use serde_json::{json, Value};

fn rig_with(name: &str, stub: &StubUpdater) -> Rig {
    let s = stub.clone();
    Rig::start_with(name, move |cfg| cfg.updater = Box::new(s))
}

fn tray(rig: &Rig) -> Loc {
    let mut c = rig.local();
    c.hello(rig.svc(), "tray");
    c
}

fn events_named<'a>(notes: &'a [Value], name: &str) -> Vec<&'a Value> {
    notes.iter().filter(|n| n["method"] == json!(name)).collect()
}

#[test]
fn a_build_that_cannot_update_says_why_and_refuses_the_calls() {
    let rig = Rig::start("update-none");
    let svc = rig.svc();
    let mut c = tray(&rig);
    let r = c.call(svc, "update.status", json!({}));
    assert_eq!(result_of(&r)["state"], json!("unavailable"), "{r}");
    assert_eq!(result_of(&r)["reason"], json!("dev_build"));
    assert!(result_of(&r)["current_version"].is_string());
    for call in ["update.check", "update.install"] {
        let r = c.call(svc, call, json!({}));
        assert_eq!(error_name(&r), "not_available", "{call}: {r}");
        assert_eq!(r["error"]["data"]["reason"], json!("dev_build"), "{call}");
    }
    // An AI never starts an install by itself: a person must confirm it, and the sentence says what happens.
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let r = mcp.call(svc, "update.install", json!({}));
    assert_eq!(error_name(&r), "needs_confirm");
    assert!(r["error"]["data"]["summary"].as_str().expect("a summary").contains("restart"), "{r}");
    rig.stop();
}

#[test]
fn a_check_answers_at_once_and_the_event_follows_when_the_work_ends() {
    let stub = StubUpdater::new(UpdateState::Idle, None);
    let rig = rig_with("update-check", &stub);
    let svc = rig.svc();
    let mut c = tray(&rig);
    let sub = c.call(svc, "events.subscribe", json!({ "topics": ["update.changed"] }));
    assert!(sub.get("result").is_some(), "{sub}");
    assert_eq!(result_of(&c.call(svc, "update.status", json!({})))["state"], json!("idle"));

    let r = c.call(svc, "update.check", json!({}));
    assert_eq!(result_of(&r)["state"], json!("checking"), "{r}");
    assert_eq!(stub.st().checks, [true], "the default mode downloads what it finds");

    // The thread ends: a package is downloaded. The face is told by an event; nobody polls.
    stub.change(UpdateState::Ready, Some("3.1.0"));
    svc.sync();
    let notes = c.notes();
    let ev = events_named(&notes, "update.changed");
    let last = ev.last().unwrap_or_else(|| panic!("no update.changed event in {notes:?}"));
    assert_eq!(last["params"]["state"], json!("ready"));
    assert_eq!(last["params"]["available_version"], json!("3.1.0"));
    let r = c.call(svc, "update.status", json!({}));
    assert_eq!(result_of(&r)["state"], json!("ready"));
    rig.stop();
}

#[test]
fn only_when_i_check_finds_without_downloading() {
    let stub = StubUpdater::new(UpdateState::Idle, None);
    let rig = rig_with("update-manual", &stub);
    let svc = rig.svc();
    let mut c = tray(&rig);
    assert!(c.call(svc, "settings.set", json!({ "update_mode": "manual" }))["result"].is_object());
    c.call(svc, "update.check", json!({}));
    assert_eq!(stub.st().checks, [false], "the mode `manual` looks and leaves the download to the person");
    rig.stop();
}

/// Rows 225, 226 and 227 on the service: the first check comes once 60 s have passed since the start, the next ones every
/// 24 h, and the mode "only when I check" never checks in the background.
#[test]
fn the_background_check_waits_sixty_seconds_then_runs_every_day_and_never_in_manual_mode() {
    let stub = StubUpdater::new(UpdateState::Idle, None);
    let rig = rig_with("update-schedule", &stub);
    let svc = rig.svc();
    rig.set_utc(T0_UTC + 59_000);
    assert!(stub.st().checks.is_empty(), "not before 60 s");
    rig.set_utc(T0_UTC + 61_000);
    assert_eq!(stub.st().checks, [true], "the first check at 60 s");
    stub.change(UpdateState::Idle, None);
    svc.sync();
    rig.set_utc(T0_UTC + 61_000 + 24 * 3600 * 1000 - 1000);
    assert_eq!(stub.st().checks.len(), 1, "not before 24 h");
    rig.set_utc(T0_UTC + 61_000 + 24 * 3600 * 1000 + 1000);
    assert_eq!(stub.st().checks.len(), 2, "the next check 24 h later");
    rig.stop();

    let stub = StubUpdater::new(UpdateState::Idle, None);
    let rig = rig_with("update-schedule-manual", &stub);
    let mut c = tray(&rig);
    c.call(rig.svc(), "settings.set", json!({ "update_mode": "manual" }));
    rig.set_utc(T0_UTC + 3 * 24 * 3600 * 1000);
    assert!(stub.st().checks.is_empty(), "the mode `manual` never checks in the background");
    rig.stop();
}

/// The tray item "Check for Updates" is `sys.tray_action` with the word `check_updates`.
#[test]
fn the_tray_item_runs_the_check() {
    use common::bridge::Bridge;
    let stub = StubUpdater::new(UpdateState::Idle, None);
    let rig = rig_with("update-tray", &stub);
    let mut b = Bridge::connect(&rig, "", "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    let r = b.conn.call(rig.svc(), "sys.tray_action", json!({ "action": "check_updates", "mono_ms": rig.mono() }));
    assert_eq!(r["result"], json!({}), "{r}");
    assert_eq!(stub.st().checks, [true]);
    rig.stop();
}

#[test]
fn update_ready_is_one_notice_for_each_version() {
    let stub = StubUpdater::new(UpdateState::Idle, None);
    let rig = rig_with("update-notice", &stub);
    let svc = rig.svc();
    let mut c = tray(&rig);
    c.call(svc, "events.subscribe", json!({ "topics": ["alert.raised"] }));
    stub.change(UpdateState::Ready, Some("3.1.0"));
    svc.sync();
    stub.change(UpdateState::Idle, None);
    svc.sync();
    stub.change(UpdateState::Ready, Some("3.1.0"));
    svc.sync();
    let notes = c.notes();
    let raised = events_named(&notes, "alert.raised");
    assert_eq!(raised.len(), 1, "the same version is announced once: {notes:?}");
    assert_eq!(raised[0]["params"]["alert"]["kind"], json!("update"));
    assert_eq!(raised[0]["params"]["alert"]["click"], json!("settings"));
    // A newer version is a new notice.
    stub.change(UpdateState::Ready, Some("3.2.0"));
    svc.sync();
    assert_eq!(events_named(&c.notes(), "alert.raised").len(), 1);
    // The notice lives in memory only; the version that was announced is in the file, so a restart does not repeat it.
    let (dir, utc) = (rig.dir.clone(), rig.utc());
    rig.stop();
    let stub2 = StubUpdater::new(UpdateState::Ready, Some("3.2.0"));
    let s2 = stub2.clone();
    let rig = Rig::start_in(&dir, utc + 1000, move |cfg| cfg.updater = Box::new(s2));
    let mut c = tray(&rig);
    c.call(rig.svc(), "events.subscribe", json!({ "topics": ["alert.raised"] }));
    stub2.change(UpdateState::Ready, Some("3.2.0"));
    rig.svc().sync();
    // The view of the first look is `ready` already; a second change to the same state is no move at all.
    assert!(events_named(&c.notes(), "alert.raised").is_empty(), "3.2.0 was announced before the restart");
    rig.stop();
}

#[test]
fn in_the_mode_automatic_the_ready_notice_is_not_shown() {
    let stub = StubUpdater::new(UpdateState::Idle, None);
    let rig = rig_with("update-auto-notice", &stub);
    let svc = rig.svc();
    let mut c = tray(&rig);
    c.call(svc, "settings.set", json!({ "update_mode": "automatic" }));
    c.call(svc, "events.subscribe", json!({ "topics": ["alert.raised"] }));
    stub.change(UpdateState::Ready, Some("3.1.0"));
    svc.sync();
    assert!(events_named(&c.notes(), "alert.raised").is_empty(), "Automatic installs at the next start and tells afterwards");
    rig.stop();
}

/// The install of a package that is ready: the answer comes first, then `service.stopping` with the reason `update`, and the
/// updater is started with the start-at-login argument, so the service comes back with no window.
#[test]
fn install_hands_over_and_the_service_stops_with_the_reason_update() {
    let stub = StubUpdater::new(UpdateState::Ready, Some("3.1.0"));
    let mut rig = rig_with("update-install", &stub);
    let svc = rig.svc();
    let mut c = tray(&rig);
    c.call(svc, "events.subscribe", json!({ "topics": ["update.changed", "service.stopping"] }));
    let r = c.call(svc, "update.install", json!({}));
    assert_eq!(result_of(&r)["state"], json!("installing"), "{r}");
    assert_eq!(stub.st().handovers, [vec!["--startup".to_string()]]);
    let notes = c.notes();
    let stopping = events_named(&notes, "service.stopping");
    assert_eq!(stopping.len(), 1, "{notes:?}");
    assert_eq!(stopping[0]["params"]["reason"], json!("update"));
    // The service has ended by itself.
    rig.svc.take().expect("running").wait();
}

#[test]
fn install_with_nothing_found_is_refused() {
    let stub = StubUpdater::new(UpdateState::Idle, None);
    let rig = rig_with("update-install-none", &stub);
    let mut c = tray(&rig);
    let r = c.call(rig.svc(), "update.install", json!({}));
    assert_eq!(error_name(&r), "bad_params");
    assert_eq!(r["error"]["data"]["reason"], json!("no_update"));
    assert!(stub.st().handovers.is_empty());
    rig.stop();
}

/// Row 228: only the mode "Automatic" installs at the start of the service.
#[test]
fn only_automatic_installs_a_waiting_package_at_the_start() {
    // The mode is saved in the file: make it, stop, and start again with a package that waits.
    for (mode, installs) in [("automatic", true), ("download_and_ask", false), ("manual", false)] {
        let stub = StubUpdater::new(UpdateState::Idle, None);
        let rig = rig_with(&format!("update-start-{mode}"), &stub);
        let mut c = tray(&rig);
        c.call(rig.svc(), "settings.set", json!({ "update_mode": mode }));
        let (dir, utc) = (rig.dir.clone(), rig.utc());
        rig.stop();

        let stub2 = StubUpdater::new(UpdateState::Ready, Some("3.1.0"));
        stub2.st().pending = Some("3.1.0".to_string());
        let s2 = stub2.clone();
        let rig = Rig::start_in(&dir, utc + 1000, move |cfg| cfg.updater = Box::new(s2));
        rig.svc().sync();
        assert_eq!(stub2.st().handovers.len(), usize::from(installs), "{mode}");
        if installs {
            // The service stopped by itself with the reason `update`; a second start does not loop: the install of this
            // version was tried, so the person decides.
            let mut rig = rig;
            rig.svc.take().expect("running").wait();
            let stub3 = StubUpdater::new(UpdateState::Ready, Some("3.1.0"));
            stub3.st().pending = Some("3.1.0".to_string());
            let s3 = stub3.clone();
            let rig = Rig::start_in(&dir, utc + 2000, move |cfg| cfg.updater = Box::new(s3));
            rig.svc().sync();
            assert!(stub3.st().handovers.is_empty(), "no loop: the install of this version did not end in this version");
            rig.stop();
        } else {
            rig.stop();
        }
    }
}

/// After an automatic install ended in the new version, the person is told once.
#[test]
fn after_an_automatic_install_the_service_says_so_once() {
    let stub = StubUpdater::new(UpdateState::Idle, None);
    let rig = rig_with("update-installed-1", &stub);
    let mut c = tray(&rig);
    c.call(rig.svc(), "settings.set", json!({ "update_mode": "automatic" }));
    let (dir, utc) = (rig.dir.clone(), rig.utc());
    rig.stop();
    // The package waits: the service hands over and stops (the mark `3.1.0` is written).
    let stub2 = StubUpdater::new(UpdateState::Ready, Some("3.1.0"));
    stub2.st().pending = Some("3.1.0".to_string());
    let s2 = stub2.clone();
    let mut rig = Rig::start_in(&dir, utc + 1000, move |cfg| cfg.updater = Box::new(s2));
    rig.svc().sync();
    rig.svc.take().expect("running").wait();
    // The new program starts: its version is `3.1.0`.
    let stub3 = StubUpdater::new(UpdateState::Idle, None);
    stub3.st().view.as_mut().expect("view").current_version = "3.1.0".to_string();
    let s3 = stub3.clone();
    let rig = Rig::start_in(&dir, utc + 2000, move |cfg| cfg.updater = Box::new(s3));
    let mut c = tray(&rig);
    let recent = c.call(rig.svc(), "alerts.recent", json!({}));
    let alerts = result_of(&recent)["alerts"].as_array().cloned().unwrap_or_default();
    assert_eq!(alerts.iter().filter(|a| a["kind"] == json!("update")).count(), 1, "{recent}");
    assert_eq!(alerts[0]["title_key"], json!("Notify_UpdateInstalledTitle"));
    let (dir, utc) = (rig.dir.clone(), rig.utc());
    rig.stop();
    // A third start says nothing more.
    let stub4 = StubUpdater::new(UpdateState::Idle, None);
    stub4.st().view.as_mut().expect("view").current_version = "3.1.0".to_string();
    let s4 = stub4.clone();
    let rig = Rig::start_in(&dir, utc + 1000, move |cfg| cfg.updater = Box::new(s4));
    let mut c = tray(&rig);
    let recent = c.call(rig.svc(), "alerts.recent", json!({}));
    assert!(result_of(&recent)["alerts"].as_array().map_or(true, |a| a.is_empty()), "{recent}");
    rig.stop();
}
