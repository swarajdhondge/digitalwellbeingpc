//!: the fake side of the scripted hour. The test script the test script runs the REAL service with the
//! REAL helper for one hour and writes a list of what it did (`events.tsv`). This test takes that list, plays it through the
//! service with the FAKE system part and writes the totals. The test script then compares the two sets of totals (within 2 s).
//!
//! `ignore`: it needs the list of a real run. Run: `PULSE_HOUR_EVENTS=<events.tsv> PULSE_HOUR_OUT=<out.json> cargo test -p
//! pulse-service --test hour_fake -- --ignored`.
//!
//! A line of the list: `<ms since the service was ready> TAB <kind> [TAB <app id> TAB <display name>]`, kind `front`, `input`,
//! `locked`, `unlocked`; the last line is `<ms> TAB end`.

mod common;

use common::bridge::Bridge;
use common::*;
use serde_json::json;

#[test]
#[ignore]
fn the_fake_gives_the_totals_of_the_events_of_a_real_hour() {
    let events = std::env::var("PULSE_HOUR_EVENTS").expect("PULSE_HOUR_EVENTS names the list of the real run");
    let out = std::env::var("PULSE_HOUR_OUT").expect("PULSE_HOUR_OUT names the file for the totals");
    let text = std::fs::read_to_string(&events).expect("read the list of the real run");
    let totals = play(&text);
    std::fs::write(&out, serde_json::to_string_pretty(&totals).expect("json")).expect("write the totals");
}

/// An idle stretch of 420 s with no input counts the first 300 s only (the idle notice is last input + 300 s). Room run 2026-12-16: the
/// fake counted all 420 s, because its safety check said "idle 1 s" and the service took that as the return of input.
#[test]
fn an_idle_stretch_counts_300_seconds_in_the_fake_hour() {
    let list = "0\tstart\n1000\tfront\tapp.a\tA\n1000\tinput\n11000\tinput\n21000\tinput\n441000\tinput\n451000\tinput\n461000\tend\n";
    let totals = play(list);
    // 20 s of use, 300 s of the idle stretch, 20 s of use (the start of the list at 0 to 1 s is not counted before the first front line)
    let s = totals["screen_seconds"].as_i64().expect("screen seconds");
    assert!((s - 340).abs() <= 3, "the idle stretch must count 300 s, the totals say {totals}");
}

fn play(text: &str) -> serde_json::Value {
    let mut script = String::new();
    let mut end_ms = 0i64;
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        let ms: i64 = f[0].parse().unwrap_or_else(|_| panic!("line {}: no time", n + 1));
        let utc = T0_UTC + ms;
        let at = format!("at {} wall {} off {OFF}", mono_of(utc), utc);
        match f.get(1).copied() {
            Some("front") => script.push_str(&format!("{at} front {} \"{}\"\n", f[2], f[3])),
            Some("input") => script.push_str(&format!("{at} input\n")),
            Some("locked") => script.push_str(&format!("{at} session locked\n")),
            Some("unlocked") => script.push_str(&format!("{at} session unlocked\n")),
            // the first line of a real run is `start` and the last two are `end` (the later one counts)
            Some("start") => {}
            Some("end") => end_ms = ms,
            other => panic!("line {}: unknown kind {other:?}", n + 1),
        }
    }
    assert!(end_ms > 0, "the list has no end line");
    let rig = Rig::start("hourfake");
    let mut b = Bridge::connect(&rig, &script, "1", Bridge::stage1_caps());
    // the safety check must say how long the person was idle, as the real helper does (with the default of 1 s it cancelled every idle stretch)
    b.idle_from_script = true;
    b.pump(rig.svc());
    rig.run_to(&mut b, T0_UTC + end_ms);
    let mut t = rig.local();
    t.hello(rig.svc(), "cli");
    let svc = rig.svc();
    let today = t.call(svc, "usage.today", json!({}));
    let day = result_of(&today)["day"].as_str().unwrap_or("").to_string();
    let apps = t.call(svc, "usage.apps", json!({ "from": day, "to": day, "top": 100 }));
    let totals = json!({
        "screen_seconds": result_of(&today)["screen_seconds"],
        "apps": result_of(&apps)["apps"].as_array().map(|a| a.iter().map(|x| (x["app"].as_str().unwrap_or("").to_string(), x["seconds"].clone())).collect::<serde_json::Map<_, _>>()),
    });
    rig.stop();
    totals
}
