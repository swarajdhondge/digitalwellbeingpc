//! Rule D7 (door section G): no call and no event puts usage data into a log. The test sends every request example of the
//! door with a marker for the app name, and some calls that fail, through the running service, and then searches all
//! log files for the marker. The marker must not be found.

mod common;

use common::bridge::Bridge;
use common::spec::Spec;
use common::*;
use serde_json::{json, Value};

const MARKER: &str = "zzmarker7";

/// Put the marker in every field that holds an app, a name, a site or a device.
fn mark(v: &mut Value) {
    match v {
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                match (k.as_str(), &*x) {
                    ("app" | "hostname" | "browser", Value::String(_)) => *x = json!(MARKER),
                    ("name" | "device_name" | "text", Value::String(_)) => *x = json!(format!("{MARKER} the app")),
                    ("path", Value::String(_)) => *x = json!(format!("C:\\Programs\\{MARKER}.exe")),
                    ("playing_apps" | "allowed_apps", Value::Array(_)) => *x = json!([MARKER]),
                    _ => mark(x),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(mark),
        _ => {}
    }
}

fn all_log_text(rig: &Rig) -> String {
    let mut all = String::new();
    for e in std::fs::read_dir(rig.dir.join("logs")).expect("log folder").flatten() {
        all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
    }
    all
}

#[test]
fn no_log_line_holds_the_name_of_an_app() {
    let spec = Spec::read();
    let rig = Rig::start("privacy");
    let svc = rig.svc();
    let line = |m: i64, what: &str| format!("at {} wall {} off 60 {what}\n", mono_of(T0_UTC + m * 60_000), T0_UTC + m * 60_000);
    let mut b = Bridge::connect(&rig, &(line(0, &format!("front {MARKER} \"{MARKER} the app\""))), "1", Bridge::stage1_caps());
    b.pump(svc);
    let mut tray = rig.local();
    tray.hello(svc, "tray");
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    // A limit on the marker app, so that alerts, toasts and a minimize command carry the marker.
    tray.call(svc, "limit.put", json!({ "app": MARKER, "daily_minutes": 0, "schedule": { "start_minute": 0, "end_minute": 1439 }, "name": format!("{MARKER} the app"), "enforcement": "block" }));
    tray.call(svc, "category.set", json!({ "app": MARKER, "category": "entertainment" }));
    tray.call(svc, "focus.start", json!({ "minutes": 5 }));
    rig.run_to(&mut b, T0_UTC + 10 * 60_000);
    assert!(b.count("do.show_alert") >= 1 && b.count("do.minimize_app") >= 1, "the marker app caused toasts and a minimize");

    let mut sent = 0;
    for ex in spec.examples.iter().filter(|e| e.kind == "request") {
        let mut req = ex.json.clone();
        mark(&mut req["params"]);
        let name = ex.name.as_str();
        if name == "hello" || name == "helper.hello" || name == "service.stop" || name.starts_with("data.delete") || name == "data.export" || name == "logs.export" || name.starts_with("backup.") {
            continue;
        }
        let from_helper = name.starts_with("sys.");
        let _ = if from_helper { b.conn.raw(svc, &req.to_string()) } else { tray.raw(svc, &req.to_string()) };
        // The same call from an AI: it waits for a person, and the summary holds the name (it is an answer, not a log).
        if !from_helper {
            let _ = mcp.raw(svc, &req.to_string());
        }
        sent += 1;
    }
    println!("{sent} request examples sent with the marker");
    // Calls that fail in many ways, each with the marker in the place of a value.
    for line in [
        format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"{MARKER}.call\",\"params\":{{}}}}"),
        format!("{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"limit.put\",\"params\":{{\"app\":5,\"name\":\"{MARKER}\"}}}}"),
        format!("{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"category.set\",\"params\":{{\"app\":\"{MARKER}\",\"category\":\"{MARKER}\"}}}}"),
        format!("{{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"events.subscribe\",\"params\":{{\"topics\":[\"{MARKER}\"]}}}}"),
        format!("{{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"usage.apps\",\"params\":{{\"from\":\"{MARKER}\",\"to\":\"x\"}}}}"),
        format!("{{ not json {MARKER} "),
        format!("{{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"data.export\",\"params\":{{\"folder\":\"/{MARKER}/nowhere\"}}}}"),
    ] {
        let _ = tray.raw(svc, &line);
    }
    // A command with no answer, and a confirm request that expires.
    b.answer_commands = false;
    rig.run_to(&mut b, T0_UTC + 20 * 60_000);
    rig.set_utc(T0_UTC + 30 * 60_000);
    b.conn.close();
    svc.sync();

    let log = all_log_text(&rig);
    println!("log lines: {}", log.lines().count());
    assert!(log.contains("service started"), "the log has its first lines: {log}");
    assert!(!log.to_lowercase().contains(MARKER), "a log line holds the marker:\n{}", log.lines().filter(|l| l.to_lowercase().contains(MARKER)).collect::<Vec<_>>().join("\n"));
    // The recent lines in memory are the same lines.
    rig.stop();
}
