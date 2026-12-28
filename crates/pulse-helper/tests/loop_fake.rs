//! The helper loop against the fake system part (a macOS test machine runs this; no desktop is needed).
//! It checks the helper side of `spec/door.md` E.6: the handshake, one `sys.*` call per event with `mono_ms`, one
//! `sys.command_result` per command, and the answers to `do.poll`.

use pulse_helper::run::{Config, Exit, Helper, Input, Link, Proof};
use pulse_sys::fake::FakeSystemPart;
use pulse_sys::{Capability, EventTimes, SysItem};
use pulse_types::model::Stamp;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::io;
use std::rc::Rc;

const BASE: i64 = 1_797_000_000_000;

#[derive(Clone, Default)]
struct MemLink {
    sent: Rc<RefCell<Vec<Value>>>,
    broken: Rc<RefCell<bool>>,
}

impl Link for MemLink {
    fn send(&mut self, line: &str) -> io::Result<()> {
        if *self.broken.borrow() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"));
        }
        assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'), "one JSON object per line");
        self.sent.borrow_mut().push(serde_json::from_str(line).expect("a line is JSON"));
        Ok(())
    }
}

fn config() -> Config {
    Config {
        proof: Proof::StartToken("0f3a9c51d27e4b86a1c05d9e7b2f4a63".into()),
        session_id: "1".into(),
        version: "3.0.0".into(),
        language: None,
        now: Box::new(|| EventTimes { wall: Stamp { utc_ms: BASE, offset_min: 60 }, mono_ms: 7_000 }),
    }
}

/// A helper that is past the handshake. The answers of the service are made by the test.
fn ready(script: &str) -> (Helper<FakeSystemPart, MemLink>, MemLink) {
    ready_with(FakeSystemPart::from_text(script).unwrap())
}

fn ready_with(part: FakeSystemPart) -> (Helper<FakeSystemPart, MemLink>, MemLink) {
    let link = MemLink::default();
    let mut h = Helper::new(part, link.clone(), config());
    h.begin().unwrap();
    assert!(h.handle(Input::Line(answer(1))).is_none());
    assert!(h.handle(Input::Line(answer(2))).is_none());
    assert!(h.is_ready());
    link.sent.borrow_mut().clear();
    (h, link)
}

fn answer(id: i64) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": {}}).to_string()
}

fn command(method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "method": method, "params": params}).to_string()
}

fn methods(link: &MemLink) -> Vec<String> {
    link.sent.borrow().iter().map(|v| v["method"].as_str().unwrap().to_string()).collect()
}

fn calls(link: &MemLink, method: &str) -> Vec<Value> {
    link.sent.borrow().iter().filter(|v| v["method"] == method).map(|v| v["params"].clone()).collect()
}

#[test]
fn handshake_is_hello_then_helper_hello_with_the_token_then_capabilities() {
    let link = MemLink::default();
    let mut h = Helper::new(FakeSystemPart::from_text("").unwrap(), link.clone(), config());
    h.begin().unwrap();
    {
        let sent = link.sent.borrow();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["method"], "hello");
        assert_eq!(sent[0]["params"], json!({"door_version": 1, "client": "helper", "client_version": "3.0.0"}));
    }
    assert!(h.handle(Input::Line(answer(1))).is_none());
    {
        let sent = link.sent.borrow();
        assert_eq!(sent[1]["method"], "helper.hello");
        assert_eq!(
            sent[1]["params"],
            json!({"proof": "start_token", "start_token": "0f3a9c51d27e4b86a1c05d9e7b2f4a63", "session_id": "1", "helper_version": "3.0.0"})
        );
    }
    assert!(!h.is_ready(), "the system part starts after the service accepted the helper");
    assert!(h.handle(Input::Line(answer(2))).is_none());
    assert!(h.is_ready());
    let sent = link.sent.borrow();
    assert_eq!(sent[2]["method"], "sys.capabilities");
    assert_eq!(sent[2]["params"]["mono_ms"], 7000);
    assert_eq!(sent[2]["params"]["items"].as_array().unwrap().len(), 19);
}

