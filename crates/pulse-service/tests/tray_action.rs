//!: the tray of the helper. `do.tray_state` carries the menu state, and `sys.tray_action` carries a click.
//! The helper connection never calls a change call itself.

mod common;

use common::*;
use pulse_types::registry::CALLS;
use serde_json::{json, Value};

const SCRIPT: &str = "";

fn start(name: &str) -> (Rig, Bridge) {
    let rig = Rig::start(name);
    let mut b = Bridge::connect(&rig, SCRIPT, "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    (rig, b)
}

fn tray_call(rig: &Rig, b: &mut Bridge, action: &str, confirm_id: Option<&str>) -> Value {
    let mut p = json!({ "action": action, "mono_ms": rig.mono() });
    if let Some(id) = confirm_id {
        p["confirm_id"] = json!(id);
    }
    let r = b.conn.call(rig.svc(), "sys.tray_action", p);
    b.pump(rig.svc());
    r
}

/// The last `do.tray_state` that the helper got.
fn last_state(b: &Bridge) -> Value {
    b.commands("do.tray_state").last().expect("a do.tray_state came")["params"].clone()
}

fn tray_client(rig: &Rig) -> Loc {
    let mut c = rig.local();
    c.hello(rig.svc(), "tray");
    c
}

#[test]
fn tray_action_focus_start_and_stop() {
    let (rig, mut b) = start("tray_action_focus");
    let svc = rig.svc();
    let mut tray = tray_client(&rig);
    assert!(last_state(&b).get("focus_running").is_none(), "no focus runs at the start: {}", last_state(&b));
    let r = tray_call(&rig, &mut b, "focus_start", None);
    assert_eq!(r["result"], json!({}), "{r}");
    assert!(tray.call(svc, "focus.current", json!({}))["result"]["session"].is_object(), "a focus session runs");
    assert_eq!(last_state(&b)["focus_running"], json!(true));
    let r = tray_call(&rig, &mut b, "focus_stop", None);
    assert_eq!(r["result"], json!({}), "{r}");
    assert!(tray.call(svc, "focus.current", json!({}))["result"]["session"].is_null());
    assert!(last_state(&b).get("focus_running").is_none(), "the field is left out when focus ends: {}", last_state(&b));
    // A failed mapped call answers with its own error, and nothing is retried.
    let r = tray_call(&rig, &mut b, "focus_stop", None);
    assert_eq!(error_name(&r), "bad_params", "{r}");
    rig.stop();
}

#[test]
fn tray_action_break_snooze_and_dismiss() {
    let (rig, mut b) = start("tray_action_break");
    let svc = rig.svc();
    // No reminder waits: the mapped calls fail with their own error.
    assert_eq!(error_name(&tray_call(&rig, &mut b, "break_snooze", None)), "bad_params");
    assert_eq!(error_name(&tray_call(&rig, &mut b, "break_dismiss", None)), "bad_params");
    let mut tray = tray_client(&rig);
    let r = tray.call(svc, "break.set", json!({ "enabled": true, "interval_minutes": 20 }));
    assert!(r.get("result").is_some(), "{r}");
    for (action, minute) in [("break_snooze", 25), ("break_dismiss", 40)] {
        rig.run_to(&mut b, T0_UTC + minute * 60_000);
        assert_eq!(last_state(&b)["break_pending"], json!(true), "a break waits before {action}: {}", last_state(&b));
        let r = tray_call(&rig, &mut b, action, None);
        assert!(r.get("result").is_some(), "{action}: {r}");
        assert!(last_state(&b).get("break_pending").is_none(), "{action} clears the pending break: {}", last_state(&b));
    }
    rig.stop();
}

#[test]
fn tray_action_confirm_yes_and_no() {
    let (rig, mut b) = start("tray_action_confirm");
    let svc = rig.svc();
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let mut tray = tray_client(&rig);
    for (action, outcome, app) in [("confirm_yes", "approved", "discord"), ("confirm_no", "declined", "reddit")] {
        let r = mcp.call(svc, "limit.put", json!({ "app": app, "daily_minutes": 60, "name": app }));
        assert_eq!(error_name(&r), "needs_confirm");
        b.pump(svc);
        let pending = tray.call(svc, "confirm.pending", json!({}));
        let id = result_of(&pending)["requests"][0]["confirm_id"].as_str().expect("a confirm id").to_string();
        let shown = last_state(&b)["confirms"].clone();
        assert_eq!(shown[0]["confirm_id"], json!(id), "the tray gets the confirm id: {shown}");
        assert!(shown[0]["summary"].is_string());
        // A confirm word with no confirm id is refused.
        assert_eq!(error_name(&tray_call(&rig, &mut b, action, None)), "bad_params");
        let r = tray_call(&rig, &mut b, action, Some(&id));
        assert_eq!(r["result"], json!({}), "{action}: {r}");
        assert!(last_state(&b).get("confirms").is_none(), "the confirm list is empty again: {}", last_state(&b));
        // The id works once.
        assert_eq!(error_name(&tray_call(&rig, &mut b, action, Some(&id))), "unknown_confirm");
        let limits = tray.call(svc, "rules.get", json!({}));
        let has = result_of(&limits)["limits"].as_array().is_some_and(|l| l.iter().any(|x| x["app"] == app));
        assert_eq!(has, outcome == "approved", "{outcome}: {limits}");
    }
    rig.stop();
}

#[test]
fn tray_action_exit_stops_the_service() {
    let (rig, mut b) = start("tray_action_exit");
    let svc = rig.svc();
    let mut tray = tray_client(&rig);
    let r = tray.call(svc, "events.subscribe", json!({ "topics": ["service.stopping"] }));
    assert!(r.get("result").is_some(), "{r}");
    let r = b.conn.call(svc, "sys.tray_action", json!({ "action": "exit", "mono_ms": rig.mono() }));
    assert_eq!(r["result"], json!({}), "{r}");
    svc.sync();
    assert!(tray.notes().iter().any(|n| n["method"] == "service.stopping"), "the service stopped");
}

#[test]
fn tray_action_refused_from_a_cli_connection_and_a_bad_word() {
    let (rig, mut b) = start("tray_action_refused");
    let svc = rig.svc();
    let mut cli = rig.local();
    cli.hello(svc, "cli");
    let r = cli.call(svc, "sys.tray_action", json!({ "action": "focus_start", "mono_ms": 1 }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    let mut tray = tray_client(&rig);
    let r = tray.call(svc, "sys.tray_action", json!({ "action": "focus_start", "mono_ms": 1 }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    assert!(tray.call(svc, "focus.current", json!({}))["result"]["session"].is_null(), "nothing ran");
    assert_eq!(error_name(&tray_call(&rig, &mut b, "open_pulse", None)), "bad_params");
    rig.stop();
}

#[test]
fn tray_action_a_helper_connection_cannot_call_the_change_calls() {
    let (rig, mut b) = start("tray_action_helper_wrong_way");
    let svc = rig.svc();
    let r = b.conn.call(svc, "focus.start", json!({}));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    let r = b.conn.call(svc, "confirm.answer", json!({ "confirm_id": "x", "answer": "yes", "input": "click" }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    rig.stop();
}

#[test]
fn tray_action_helper_allowed_list_is_unchanged() {
    let (rig, mut b) = start("tray_action_helper_list");
    let svc = rig.svc();
    let mut allowed: Vec<&str> = Vec::new();
    for call in CALLS {
        // `service.stop` would stop the rig if it were allowed, so it is a real check of the refusal too.
        let r = b.conn.call(svc, call.name, json!({}));
        if r["error"]["name"] != json!("not_allowed") {
            allowed.push(call.name);
        }
    }
    let want: Vec<&str> = CALLS.iter().map(|c| c.name).filter(|n| *n == "hello" || *n == "helper.hello" || n.starts_with("sys.")).collect();
    assert_eq!(allowed, want, "the calls that a helper connection may make");
    rig.stop();
}
