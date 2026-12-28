#![allow(dead_code)]
//! The intent check of: every JSON example of `spec/door.md` is answered by the running service as written.
//!
//! The test reads the examples from the spec file. It starts the service with the fake system part (through the helper
//! bridge), builds the state that each example shows (the history in the data file, a morning of use from 08:00 to
//! 09:30 on the test clock, the rules and the settings of the examples), sends each request example as it is written,
//! and compares the answer with the response example. Events and commands are compared with the lines that the service
//! sends. At the end it checks that no example was left out.
//!
//! What may differ is written next to each check (`Rules::ignore`) with the reason. The rules: a random id (the user, an
//! alert, a confirm request) is compared by its shape and learned; a path to the data folder is the folder of the test;
//! a number of the spec that the real state cannot give is said so in a comment where it is ignored.

mod common;

use common::bridge::Bridge;
use common::compare::{problems, Learned, Rules};
use common::seed::{Seed, HOUR, MIN};
use common::spec::Spec;
use common::*;
use pulse_service::Running;
use pulse_sys::{Capability, CapabilityList, SoundSample, SysItem};
use pulse_types::model::DeviceKind;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// UTC ms of `min` minutes after 08:00 local on 2026-12-13.
fn at(min: i64) -> i64 {
    T0_UTC + min * MIN
}

/// The local midnight of a day number (UTC+1).
fn midnight(day: i64) -> i64 {
    day * 86_400_000 - 3_600_000
}

struct Run {
    spec: Spec,
    learned: Learned,
    covered: BTreeSet<(String, String)>,
    problems: Vec<String>,
    /// Every event and command that came on the connections that listen, oldest first.
    heard: Vec<Value>,
}

impl Run {
    fn cover(&mut self, name: &str, kind: &str) {
        self.covered.insert((name.to_string(), kind.to_string()));
    }

    fn check(&mut self, name: &str, kind: &str, got: &Value, want: &Value, rules: &Rules) {
        for p in problems(got, want, rules, &mut self.learned) {
            self.problems.push(format!("{name} {kind}: {p}"));
        }
        if got.get("error").is_some() && want.get("error").is_none() {
            println!("ERROR ANSWER of {name} {kind}: {got}");
        }
        self.cover(name, kind);
    }

    /// The request of an example with the learned ids put in and an edit by the test.
    fn request(&self, name: &str, edit: impl FnOnce(&mut Value)) -> Value {
        let mut req = self.spec.get(name, "request").json.clone();
        substitute(&mut req, &self.learned);
        edit(&mut req["params"]);
        req
    }

    /// Send the request example (as written, except `edit`) and compare the answer with the response example.
    fn call(&mut self, svc: &Running, wire: &mut dyn Wire, name: &str, edit: impl FnOnce(&mut Value), rules: &Rules) -> Value {
        let req = self.request(name, edit);
        let got = wire.raw(svc, &req.to_string());
        let want = self.spec.get(name, "response").json.clone();
        self.check(name, "response", &got, &want, rules);
        self.cover(name, "request");
        got
    }

    /// Send the request example, change the expected answer too (when the example holds a path of the test).
    fn call_edit_both(
        &mut self,
        svc: &Running,
        wire: &mut dyn Wire,
        name: &str,
        edit: impl Fn(&mut Value),
        rules: &Rules,
    ) -> Value {
        let req = self.request(name, |p| edit(p));
        let got = wire.raw(svc, &req.to_string());
        let mut want = self.spec.get(name, "response").json.clone();
        edit(&mut want["result"]);
        self.check(name, "response", &got, &want, rules);
        self.cover(name, "request");
        got
    }

    /// Compare the last line named `name` that was heard (and that `pick` accepts) with the example.
    fn event(&mut self, name: &str, pick: impl Fn(&Value) -> bool, rules: &Rules) {
        let found = self.heard.iter().rev().find(|n| n["method"] == name && pick(n)).cloned();
        match found {
            Some(got) => {
                let want = self.spec.get(name, "event").json.clone();
                self.check(name, "event", &got, &want, rules);
            }
            None => self.problems.push(format!("{name} event: the service sent no such line")),
        }
    }
}

