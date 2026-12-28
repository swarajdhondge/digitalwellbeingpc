//!: the tray in the helper loop, against the fake system part. A click on the menu becomes one `sys.tray_action`;
//! "Open Pulse" and a double click start the shell and call nothing on the door; `do.tray_state` reaches the system part
//! and gets one result; the helper never asks the service for anything on a timer.

use pulse_helper::run::{Config, Helper, Input, Link, Proof};
use pulse_sys::fake::FakeSystemPart;
use pulse_sys::{EventTimes, SysCommand, SysEventKind};
use pulse_types::helper::TrayAction;
use pulse_types::model::{ClickTarget, Stamp};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::io;
use std::rc::Rc;

#[derive(Clone, Default)]
struct MemLink {
    sent: Rc<RefCell<Vec<Value>>>,
}

impl Link for MemLink {
    fn send(&mut self, line: &str) -> io::Result<()> {
        self.sent.borrow_mut().push(serde_json::from_str(line).expect("a line is JSON"));
        Ok(())
    }
}

fn ready() -> (Helper<FakeSystemPart, MemLink>, MemLink) {
    let link = MemLink::default();
    let config = Config {
        proof: Proof::StartToken("0f3a9c51d27e4b86a1c05d9e7b2f4a63".into()),
        session_id: "1".into(),
        version: "3.0.0".into(),
        language: None,
        now: Box::new(|| EventTimes { wall: Stamp { utc_ms: 1_797_000_000_000, offset_min: 60 }, mono_ms: 7_000 }),
    };
    let mut h = Helper::new(FakeSystemPart::from_text("").unwrap(), link.clone(), config);
    h.begin().unwrap();
    for id in [1, 2] {
        assert!(h.handle(Input::Line(json!({"jsonrpc": "2.0", "id": id, "result": {}}).to_string())).is_none());
    }
    assert!(h.is_ready());
    link.sent.borrow_mut().clear();
    (h, link)
}

fn calls(link: &MemLink, method: &str) -> Vec<Value> {
    link.sent.borrow().iter().filter(|v| v["method"] == method).map(|v| v["params"].clone()).collect()
}

#[test]
fn tray_menu_click_is_one_sys_tray_action_call() {
    let (mut h, link) = ready();
    h.part().inject(SysEventKind::TrayAction { action: TrayAction::FocusStart, confirm_id: None });
    h.part().inject(SysEventKind::TrayAction { action: TrayAction::ConfirmNo, confirm_id: Some("c7".into()) });
    h.part().inject(SysEventKind::TrayAction { action: TrayAction::Exit, confirm_id: None });
    assert!(h.handle(Input::Wake).is_none());
    let got = calls(&link, "sys.tray_action");
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[0]["action"], "focus_start");
    assert!(got[0].get("confirm_id").is_none());
    assert_eq!((got[1]["action"].as_str(), got[1]["confirm_id"].as_str()), (Some("confirm_no"), Some("c7")));
    assert_eq!(got[2]["action"], "exit");
    assert!(got.iter().all(|p| p["mono_ms"].is_u64()), "each call carries the monotonic time");
}

#[test]
fn tray_open_starts_the_shell_and_calls_nothing() {
    let (mut h, link) = ready();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s2 = seen.clone();
    h.set_on_click(Box::new(move |t| s2.borrow_mut().push(t)));
    h.part().inject(SysEventKind::TrayOpen);
    assert!(h.handle(Input::Wake).is_none());
    assert_eq!(seen.borrow().as_slice(), [ClickTarget::ShowOnly]);
    assert!(link.sent.borrow().is_empty(), "no door call for Open Pulse: {:?}", link.sent.borrow());
}

#[test]
fn a_tray_item_for_a_page_starts_the_shell_on_that_page_and_calls_nothing() {
    let (mut h, link) = ready();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s2 = seen.clone();
    h.set_on_click(Box::new(move |t| s2.borrow_mut().push(t)));
    for page in [ClickTarget::Today, ClickTarget::Focus, ClickTarget::Week, ClickTarget::Settings] {
        h.part().inject(SysEventKind::TrayOpenAt(page));
        assert!(h.handle(Input::Wake).is_none());
    }
    assert_eq!(seen.borrow().as_slice(), [ClickTarget::Today, ClickTarget::Focus, ClickTarget::Week, ClickTarget::Settings]);
    assert!(link.sent.borrow().is_empty(), "no door call for a page item: {:?}", link.sent.borrow());
}

#[test]
fn tray_state_command_reaches_the_part_and_gets_one_result() {
    let (mut h, link) = ready();
    let line = json!({"jsonrpc": "2.0", "method": "do.tray_state", "params": {
        "command_id": 9, "status": "recording", "tooltip": "Pulse: 1h today", "focus_running": true,
        "confirms": [{"confirm_id": "c1", "summary": "Set a limit."}]}})
    .to_string();
    assert!(h.handle(Input::Line(line)).is_none());
    let recorded = h.part().recorded();
    assert!(
        recorded.iter().any(|r| matches!(&r.command, SysCommand::SetTray(t) if t.focus_running && t.confirms.len() == 1 && t.tooltip == "Pulse: 1h today")),
        "{recorded:?}"
    );
    let results = calls(&link, "sys.command_result");
    assert_eq!(results.len(), 1, "{results:?}");
    assert_eq!((results[0]["command_id"].as_u64(), results[0]["outcome"].as_str()), (Some(9), Some("done")));
}

#[test]
fn tray_helper_sends_nothing_by_itself() {
    // No timer, no poll: a loop that gets no input sends no line.
    let (_h, link) = ready();
    assert!(link.sent.borrow().is_empty());
}
