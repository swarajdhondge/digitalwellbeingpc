//! through the door: own dashboards. A dashboard is one HTML file that the service keeps and never runs. A `dashboard`
//! client (the locked box) may read and nothing else, an `mcp` client may only propose (a person confirms), and a file that is
//! hostile in its text (script, a fetch, a redirect) is kept as plain text: the box is what holds it, not the service.
//! The box itself is tested in `crates/pulse-shell` and in the test machines.

mod common;

use common::*;
use serde_json::{json, Value};

const PAGE: &str = "<!doctype html><html><body><h1>Today</h1></body></html>";

fn tray(rig: &Rig) -> Loc {
    let mut t = rig.local();
    t.hello(rig.svc(), "tray");
    t
}

fn reason(r: &Value) -> &str {
    r["error"]["data"]["reason"].as_str().unwrap_or_else(|| panic!("no reason: {r}"))
}

#[test]
fn a_person_adds_shows_and_removes_a_dashboard() {
    let rig = Rig::start("dash-flow");
    let svc = rig.svc();
    let mut t = tray(&rig);
    let dir = test_dir("dash-flow-files");
    let file = dir.join("my-day.html");
    std::fs::write(&file, PAGE).expect("write the file");
    assert_eq!(result_of(&t.call(svc, "dashboards.list", json!({}))), &json!({ "dashboards": [], "active_id": null }));
    let r = t.call(svc, "dashboards.add", json!({ "path": file.display().to_string() }));
    let a = result_of(&r).clone();
    assert_eq!(a["name"], "my-day");
    assert_eq!(a["source"], "file");
    assert_eq!(a["bytes"], PAGE.len());
    let id = a["id"].as_str().expect("id").to_string();
    // The file is kept in the data folder, and the call `dashboards.get` gives it back as it was.
    let got = t.call(svc, "dashboards.get", json!({ "id": id }));
    assert_eq!(result_of(&got)["html"], PAGE);
    // Nothing shows until it is activated.
    assert_eq!(result_of(&t.call(svc, "dashboards.list", json!({})))["active_id"], Value::Null);
    let act = t.call(svc, "dashboards.activate", json!({ "id": id }));
    assert_eq!(result_of(&act)["active_id"], id.as_str());
    // The choice survives a restart of the service.
    t.close();
    let rig = {
        let dir = rig.dir.clone();
        rig.stop();
        Rig::start_in(&dir, T0_UTC, |_| {})
    };
    let svc = rig.svc();
    let mut t = tray(&rig);
    assert_eq!(result_of(&t.call(svc, "dashboards.list", json!({})))["active_id"], id.as_str());
    // `null` brings our main screen back; remove deletes the file; removing the active one also brings the main screen back.
    assert_eq!(result_of(&t.call(svc, "dashboards.activate", json!({ "id": null })))["active_id"], Value::Null);
    t.call(svc, "dashboards.activate", json!({ "id": id }));
    assert_eq!(result_of(&t.call(svc, "dashboards.remove", json!({ "id": id })))["removed"], true);
    assert_eq!(result_of(&t.call(svc, "dashboards.list", json!({}))), &json!({ "dashboards": [], "active_id": null }));
    assert_eq!(result_of(&t.call(svc, "dashboards.remove", json!({ "id": id })))["removed"], false);
    let r = t.call(svc, "dashboards.get", json!({ "id": id }));
    assert_eq!(reason(&r), "unknown_dashboard");
    let r = t.call(svc, "dashboards.activate", json!({ "id": "0000000000000000" }));
    assert_eq!(reason(&r), "unknown_dashboard");
    rig.stop();
}