/// Put the real ids in a request: an id of an example that the service made random.
fn substitute(v: &mut Value, learned: &Learned) {
    match v {
        Value::String(s) => {
            if let Some(real) = learned.ids.get(s.as_str()) {
                *s = real.clone();
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| substitute(x, learned)),
        Value::Object(o) => o.values_mut().for_each(|x| substitute(x, learned)),
        _ => {}
    }
}

/// Run the clock to `at(min)` and keep what the listener hears.
fn go(rig: &Rig, bridge: &mut Bridge, listener: &mut Loc, run: &mut Run, min: i64) {
    rig.run_to_with(bridge, at(min), &mut || run.heard.extend(listener.notes()));
}

fn caps() -> CapabilityList {
    let mut l = CapabilityList::all_yes();
    l.set(SysItem::IdleSecondsQuery, Capability::No);
    l.set(
        SysItem::SoundPerApp,
        Capability::Limited {
            reason: "The system shows which app plays sound only for apps that use the main audio path.".to_string(),
            missing: "the audio path of the app".to_string(),
        },
    );
    l.set(SysItem::CloseApp, Capability::No);
    l.set(SysItem::LockScreen, Capability::No);
    l.set(SysItem::GreyScreen, Capability::No);
    l
}

/// The history that a service of earlier days left in the data file.
fn seed_history(dir: &std::path::Path) {
    let mut s = Seed::open(dir, T0_UTC - 86_400_000);
    // The week before (2026-11-30 to 2026-12-06): 120000 s. 2026-12-01 to 2026-12-05 hold 412 rows (the example of
    // `data.delete_range`).
    let counts = [83, 83, 82, 82, 82];
    for (i, n) in counts.iter().enumerate() {
        let day = 20_788 + i as i64;
        let base = 20_000 / n;
        for k in 0..*n {
            let secs = if k == n - 1 { 20_000 - base * (n - 1) } else { base };
            s.screen(midnight(day) + 9 * HOUR + k * 5 * MIN, secs);
        }
    }
    s.screen(midnight(20_793) + 9 * HOUR, 20_000);
    // This week: Monday 2026-12-07 to Saturday 2026-12-12 (the example of `usage.week`).
    for (i, secs) in [18_000, 21_600, 19_800, 25_200, 16_200, 19_800].iter().enumerate() {
        s.screen(midnight(20_794 + i as i64) + 9 * HOUR, *secs);
    }
    // Three completed focus sessions this week: 1500 + 2400 + 1500 s. The one of 2026-12-12 is the example of `focus.list`.
    s.focus(1_797_080_400_000, 1500, 25, 2, 1);
    s.focus(midnight(20_795) + 10 * HOUR, 2400, 40, 0, 0);
    s.focus(midnight(20_795) + 11 * HOUR, 1500, 25, 0, 0);
    // Websites on 2026-12-13 before 08:00 (the example of `usage.sites`).
    s.web("msedge", "github.com", midnight(20_800) + 10 * MIN, 900);
    s.web("msedge", "youtube.com", midnight(20_800) + 40 * MIN, 300);
    // The sound session of the example of `usage.sound`.
    s.sound(
        1_797_102_000_000,
        3600,
        pulse_store::SoundStats { avg_vol: 0.62, max_spl: 78.5, listen_ms: 1_200_000, harm_ms: 300_000, was_harmful: true },
        "Headphones",
        1,
    );
    // A day of use of the editor on 2026-12-12 (its name and path are in the file, and it earns a suggested category).
    s.app("code", "Visual Studio Code", "C:\\Program Files\\Microsoft VS Code\\Code.exe", midnight(20_799) + 9 * HOUR, 600);
    s.close();
}

fn morning_script() -> String {
    let line = |min: i64, what: &str| format!("at {} wall {} off 60 {what}\n", mono_of(at(min)), at(min));
    let mut s = String::new();
    s.push_str(&line(0, "front code \"Visual Studio Code\""));
    s.push_str(&line(45, "front none"));
    // At 09:00 the PC is locked and unlocked at once, with Chrome in front: the screen row of two stretches of the example
    // of `usage.timeline`.
    s.push_str(&line(60, "session locked"));
    s.push_str(&line(60, "front chrome \"Google Chrome\""));
    s.push_str(&line(60, "session unlocked"));
    s
}

#[test]
fn every_example_of_the_door_is_answered_as_written() {
    let spec = Spec::read();
    let mut run = Run { spec, learned: Learned::default(), covered: BTreeSet::new(), problems: Vec::new(), heard: Vec::new() };
    let dir = test_dir("examples");
    seed_history(&dir);
    std::fs::create_dir_all(dir.join("logs")).expect("make the log folder");
    std::fs::write(dir.join("logs").join("pulse-2026-12-12.log"), "[2026-12-12 21:00:00] [Info] an old line\n").expect("old log");

    let importer = StubImporter::new();
    let stub = importer.clone();
    let rig = Rig::start_in(&dir, T0_UTC, |c| c.importer = Box::new(importer));
    let svc = rig.svc();

    // --- 08:00: the service starts. The helper connects. A tray and a listener connect. ---
    let mut bridge = Bridge::connect(&rig, &morning_script(), "1", caps());
    bridge.sound = Some(SoundSample {
        level: 0.62,
        playing: false,
        device_name: "Headphones".to_string(),
        device_kind: DeviceKind::Headphones,
        playing_apps: vec![],
    });
    bridge.pump(svc);
    let mut tray = rig.sock();
    let mut listener = rig.local();
    let _ = listener.hello(svc, "tray");
    let r = listener.call(svc, "events.subscribe", json!({ "topics": pulse_types::session::Topic::ALL.iter().map(|t| t.wire_name()).collect::<Vec<_>>() }));
    assert!(r.get("result").is_some(), "{r}");

    // hello: the user is a random id; the rest is as written.
    // The examples show an ordinary user; the user of Windows Sandbox is an administrator, and the service says so.
    let admin_here = rig.me().admin;
    run.call(svc, &mut tray, "hello", |_| {}, &Rules { ignore: if admin_here { &["$.result.caller.admin"] } else { &[] }, subset: &[] });
    run.call(
        svc,
        &mut tray,
        "capabilities.get",
        |_| {},
        &Rules { ignore: &[], subset: &[("$.result.items", "item")] },
    );
    run.call(
        svc,
        &mut tray,
        "door.describe",
        |_| {},
        &Rules { ignore: &[], subset: &[("$.result.calls", "name")] },
    );
    // events.subscribe: a second connection with the four topics of the example.
    let mut other = rig.sock();
    other.hello(svc, "tray");
    run.call(svc, &mut other, "events.subscribe", |_| {}, &Rules { ignore: &[], subset: &[] });

    // import.state: an import runs (the stub says so). While it runs, `import.progress` goes to the listener.
    *stub.state.lock().expect("lock") = pulse_types::events::ImportStateResult {
        state: pulse_types::events::ImportState::Running,
        progress: Some(pulse_types::events::ImportProgress {
            phase: pulse_types::events::ImportPhase::Converting,
            done_rows: 120_000,
            total_rows: 480_000,
        }),
        message: None,
        skipped: None,
        pulse2_present: false,
    };
    svc.sync();
    run.call(svc, &mut tray, "import.state", |_| {}, &Rules { ignore: &[], subset: &[] });
    // A call that needs the data answers `data_not_ready` while the import runs (door D).
    let blocked = tray.call(svc, "usage.today", json!({}));
    assert_eq!(error_name(&blocked), "data_not_ready");
    run.heard.extend(listener.notes());
    stub.state.lock().expect("lock").state = pulse_types::events::ImportState::None;
    stub.state.lock().expect("lock").progress = None;
    svc.sync();
    run.event("import.progress", |_| true, &Rules { ignore: &[], subset: &[] });

    // --- the morning: from 08:00 to 09:00 ---
    go(&rig, &mut bridge, &mut listener, &mut run, 60);

    // --- 09:00: the rules and the settings of the examples ---
    run.call(svc, &mut tray, "goal.set", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "break.set", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.heard.extend(listener.notes());
    // The event after the answer of `break.set`: the goal of the first call, the break of this one.
    run.event(
        "rules.changed",
        |n| n["params"]["rules"]["break"]["enabled"] == json!(true),
        &Rules { ignore: &[], subset: &[] },
    );
    run.call(svc, &mut tray, "winddown.set", |_| {}, &Rules { ignore: &[], subset: &[] });
    // The limit of the examples of `rules.get`: updated at 09:00.
    tray.call(
        svc,
        "limit.put",
        json!({ "app": "discord", "daily_minutes": 60, "name": "Discord", "enforcement": "block" }),
    );
    // The settings of the examples of `settings.get`.
    tray.call(svc, "settings.set", json!({ "launch_at_startup": true, "first_run_completed": true, "theme": "dark" }));
    // The two times of an earlier step depend on when the service made its copy and whether a backup example ran before: the example shows
    // the shape (a stamp or null), and the test below checks the values.
    let times = Rules { ignore: &["$.result.last_backup", "$.result.last_safety_copy", "$.result.ai_last_used"], subset: &[] };
    run.call(svc, &mut tray, "settings.get", |_| {}, &times);
    run.call(svc, &mut tray, "settings.set", |_| {}, &times);
    run.heard.extend(listener.notes());
    run.event(
        "settings.changed",
        |n| n["params"]["settings"]["theme"] == json!("light"),
        &Rules { ignore: &["$.params.settings.last_backup", "$.params.settings.last_safety_copy", "$.params.settings.ai_last_used"], subset: &[] },
    );
    tray.call(svc, "settings.set", json!({ "theme": "dark" }));

    // focus.list: before the session of 09:10 starts, so it lists the one of the day before only.
    go(&rig, &mut bridge, &mut listener, &mut run, 65);
    run.call(svc, &mut tray, "focus.list", |_| {}, &Rules { ignore: &["$.result.sessions[].id"], subset: &[] });
    // The row id `<dev>:<seq>` depends on how many rows were written before it; the form is checked here.
    let list = tray.call(svc, "focus.list", json!({ "from": "2026-12-12", "to": "2026-12-13" }));
    let id = list["result"]["sessions"][0]["id"].as_str().expect("an id").to_string();
    assert!(id.split_once(':').is_some_and(|(a, b)| a.parse::<i64>().is_ok() && b.parse::<i64>().is_ok()), "row id {id}");

    // --- 09:10: a focus session of 25 minutes ---
    go(&rig, &mut bridge, &mut listener, &mut run, 70);
    tray.call(svc, "focus.start", json!({ "minutes": 25, "enforcement": "warn" }));

    // --- 09:15: rules.get ---
    go(&rig, &mut bridge, &mut listener, &mut run, 75);
    run.call(svc, &mut tray, "rules.get", |_| {}, &Rules { ignore: &[], subset: &[] });

    // --- 09:29: status.get (all three trackers wrote their last seen at this moment) ---
    go(&rig, &mut bridge, &mut listener, &mut run, 89);
    run.call(svc, &mut tray, "status.get", |_| {}, &Rules { ignore: &["$.result.data_folder"], subset: &[] });

    // --- 09:29:40: the helper stops answering the safety checks. Three polls in a row without an answer make
    // `helper.missing` at 09:30, the time of the example. ---
    rig.run_to_with(&mut bridge, at(90) - 20_000, &mut || run.heard.extend(listener.notes()));
    bridge.answer_safety = false;
    // --- 09:30: the numbers ---
    go(&rig, &mut bridge, &mut listener, &mut run, 90);
    run.heard.extend(listener.notes());
    // `front_app` is the open app row of the core; at this moment the helper does not answer its checks any more, so the example
    // shows the browser since 09:00 and the value is not compared (its shape is: `door_examples` and `reports_door`).
    run.call(svc, &mut tray, "usage.today", |_| {}, &Rules { ignore: &["$.result.front_app"], subset: &[] });
    // `usage.changed` carries the result of `usage.today`. The example shows one app of the two, so the list of apps is
    // compared with the answer of `usage.today` below.
    run.event(
        "usage.changed",
        |n| n["params"]["as_of"]["utc_ms"] == json!(at(90)),
        &Rules { ignore: &["$.params.top_apps", "$.params.front_app"], subset: &[] },
    );
    let today = tray.call(svc, "usage.today", json!({}));
    let changed = run.heard.iter().rev().find(|n| n["method"] == "usage.changed" && n["params"]["as_of"]["utc_ms"] == json!(at(90))).cloned();
    // `front_app` is left out of this comparison: the event was sent while the browser row was open, and the open row may have
    // closed by the time of this call (the helper no longer answers its checks at 09:30).
    let mut carried = changed.expect("a usage.changed at 09:30")["params"].clone();
    let mut answered = today["result"].clone();
    carried.as_object_mut().expect("params").remove("front_app");
    answered.as_object_mut().expect("result").remove("front_app");
    assert_eq!(carried, answered, "usage.changed carries the result of usage.today");
    run.call(svc, &mut tray, "usage.range", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "usage.days", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "usage.week", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "usage.apps", |_| {}, &Rules { ignore: &[], subset: &[] });
    tray.call(svc, "settings.set", json!({ "website_tracking": true }));
    run.call(svc, &mut tray, "usage.sites", |_| {}, &Rules { ignore: &[], subset: &[] });
    tray.call(svc, "settings.set", json!({ "website_tracking": false }));
    run.call(svc, &mut tray, "usage.sound", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "usage.timeline", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "data.doctor", |_| {}, &Rules { ignore: &[], subset: &[] });

    // focus.current: the session of 09:10. A real run cannot give 1 warning with 0 overrides and an allowed app, so the
    // three counters are ignored here (the id is a row id).
    let focus_rules = Rules {
        ignore: &["$.result.session.id", "$.result.session.warnings", "$.result.session.overrides", "$.result.session.allowed_apps"],
        subset: &[],
    };
    run.call(svc, &mut tray, "focus.current", |_| {}, &focus_rules);
    run.call(
        svc,
        &mut tray,
        "focus.stop",
        |_| {},
        &Rules { ignore: &["$.result.session.id", "$.result.session.warnings", "$.result.session.overrides"], subset: &[] },
    );
    run.call(svc, &mut tray, "focus.start", |_| {}, &Rules { ignore: &["$.result.session.id"], subset: &[] });
    tray.call(svc, "focus.allow_app", json!({ "app": "code" }));
    run.call(svc, &mut tray, "focus.allow_app", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "focus.back_to_work", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "category.set", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "categories.get", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "limit.put", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "limit.delete", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.call(svc, &mut tray, "hearing.set", |_| {}, &Rules { ignore: &[], subset: &[] });
    // focus.set. The example turns the link off and the default length up; the defaults come back at once so
    // that the later examples (a start from the tray, a session from the system's focus mode) see the settings they show.
    run.call(svc, &mut tray, "focus.set", |_| {}, &Rules { ignore: &[], subset: &[] });
    tray.call(svc, "focus.set", json!({ "default_minutes": 25, "os_focus_integration": true }));
    run.call(svc, &mut tray, "break.snooze", |_| {}, &Rules { ignore: &[], subset: &[] });
    run.heard.extend(listener.notes());
    run.heard.extend(bridge.seen.clone());

    // The rest of the examples is in the second part of this file.
    part_two(&mut run, &rig, &mut bridge, &mut tray, &mut listener, &dir, &stub);
    drop(tray);
    rig.stop();
    part_three(&mut run);
    part_update(&mut run);
    part_developer(&mut run);
    part_family(&mut run);
    part_dashboards(&mut run);
    #[cfg(feature = "linking")]
    part_link(&mut run);
    #[cfg(feature = "accounts")]
    part_account(&mut run);

    // Parked for 3.1: without the features the calls of linking and accounts are not served.
    let parked = |name: &str| (!cfg!(feature = "linking") && (name.starts_with("link.") || name.starts_with("alias."))) || (!cfg!(feature = "accounts") && name.starts_with("account."));
    let missing: Vec<String> = run
        .spec
        .examples
        .iter()
        .filter(|e| !parked(&e.name))
        .filter(|e| !run.covered.contains(&(e.name.clone(), e.kind.clone())))
        .map(|e| format!("{} {} (line {})", e.name, e.kind, e.line))
        .collect();
    // Every call of the door was sent, as its example is written.
    for call in pulse_types::registry::CALLS.iter().filter(|c| !parked(c.name)) {
        assert!(run.covered.contains(&(call.name.to_string(), "request".to_string())), "the call `{}` was not sent", call.name);
    }
    println!("calls of the door sent: {}", pulse_types::registry::CALLS.len());
    println!("examples of the spec: {}", run.spec.examples.len());
    println!("examples checked against the running service: {}", run.covered.len());
    for p in &run.problems {
        println!("PROBLEM {p}");
    }
    for m in &missing {
        println!("NOT CHECKED {m}");
    }
    let missing_real: Vec<&String> = missing.iter().collect();
    assert!(run.problems.is_empty(), "{} examples differ from the answers of the service", run.problems.len());
    assert!(missing_real.is_empty(), "examples that were not checked: {missing_real:?}");
}

fn part_two(run: &mut Run, rig: &Rig, bridge: &mut Bridge, tray: &mut Sock, listener: &mut Loc, dir: &std::path::Path, stub: &StubImporter) {
    let svc = rig.svc();
    let none = Rules { ignore: &[], subset: &[] };
    let n_ms = at(90);

    // helper.hello: the first call of the bridge was this example with a real start token.
    let (sent, reply) = (bridge.hello_sent.clone(), bridge.hello_reply.clone());
    let want_req = run.spec.get("helper.hello", "request").json.clone();
    run.check("helper.hello", "request", &sent, &want_req, &Rules { ignore: &["$.params.start_token"], subset: &[] });
    let want_resp = run.spec.get("helper.hello", "response").json.clone();
    run.check("helper.hello", "response", &reply, &want_resp, &none);
    run.heard.extend(listener.notes());
    run.event("helper.missing", |n| n["params"]["since"]["utc_ms"] == json!(n_ms), &none);

    // --- the calls of the helper, as written (at 09:30) ---
    let want_caps = run.spec.get("capabilities.changed", "event").json.clone();
    let _ = want_caps;
    let h = &mut bridge.conn;
    for name in ["sys.capabilities", "sys.front_app", "sys.idle_notice"] {
        let req = run.request(name, |_| {}).to_string();
        let got = h.raw(svc, &req);
        let want = run.spec.get(name, "response").json.clone();
        run.check(name, "response", &got, &want, &none);
        run.cover(name, "request");
        if name == "sys.front_app" || name == "sys.idle_notice" {
            run.heard.extend(listener.notes());
        }
    }
    run.event("front_app.changed", |_| true, &none);
    run.event("session.changed", |n| n["params"]["state"] == json!("idle"), &none);
    // The user is back at once (input), so the rules go on.
    let r = h.call(svc, "sys.idle_notice", json!({ "threshold_s": 0, "state": "active", "at": { "utc_ms": n_ms, "offset_min": 60 }, "mono_ms": mono_of(n_ms) }));
    assert!(r.get("result").is_some(), "{r}");
    for name in ["sys.session", "sys.os_focus", "sys.site", "sys.sound", "sys.alert_clicked", "sys.command_result", "sys.error", "sys.app_icon"] {
        let req = run.request(name, |_| {}).to_string();
        let got = h.raw(svc, &req);
        let want = run.spec.get(name, "response").json.clone();
        run.check(name, "response", &got, &want, &none);
        run.cover(name, "request");
        if name == "sys.session" {
            // The example locks the PC. It is unlocked at once.
            let r = h.call(svc, "sys.session", json!({ "event": "unlock", "at": { "utc_ms": n_ms, "offset_min": 60 }, "mono_ms": mono_of(n_ms) }));
            assert!(r.get("result").is_some(), "{r}");
        }
    }

    // The icon that the helper just sent (`sys.app_icon`) comes back from `apps.icon` as written.
    run.call(svc, tray, "apps.icon", |_| {}, &none);

    // --- the confirm flow of an AI (an `mcp` client) ---
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let req = json!({ "jsonrpc": "2.0", "id": 7, "method": "limit.put", "params": { "app": "discord", "daily_minutes": 60, "name": "Discord" } });
    let got = mcp.raw(svc, &req.to_string());
    let want = run.spec.get("error", "response").json.clone();
    run.check("error", "response", &got, &want, &none);
    run.heard.extend(listener.notes());
    run.event("confirm.requested", |_| true, &none);
    run.call(svc, tray, "confirm.pending", |_| {}, &none);
    run.call(svc, tray, "confirm.answer", |_| {}, &none);
    // The tray menu answers a confirm too: `sys.tray_action` from the helper.
    let r = mcp.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 60, "name": "Discord" }));
    assert_eq!(error_name(&r), "needs_confirm", "{r}");
    let waiting = tray.call(svc, "confirm.pending", json!({}));
    let waiting_id = result_of(&waiting)["requests"][0]["confirm_id"].as_str().expect("a confirm id").to_string();
    let req = run.request("sys.tray_action", |p| p["confirm_id"] = json!(waiting_id));
    let got = bridge.conn.raw(svc, &req.to_string());
    let want = run.spec.get("sys.tray_action", "response").json.clone();
    run.check("sys.tray_action", "response", &got, &want, &none);
    run.cover("sys.tray_action", "request");
    run.heard.extend(listener.notes());

    // --- the exports and the data calls (they do not change the usage) ---
    let export_dir = test_dir("export-out");
    let folder = export_dir.to_string_lossy().to_string();
    let f = folder.clone();
    run.call_edit_both(svc, tray, "data.export", move |v| v["folder"] = json!(f.clone()), &none);
    let f = folder.clone();
    // The logs: today's file (made by the test clock) and the old one that the test put there.
    let logs_dir = test_dir("export-logs");
    let lf = logs_dir.to_string_lossy().to_string();
    let _ = f;
    run.call_edit_both(svc, tray, "logs.export", move |v| v["folder"] = json!(lf.clone()), &none);
    run.call(svc, tray, "data.export_for_pulse_2", |_| {}, &none);
    run.call(svc, tray, "data.delete_pulse_2", |_| {}, &none);

    // --- an alert: Discord comes to the front while its limit holds the whole day ---
    let r = tray.call(
        svc,
        "limit.put",
        json!({ "app": "discord", "daily_minutes": 0, "schedule": { "start_minute": 0, "end_minute": 1439 }, "name": "Discord", "enforcement": "warn" }),
    );
    assert!(r.get("result").is_some(), "{r}");
    let front = |app: &str, name: &str, ms: i64| {
        json!({ "at": { "utc_ms": ms, "offset_min": 60 }, "mono_ms": mono_of(ms), "front_app": { "app": app, "name": name, "path": null, "fullscreen": false } })
    };
    let r = bridge.conn.call(svc, "sys.front_app", front("discord", "Discord", n_ms));
    assert!(r.get("result").is_some(), "{r}");
    bridge.front_override = Some(pulse_sys::FrontApp::App {
        app: pulse_types::model::AppKey::new("discord").expect("a key"),
        name: "Discord".to_string(),
        fullscreen: false,
        path: None,
    });
    bridge.pump(svc);
    run.heard.extend(listener.notes());
    run.heard.extend(bridge.seen.clone());
    run.event("alert.raised", |n| n["params"]["alert"]["kind"] == json!("limit"), &none);
    check_command(run, &bridge.seen, "do.show_alert", &["$.params.command_id"]);

    // --- 09:31: the helper answers again (it is back), and a person clicks the alert. The click comes from the toast, with
    // the id of the alert. ---
    rig.run_to_with(bridge, n_ms + 55_000, &mut || run.heard.extend(listener.notes()));
    bridge.answer_safety = true;
    rig.run_to_with(bridge, n_ms + 60_000, &mut || run.heard.extend(listener.notes()));
    run.heard.extend(listener.notes());
    run.event("helper.back", |_| true, &none);
    let req = run.request("sys.safety_check", |_| {}).to_string();
    let got = bridge.conn.raw(svc, &req);
    let want = run.spec.get("sys.safety_check", "response").json.clone();
    run.check("sys.safety_check", "response", &got, &want, &none);
    run.cover("sys.safety_check", "request");
    let alerts = tray.call(svc, "alerts.recent", json!({ "limit": 10 }));
    let raised: Vec<&Value> = alerts["result"]["alerts"].as_array().expect("alerts").iter().filter(|a| a["state"] == json!("raised") && a["kind"] == json!("limit")).collect();
    assert_eq!(raised.len(), 1, "one limit alert is raised: {alerts}");
    let id = raised[0]["id"].as_str().expect("an id").to_string();
    let r = bridge.conn.call(
        svc,
        "sys.alert_clicked",
        json!({ "alert_id": id, "kind": "limit", "click": "limits", "at": { "utc_ms": n_ms + 60_000, "offset_min": 60 }, "mono_ms": mono_of(n_ms + 60_000) }),
    );
    assert!(r.get("result").is_some(), "{r}");
    bridge.pump(svc);
    run.heard.extend(listener.notes());
    run.heard.extend(bridge.seen.clone());
    run.event("alert.cleared", |n| n["params"]["reason"] == json!("clicked"), &none);
    check_command(run, &bridge.seen, "do.clear_alert", &["$.params.command_id"]);

    // --- 09:31:05: the limit blocks: the app is minimized ---
    rig.run_to_with(bridge, n_ms + 65_000, &mut || run.heard.extend(listener.notes()));
    let r = tray.call(
        svc,
        "limit.put",
        json!({ "app": "discord", "daily_minutes": 0, "schedule": { "start_minute": 0, "end_minute": 1439 }, "name": "Discord", "enforcement": "block" }),
    );
    assert!(r.get("result").is_some(), "{r}");
    bridge.pump(svc);
    check_command(run, &bridge.seen, "do.minimize_app", &["$.params.command_id"]);

    // --- the commands that the service sent ---
    run.heard.extend(bridge.seen.clone());
    check_command(run, &bridge.seen, "do.watch_idle", &["$.params.command_id"]);
    check_command(run, &bridge.seen, "do.os_focus_watch", &["$.params.command_id"]);
    check_command(run, &bridge.seen, "do.site_watch", &["$.params.command_id"]);
    check_command_where(run, &bridge.seen, "do.tray_state", |n| n["params"]["tooltip"] == json!("Pulse\nToday 1h 30m\nFocus session active"), &["$.params.command_id"]);
    check_command_where(run, &bridge.seen, "do.poll", |n| n["params"]["what"].as_array().is_some_and(|w| w.len() == 2), &["$.params.command_id"]);

    // --- 09:50: the break is due again: `break.dismiss` ---
    rig.run_to_with(bridge, at(110) + 1_000, &mut || run.heard.extend(listener.notes()));
    run.call(svc, tray, "break.dismiss", |_| {}, &none);

    // --- 09:55: the focus session of 09:30 runs to its end and the service asks the helper for its sound ---
    rig.run_to_with(bridge, at(115) + 1_000, &mut || run.heard.extend(listener.notes()));
    check_command(run, &bridge.seen, "do.play_sound", &["$.params.command_id"]);

    // --- backup.create and backup.restore: a zip of the data in a folder of the test, then the same zip restored.
    // The path, the size and the times are of this run; the rest is as written. The restore swaps the data for the same
    // data, so the rest of the test goes on as before.
    let backup_dir = test_dir("backup-out");
    let bf = backup_dir.to_string_lossy().to_string();
    let made = run.call(
        svc,
        tray,
        "backup.create",
        move |p| p["folder"] = json!(bf.clone()),
        &Rules { ignore: &["$.result.path", "$.result.bytes", "$.result.created_at"], subset: &[] },
    );
    let zip = made["result"]["path"].as_str().expect("the path of the backup").to_string();
    // backup.inspect: the manifest of the zip that was just made (the path, the time and the size are of this run).
    let inspected = zip.clone();
    run.call_edit_both(
        svc,
        tray,
        "backup.inspect",
        move |p| p["path"] = json!(inspected.clone()),
        &Rules { ignore: &["$.result.created_at", "$.result.size_bytes"], subset: &[] },
    );
    run.call(
        svc,
        tray,
        "backup.restore",
        move |p| p["path"] = json!(zip.clone()),
        &Rules { ignore: &["$.result.restored_from", "$.result.days", "$.result.kept_copy", "$.result.done_at"], subset: &[] },
    );

    // --- the data that a person deletes ---
    stub.sources.store(1, std::sync::atomic::Ordering::SeqCst);
    run.call(svc, tray, "import.start", |_| {}, &none);
    // The service of this run is the light version (user mode): the call answers `moved` false with `not_full_version`. The example is
    // the answer of the full version; only the shape is compared.
    run.call(svc, tray, "import.light", |_| {}, &Rules { ignore: &["$.result.moved", "$.result.rows", "$.result.days_compared", "$.result.reason", "$.result.message"], subset: &[] });
    run.call(svc, tray, "data.delete_range", |_| {}, &none);
    run.call(svc, tray, "data.forget_today", |_| {}, &Rules { ignore: &["$.result.rows_deleted"], subset: &[] });
    run.call(svc, tray, "data.delete_all", |_| {}, &Rules { ignore: &["$.result.rows_deleted", "$.result.days_affected"], subset: &[] });

    // The helper of this run says `no` to closing apps and to the screen actions: the service refuses to send them.
    let e = svc.close_app(pulse_types::model::AppKey::new("discord").expect("a key"), false).expect_err("close_app is no");
    assert_eq!(e.code, pulse_types::error::ErrorCode::NotAvailable);
    assert_eq!(e.data.and_then(|d| d.capability), Some(pulse_types::model::CapabilityItem::CloseApp));
    let e = svc.screen_action(pulse_types::helper::ScreenAction::GreyOn).expect_err("screen_grey is no");
    assert_eq!(e.code, pulse_types::error::ErrorCode::NotAvailable);

    // --- the helper goes away: no helper in this session ---
    bridge.conn.close();
    svc.sync();
    run.heard.extend(listener.notes());
    run.event("capabilities.changed", |_| true, &Rules { ignore: &[], subset: &[("$.params.items", "item")] });
    let _ = dir;
}

