//! The rules of the door that keep the service safe: who may call, one service for each user, a subscriber that does not
//! read, the checks of every line, the client kinds, the confirm flow of an AI, the start tokens of the helper.

mod common;

use common::*;
use pulse_service::Running;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn log_text(rig: &Rig) -> String {
    let mut all = String::new();
    for e in std::fs::read_dir(rig.dir.join("logs")).expect("log folder").flatten() {
        all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
    }
    all
}

#[test]
fn the_caller_comes_from_the_socket_and_not_from_the_message() {
    let rig = Rig::start("who");
    let svc = rig.svc();
    let mut c = rig.sock();
    // A hello that names another user and another kind of caller: the extra fields change nothing.
    let r = c.call(
        svc,
        "hello",
        json!({ "door_version": 1, "client": "tray", "client_version": "3.0.0",
                "user": "00000000-0000-4000-8000-000000000000", "caller": { "kind": "helper", "user": "00000000-0000-4000-8000-000000000000", "admin": true } }),
    );
    let me = result_of(&r)["caller"].clone();
    assert_eq!(me["kind"], "os_user");
    // The caller is read from the system: an administrator (the user of Windows Sandbox) is one.
    assert_eq!(me["admin"], rig.me().admin);
    assert_ne!(me["user"], "00000000-0000-4000-8000-000000000000");
    // A call that carries a user: no call has a `user` parameter, so it is not read.
    let t = c.call(svc, "usage.today", json!({ "user": "00000000-0000-4000-8000-000000000000" }));
    assert!(t.get("result").is_some(), "{t}");
    // A client cannot claim to be the helper: the helper calls need `helper.hello` with a start token.
    let r = c.call(svc, "sys.front_app", json!({ "at": { "utc_ms": 1, "offset_min": 0 }, "mono_ms": 1 }));
    assert_eq!(error_name(&r), "not_allowed");
    rig.stop();
}

#[cfg(unix)]
mod second_user {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    fn sh(cmd: &str) -> (bool, String) {
        let o = Command::new("sh").arg("-c").arg(cmd).output().expect("run sh");
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    }

    fn in_the_room() -> bool {
        sh("sysctl -n kern.hv_vmm_present").1.trim() == "1"
    }

    /// A second, standard user. It is made in the test setup only (a virtual machine), never on the host.
    fn ensure_user(name: &str) {
        if sh(&format!("id {name}")).0 {
            return;
        }
        let (ok, text) = sh(&format!("sudo -n sysadminctl -addUser {name} -password {name}pw"));
        assert!(ok && sh(&format!("id {name}")).0, "could not make the user {name} in the room: {text}");
    }

    /// The test that the card asks for: a second system user connects and must be refused.
    #[test]
    fn a_second_user_in_the_room_is_refused() {
        if !in_the_room() {
            // The test makes a user and writes in /tmp: it runs in the test setup only. It never runs on the host.
            println!("NOT RUN: this test makes a second system user, so it runs in the test room only");
            return;
        }
        ensure_user("pulsetest2");
        let dir = std::path::PathBuf::from(format!("/tmp/pulse-s15-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("make the folder");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("mode");
        let rig = Rig::start_in(&dir, T0_UTC, |_| {});
        let svc = rig.svc();
        let sock = rig.svc().door_address().to_string();
        let hello = r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"door_version":1,"client":"tray","client_version":"3.0.0"}}"#;
        let status = r#"{"jsonrpc":"2.0","id":2,"method":"status.get","params":{}}"#;
        let ask = format!("printf '%s\\n%s\\n' '{hello}' '{status}' | sudo -n -u pulsetest2 nc -U -w 5 {sock} 2>&1");

        // Lock 1: the folder of the door is 0700 and the socket 0600. The other user cannot even open the door.
        let (_, out) = sh(&ask);
        assert!(!out.contains("\"result\""), "the other user got an answer through the file modes: {out}");

        // Lock 2: the file modes are opened on purpose (folder 0755, socket 0666). The service itself must refuse the
        // other user: it reads the user from the socket.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("mode");
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o666)).expect("mode");
        let (_, out) = sh(&ask);
        assert!(out.contains("\"not_allowed\""), "the other user was not refused by the service: {out}");
        assert!(out.contains("wrong_user"), "{out}");
        assert!(!out.contains("\"result\""), "the other user got an answer: {out}");

        // The user of the service still works, and the refusal is in the log (no usage data in the line).
        let mut c = rig.sock();
        assert!(result_of(&c.hello(svc, "tray")).is_object());
        assert!(log_text(&rig).contains("refused a caller that is another user of this PC"));
        rig.stop();
    }
}