#[test]
fn the_peer_proof_has_no_token() {
    let link = MemLink::default();
    let mut cfg = config();
    cfg.proof = Proof::Peer;
    let mut h = Helper::new(FakeSystemPart::from_text("").unwrap(), link.clone(), cfg);
    h.begin().unwrap();
    h.handle(Input::Line(answer(1)));
    assert_eq!(link.sent.borrow()[1]["params"], json!({"proof": "peer", "session_id": "1", "helper_version": "3.0.0"}));
}

/// Door E.6: the helper tells the language of its session in `helper.hello`, for both proofs (the service of system mode cannot
/// read the language of a user itself).
#[test]
fn the_helper_tells_the_language_of_its_session() {
    for proof in [Proof::StartToken("0f3a9c51d27e4b86a1c05d9e7b2f4a63".into()), Proof::Peer] {
        let link = MemLink::default();
        let mut cfg = config();
        cfg.proof = proof.clone();
        cfg.language = Some("de-DE".into());
        let mut h = Helper::new(FakeSystemPart::from_text("").unwrap(), link.clone(), cfg);
        h.begin().unwrap();
        h.handle(Input::Line(answer(1)));
        let params = link.sent.borrow()[1]["params"].clone();
        assert_eq!(params["language"], "de-DE", "{proof:?}: {params}");
        assert_eq!(params["session_id"], "1");
    }
}

#[test]
fn a_refused_hello_ends_the_helper() {
    let link = MemLink::default();
    let mut h = Helper::new(FakeSystemPart::from_text("").unwrap(), link.clone(), config());
    h.begin().unwrap();
    h.handle(Input::Line(answer(1)));
    let refused = json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32001, "name": "not_allowed", "message": "no"}}).to_string();
    let exit = h.handle(Input::Line(refused)).expect("the helper ends");
    assert_eq!(exit, Exit::Refused("helper.hello: not_allowed".into()));
    assert_eq!(exit.code(), 3);
    assert!(!h.is_ready());
}

#[test]
fn every_event_becomes_one_call_with_mono_ms() {
    let script = format!(
        r#"
at 1000 wall {w0} off 60 front code "VS Code"
at 2000 wall {w1} off 60 front none
at 3000 wall {w2} off 60 session locked
at 4000 wall {w3} off 60 session unlocked
at 5000 wall {w4} off 60 sound 0.62 1 headphones spotify chrome
at 6000 wall {w5} off 60 alertclick 9b27d4e86a105c3f limit limits
at 7000 wall {w6} off 60 error show_alert "The toast could not be shown."
at 8000 wall {w7} off 60 clockjump {w8}
"#,
        w0 = BASE + 1000,
        w1 = BASE + 2000,
        w2 = BASE + 3000,
        w3 = BASE + 4000,
        w4 = BASE + 5000,
        w5 = BASE + 6000,
        w6 = BASE + 7000,
        w7 = BASE + 8000,
        w8 = BASE + 3_608_000,
    );
    let (mut h, link) = ready(&script);
    h.part().advance_to(9000);
    assert!(h.handle(Input::Wake).is_none());
    assert_eq!(
        methods(&link),
        ["sys.front_app", "sys.front_app", "sys.session", "sys.session", "sys.sound", "sys.alert_clicked", "sys.error", "sys.session"]
    );
    let sent = link.sent.borrow();
    for v in sent.iter() {
        assert!(v["params"]["mono_ms"].is_u64(), "mono_ms on every sys call: {v}");
    }
    assert_eq!(
        sent[0]["params"],
        json!({"at": {"utc_ms": BASE + 1000, "offset_min": 60}, "mono_ms": 1000,
               "front_app": {"app": "code", "name": "VS Code", "path": null, "fullscreen": false}})
    );
    assert!(sent[1]["params"].get("front_app").is_none(), "nothing in front: no front_app");
    assert_eq!(sent[2]["params"]["event"], "lock");
    assert_eq!(sent[3]["params"]["event"], "unlock");
    assert_eq!(sent[4]["params"]["playing_apps"], json!(["spotify", "chrome"]));
    assert_eq!(sent[4]["params"]["device_kind"], "headphones");
    assert_eq!(
        sent[5]["params"],
        json!({"alert_id": "9b27d4e86a105c3f", "kind": "limit", "click": "limits", "at": {"utc_ms": BASE + 6000, "offset_min": 60}, "mono_ms": 6000})
    );
    assert_eq!(sent[6]["params"]["item"], "show_alert");
    assert_eq!(sent[7]["params"]["event"], "clock_change");
    assert_eq!(sent[7]["params"]["clock_delta_ms"], 3_600_000);
}

