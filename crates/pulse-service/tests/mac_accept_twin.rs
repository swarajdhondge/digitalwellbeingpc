//! The twin of the Mac acceptance hour (the test script). The test machine ran one scripted hour with the real
//! helper and wrote what the script did (the app switches, the inputs, the lock). This test plays the same script through the fake
//! system part, with the same rules, and writes the totals and the alerts of the service to `twin.json`.
//! the test script then holds the two results side by side. The test does nothing unless `PULSE_ACCEPT_DIR` names
//! the folder of a run, so the ordinary test run is not touched.

mod common;

use common::bridge::Bridge;
use common::*;
use serde_json::{json, Value};
use std::path::Path;

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// `ms<TAB>text` lines.
fn log(text: &str) -> Vec<(i64, String)> {
    text.lines().filter(|l| !l.trim().is_empty()).map(|l| {
        let (ms, rest) = l.split_once('\t').unwrap_or((l, ""));
        (ms.trim().parse::<i64>().unwrap_or_else(|_| panic!("a time in {l:?}")), rest.trim().to_string())
    }).collect()
}

fn name_of(bundle: &str) -> &'static str {
    match bundle {
        "com.apple.textedit" => "TextEdit",
        "com.apple.calculator" => "Calculator",
        "com.apple.dictionary" => "Dictionary",
        "com.apple.stickies" => "Stickies",
        other => panic!("an app that the script does not know: {other}"),
    }
}

#[test]
fn the_twin_of_the_scripted_hour() {
    let Some(dir) = std::env::var_os("PULSE_ACCEPT_DIR").map(std::path::PathBuf::from) else {
        eprintln!("PULSE_ACCEPT_DIR is not set: nothing to play");
        return;
    };
    let config: Value = serde_json::from_str(&read(&dir, "config.json")).expect("config.json");
    let t0 = config["t0_ms"].as_i64().expect("t0_ms");
    let t_end = config["t_end_ms"].as_i64().expect("t_end_ms");
    let local_sec = config["t0_local_sec"].as_i64().expect("t0_local_sec");
    // The twin day: the same second of the local day as the real run, on the first day at or after the base day of the tests.
    let twin_t0 = T0_UTC + ((local_sec - 8 * 3600).rem_euclid(86_400)) * 1000;
    let map = |real_ms: i64| twin_t0 + (real_ms - t0);

    let mut lines: Vec<(i64, usize, String)> = Vec::new();
    for (ms, bundle) in log(&read(&dir, "switch.log")) {
        let b = bundle.to_lowercase();
        lines.push((ms, 1, format!("front {b} \"{}\"", name_of(&b))));
    }
    for (ms, _) in log(&read(&dir, "inputs.log")) {
        lines.push((ms, 2, "input".to_string()));
    }
    for (ms, what) in log(&read(&dir, "phases.log")) {
        match what.as_str() {
            "lock" => {
                lines.push((ms, 3, "session locked".to_string()));
                lines.push((ms + config["lock_front_none_after_ms"].as_i64().unwrap_or(1000), 4, "front none".to_string()));
            }
            "unlock" => lines.push((ms, 3, "session unlocked".to_string())),
            _ => {}
        }
    }
    lines.sort_by_key(|l| (l.0, l.1));
    lines.retain(|l| l.0 >= t0 && l.0 <= t_end);
    let script: String = lines.iter().map(|(ms, _, what)| format!("at {} wall {} off 60 {what}\n", mono_of(map(*ms)), map(*ms))).collect();

    let sdir = test_dir("twin");
    // the real service counts from its first front app event, 0.1 s after t0; a start 10 s earlier counted 10 s the real one did not (test run 2026-12-16)
    let rig = Rig::start_in(&sdir, twin_t0 - 200, |_| {});
    let svc = rig.svc();
    let mut b = Bridge::connect(&rig, &script, "1", Bridge::all_yes());
    // the safety check must say how long the person was idle, as the real helper does (with the default of 1 s it cancelled every idle stretch)
    b.idle_from_script = true;
    b.pump(svc);
    let mut t = rig.local();
    t.hello(svc, "tray");
    t.call(svc, "goal.set", json!({ "minutes": config["goal"], "notify": true, "remind_every_minutes": 0 }));
    t.call(svc, "limit.put", json!({ "app": config["limit_app"], "daily_minutes": config["limit"], "enforcement": "warn", "remind_every_minutes": 0 }));
    t.call(svc, "break.set", json!({ "enabled": true, "interval_minutes": config["break"], "sound": true }));
    t.call(svc, "winddown.set", json!({ "enabled": true, "start_minute": config["wd_start"], "end_minute": config["wd_end"], "show_notification": true, "show_visual_cue": true }));
    rig.run_to(&mut b, map(t_end));

    // Two days wide: the run may cross a local midnight. Nothing else is in the folder.
    let range = json!({ "from": "2026-12-12", "to": "2026-12-16" });
    let r = result_of(&t.call(svc, "usage.range", range.clone())).clone();
    let a = result_of(&t.call(svc, "usage.apps", json!({ "from": "2026-12-12", "to": "2026-12-16", "top": 100 }))).clone();
    let al = result_of(&t.call(svc, "alerts.recent", json!({ "limit": 50 }))).clone();
    let alerts: Vec<Value> = al["alerts"].as_array().expect("alerts").iter().map(|x| {
        json!({ "kind": x["kind"], "rel_s": (x["raised_at"]["utc_ms"].as_i64().unwrap_or(0) - twin_t0) as f64 / 1000.0 })
    }).collect();
    let doc = json!({ "total_seconds": r["total_seconds"], "apps": a["apps"], "alerts": alerts, "script_lines": lines.len() });
    std::fs::write(dir.join("twin.json"), serde_json::to_string_pretty(&doc).expect("json")).expect("write twin.json");
    println!("twin: {doc}");
    rig.stop();
}