#[test]
fn only_one_service_of_a_user_starts() {
    let rig = Rig::start("one");
    // The same folder, the same door: the second service says why and starts nothing.
    let clock = std::sync::Arc::new(pulse_service::clock::TestClock::new(M0, T0_UTC));
    let second = pulse_service::start(config(&rig.dir, &clock));
    let err = second.err().expect("a second service of the same user must not start");
    let text = err.to_string();
    assert!(matches!(err, pulse_service::StartError::AlreadyRunning(_)), "{text}");
    assert!(text.contains("already running") && text.contains("did not start"), "the words say why: {text}");
    // The first one is not harmed: its door still answers.
    let mut c = rig.sock();
    assert!(result_of(&c.hello(rig.svc(), "tray")).is_object());

    // The same data folder with another door (a second service that found no socket): the data file is the second lock.
    let other = test_dir("one-other");
    let mut cfg = config(&rig.dir, &clock);
    cfg.door_address = Some(if cfg!(windows) { r"\\.\pipe\pulse3-test-other".to_string() } else { other.join("x.sock").to_string_lossy().into_owned() });
    let err = pulse_service::start(cfg).err().expect("the data folder is taken");
    assert!(matches!(err, pulse_service::StartError::AlreadyRunning(_)), "{err}");
    assert!(err.to_string().contains("data folder"), "{err}");

    // After the first one has stopped, a new one starts (the socket file of the first is gone).
    let dir = rig.dir.clone();
    rig.stop();
    let again = Rig::start_in(&dir, T0_UTC, |_| {});
    let mut c = again.sock();
    assert!(result_of(&c.hello(again.svc(), "tray")).is_object());
    again.stop();
}

#[cfg(unix)]
#[test]
fn a_stale_socket_file_is_removed_only_when_nobody_answers() {
    let dir = test_dir("stale");
    // A socket file that a killed service left: nobody answers on it.
    let path = dir.join("pulse3.sock");
    drop(std::os::unix::net::UnixListener::bind(&path).expect("bind a stale socket"));
    assert!(path.exists());
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let mut c = rig.sock();
    assert!(result_of(&c.hello(rig.svc(), "tray")).is_object());
    rig.stop();
}

/// Gate: two starts that come together over a stale socket file. Exactly one runs, and it answers `hello`
/// (the other says "already running"). Before the fix a start could remove the new file of the other and leave a service
/// with no door.
#[cfg(unix)]
#[test]
fn two_starts_over_a_stale_socket_file_leave_one_service_with_a_door() {
    for round in 0..50 {
        let dir = test_dir("race");
        let path = dir.join("pulse3.sock");
        drop(std::os::unix::net::UnixListener::bind(&path).expect("bind a stale socket"));
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let starts: Vec<_> = (0..2)
            .map(|_| {
                let (dir, barrier) = (dir.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let clock = std::sync::Arc::new(pulse_service::clock::TestClock::new(M0, T0_UTC));
                    let cfg = config(&dir, &clock);
                    barrier.wait();
                    pulse_service::start(cfg)
                })
            })
            .collect();
        let results: Vec<_> = starts.into_iter().map(|h| h.join().expect("the start did not panic")).collect();
        let running: Vec<_> = results.into_iter().filter_map(Result::ok).collect();
        assert_eq!(running.len(), 1, "round {round}: exactly one service runs");
        let svc = &running[0];
        let mut c = Sock::connect(svc.door_address());
        assert!(result_of(&c.hello(svc, "tray")).is_object(), "round {round}: the service has a door");
        for s in running {
            s.stop();
        }
    }
}

/// (door A): the data folder is mode 0700 also when it existed before with a wider mode, a link in its
/// place is refused, and the log files are mode 0600.
#[cfg(unix)]
#[test]
fn the_data_folder_is_checked_and_closed_at_every_start() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = test_dir("mode");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("widen the folder");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let mode = |p: &std::path::Path| std::fs::metadata(p).expect("metadata").mode() & 0o777;
    assert_eq!(mode(&dir), 0o700, "the folder was wider and is closed now");
    let logs: Vec<_> = std::fs::read_dir(dir.join("logs")).expect("logs").flatten().collect();
    assert!(!logs.is_empty(), "the service wrote a log");
    for f in &logs {
        assert_eq!(mode(&f.path()), 0o600, "{:?}", f.path());
    }
    rig.stop();
    // A link in place of the folder is refused.
    let target = test_dir("mode-target");
    let link = test_dir("mode-link").join("data");
    std::os::unix::fs::symlink(&target, &link).expect("make a link");
    let clock = std::sync::Arc::new(pulse_service::clock::TestClock::new(M0, T0_UTC));
    let err = pulse_service::start(config(&link, &clock)).err().expect("a link is refused");
    assert!(err.to_string().contains("link"), "{err}");
}