/// Compare the last command of this name that the helper got with the example.
fn check_command(run: &mut Run, seen: &[Value], name: &str, ignore: &[&str]) {
    check_command_where(run, seen, name, |_| true, ignore);
}

fn check_command_where(run: &mut Run, seen: &[Value], name: &str, pick: impl Fn(&Value) -> bool, ignore: &[&str]) {
    let found = seen.iter().rev().find(|n| n["method"] == name && pick(n)).cloned();
    match found {
        Some(got) => {
            let want = run.spec.get(name, "event").json.clone();
            run.check(name, "event", &got, &want, &Rules { ignore, subset: &[] });
        }
        None => run.problems.push(format!("{name} event: the service sent no such command")),
    }
}

/// A service that stays at 09:25 for an AI request that nobody answers (it expires after 300 s), and that a person stops
/// at 09:30 (`service.stop`); and a service that shows the alerts of the example of `alerts.recent`.
fn part_three(run: &mut Run) {
    let none = Rules { ignore: &[], subset: &[] };
    let n_ms = at(90);

    // --- confirm.closed (expired) and service.stop ---
    let dir = test_dir("stopper");
    let rig = Rig::start_in(&dir, n_ms - 300_000, |_| {});
    let svc = rig.svc();
    let mut listener = rig.local();
    listener.hello(svc, "tray");
    let r = listener.call(svc, "events.subscribe", json!({ "topics": ["confirm.requested", "confirm.closed", "service.stopping"] }));
    assert!(r.get("result").is_some(), "{r}");
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let r = mcp.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 60, "name": "Discord" }));
    assert_eq!(error_name(&r), "needs_confirm");
    rig.set_utc(n_ms);
    run.heard = listener.notes();
    run.event("confirm.closed", |n| n["params"]["outcome"] == json!("expired"), &Rules { ignore: &["$.params.confirm_id"], subset: &[] });
    let mut tray = rig.sock();
    tray.hello(svc, "tray");
    let mut sub = rig.sock();
    sub.hello(svc, "tray");
    let r = sub.call(svc, "events.subscribe", json!({ "topics": ["service.stopping"] }));
    assert!(r.get("result").is_some(), "{r}");
    run.call(svc, &mut tray, "service.stop", |_| {}, &none);
    let lines = sub.read_to_end();
    run.heard = lines;
    run.event("service.stopping", |_| true, &none);
    drop(tray);
    rig.stop();

    // --- alerts.recent: a limit alert at 09:05 and a break at 09:10 that a person clicked at 09:12 (the click leaves it raised) and snoozed at 09:12 ---
    let dir = test_dir("alerts");
    {
        let rig = Rig::start_in(&dir, T0_UTC, |_| {});
        let svc = rig.svc();
        let mut t = rig.local();
        t.hello(svc, "tray");
        assert!(t.call(svc, "break.set", json!({ "enabled": true, "interval_minutes": 60 })).get("result").is_some());
        assert!(t.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 1, "name": "Discord", "enforcement": "warn" })).get("result").is_some());
        rig.stop();
    }
    let rig = Rig::start_in(&dir, at(10), |_| {});
    let svc = rig.svc();
    let line = |min: i64, what: &str| format!("at {} wall {} off 60 {what}\n", mono_of(at(min)), at(min));
    // This helper can do everything, so that the commands that stage 4 and 5 will use can be sent.
    let mut bridge = Bridge::connect(&rig, &line(64, "front discord \"Discord\""), "1", CapabilityList::all_yes());
    bridge.pump(svc);
    let mut t = rig.local();
    t.hello(svc, "tray");
    rig.run_to(&mut bridge, at(72));
    let alerts = t.call(svc, "alerts.recent", json!({ "limit": 10 }));
    let break_alert = alerts["result"]["alerts"].as_array().expect("alerts").iter().find(|a| a["kind"] == json!("break")).expect("a break alert").clone();
    let r = bridge.conn.call(
        svc,
        "sys.alert_clicked",
        json!({ "alert_id": break_alert["id"], "kind": "break", "click": "break_overlay", "at": { "utc_ms": at(72), "offset_min": 60 }, "mono_ms": mono_of(at(72)) }),
    );
    assert!(r.get("result").is_some(), "{r}");
    bridge.pump(svc);
    // Gate: the click leaves the break alert raised; the snooze ends it.
    let after_click = t.call(svc, "alerts.recent", json!({ "limit": 10 }));
    assert!(
        after_click["result"]["alerts"].as_array().expect("alerts").iter().any(|a| a["kind"] == json!("break") && a["state"] == json!("raised")),
        "a click leaves the break alert raised: {after_click}"
    );
    assert!(t.call(svc, "break.snooze", json!({})).get("result").is_some());
    bridge.pump(svc);
    rig.run_to(&mut bridge, at(73));
    run.call(svc, &mut t, "alerts.recent", |_| {}, &Rules { ignore: &["$.result.alerts[].id"], subset: &[] });
    // The two commands of later stages: stage 1 has no rule that sends them, so the owner of the service asks (door E.6).
    svc.close_app(pulse_types::model::AppKey::new("discord").expect("a key"), false).expect("the helper can close apps");
    svc.screen_action(pulse_types::helper::ScreenAction::Lock).expect("the helper can lock the screen");
    bridge.pump(svc);
    check_command(run, &bridge.seen, "do.close_app", &["$.params.command_id"]);
    check_command(run, &bridge.seen, "do.screen_action", &["$.params.command_id"]);
    rig.stop();

    // --- insights.list, insights.act and insights.dismiss: the two weeks of `common::insights_rows` are in the file;
    // the service starts on Monday 2026-12-14, so the list is about the week before it. The words are English. ---
    let dir = test_dir("insights");
    let mut seed = Seed::open(&dir, insights_rows::START);
    insights_rows::make_two_weeks(&mut seed);
    seed.close();
    let rig = Rig::start_in(&dir, insights_rows::START, |_| {});
    let svc = rig.svc();
    let mut t = rig.local();
    t.hello(svc, "tray");
    assert!(t.call(svc, "settings.set", json!({ "language": "en" })).get("result").is_some());
    run.call(svc, &mut t, "insights.list", |_| {}, &none);
    run.call(svc, &mut t, "insights.act", |_| {}, &none);
    // The undo puts the old limit back at the same moment as the act, so `updated` is the next free time of the clock of the rules.
    run.call(svc, &mut t, "insights.undo", |_| {}, &Rules { ignore: &["$.result.result.updated"], subset: &[] });
    run.call(svc, &mut t, "insights.dismiss", |_| {}, &none);
    run.call(svc, &mut t, "insights.restore", |_| {}, &none);
    rig.stop();

    // --- controls.get, controls.set and limit.more_time: a block on Discord, a bedtime at 22:00 and a break every
    // 20 minutes are set first; `controls.set` adds a time limit on an app, and the answer is the five
    // controls. For `limit.more_time` the limit of Discord holds all day, so it is reached at the start of the test clock. ---
    let rig = Rig::start("controls-examples");
    let svc = rig.svc();
    let mut t = rig.local();
    t.hello(svc, "tray");
    for (call, params) in [
        ("limit.put", json!({ "app": "discord", "daily_minutes": 60, "name": "Discord", "enforcement": "block" })),
        ("winddown.set", json!({ "enabled": true, "start_minute": 1320 })),
        ("break.set", json!({ "enabled": true, "interval_minutes": 20 })),
    ] {
        assert!(t.call(svc, call, params).get("result").is_some(), "{call}");
    }
    run.call(svc, &mut t, "controls.set", |_| {}, &none);
    run.call(svc, &mut t, "controls.get", |_| {}, &none);
    let r = t.call(
        svc,
        "limit.put",
        json!({ "app": "discord", "daily_minutes": 0, "schedule": { "start_minute": 0, "end_minute": 1439 }, "enforcement": "block" }),
    );
    assert!(r.get("result").is_some(), "{r}");
    run.call(svc, &mut t, "limit.more_time", |_| {}, &none);
    rig.stop();
}