/// The icon of an app goes to the service once, right after the first `sys.front_app` of that app, as base64 with its type and no path.
#[test]
fn the_icon_of_an_app_is_sent_once_after_its_first_front_app() {
    let script = format!(
        r#"
at 1000 wall {w0} off 60 front code "VS Code"
at 2000 wall {w1} off 60 front chrome "Chrome"
at 3000 wall {w2} off 60 front code "VS Code"
"#,
        w0 = BASE + 1000,
        w1 = BASE + 2000,
        w2 = BASE + 3000,
    );
    let mut part = FakeSystemPart::from_text(&script).unwrap();
    let png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
    part.set_icon("code", pulse_sys::AppIcon { mime: "image/png", data: png.clone() });
    let (mut h, link) = ready_with(part);
    h.part().advance_to(4000);
    assert!(h.handle(Input::Wake).is_none());
    assert_eq!(methods(&link), ["sys.front_app", "sys.app_icon", "sys.front_app", "sys.front_app"]);
    let icon = calls(&link, "sys.app_icon");
    assert_eq!(icon.len(), 1);
    assert_eq!(icon[0]["app"], "code");
    assert_eq!(icon[0]["type"], "image/png");
    assert_eq!(icon[0]["mono_ms"], 1000);
    assert_eq!(pulse_types::icon::base64_decode(icon[0]["data"].as_str().unwrap()).unwrap(), png);
}

/// An icon that missed is asked again when any other app comes to the front, not only when the same app does.
#[test]
fn a_missed_icon_is_asked_again_when_another_app_is_in_front() {
    let script = format!(
        "at 1000 wall {w0} off 60 front code \"VS Code\"\nat 2000 wall {w1} off 60 front chrome \"Chrome\"\n",
        w0 = BASE + 1000,
        w1 = BASE + 2000,
    );
    let part = FakeSystemPart::from_text(&script).unwrap();
    let (mut h, link) = ready_with(part);
    h.part().advance_to(1500);
    assert!(h.handle(Input::Wake).is_none());
    assert_eq!(methods(&link), ["sys.front_app"], "no icon yet: nothing is sent");
    let png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
    h.part().set_icon("code", pulse_sys::AppIcon { mime: "image/png", data: png });
    h.part().advance_to(3000);
    assert!(h.handle(Input::Wake).is_none());
    assert_eq!(methods(&link), ["sys.front_app", "sys.front_app", "sys.app_icon"]);
    assert_eq!(calls(&link, "sys.app_icon")[0]["app"], "code");
}

///: the focus mode of the system is one call, `sys.os_focus`, with `active` and the two times.
#[test]
fn the_focus_mode_of_the_system_is_one_call() {
    let script = format!(
        "at 1000 wall {a} off 60 osfocus on\nat 2000 wall {b} off 60 osfocus off\n",
        a = BASE + 1000,
        b = BASE + 2000
    );
    let (mut h, link) = ready(&script);
    h.part().advance_to(3000);
    assert!(h.handle(Input::Wake).is_none());
    assert_eq!(methods(&link), ["sys.os_focus", "sys.os_focus"]);
    let sent = link.sent.borrow();
    assert_eq!(sent[0]["params"], json!({"active": true, "at": {"utc_ms": BASE + 1000, "offset_min": 60}, "mono_ms": 1000}));
    assert_eq!(sent[1]["params"]["active"], false);
}