/// The card: a client that subscribes and then never reads must not block another client. The other client gets its
/// answer within 100 ms. The service drops the one that does not read when its queue of 256 events is full.
#[test]
fn a_subscriber_that_never_reads_does_not_block_another_client() {
    let rig = Rig::start("slow");
    let svc = rig.svc();
    let mut slow = rig.sock();
    slow.hello(svc, "tray");
    let r = slow.call(svc, "events.subscribe", json!({ "topics": ["rules.changed"] }));
    assert!(r.get("result").is_some(), "{r}");
    // The slow client reads nothing from here on. Another client makes many changes: each one is an event for the
    // slow client (about 700 bytes), more than the socket and the queue can hold.
    let mut busy = rig.sock();
    busy.hello(svc, "tray");
    // Plan decision (core plan, R4 decision 2): the 4000 calls each write the data file, so a busy host alone can pass
    // 100 ms. `base` is the worst time of the same calls on a second service that has no slow subscriber. Each round runs one
    // call there and one call here, so both see the same stalls of the host (a `base` taken first, in a calm moment, failed 7 of
    // 100 runs under load, 2026-12-16).
    let ctl = Rig::start("slow-base");
    let csvc = ctl.svc();
    let mut c = ctl.sock();
    c.hello(csvc, "tray");
    let mut base = Duration::ZERO;
    let mut worst = Duration::ZERO;
    for i in 0..4000u32 {
        let t = Instant::now();
        let r = c.call(csvc, "goal.set", json!({ "minutes": 100 + (i % 2), "notify": true, "remind_every_minutes": 0 }));
        base = base.max(t.elapsed());
        assert!(r.get("result").is_some(), "{r}");
        let t = Instant::now();
        let r = busy.call(svc, "goal.set", json!({ "minutes": 100 + (i % 2), "notify": true, "remind_every_minutes": 0 }));
        worst = worst.max(t.elapsed());
        assert!(r.get("result").is_some(), "{r}");
    }
    ctl.stop();
    let t = Instant::now();
    let s = busy.call(svc, "status.get", json!({}));
    let latency = t.elapsed();
    assert!(s.get("result").is_some(), "{s}");
    println!("the other client: worst answer {worst:?}, base (no slow subscriber) {base:?}, status.get {latency:?}");
    let bar = Duration::from_millis(100).max(base * 2);
    assert!(worst < bar, "an answer took {worst:?}; the bar is max(100 ms, 2 * base) = {bar:?}, base = {base:?}");
    assert!(latency < Duration::from_millis(100), "status.get took {latency:?}");
    // The service dropped the slow subscriber and wrote one line: the client kind and the words "buffer full".
    let info = svc.info().expect("info");
    assert!(info.dropped_subscribers >= 1, "the slow subscriber was not dropped");
    let log = log_text(&rig);
    assert!(log.contains("dropped a subscriber (tray): buffer full"), "{log}");
    // The connection of the slow client ends: it reads what the socket held, and then the end of the stream.
    let rest = slow.read_to_end();
    assert!(rest.len() < 4000, "the slow client should have lost events");
    rig.stop();
}

#[test]
fn one_event_stream_for_each_subscriber_in_order() {
    let rig = Rig::start("streams");
    let svc = rig.svc();
    let mut a = rig.local();
    a.hello(svc, "tray");
    a.call(svc, "events.subscribe", json!({ "topics": ["rules.changed"] }));
    let mut b = rig.local();
    b.hello(svc, "tray");
    b.call(svc, "events.subscribe", json!({ "topics": ["rules.changed", "settings.changed"] }));
    let mut c = rig.local();
    c.hello(svc, "tray"); // subscribes to nothing
    for i in 1..=5 {
        let r = c.call(svc, "goal.set", json!({ "minutes": i * 10 }));
        assert!(r.get("result").is_some(), "{r}");
    }
    c.call(svc, "settings.set", json!({ "theme": "light" }));
    let goals = |notes: Vec<Value>| -> Vec<i64> {
        notes.iter().filter(|n| n["method"] == "rules.changed").map(|n| n["params"]["rules"]["goal"]["minutes"].as_i64().unwrap_or(-1)).collect()
    };
    let an = a.notes();
    assert_eq!(goals(an.clone()), vec![10, 20, 30, 40, 50], "events come in the order that they happened");
    assert!(an.iter().all(|n| n["method"] == "rules.changed"), "a subscriber gets only its topics");
    let bn = b.notes();
    assert_eq!(goals(bn.clone()), vec![10, 20, 30, 40, 50]);
    assert!(bn.iter().any(|n| n["method"] == "settings.changed"));
    assert!(c.notes().is_empty(), "a client that subscribed to nothing gets no event");
    // The answer comes before the event on the connection of the one who changed (door E): c is not subscribed, so b
    // subscribes to see it.
    c.call(svc, "events.subscribe", json!({ "topics": ["rules.changed"] }));
    c.conn_send_check(svc);
    rig.stop();
}