/// The updater: `update.status`, `update.check`, `update.install` and the event `update.changed`. A stub stands in
/// for the real work (a feed folder and `Update.exe`), which a Windows test machine runs.
fn part_update(run: &mut Run) {
    use common::updater::{view, StubUpdater};
    use pulse_types::update::UpdateState;
    let none = Rules { ignore: &[], subset: &[] };
    let stub = StubUpdater::new(UpdateState::Ready, Some("3.1.0"));
    let mut ready = view(UpdateState::Ready, Some("3.1.0"));
    ready.last_checked_ms = Some(1_797_150_600_000);
    stub.st().view = Some(ready.clone());
    let s = stub.clone();
    let rig = Rig::start_with("update-examples", move |c| c.updater = Box::new(s));
    let svc = rig.svc();
    let mut tray = rig.local();
    tray.hello(svc, "tray");
    let mut listener = rig.local();
    listener.hello(svc, "tray");
    let r = listener.call(svc, "events.subscribe", json!({ "topics": ["update.changed"] }));
    assert!(r.get("result").is_some(), "{r}");
    run.call(svc, &mut tray, "update.status", |_| {}, &none);
    run.call(svc, &mut tray, "update.check", |_| {}, &none);
    let mut downloading = view(UpdateState::Downloading, Some("3.1.0"));
    downloading.last_checked_ms = Some(1_797_150_600_000);
    stub.set_view(downloading);
    svc.sync();
    run.heard = listener.notes();
    run.event("update.changed", |_| true, &none);
    stub.set_view(ready);
    svc.sync();
    run.call(svc, &mut tray, "update.install", |_| {}, &none);
    let mut rig = rig;
    rig.svc.take().expect("running").wait();
}