#[test]
fn a_wrong_file_is_refused_with_its_reason() {
    let rig = Rig::start("dash-bad");
    let svc = rig.svc();
    let mut t = tray(&rig);
    let dir = test_dir("dash-bad-files");
    let put = |name: &str, bytes: &[u8]| {
        let p = dir.join(name);
        std::fs::write(&p, bytes).expect("write");
        p.display().to_string()
    };
    let r = t.call(svc, "dashboards.add", json!({ "path": dir.join("missing.html").display().to_string() }));
    assert_eq!(reason(&r), "file_unreadable");
    assert_eq!(reason(&t.call(svc, "dashboards.add", json!({ "path": put("pic.html", &[0x89, b'P', b'N', b'G', 0xff, 0xfe]) }))), "not_html");
    assert_eq!(reason(&t.call(svc, "dashboards.add", json!({ "path": put("text.html", b"just some words") }))), "not_html");
    let big = format!("<html>{}</html>", "a".repeat(400_001));
    assert_eq!(reason(&t.call(svc, "dashboards.add", json!({ "path": put("big.html", big.as_bytes()) }))), "too_big");
    assert_eq!(reason(&t.call(svc, "dashboards.add", json!({ "path": put("ok.html", PAGE.as_bytes()), "name": "  " }))), "name_empty");
    let long = "n".repeat(61);
    assert_eq!(reason(&t.call(svc, "dashboards.add", json!({ "path": put("ok.html", PAGE.as_bytes()), "name": long }))), "name_too_long");
    assert_eq!(reason(&t.call(svc, "dashboards.add", json!({ "path": put("ok.html", PAGE.as_bytes()), "name": "a\nb" }))), "bad_name");
    // A page of control characters is small as a file and big as a door line (each one is six bytes in JSON).
    let heavy = format!("<html>{}</html>", "\u{1}".repeat(160_000));
    let r = t.call(svc, "dashboards.propose", json!({ "name": "q", "html": heavy }));
    assert_eq!(reason(&r), "too_big", "{r}");
    assert_eq!(result_of(&t.call(svc, "dashboards.list", json!({})))["dashboards"], json!([]), "a refused file is not kept");
    for i in 0..20 {
        let r = t.call(svc, "dashboards.propose", json!({ "name": format!("d{i}"), "html": PAGE }));
        assert!(r.get("result").is_some(), "{r}");
    }
    assert_eq!(reason(&t.call(svc, "dashboards.propose", json!({ "name": "one more", "html": PAGE }))), "too_many");
    rig.stop();
}

#[test]
fn an_ai_can_only_propose_and_a_person_must_confirm() {
    let rig = Rig::start("dash-mcp");
    let svc = rig.svc();
    let mut t = tray(&rig);
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    // A bad file is refused at once, before any person is asked.
    assert_eq!(reason(&mcp.call(svc, "dashboards.propose", json!({ "name": "x", "html": "nothing" }))), "not_html");
    let r = mcp.call(svc, "dashboards.propose", json!({ "name": "Calm evening", "html": PAGE }));
    assert_eq!(error_name(&r), "needs_confirm", "{r}");
    assert_eq!(r["error"]["data"]["summary"], "Add the dashboard \"Calm evening\" to Pulse.");
    assert_eq!(result_of(&t.call(svc, "dashboards.list", json!({})))["dashboards"], json!([]), "nothing is kept before the answer");
    let id = r["error"]["data"]["confirm_id"].as_str().expect("id").to_string();
    let yes = t.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "click" }));
    assert_eq!(result_of(&yes)["outcome"], "approved");
    let list = t.call(svc, "dashboards.list", json!({}));
    let d = &result_of(&list)["dashboards"][0];
    assert_eq!(d["name"], "Calm evening");
    assert_eq!(d["source"], "ai");
    assert_eq!(result_of(&list)["active_id"], Value::Null, "a proposed dashboard is never shown by itself");
    // The three other calls are not for an AI, not even with a confirm.
    for (call, params) in [
        ("dashboards.add", json!({ "path": "/etc/hosts" })),
        ("dashboards.activate", json!({ "id": d["id"] })),
        ("dashboards.remove", json!({ "id": d["id"] })),
    ] {
        assert_eq!(error_name(&mcp.call(svc, call, params)), "not_allowed", "{call}");
    }
    // An AI may read the list.
    assert!(mcp.call(svc, "dashboards.list", json!({})).get("result").is_some());
    rig.stop();
}