#[test]
fn a_click_starts_the_click_handler() {
    let (mut h, _link) = ready("at 1000 wall 1797000001000 off 60 alertclick abc goal today\n");
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s2 = seen.clone();
    h.set_on_click(Box::new(move |t| s2.borrow_mut().push(t)));
    h.part().advance_to(2000);
    h.handle(Input::Wake);
    assert_eq!(seen.borrow().as_slice(), [pulse_types::model::ClickTarget::Today]);
}

#[test]
fn watch_idle_registers_the_thresholds_and_gets_one_result_then_notices_follow() {
    let script = format!(
        "at 0 wall {b} off 60 input\nat 400000 wall {w} off 60 input\n",
        b = BASE,
        w = BASE + 400_000
    );
    let (mut h, link) = ready(&script);
    h.handle(Input::Line(command("do.watch_idle", json!({"command_id": 100, "thresholds_s": [300]}))));
    h.part().advance_to(310_000);
    h.handle(Input::Wake);
    h.part().advance_to(400_000);
    h.handle(Input::Wake);
    assert_eq!(methods(&link), ["sys.command_result", "sys.idle_notice", "sys.idle_notice"]);
    let sent = link.sent.borrow();
    assert_eq!(sent[0]["params"], json!({"command_id": 100, "outcome": "done", "mono_ms": 7000}));
    // the notice has the moment the threshold was passed: last input at 0, so 300 s
    assert_eq!(sent[1]["params"]["threshold_s"], 300);
    assert_eq!(sent[1]["params"]["state"], "idle");
    assert_eq!(sent[1]["params"]["mono_ms"], 300_000);
    assert_eq!(sent[2]["params"]["state"], "active");
    assert_eq!(sent[2]["params"]["threshold_s"], 0);
}

#[test]
fn a_command_gets_exactly_one_result_also_when_the_part_sends_its_own() {
    let (mut h, link) = ready("");
    h.handle(Input::Line(command(
        "do.show_alert",
        json!({"command_id": 101, "alert_id": "9b27d4e86a105c3f", "kind": "limit", "title": "App limit reached",
               "body": "Discord: you reached your limit for today.", "click": "limits", "sound": true}),
    )));
    h.handle(Input::Line(command("do.clear_alert", json!({"command_id": 102, "alert_id": "9b27d4e86a105c3f"}))));
    h.handle(Input::Line(command("do.minimize_app", json!({"command_id": 103, "app": "discord"}))));
    let results = calls(&link, "sys.command_result");
    let ids: Vec<u64> = results.iter().map(|r| r["command_id"].as_u64().unwrap()).collect();
    assert_eq!(ids, [101, 102, 103], "one result for each command, not two");
    assert!(results.iter().all(|r| r["outcome"] == "done"));
}

#[test]
fn a_command_to_an_item_that_is_no_gets_not_supported_once() {
    let part = FakeSystemPart::from_text("").unwrap().with_capability(SysItem::CloseApp, Capability::No);
    let (mut h, link) = ready_with(part);
    h.handle(Input::Line(command("do.close_app", json!({"command_id": 104, "app": "discord", "force": false}))));
    let results = calls(&link, "sys.command_result");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["command_id"], 104);
    assert_eq!(results[0]["outcome"], "not_supported");
}

#[test]
fn a_poll_of_the_safety_check_answers_with_the_front_app_and_the_idle_seconds() {
    let script = format!(
        "at 0 wall {b} off 60 input\nat 1000 wall {w} off 60 front code \"VS Code\" fullscreen\n",
        b = BASE,
        w = BASE + 1000
    );
    let (mut h, link) = ready(&script);
    h.part().advance_to(12_000);
    h.handle(Input::Wake); // the front app event
    link.sent.borrow_mut().clear();
    h.handle(Input::Line(command("do.poll", json!({"command_id": 107, "what": ["safety_check"]}))));
    let checks = calls(&link, "sys.safety_check");
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0]["idle_seconds"], 12);
    assert_eq!(checks[0]["mono_ms"], 12_000);
    assert_eq!(checks[0]["front_app"], json!({"app": "code", "name": "VS Code", "path": null, "fullscreen": true}));
    assert!(calls(&link, "sys.command_result").is_empty(), "do.poll gets no command result");
}