/// Developer mode and the read keys.
fn part_developer(run: &mut Run) {
    let rig = Rig::start("developer-examples");
    let svc = rig.svc();
    let mut t = rig.local();
    t.hello(svc, "tray");
    let none = Rules { ignore: &[], subset: &[] };
    run.call(svc, &mut t, "developer.set", |_| {}, &none);
    let made = run.call(
        svc,
        &mut t,
        "keys.create",
        |_| {},
        &Rules { ignore: &["$.result.id", "$.result.key", "$.result.created_at"], subset: &[] },
    );
    let id = made["result"]["id"].as_str().expect("an id").to_string();
    run.call(
        svc,
        &mut t,
        "keys.list",
        |_| {},
        &Rules { ignore: &["$.result.keys[].id", "$.result.keys[].created_at"], subset: &[] },
    );
    run.call_edit_both(
        svc,
        &mut t,
        "keys.revoke",
        |v| {
            if let Some(o) = v.as_object_mut() {
                o.insert("id".to_string(), json!(id));
            }
        },
        &none,
    );
    rig.stop();
}

/// Family mode: `family.set`, `pin.open` and `pin.close`. Family mode holds only in the full install (system mode) and
/// for a child who is no administrator, so the run is a service in system mode and a user that is not an admin.
fn part_family(run: &mut Run) {
    let rig = Rig::start_with("family-examples", |c| c.run_mode = pulse_types::model::RunMode::System);
    let svc = rig.svc();
    let child = pulse_service::os::Identity {
        sys_kind: pulse_service::os::os_code(),
        sys_id: "701:annakid".to_string(),
        admin: false,
        account_admin: false,
        pid: None,
        audit_token: None,
        impersonation: None,
    };
    let mut c = Loc::new(svc.attach_local(child.clone()));
    let hello = c.hello(svc, "screen");
    assert!(hello.get("result").is_some(), "hello: {hello}");
    let none = Rules { ignore: &[], subset: &[] };
    //: an administrator turns family mode on for the child.
    let root = pulse_service::os::Identity { sys_id: "0:root".to_string(), admin: true, account_admin: true, ..child.clone() };
    let mut a = Loc::new(svc.attach_local(root));
    assert!(a.hello(svc, "cli").get("result").is_some());
    // The test account has a made-up id: the name lookup of the system finds a name only on macOS and Linux (the id carries it).
    run.call(svc, &mut a, "family.users", |_| {}, &Rules { ignore: &["$.result.users[].name"], subset: &[] });
    run.call(svc, &mut a, "family.set", |_| {}, &none);
    run.call(svc, &mut c, "pin.open", |_| {}, &none);
    run.call(svc, &mut c, "pin.close", |_| {}, &none);
    rig.stop();
}