trait OrderCheck {
    fn conn_send_check(&mut self, svc: &Running);
}

impl OrderCheck for Loc {
    /// On one connection the answer of a change call comes before the event that the change causes.
    fn conn_send_check(&mut self, svc: &Running) {
        let _ = self.notes();
        let r = self.call(svc, "goal.set", json!({ "minutes": 77 }));
        assert!(r.get("result").is_some());
        // The answer was taken by `call`; the event is queued after it.
        let after = self.notes();
        assert!(after.iter().any(|n| n["method"] == "rules.changed"), "the event follows the answer");
    }
}

#[test]
fn every_line_is_checked_before_it_is_used() {
    let rig = Rig::start("lines");
    let svc = rig.svc();
    let mut c = rig.local();
    // Before hello.
    let r = c.call(svc, "status.get", json!({}));
    assert_eq!(error_name(&r), "hello_required");
    // Not JSON, not a request, a batch, a wrong version of JSON-RPC, params that are not an object.
    assert_eq!(error_name(&c.raw(svc, "this is not json")), "parse_error");
    assert_eq!(error_name(&c.raw(svc, r#"{"id":1,"method":"hello","params":{}}"#)), "invalid_request");
    assert_eq!(error_name(&c.raw(svc, r#"[{"jsonrpc":"2.0","id":1,"method":"hello","params":{}}]"#)), "invalid_request");
    assert_eq!(error_name(&c.raw(svc, r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":[1]}"#)), "invalid_request");
    // A door version that the service does not answer: the connection stays open and the error lists the versions.
    let r = c.call(svc, "hello", json!({ "door_version": 2, "client": "tray", "client_version": "3.0.0" }));
    assert_eq!(error_name(&r), "door_version_not_supported");
    assert_eq!(r["error"]["data"]["supported_door_versions"], json!([1]));
    let r = c.call(svc, "hello", json!({ "door_version": 0, "client": "tray", "client_version": "3.0.0" }));
    assert_eq!(error_name(&r), "door_version_not_supported");
    // An unknown kind of client.
    let r = c.call(svc, "hello", json!({ "door_version": 1, "client": "toaster", "client_version": "3.0.0" }));
    assert_eq!(error_name(&r), "bad_params");
    // Now the good one, and a second one.
    assert!(c.hello(svc, "tray").get("result").is_some());
    let r = c.hello(svc, "tray");
    assert_eq!(error_name(&r), "bad_params");
    assert_eq!(r["error"]["data"]["reason"], "already_said_hello");
    // Unknown call, bad parameters (the error never repeats the value that was sent).
    assert_eq!(error_name(&c.call(svc, "no.such.call", json!({}))), "unknown_method");
    let r = c.call(svc, "limit.put", json!({ "app": "zzmarker", "daily_minutes": "sixty" }));
    assert_eq!(error_name(&r), "bad_params");
    assert!(!r.to_string().contains("zzmarker") && !r.to_string().contains("sixty"), "{r}");
    let r = c.call(svc, "limit.put", json!({ "daily_minutes": 5 }));
    assert_eq!(r["error"]["data"]["reason"], "field_missing");
    // A range that is wrong.
    let r = c.call(svc, "usage.range", json!({ "from": "2026-12-13", "to": "2026-12-12" }));
    assert_eq!(r["error"]["data"]["reason"], "from_after_to");
    let r = c.call(svc, "usage.range", json!({ "from": "2020-01-01", "to": "2026-12-12" }));
    assert_eq!(r["error"]["data"]["reason"], "range_too_long");
    let r = c.call(svc, "usage.range", json!({ "from": "2026-02-30", "to": "2026-03-01" }));
    assert_eq!(error_name(&r), "bad_params");
    let r = c.call(svc, "usage.apps", json!({ "from": "2026-12-13", "to": "2026-12-13", "top": 101 }));
    assert_eq!(r["error"]["data"]["reason"], "top_out_of_range");
    // The rules of 2.x: a limit with no cap and no schedule; no break or focus session to act on.
    let r = c.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 0 }));
    assert_eq!(r["error"]["data"]["reason"], "no_cap_no_schedule");
    assert_eq!(c.call(svc, "break.snooze", json!({}))["error"]["data"]["reason"], "no_break_pending");
    assert_eq!(c.call(svc, "break.dismiss", json!({}))["error"]["data"]["reason"], "no_break_pending");
    assert_eq!(c.call(svc, "focus.stop", json!({}))["error"]["data"]["reason"], "no_focus_session");
    assert_eq!(c.call(svc, "focus.allow_app", json!({ "app": "x" }))["error"]["data"]["reason"], "no_focus_session");
    // A goal above 1440 is cut to 1440 (the rule of 2.x), not refused.
    assert_eq!(result_of(&c.call(svc, "goal.set", json!({ "minutes": 2000 })))["minutes"], 1440);
    assert_eq!(result_of(&c.call(svc, "goal.set", json!({ "minutes": 0 })))["minutes"], Value::Null);
    // A delete asks for `confirmed`.
    let r = c.call(svc, "data.delete_all", json!({ "confirmed": false }));
    assert_eq!(r["error"]["data"]["reason"], "not_confirmed");
    rig.stop();
}

#[cfg(unix)]
#[test]
fn a_line_over_one_megabyte_is_refused_and_the_connection_closes() {
    let rig = Rig::start("long");
    let mut c = rig.sock();
    c.hello(rig.svc(), "tray");
    let long = format!("{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"status.get\",\"params\":{{\"pad\":\"{}\"}}}}", "x".repeat(1_100_000));
    // The service reads the line until it is over the limit, answers `invalid_request` and closes the connection. A client
    // that is still writing may see the end of the connection before it reads the answer.
    let finished = c.try_write_line(&long);
    let lines = c.read_to_end();
    println!("the client finished its line: {finished}; it read {} lines", lines.len());
    assert!(lines.iter().all(|l| l["error"]["name"] == "invalid_request"), "{lines:?}");
    rig.svc().sync();
    assert!(log_text(&rig).contains("a line was longer than the limit"));
    // The service is fine, and a new connection works.
    let mut d = rig.sock();
    assert!(result_of(&d.hello(rig.svc(), "tray")).is_object());
    rig.stop();
}

#[test]
fn the_kind_of_client_decides_what_it_may_call() {
    let rig = Rig::start("kinds");
    let svc = rig.svc();
    let mut dash = rig.local();
    dash.hello(svc, "dashboard");
    assert!(dash.call(svc, "usage.today", json!({})).get("result").is_some());
    assert_eq!(error_name(&dash.call(svc, "goal.set", json!({ "minutes": 5 }))), "not_allowed");
    assert_eq!(error_name(&dash.call(svc, "service.stop", json!({}))), "not_allowed");
    // A dashboard may not listen to everything (door E.5).
    let r = dash.call(svc, "events.subscribe", json!({ "topics": ["usage.changed", "confirm.requested"] }));
    assert_eq!(error_name(&r), "not_allowed");
    let r = dash.call(svc, "events.subscribe", json!({ "topics": ["usage.changed", "rules.changed"] }));
    assert!(r.get("result").is_some(), "{r}");
    let mut tool = rig.local();
    tool.hello(svc, "tool");
    assert_eq!(error_name(&tool.call(svc, "limit.delete", json!({ "app": "x" }))), "not_allowed");
    // A word that this build does not know is refused.
    let mut tray = rig.local();
    tray.hello(svc, "tray");
    let r = tray.call(svc, "events.subscribe", json!({ "topics": ["a.future.topic"] }));
    assert_eq!(error_name(&r), "bad_params");
    let r = tray.call(svc, "category.set", json!({ "app": "x", "category": "something-new" }));
    assert_eq!(error_name(&r), "bad_params");
    // The helper calls are for the helper only.
    for m in ["sys.sound", "sys.error", "sys.session"] {
        assert_eq!(error_name(&tray.call(svc, m, json!({}))), "not_allowed", "{m}");
    }
    assert_eq!(error_name(&tray.call(svc, "helper.hello", json!({ "proof": "peer", "session_id": "1", "helper_version": "3" }))), "not_allowed");
    // A helper client with a bad token, a used token, a token of another session, the proof `peer` (system mode).
    let mut h = rig.local();
    h.hello(svc, "helper");
    let bad = h.call(svc, "helper.hello", json!({ "proof": "start_token", "start_token": "nope", "session_id": "1", "helper_version": "3" }));
    assert_eq!(bad["error"]["data"]["reason"], "bad_token");
    let peer = h.call(svc, "helper.hello", json!({ "proof": "peer", "session_id": "1", "helper_version": "3" }));
    assert_eq!(error_name(&peer), "not_allowed");
    let token = svc.issue_start_token("7").expect("a token");
    let other_session = h.call(svc, "helper.hello", json!({ "proof": "start_token", "start_token": token, "session_id": "8", "helper_version": "3" }));
    assert_eq!(other_session["error"]["data"]["reason"], "bad_token");
    let good = h.call(svc, "helper.hello", json!({ "proof": "start_token", "start_token": token, "session_id": "7", "helper_version": "3" }));
    assert!(good.get("result").is_some(), "{good}");
    // A used token does not work again, even from another connection.
    let mut h2 = rig.local();
    h2.hello(svc, "helper");
    let used = h2.call(svc, "helper.hello", json!({ "proof": "start_token", "start_token": token, "session_id": "7", "helper_version": "3" }));
    assert_eq!(used["error"]["data"]["reason"], "bad_token");
    // A second helper.hello on one connection.
    let again = h.call(svc, "helper.hello", json!({ "proof": "start_token", "start_token": token, "session_id": "7", "helper_version": "3" }));
    assert_eq!(again["error"]["data"]["reason"], "already_said_helper_hello");
    // A token works for 60 seconds only.
    let late = svc.issue_start_token("9").expect("a token");
    rig.set_utc(T0_UTC + 61_000);
    let mut h3 = rig.local();
    h3.hello(svc, "helper");
    let r = h3.call(svc, "helper.hello", json!({ "proof": "start_token", "start_token": late, "session_id": "9", "helper_version": "3" }));
    assert_eq!(r["error"]["data"]["reason"], "bad_token");
    rig.stop();
}

#[test]
fn an_ai_never_changes_anything_directly_and_never_confirms() {
    let rig = Rig::start("confirm");
    let svc = rig.svc();
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let mut tray = rig.local();
    tray.hello(svc, "tray");
    tray.call(svc, "events.subscribe", json!({ "topics": ["confirm.requested", "confirm.closed", "rules.changed"] }));
    // Reads work.
    assert!(mcp.call(svc, "rules.get", json!({})).get("result").is_some());
    // A bad change is refused at once; a good one waits for a person and changes nothing.
    assert_eq!(error_name(&mcp.call(svc, "goal.set", json!({ "minutes": 10, "remind_every_minutes": 7 }))), "bad_params");
    let r = mcp.call(svc, "goal.set", json!({ "minutes": 90 }));
    assert_eq!(error_name(&r), "needs_confirm");
    let id = r["error"]["data"]["confirm_id"].as_str().expect("an id").to_string();
    assert_eq!(r["error"]["data"]["summary"], "Set the daily screen time goal to 90 minutes.");
    assert_eq!(result_of(&tray.call(svc, "rules.get", json!({})))["goal"]["minutes"], Value::Null, "nothing changed yet");
    // The AI cannot answer, and cannot make a list of what waits for confirm.answer.
    assert_eq!(error_name(&mcp.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "click" }))), "not_allowed");
    // A face answers with the wrong kind of input: refused. The tray with a click: it works.
    assert_eq!(error_name(&tray.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "typed" }))), "not_allowed");
    let pending = tray.call(svc, "confirm.pending", json!({}));
    assert_eq!(result_of(&pending)["requests"].as_array().map(Vec::len), Some(1));
    let yes = tray.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "click" }));
    assert_eq!(result_of(&yes)["outcome"], "approved");
    assert_eq!(result_of(&yes)["result"]["minutes"], 90);
    // A confirm id works once.
    assert_eq!(error_name(&tray.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "click" }))), "unknown_confirm");
    // A person says no: nothing changes.
    let r = mcp.call(svc, "goal.set", json!({ "minutes": 30 }));
    let id2 = r["error"]["data"]["confirm_id"].as_str().expect("an id").to_string();
    let no = tray.call(svc, "confirm.answer", json!({ "confirm_id": id2, "answer": "no", "input": "click" }));
    assert_eq!(result_of(&no)["outcome"], "declined");
    assert_eq!(result_of(&no)["result"], Value::Null);
    assert_eq!(result_of(&tray.call(svc, "rules.get", json!({})))["goal"]["minutes"], 90);
    // A `cli` answers with typed text only.
    let mut cli = rig.local();
    cli.hello(svc, "cli");
    let r = mcp.call(svc, "goal.set", json!({ "minutes": 20 }));
    let id3 = r["error"]["data"]["confirm_id"].as_str().expect("an id").to_string();
    assert_eq!(error_name(&cli.call(svc, "confirm.answer", json!({ "confirm_id": id3, "answer": "yes", "input": "click" }))), "not_allowed");
    assert_eq!(result_of(&cli.call(svc, "confirm.answer", json!({ "confirm_id": id3, "answer": "yes", "input": "typed" })))["outcome"], "approved");
    // At most 10 requests wait for one user.
    for i in 0..10 {
        let r = mcp.call(svc, "goal.set", json!({ "minutes": 100 + i }));
        assert_eq!(error_name(&r), "needs_confirm", "{r}");
    }
    assert_eq!(error_name(&mcp.call(svc, "goal.set", json!({ "minutes": 5 }))), "busy");
    // A request that nobody answers expires after 300 s.
    rig.set_utc(T0_UTC + 301_000);
    let pending = tray.call(svc, "confirm.pending", json!({}));
    assert_eq!(result_of(&pending)["requests"].as_array().map(Vec::len), Some(0));
    let closed = tray.notes().iter().filter(|n| n["method"] == "confirm.closed" && n["params"]["outcome"] == "expired").count();
    assert_eq!(closed, 10);
    rig.stop();
}