#[test]
fn the_safety_check_leaves_out_what_the_system_cannot_give() {
    let part = FakeSystemPart::from_text("").unwrap().with_capability(SysItem::IdleSecondsQuery, Capability::No);
    let (mut h, link) = ready_with(part);
    h.handle(Input::Line(command("do.poll", json!({"command_id": 7, "what": ["safety_check"]}))));
    let checks = calls(&link, "sys.safety_check");
    assert_eq!(checks.len(), 1);
    assert!(checks[0].get("idle_seconds").is_none(), "no counter, no idle_seconds");
    assert!(checks[0].get("front_app").is_none(), "nothing in front, no front_app");
}

#[test]
fn a_lost_front_app_event_is_repaired_by_the_next_safety_check() {
    // The wrong way: count on the foreground event alone. The fake loses the event; the check still
    // shows the new front app.
    let script = format!("at 1000 wall {w} off 60 front notepad \"Notepad\"\n", w = BASE + 1000);
    let (mut h, link) = ready(&script);
    h.part().lose(pulse_sys::fake::Lose::Next(pulse_sys::EventKind::FrontApp));
    h.part().advance_to(2000);
    h.handle(Input::Wake);
    assert!(calls(&link, "sys.front_app").is_empty(), "the event was lost");
    h.handle(Input::Line(command("do.poll", json!({"command_id": 8, "what": ["safety_check"]}))));
    let checks = calls(&link, "sys.safety_check");
    assert_eq!(checks[0]["front_app"]["app"], "notepad");
}

#[test]
fn noise_from_the_service_is_ignored() {
    let (mut h, link) = ready("");
    assert!(h.handle(Input::Line("not json".into())).is_none());
    assert!(h.handle(Input::Line(command("helper.missing", json!({})))).is_none());
    assert!(h.handle(Input::Line(command("do.something_new", json!({"command_id": 1})))).is_none());
    assert!(link.sent.borrow().is_empty());
}

#[test]
fn a_closed_door_ends_the_helper_with_exit_zero() {
    let (mut h, _link) = ready("");
    let exit = h.handle(Input::Closed("end of file".into())).unwrap();
    assert_eq!(exit, Exit::DoorClosed);
    assert_eq!(exit.code(), 0);
}

#[test]
fn a_broken_link_ends_the_helper() {
    let (mut h, link) = ready("at 1000 wall 1797000001000 off 60 session locked\n");
    *link.broken.borrow_mut() = true;
    h.part().advance_to(2000);
    let exit = h.handle(Input::Wake).expect("the helper ends");
    assert!(matches!(exit, Exit::LinkBroken(_)));
}

/// A system part whose alerts finish on another thread: `show_alert` returns at once and sends its result later
/// (as the Windows toast thread does); `clear_alert` refuses and sends nothing.
struct LatePart {
    inner: FakeSystemPart,
    owed: Vec<u64>,
}