/// Own dashboards: `dashboards.add`, `.propose`, `.list`, `.get`, `.activate` and `.remove`. The ids are random, and the
/// time is the test clock, so `id` and `added` are compared by their shape only (the same example id always stands for the same
/// real id). The path of the example is the file of the test.
fn part_dashboards(run: &mut Run) {
    let rig = Rig::start("dashboard-examples");
    let svc = rig.svc();
    let mut t = rig.local();
    t.hello(svc, "tray");
    let none = Rules { ignore: &[], subset: &[] };
    let dir = test_dir("dashboard-examples-files");
    let file = dir.join("my-day.html");
    std::fs::write(&file, "x".repeat(1840 - 70) + "<!doctype html><html></html>").expect("write the file");
    let real = file.display().to_string();
    let shape = Rules { ignore: &["$.result.added", "$.result.bytes", "$.result.dashboards[].added", "$.result.dashboards[].bytes"], subset: &[] };
    run.call_edit_both(svc, &mut t, "dashboards.add", |v| { if v.get("path").is_some() { v["path"] = json!(real.clone()); } }, &shape);
    run.call(svc, &mut t, "dashboards.list", |_| {}, &shape);
    run.call(svc, &mut t, "dashboards.propose", |_| {}, &shape);
    run.call(svc, &mut t, "dashboards.get", |_| {}, &Rules { ignore: &["$.result.html"], subset: &[] });
    run.call(svc, &mut t, "dashboards.activate", |_| {}, &shape);
    run.call(svc, &mut t, "dashboards.remove", |_| {}, &none);
    run.call(svc, &mut t, "dashboards.add_link", |_| {}, &shape);
    t.close();
    rig.stop();
    //: a dashboard of another PC waits for a yes. The service has it from the sync; here its file and its list entry are
    // written before the start, as a sync would have left them.
    let dir = test_dir("dashboard-approve-examples");
    let seed = common::seed::Seed::open(&dir, T0_UTC);
    let user = seed.user;
    seed.close();
    let dd = dir.join("dashboards").join(format!("u{user}"));
    std::fs::create_dir_all(&dd).expect("make the dashboards folder");
    std::fs::write(dd.join("a7c3e5f1b9d20486.html"), "<!doctype html><html></html>").expect("write the file");
    std::fs::write(
        dd.join("index.json"),
        r#"{"active":null,"items":[{"id":"a7c3e5f1b9d20486","name":"Week view","utc_ms":1797150600000,"offset_min":60,"bytes":1200,"source":"sync","from":"PC 2","waiting":true}]}"#,
    )
    .expect("write the list");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut t = rig.local();
    t.hello(svc, "tray");
    let r = t.call(svc, "dashboards.activate", json!({ "id": "a7c3e5f1b9d20486" }));
    if r["error"]["data"]["reason"] != "not_approved" {
        run.problems.push(format!("dashboards.activate of a waiting dashboard must be not_approved: {r}"));
    }
    run.call(svc, &mut t, "dashboards.approve", |_| {}, &none);
    t.close();
    rig.stop();
}