/// Stage 5 built system mode, so the old refusal ("this build serves user mode only") is gone. A run mode that this build
/// does not know is still refused, with words. System mode itself is tested in `system_mode.rs`.
#[test]
fn the_service_says_no_to_a_mode_it_does_not_know() {
    let dir = test_dir("system");
    let clock = std::sync::Arc::new(pulse_service::clock::TestClock::new(M0, T0_UTC));
    let mut cfg = config(&dir, &clock);
    cfg.run_mode = pulse_types::model::RunMode::Unknown;
    let err = pulse_service::start(cfg).err().expect("an unknown mode is refused");
    assert!(err.to_string().contains("run mode"), "{err}");
}

/// The service starts the helper as its child with a start token in the environment, never on the command line (door C).
#[cfg(unix)]
#[test]
fn the_service_starts_the_helper_with_a_token_in_its_environment() {
    use std::os::unix::fs::PermissionsExt;
    let dir = test_dir("child");
    let out = dir.join("child-out.txt");
    let program = dir.join("fake-helper.sh");
    // The "helper" writes what it got and stays alive.
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho \"args=$#\" > {out}.part\necho \"token=$PULSE_START_TOKEN\" >> {out}.part\necho \"others=$(env | grep -c -E '^(PULSE_DOOR|PULSE_SESSION_ID)=')\" >> {out}.part\nmv {out}.part {out}\nsleep 30\n",
            out = out.display()
        ),
    )
    .expect("write the script");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let rig = Rig::start_in(&dir, T0_UTC, |c| c.helper_program = Some(program.clone()));
    let end = Instant::now() + Duration::from_secs(10);
    while !out.exists() {
        assert!(Instant::now() < end, "the helper did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let text = std::fs::read_to_string(&out).expect("read");
    let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).unwrap_or("").to_string();
    assert_eq!(field("args"), "0", "nothing is on the command line");
    let token = field("token");
    assert_eq!(token.len(), 64, "a token of 256 bits");
    assert_eq!(field("others"), "0", "the token is the only variable that the service sets (door E.6)");
    // The token is good for the session that the service named, once.
    let session = pulse_service::os::own_session_id();
    let mut h = rig.local();
    h.hello(rig.svc(), "helper");
    let r = h.call(rig.svc(), "helper.hello", json!({ "proof": "start_token", "start_token": token, "session_id": session, "helper_version": "3.0.0" }));
    assert!(r.get("result").is_some(), "{r}");
    let mut h2 = rig.local();
    h2.hello(rig.svc(), "helper");
    let again = h2.call(rig.svc(), "helper.hello", json!({ "proof": "start_token", "start_token": token, "session_id": session, "helper_version": "3.0.0" }));
    assert_eq!(again["error"]["data"]["reason"], "bad_token", "a token works once");
    // The child ends with the service.
    rig.stop();
}