impl pulse_sys::SystemPart for LatePart {
    fn start(&mut self) -> Result<pulse_sys::CapabilityList, pulse_sys::SysError> {
        self.inner.start()
    }
    fn poll_event(&mut self) -> Option<pulse_sys::SysEvent> {
        self.inner.poll_event()
    }
    fn register_idle_thresholds(&mut self, s: &[u32]) -> Result<(), pulse_sys::SysError> {
        self.inner.register_idle_thresholds(s)
    }
    fn front_app_now(&mut self) -> Result<pulse_sys::Timed<pulse_sys::FrontApp>, pulse_sys::SysError> {
        self.inner.front_app_now()
    }
    fn local_offset(&mut self, utc_ms: i64) -> Result<i32, pulse_sys::SysError> {
        self.inner.local_offset(utc_ms)
    }
    fn idle_seconds_now(&mut self) -> Result<pulse_sys::Timed<u32>, pulse_sys::SysError> {
        self.inner.idle_seconds_now()
    }
    fn show_alert(&mut self, c: pulse_types::helper::DoShowAlert) -> Result<(), pulse_sys::SysError> {
        self.owed.push(c.command_id);
        Ok(())
    }
    fn clear_alert(&mut self, _c: pulse_types::helper::DoClearAlert) -> Result<(), pulse_sys::SysError> {
        Err(pulse_sys::SysError::Failed("the notification thread is not running".into()))
    }
    fn minimize_app(&mut self, c: pulse_types::helper::DoMinimizeApp) -> Result<(), pulse_sys::SysError> {
        self.inner.minimize_app(c)
    }
    fn close_app(&mut self, c: pulse_types::helper::DoCloseApp) -> Result<(), pulse_sys::SysError> {
        self.inner.close_app(c)
    }
    fn set_tray(&mut self, c: pulse_types::helper::DoTrayState) -> Result<(), pulse_sys::SysError> {
        self.inner.set_tray(c)
    }
    fn screen_action(&mut self, c: pulse_types::helper::DoScreenAction) -> Result<(), pulse_sys::SysError> {
        self.inner.screen_action(c)
    }
}

#[test]
fn a_result_that_the_part_sends_later_is_not_sent_twice_and_a_refusal_with_no_result_is_answered() {
    let link = MemLink::default();
    let part = LatePart { inner: FakeSystemPart::from_text("").unwrap(), owed: Vec::new() };
    let mut h = Helper::new(part, link.clone(), config());
    h.begin().unwrap();
    h.handle(Input::Line(answer(1)));
    h.handle(Input::Line(answer(2)));
    link.sent.borrow_mut().clear();
    h.handle(Input::Line(command(
        "do.show_alert",
        json!({"command_id": 201, "alert_id": "a1", "kind": "goal", "title": "t", "body": "b", "click": "today", "sound": false}),
    )));
    assert!(calls(&link, "sys.command_result").is_empty(), "the part owes the result; the helper sends none now");
    h.handle(Input::Line(command("do.clear_alert", json!({"command_id": 202, "alert_id": "a1"}))));
    let results = calls(&link, "sys.command_result");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["command_id"], 202);
    assert_eq!(results[0]["outcome"], "failed");
    assert_eq!(results[0]["detail"], "the notification thread is not running");
    assert_eq!(h.part().owed, [201]);
}

/// A system part that cannot start: the helper sends `sys.error` with the item, then ends with `PartFailed` (system part
/// rule 7).
struct NoStart(FakeSystemPart);

impl pulse_sys::SystemPart for NoStart {
    fn start(&mut self) -> Result<pulse_sys::CapabilityList, pulse_sys::SysError> {
        Err(pulse_sys::SysError::Failed("the window hook was refused".into()))
    }
    fn poll_event(&mut self) -> Option<pulse_sys::SysEvent> {
        self.0.poll_event()
    }
    fn register_idle_thresholds(&mut self, s: &[u32]) -> Result<(), pulse_sys::SysError> {
        self.0.register_idle_thresholds(s)
    }
    fn front_app_now(&mut self) -> Result<pulse_sys::Timed<pulse_sys::FrontApp>, pulse_sys::SysError> {
        self.0.front_app_now()
    }
    fn local_offset(&mut self, utc_ms: i64) -> Result<i32, pulse_sys::SysError> {
        self.0.local_offset(utc_ms)
    }
    fn idle_seconds_now(&mut self) -> Result<pulse_sys::Timed<u32>, pulse_sys::SysError> {
        self.0.idle_seconds_now()
    }
    fn show_alert(&mut self, c: pulse_types::helper::DoShowAlert) -> Result<(), pulse_sys::SysError> {
        self.0.show_alert(c)
    }
    fn clear_alert(&mut self, c: pulse_types::helper::DoClearAlert) -> Result<(), pulse_sys::SysError> {
        self.0.clear_alert(c)
    }
    fn minimize_app(&mut self, c: pulse_types::helper::DoMinimizeApp) -> Result<(), pulse_sys::SysError> {
        self.0.minimize_app(c)
    }
    fn close_app(&mut self, c: pulse_types::helper::DoCloseApp) -> Result<(), pulse_sys::SysError> {
        self.0.close_app(c)
    }
    fn set_tray(&mut self, c: pulse_types::helper::DoTrayState) -> Result<(), pulse_sys::SysError> {
        self.0.set_tray(c)
    }
    fn screen_action(&mut self, c: pulse_types::helper::DoScreenAction) -> Result<(), pulse_sys::SysError> {
        self.0.screen_action(c)
    }
}