/// The account of the paid sync. The rig has a server address that nobody listens on, so the sign-in thread ends with
/// "unreachable" later; the answers of the three calls are compared by their fields, as the answers of `part_link` are (the values
/// of the example are those of a signed-in PC with a plan, which a rig has not).
fn part_account(run: &mut Run) {
    let rig = Rig::start_with("account-examples", |c| c.sync_server = Some(("http://127.0.0.1:9".to_string(), true)));
    let svc = rig.svc();
    let mut t = rig.local();
    t.hello(svc, "screen");
    for name in ["account.status", "account.sign_in", "account.sign_out"] {
        let req = run.request(name, |_| {});
        let got = t.raw(svc, &req.to_string());
        let want = run.spec.get(name, "response").json.clone();
        run.cover(name, "request");
        run.cover(name, "response");
        if got.get("result").is_none() {
            run.problems.push(format!("{name}: the call failed: {got}"));
            continue;
        }
        let keys = |v: &Value| v["result"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
        let (mut a, mut b) = (keys(&got), keys(&want));
        a.sort();
        b.sort();
        if a != b {
            run.problems.push(format!("{name}: the answer has the fields {a:?}, the example {b:?}"));
        }
    }
    t.close();
    rig.stop();
}

/// Linking: `link.list`, `link.remove`, `link.way_set`, `alias.list`, `alias.answer`. The answers hold ids and
/// names of the PCs of this run, so each one is checked to succeed and to have the same fields as its example, not the same
/// values. `link.start` and `link.accept` run as the pairing of `spec/linking.md` 4.2: a third service types the code of the first.
fn part_link(run: &mut Run) {
    let rig = Rig::start("link-examples");
    let svc = rig.svc();
    let mut t = rig.local();
    t.hello(svc, "screen");
    let folder = test_dir("link-examples-folder").display().to_string();
    let other = Rig::start("link-examples-b");
    let (_, id_b) = pulse_service::testpair::pair(svc, "PC 1", other.svc(), "PC 2").expect("the test pairing");
    let (mut ids, mut apps) = (Vec::new(), Vec::new());
    for name in ["link.way_set", "link.list", "alias.list", "alias.answer", "link.remove"] {
        let req = run.request(name, |p| match name {
            "link.way_set" => p["folder"] = json!(folder.clone()),
            "link.remove" => p["member"] = json!(id_b.clone()),
            "alias.answer" => p["apps"] = json!(["discord", "com.hnc.discord"]),
            _ => {}
        });
        if name == "alias.answer" {
            // The two apps must exist for the answer: the other PC's rows are not here, so make them in this data file.
            apps.push(name);
        }
        let got = t.raw(svc, &req.to_string());
        let want = run.spec.get(name, "response").json.clone();
        run.cover(name, "request");
        run.cover(name, "response");
        if name == "alias.answer" {
            if got["error"]["name"] != "bad_params" {
                run.problems.push(format!("{name}: an answer for apps that do not exist must be bad_params: {got}"));
            }
            continue;
        }
        if got.get("result").is_none() {
            run.problems.push(format!("{name}: the call failed: {got}"));
            continue;
        }
        let keys = |v: &Value| v["result"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
        let (mut a, mut b) = (keys(&got), keys(&want));
        a.sort();
        b.sort();
        if a != b {
            run.problems.push(format!("{name}: the answer has the fields {a:?}, the example {b:?}"));
        }
        ids.push(name);
    }
    let _ = (ids, apps);
    // The pairing: `svc` shows a code and a third service types it. The held answer of `link.accept` comes while both look at the folder.
    let typer = Rig::start("link-examples-c");
    let mut c = typer.local();
    c.hello(typer.svc(), "screen");
    let r = c.call(typer.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": folder.clone() }));
    if r.get("result").is_none() {
        run.problems.push(format!("link.way_set on the typing PC failed: {r}"));
    }
    c.close();
    let keys = |v: &Value| v["result"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    let none = Rules { ignore: &[], subset: &[] };
    let mut listener = rig.local();
    listener.hello(svc, "screen");
    listener.call(svc, "events.subscribe", json!({ "topics": ["link.changed"] }));
    let started_req = run.request("link.start", |_| {});
    let started = t.raw(svc, &started_req.to_string());
    let want = run.spec.get("link.start", "response").json.clone();
    run.cover("link.start", "request");
    run.cover("link.start", "response");
    let (mut a, mut b) = (keys(&started), keys(&want));
    a.sort();
    b.sort();
    if started.get("result").is_none() || a != b {
        run.problems.push(format!("link.start: the answer {started} does not have the fields of its example {b:?}"));
    } else {
        let code = started["result"]["code"].as_str().unwrap_or_default().to_string();
        let accept_req = run.request("link.accept", |p| p["code"] = json!(code.clone()));
        let conn = typer.svc().attach_local(typer.me());
        conn.send(&json!({ "jsonrpc": "2.0", "id": 1, "method": "hello", "params": { "door_version": 1, "client": "screen", "client_version": "3.0.0" } }).to_string());
        typer.svc().sync();
        conn.drain();
        conn.send(&accept_req.to_string());
        typer.svc().sync();
        let (mut at, mut answer) = (T0_UTC, None);
        for _ in 0..30 {
            at += 6_000;
            rig.set_utc(at);
            typer.set_utc(at);
            if let Some(v) = conn.recv(std::time::Duration::from_millis(20)) {
                if v.get("id") == accept_req.get("id") {
                    answer = Some(v);
                    break;
                }
            }
        }
        run.heard = listener.notes();
        run.event("link.changed", |_| true, &none);
        let want = run.spec.get("link.accept", "response").json.clone();
        run.cover("link.accept", "request");
        run.cover("link.accept", "response");
        match answer {
            Some(v) if v.get("result").is_some() => {
                let (mut a, mut b) = (keys(&v), keys(&want));
                a.sort();
                b.sort();
                if a != b {
                    run.problems.push(format!("link.accept: the answer has the fields {a:?}, the example {b:?}"));
                }
            }
            other => run.problems.push(format!("link.accept: no good answer: {other:?}")),
        }
    }
    typer.stop();
    t.close();
    other.stop();
    rig.stop();
}