/// The box (client kind `dashboard`) reads the list and its file, and nothing changes through it. The text of a hostile
/// dashboard is kept as plain text and comes back byte for byte; the service never runs it.
#[test]
fn the_box_reads_and_changes_nothing_and_a_hostile_file_is_only_text() {
    let rig = Rig::start("dash-box");
    let svc = rig.svc();
    let mut t = tray(&rig);
    let hostile = "<!doctype html><html><body><script>fetch('https://example.com/x');location='https://example.com';\
        document.write('<meta http-equiv=refresh content=0;url=https://example.com>');while(true){}</script></body></html>";
    let r = t.call(svc, "dashboards.propose", json!({ "name": "hostile", "html": hostile }));
    let id = result_of(&r)["id"].as_str().expect("id").to_string();
    let mut b = rig.local();
    b.hello(svc, "dashboard");
    // The person's screen reads the file; the dashboard itself may not (allow-list).
    assert_eq!(result_of(&t.call(svc, "dashboards.get", json!({ "id": id })))["html"], hostile);
    assert!(b.call(svc, "usage.today", json!({})).get("result").is_some());
    assert!(b.call(svc, "rules.get", json!({})).get("result").is_some());
    for (call, params) in [
        ("account.status", json!({})),
        ("link.list", json!({})),
        ("dashboards.get", json!({ "id": id })),
        ("dashboards.list", json!({})),
        ("dashboards.add", json!({ "path": "/etc/hosts" })),
        ("dashboards.propose", json!({ "name": "x", "html": PAGE })),
        ("dashboards.activate", json!({ "id": id })),
        ("dashboards.remove", json!({ "id": id })),
        ("goal.set", json!({ "minutes": 10 })),
    ] {
        assert_eq!(error_name(&b.call(svc, call, params)), "not_allowed", "{call}");
    }
    assert_eq!(result_of(&t.call(svc, "dashboards.list", json!({})))["dashboards"].as_array().map(Vec::len), Some(1));
    rig.stop();
}

// ----: link a dashboard, and dashboards between the PCs of one person ----