#[test]
fn a_system_part_that_cannot_start_says_so_before_the_helper_ends() {
    let link = MemLink::default();
    let mut h = Helper::new(NoStart(FakeSystemPart::from_text("").unwrap()), link.clone(), config());
    h.begin().unwrap();
    assert!(h.handle(Input::Line(answer(1))).is_none());
    link.sent.borrow_mut().clear();
    let exit = h.handle(Input::Line(answer(2))).expect("the helper ends");
    assert!(matches!(exit, Exit::PartFailed(_)), "{exit:?}");
    let errors = calls(&link, "sys.error");
    assert_eq!(errors.len(), 1, "{:?}", methods(&link));
    assert_eq!(errors[0]["item"], "front_app_events");
}

fn show_alert_command(kind: &str, click: &str) -> String {
    command(
        "do.show_alert",
        json!({"command_id": 7, "alert_id": "9b27d4e86a105c3f", "kind": kind, "title": "t", "body": "b", "click": click, "sound": false}),
    )
}

// (door E.5): the toast of an overlay that is due starts the shell on that overlay; no other alert does.
#[test]
fn the_toast_of_a_due_overlay_starts_the_shell_on_it() {
    let (mut h, link) = ready("");
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s2 = seen.clone();
    h.set_on_due(Box::new(move |t| s2.borrow_mut().push(t)));
    for (kind, click) in [
        ("goal", "today"),
        ("limit", "limits"),
        ("winddown", "settings"),
        ("hearing", "sound"),
        ("hint", "show_only"),
        ("update", "settings"),
        ("weekly", "week"),
        // the break is no longer waiting, the distraction is gone: the click target is only "show the window"
        ("break", "show_only"),
        ("focus", "show_only"),
    ] {
        h.handle(Input::Line(show_alert_command(kind, click)));
    }
    assert!(seen.borrow().is_empty(), "no overlay is due: {:?}", seen.borrow());
    h.handle(Input::Line(show_alert_command("break", "break_overlay")));
    h.handle(Input::Line(show_alert_command("focus", "focus_overlay")));
    assert_eq!(seen.borrow().as_slice(), [pulse_types::model::ClickTarget::BreakOverlay, pulse_types::model::ClickTarget::FocusOverlay]);
    // Every show command got its one result.
    assert_eq!(methods(&link).iter().filter(|m| *m == "sys.command_result").count(), 11);
}

//: a sound command gets one result, and the fake records it.
#[test]
fn a_play_sound_command_gets_one_result() {
    let (mut h, link) = ready("");
    h.handle(Input::Line(command("do.play_sound", json!({"command_id": 9, "cue": "focus_completed"}))));
    assert_eq!(methods(&link), ["sys.command_result"]);
    // the fake part sends the result itself, with its own clock
    assert_eq!(link.sent.borrow()[0]["params"], json!({"command_id": 9, "outcome": "done", "mono_ms": 0}));
    assert!(h.part().recorded().iter().any(|r| matches!(&r.command, pulse_sys::SysCommand::PlaySound(p) if p.command_id == 9)));
}