/// Gate: a helper child that ends is started again: at once after the first end, 5 s after the second, then
/// every 30 s. Each start is one log line. A start comes only at a wake of the service, so the test moves the clock.
#[cfg(unix)]
#[test]
fn a_helper_child_that_ends_is_started_again() {
    use std::os::unix::fs::PermissionsExt;
    let dir = test_dir("restart");
    let out = dir.join("starts.txt");
    let program = dir.join("fake-helper.sh");
    // The "helper" notes one line and ends at once.
    std::fs::write(&program, format!("#!/bin/sh\necho start >> {}\n", out.display())).expect("write the script");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let rig = Rig::start_in(&dir, T0_UTC, |c| c.helper_program = Some(program.clone()));
    let starts = || std::fs::read_to_string(&out).map_or(0, |t| t.lines().count());
    // Wait until the child of the first start has run, so that the service can see that it ended.
    let wait_for = |n: usize| {
        let end = Instant::now() + Duration::from_secs(10);
        while starts() < n {
            assert!(Instant::now() < end, "only {} starts, wanted {n}", starts());
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    wait_for(1);
    // 5 s later the service looks, sees the end and starts the second one at once.
    rig.set_utc(T0_UTC + 5_000);
    wait_for(2);
    // The second end: the third start waits 5 s.
    rig.set_utc(T0_UTC + 10_000);
    assert_eq!(starts(), 2, "the third start waits 5 s after the second end");
    rig.set_utc(T0_UTC + 15_000);
    wait_for(3);
    // The third end: the fourth start waits 30 s.
    rig.set_utc(T0_UTC + 20_000);
    rig.set_utc(T0_UTC + 40_000);
    assert_eq!(starts(), 3, "the fourth start waits 30 s");
    rig.set_utc(T0_UTC + 51_000);
    wait_for(4);
    rig.stop();
    let log = std::fs::read_dir(dir.join("logs")).ok().into_iter().flatten().flatten().map(|f| std::fs::read_to_string(f.path()).unwrap_or_default()).collect::<String>();
    assert!(log.matches("started the helper as a child").count() >= 4, "one log line for each start: {log}");
}

/// Door E.4 step 3: the sentence that a person reads comes from the service, never from free text of
/// the request, and each sentence says what changes.
#[test]
fn the_confirm_sentence_says_what_really_changes() {
    let rig = Rig::start("sentence");
    let svc = rig.svc();
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let mut say = |method: &str, params: Value| -> String {
        let r = mcp.call(svc, method, params);
        assert_eq!(error_name(&r), "needs_confirm", "{r}");
        r["error"]["data"]["summary"].as_str().expect("a summary").to_string()
    };
    // The name of the request never decides the words; the real app does.
    let s = say("limit.put", json!({ "app": "code", "name": "Discord", "daily_minutes": 1, "enforcement": "block" }));
    assert!(!s.contains("Discord"), "{s}");
    assert!(s.contains("code"), "{s}");
    // A value of a setting is in the sentence; a shorter history says that data goes.
    let s = say("settings.set", json!({ "retention_months": 3 }));
    assert!(s.contains("3 months") && s.contains("deleted"), "{s}");
    // The folder of an export is named.
    let s = say("data.export", json!({ "folder": "/tmp/pulse-out" }));
    assert!(s.contains("/tmp/pulse-out"), "{s}");
    let s = say("logs.export", json!({ "folder": "/tmp/pulse-logs" }));
    assert!(s.contains("/tmp/pulse-logs"), "{s}");
    // Each field of the other calls shows its new value.
    let s = say("break.set", json!({ "enabled": true, "interval_minutes": 45 }));
    assert!(s.contains("45 minutes"), "{s}");
    let s = say("winddown.set", json!({ "start_minute": 1320, "end_minute": 420 }));
    assert!(s.contains("22:00") && s.contains("07:00"), "{s}");
    let s = say("hearing.set", json!({ "threshold_db": 70.0 }));
    assert!(s.contains("70"), "{s}");
    let s = say("focus.start", json!({ "minutes": 25, "enforcement": "block" }));
    assert!(s.contains("25 minutes") && s.contains("minimize"), "{s}");
}

/// Gate, the part that was left open: the name that a limit is stored with is the service's own name for the
/// app, not the `name` of the request.
#[test]
fn a_limit_is_stored_with_the_name_of_the_service() {
    let rig = Rig::start("limit-name");
    let svc = rig.svc();
    let mut c = rig.local();
    c.hello(svc, "tray");
    let r = c.call(svc, "limit.put", json!({ "app": "code", "name": "Discord", "daily_minutes": 5, "enforcement": "warn" }));
    let stored = result_of(&r)["name"].as_str().expect("a name").to_string();
    assert_ne!(stored, "Discord", "{r}");
    let rules = result_of(&c.call(svc, "rules.get", json!({}))).clone();
    assert_eq!(rules["limits"][0]["name"], json!(stored));
    rig.stop();
}

/// Door B: any call before `hello` gets `hello_required`, an unknown name too.
#[test]
fn any_call_before_hello_gets_hello_required() {
    let rig = Rig::start("prehello");
    let svc = rig.svc();
    let mut c = rig.local();
    assert_eq!(error_name(&c.call(svc, "no.such.call", json!({}))), "hello_required");
    assert_eq!(error_name(&c.call(svc, "usage.today", json!({}))), "hello_required");
    c.hello(svc, "tray");
    assert_eq!(error_name(&c.call(svc, "no.such.call", json!({}))), "unknown_method");
}