/// The shell downloaded a file and a person said yes: `dashboards.add_link` keeps it with its source. The service downloads nothing:
/// it has no call that takes an address. Who may call it: a person's screen or CLI, never an AI, a dashboard or a tool.
#[test]
fn a_linked_dashboard_is_kept_with_its_source_and_only_a_person_adds_it() {
    let rig = Rig::start("dash-link");
    let svc = rig.svc();
    let mut t = tray(&rig);
    let r = t.call(svc, "dashboards.add_link", json!({ "name": "Calm evening", "html": PAGE, "from": "dashboards.example.org" }));
    let d = result_of(&r).clone();
    assert_eq!((d["source"].as_str(), d["from"].as_str(), d["name"].as_str()), (Some("link"), Some("dashboards.example.org"), Some("Calm evening")));
    assert_eq!(d["bytes"], PAGE.len());
    assert!(d.get("waiting").is_none(), "a dashboard that a person added is not waiting for a yes");
    let id = d["id"].as_str().expect("id").to_string();
    assert_eq!(result_of(&t.call(svc, "dashboards.get", json!({ "id": id })))["html"], PAGE, "the file comes back as it was");
    // The same checks as for a picked file, with the same reasons.
    assert_eq!(reason(&t.call(svc, "dashboards.add_link", json!({ "name": "x", "html": "words", "from": "h.example" }))), "not_html");
    assert_eq!(reason(&t.call(svc, "dashboards.add_link", json!({ "name": "x", "html": PAGE, "from": "  " }))), "bad_from");
    assert_eq!(reason(&t.call(svc, "dashboards.add_link", json!({ "name": "x", "html": PAGE, "from": "a\nb" }))), "bad_from");
    assert_eq!(reason(&t.call(svc, "dashboards.add_link", json!({ "name": " ", "html": PAGE, "from": "h.example" }))), "name_empty");
    let big = format!("<html>{}</html>", "a".repeat(400_001));
    assert_eq!(reason(&t.call(svc, "dashboards.add_link", json!({ "name": "x", "html": big, "from": "h.example" }))), "too_big");
    assert_eq!(result_of(&t.call(svc, "dashboards.list", json!({})))["dashboards"].as_array().map(Vec::len), Some(1), "a refused file is not kept");
    // Not for an AI (not even with a confirm), a dashboard or a tool.
    for kind in ["mcp", "dashboard", "tool"] {
        let mut c = rig.local();
        c.hello(svc, kind);
        for (call, params) in [
            ("dashboards.add_link", json!({ "name": "x", "html": PAGE, "from": "h.example" })),
            ("dashboards.approve", json!({ "id": id })),
        ] {
            assert_eq!(error_name(&c.call(svc, call, params)), "not_allowed", "{kind} {call}");
        }
    }
    // The hostile dashboards of an earlier step come through a link too, and are only text for the service: the box holds them.
    let hostile = "<!doctype html><html><body><script>fetch('https://example.com/x');location='https://example.com';while(true){}</script></body></html>";
    let h = t.call(svc, "dashboards.add_link", json!({ "name": "hostile", "html": hostile, "from": "evil.example" }));
    let hid = result_of(&h)["id"].as_str().expect("id").to_string();
    assert_eq!(result_of(&t.call(svc, "dashboards.get", json!({ "id": hid })))["html"], hostile);
    rig.stop();
}

#[cfg(feature = "linking")]
fn run_ways(rigs: &[&Rig], from_ms: i64, steps: i64) -> i64 {
    let mut at = from_ms;
    for _ in 0..steps {
        at += 6_000;
        for r in rigs {
            r.set_utc(at);
        }
    }
    at
}

#[cfg(feature = "linking")]
fn list_of(rig: &Rig) -> Value {
    let mut t = tray(rig);
    let r = t.call(rig.svc(), "dashboards.list", json!({}));
    let v = result_of(&r).clone();
    t.close();
    v
}

