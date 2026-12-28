//!: developer mode and the read keys on the door (`developer.set`, `keys.create`, `keys.list`, `keys.revoke`).
//! The local web address is not built yet (it waits for), so its tests are not here.

mod common;

use common::*;
use serde_json::json;

#[test]
fn a_tool_changes_nothing_until_developer_mode_is_on() {
    let rig = Rig::start("developer-tool");
    let svc = rig.svc();
    let mut tray = rig.local();
    tray.hello(svc, "tray");
    let mut tool = rig.local();
    tool.hello(svc, "tool");
    let goal = json!({ "minutes": 120 });

    // Off by default: a change call is refused, a read works.
    let r = tool.call(svc, "goal.set", goal.clone());
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    assert!(tool.call(svc, "usage.today", json!({})).get("result").is_some());
    assert_eq!(result_of(&tray.call(svc, "keys.list", json!({})))["developer"], json!(false));

    // On: the change call runs. Developer mode and the keys stay closed to a tool, and an AI never gets them.
    assert_eq!(result_of(&tray.call(svc, "developer.set", json!({ "on": true })))["on"], json!(true));
    let r = tool.call(svc, "goal.set", goal.clone());
    assert!(r.get("result").is_some(), "{r}");
    for (call, params) in [("developer.set", json!({ "on": false })), ("keys.create", json!({ "label": "x" })), ("keys.list", json!({})), ("keys.revoke", json!({ "id": "a1b2c3d4" }))] {
        let r = tool.call(svc, call, params);
        assert_eq!(error_name(&r), "not_allowed", "{call}: {r}");
    }
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    for (call, params) in [("developer.set", json!({ "on": false })), ("keys.create", json!({ "label": "x" }))] {
        let r = mcp.call(svc, call, params);
        assert_eq!(error_name(&r), "not_allowed", "{call}: {r}");
    }

    // Off again: the tool is refused again.
    tray.call(svc, "developer.set", json!({ "on": false }));
    let r = tool.call(svc, "goal.set", goal);
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    rig.stop();
}

#[test]
fn a_key_is_shown_once_and_listed_without_the_key() {
    let rig = Rig::start("developer-keys");
    let svc = rig.svc();
    let mut tray = rig.local();
    tray.hello(svc, "tray");

    let made = tray.call(svc, "keys.create", json!({ "label": "my script" }));
    let key = result_of(&made)["key"].as_str().expect("the key").to_string();
    let id = result_of(&made)["id"].as_str().expect("the id").to_string();
    assert!(key.starts_with("pulse_rk_"), "{key}");

    let list = tray.call(svc, "keys.list", json!({}));
    assert!(!list.to_string().contains(&key), "keys.list shows the key: {list}");
    assert_eq!(result_of(&list)["keys"][0]["id"], json!(id));

    assert_eq!(error_name(&tray.call(svc, "keys.create", json!({ "label": "  " }))), "bad_params");
    assert_eq!(error_name(&tray.call(svc, "keys.revoke", json!({ "id": "00000000" }))), "bad_params");
    assert!(tray.call(svc, "keys.revoke", json!({ "id": id })).get("result").is_some());
    assert_eq!(result_of(&tray.call(svc, "keys.list", json!({})))["keys"], json!([]));
    rig.stop();
}