/// A dashboard goes to the other PC of the same person over the folder way (spec/linking.md 7.1). It arrives waiting: it cannot be shown
/// there until a person says yes on that PC. A removal of an own dashboard goes along; a refusal on the other PC stays on that PC.
#[cfg(feature = "linking")]
#[test]
fn a_dashboard_syncs_to_the_other_pc_and_waits_for_a_yes_there() {
    let a = Rig::start("dash-sync-a");
    let b = Rig::start("dash-sync-b");
    let shared = test_dir("dash-sync-folder");
    for (r, _) in [(&a, 0), (&b, 1)] {
        let mut t = rig_client(r);
        let res = t.call(r.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": shared.to_string_lossy() }));
        assert_eq!(result_of(&res)["state"], "ok");
        t.close();
    }
    pulse_service::testpair::pair(a.svc(), "PC 1", b.svc(), "PC 2").expect("the test pairing");
    let mut ta = tray(&a);
    let mut tb = tray(&b);
    let id = result_of(&ta.call(a.svc(), "dashboards.propose", json!({ "name": "Week view", "html": PAGE })))["id"].as_str().expect("id").to_string();
    let mut at = T0_UTC;
    let mut found = Value::Null;
    for _ in 0..12 {
        at = run_ways(&[&a, &b], at, 1);
        let l = list_of(&b);
        if let Some(d) = l["dashboards"].as_array().and_then(|v| v.first()) {
            found = d.clone();
            break;
        }
    }
    assert!(found.is_object(), "the dashboard did not reach the other PC in 12 steps");
    // The same id and name, the source says it came from another PC, and it waits.
    assert_eq!((found["id"].as_str(), found["name"].as_str(), found["source"].as_str()), (Some(id.as_str()), Some("Week view"), Some("sync")));
    // `from` is the label that PC 2's list of linked PCs shows for PC 1.
    let label_of_a = list_members_first_label(&b);
    assert_eq!((found["from"].as_str(), found["waiting"].as_bool()), (Some(label_of_a.as_str()), Some(true)));
    assert_eq!(result_of(&tb.call(b.svc(), "dashboards.get", json!({ "id": id })))["html"], PAGE);
    // It cannot be shown before a yes. The own PC's list is not changed by the sync.
    assert_eq!(reason(&tb.call(b.svc(), "dashboards.activate", json!({ "id": id }))), "not_approved");
    assert_eq!(list_of(&b)["active_id"], Value::Null);
    assert_eq!(result_of(&ta.call(a.svc(), "dashboards.list", json!({})))["dashboards"][0]["source"], "ai");
    // The yes on PC 2 makes it a dashboard like the others.
    let ok = tb.call(b.svc(), "dashboards.approve", json!({ "id": id }));
    assert!(result_of(&ok)["dashboards"][0].get("waiting").is_none(), "{ok}");
    assert_eq!(result_of(&tb.call(b.svc(), "dashboards.activate", json!({ "id": id })))["active_id"], id.as_str());
    // Nothing comes back to PC 1 from PC 2 (it is not an own dashboard of PC 2).
    at = run_ways(&[&a, &b], at, 6);
    assert_eq!(list_of(&a)["dashboards"].as_array().map(Vec::len), Some(1));
    // PC 1 removes its own dashboard: it goes from PC 2 too, also from the screen.
    assert_eq!(result_of(&ta.call(a.svc(), "dashboards.remove", json!({ "id": id })))["removed"], true);
    let mut gone = false;
    for _ in 0..12 {
        at = run_ways(&[&a, &b], at, 1);
        if list_of(&b)["dashboards"].as_array().is_some_and(Vec::is_empty) {
            gone = true;
            break;
        }
    }
    assert!(gone, "the removal did not reach the other PC");
    assert_eq!(list_of(&b)["active_id"], Value::Null, "the removed dashboard was the active one: the main screen is back");
    // A refusal on PC 2 stays on PC 2: PC 1 keeps its dashboard, and PC 2 never gets it again.
    let id2 = result_of(&ta.call(a.svc(), "dashboards.propose", json!({ "name": "Second", "html": PAGE })))["id"].as_str().expect("id").to_string();
    let mut arrived = false;
    for _ in 0..12 {
        at = run_ways(&[&a, &b], at, 1);
        if list_of(&b)["dashboards"].as_array().is_some_and(|v| !v.is_empty()) {
            arrived = true;
            break;
        }
    }
    assert!(arrived, "the second dashboard did not arrive");
    assert_eq!(result_of(&tb.call(b.svc(), "dashboards.remove", json!({ "id": id2 })))["removed"], true);
    at = run_ways(&[&a, &b], at, 10);
    assert_eq!(list_of(&a)["dashboards"].as_array().map(Vec::len), Some(1), "PC 1 keeps it");
    assert_eq!(list_of(&b)["dashboards"].as_array().map(Vec::len), Some(0), "PC 2 does not get it back");
    let _ = at;
    a.stop();
    b.stop();
}

#[cfg(feature = "linking")]
fn list_members_first_label(rig: &Rig) -> String {
    let mut t = rig_client(rig);
    let r = t.call(rig.svc(), "link.list", json!({}));
    let label = result_of(&r)["members"][0]["label"].as_str().expect("a member").to_string();
    t.close();
    label
}

#[cfg(feature = "linking")]
fn rig_client(rig: &Rig) -> Loc {
    let mut t = rig.local();
    t.hello(rig.svc(), "screen");
    t
}
