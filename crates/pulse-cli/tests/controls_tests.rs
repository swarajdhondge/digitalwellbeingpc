//!: the controls from the `pulse` command. The command asks a fake door here; the confirm flow of the real
//! service is in `crates/pulse-service/tests/controls_confirm.rs`.

use pulse_cli::app::{CliApp, ERROR, OK};
use pulse_cli::door::{Backend, CallError, ConnectError, Door, LaunchError, Launched};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Default)]
struct Inner {
    calls: RefCell<Vec<(String, Value)>>,
    /// What each method answers. A method not here answers `{}`.
    answers: RefCell<Vec<(String, Value)>>,
    /// The lines a person types in a terminal; none means that standard input is not a terminal.
    typed: RefCell<Option<Vec<String>>>,
}

#[derive(Clone, Default)]
struct Fake(Rc<Inner>);

struct FakeDoor(Rc<Inner>);

impl Door for FakeDoor {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, CallError> {
        self.0.calls.borrow_mut().push((method.to_string(), params));
        let answers = self.0.answers.borrow();
        Ok(answers.iter().rev().find(|(m, _)| m == method).map_or_else(|| json!({}), |(_, v)| v.clone()))
    }
}

impl Backend for Fake {
    fn data_dir(&self) -> Result<PathBuf, String> {
        Ok(PathBuf::from("/data"))
    }
    fn connect(&self) -> Result<Box<dyn Door>, ConnectError> {
        Ok(Box::new(FakeDoor(self.0.clone())))
    }
    fn launch_service(&self) -> Result<Box<dyn Launched>, LaunchError> {
        Err(LaunchError::NotFound)
    }
    fn typed_answer(&self) -> Option<String> {
        let mut typed = self.0.typed.borrow_mut();
        let lines = typed.as_mut()?;
        if lines.is_empty() { None } else { Some(lines.remove(0)) }
    }
}

impl Fake {
    fn answer(&self, method: &str, value: Value) -> &Fake {
        self.0.answers.borrow_mut().push((method.to_string(), value));
        self
    }
    fn types(&self, lines: &[&str]) {
        *self.0.typed.borrow_mut() = Some(lines.iter().map(|l| (*l).to_string()).collect());
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        self.0.calls.borrow().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        let code = CliApp::new(self, &mut out, &mut err, false).run(&args);
        (code, String::from_utf8(out).expect("utf8"), String::from_utf8(err).expect("utf8"))
    }
}

fn controls_value(block_minutes: u64) -> Value {
    json!({
        "time_limits": [ { "control": "time_limit", "target_kind": "app", "target": "discord", "name": "Discord", "enabled": true,
            "minutes": 60, "used_seconds_today": 0, "reached": true, "more_time_available": true } ],
        "blocks": [ { "control": "block", "target_kind": "app", "target": "game", "name": "Game", "enabled": true,
            "minutes": block_minutes, "used_seconds_today": 0, "reached": false, "more_time_available": false } ],
        "bedtime": { "enabled": true, "start_minute": 1320, "end_minute": 420 },
        "focus_session": { "enabled": false, "minutes": 25 },
        "break": { "enabled": true, "minutes": 20 } })
}

#[test]
fn controls_lists_every_control_and_has_json() {
    let fake = Fake::default();
    fake.answer("controls.get", controls_value(30));
    let (code, out, _) = fake.run(&["controls"]);
    assert_eq!(code, OK);
    assert!(out.contains("Time limit: Discord (discord): on, 60 min/day, limit reached"), "{out}");
    assert!(out.contains("Block: Game (game): on, 30 min/day"), "{out}");
    assert!(out.contains("Bedtime: on, Active from 22:00 to 07:00"), "{out}");
    assert!(out.contains("Focus session: off, 25 min"), "{out}");
    assert!(out.contains("Break reminders: on, 20 min"), "{out}");
    let (code, out, _) = fake.run(&["controls", "--json"]);
    assert_eq!(code, OK);
    assert_eq!(serde_json::from_str::<Value>(out.trim()).expect("JSON"), controls_value(30));
}

#[test]
fn controls_limit_set_makes_one_controls_set_call_and_keeps_the_kind_of_a_block() {
    let fake = Fake::default();
    fake.answer("controls.get", controls_value(30)).answer("controls.set", controls_value(45));
    // A new limit is a time limit.
    let (code, ..) = fake.run(&["limit", "set", "Discord", "90"]);
    assert_eq!(code, OK);
    // A block stays a block, with no switch; `--warn` makes it a time limit.
    fake.run(&["limit", "set", "game", "45"]);
    fake.run(&["limit", "off", "game"]);
    fake.run(&["limit", "set", "game", "45", "--warn"]);
    fake.run(&["limit", "set", "chat", "10", "--block"]);
    assert_eq!(
        fake.calls("controls.set"),
        vec![
            json!({ "control": "time_limit", "target": "discord", "number": 90 }),
            json!({ "control": "block", "target": "game", "number": 45 }),
            json!({ "control": "block", "target": "game", "enabled": false }),
            json!({ "control": "time_limit", "target": "game", "number": 45 }),
            json!({ "control": "block", "target": "chat", "number": 10 }),
        ]
    );
}

#[test]
fn controls_limit_remove_more_time_and_bad_words() {
    let fake = Fake::default();
    fake.answer("limit.delete", json!({ "deleted": true }));
    let (code, out, _) = fake.run(&["limit", "remove", "discord"]);
    assert_eq!((code, out.as_str()), (OK, "Removed the limit for discord.\n"));
    assert_eq!(fake.calls("limit.delete"), vec![json!({ "app": "discord" })]);
    fake.answer("limit.delete", json!({ "deleted": false }));
    assert_eq!(fake.run(&["limit", "remove", "discord"]).0, ERROR);
    fake.answer("limit.more_time", json!({ "app": "discord", "until": { "utc_ms": 1797150600000i64, "offset_min": 60 } }));
    let (code, out, _) = fake.run(&["limit", "more", "discord"]);
    assert_eq!(code, OK);
    assert!(out.starts_with("discord has 5 more minutes, until "), "{out}");
    assert_eq!(fake.calls("limit.more_time"), vec![json!({ "app": "discord" })]);
    let before = fake.0.calls.borrow().len();
    for bad in [&["limit"][..], &["limit", "set", "x"], &["limit", "set", "x", "abc"], &["limit", "nope", "x"], &["limit", "set", "x", "5", "--block", "--warn"]] {
        assert_eq!(fake.run(bad).0, ERROR, "{bad:?}");
    }
    assert_eq!(fake.0.calls.borrow().len(), before, "a command that is wrong makes no call");
}

#[test]
fn controls_bedtime_break_and_focus_words() {
    let fake = Fake::default();
    fake.answer("controls.set", controls_value(30)).answer("controls.get", controls_value(30));
    assert_eq!(fake.run(&["bedtime", "on", "22:30"]).0, OK);
    assert_eq!(fake.run(&["bedtime", "off"]).0, OK);
    assert_eq!(fake.run(&["break", "30"]).0, OK);
    assert_eq!(fake.run(&["focus", "start", "50"]).0, OK);
    assert_eq!(fake.run(&["focus", "stop"]).0, OK);
    assert_eq!(
        fake.calls("controls.set"),
        vec![
            json!({ "control": "bedtime", "enabled": true, "number": 1350 }),
            json!({ "control": "bedtime", "enabled": false }),
            json!({ "control": "break", "number": 30 }),
            json!({ "control": "focus_session", "enabled": true, "number": 50 }),
            json!({ "control": "focus_session", "enabled": false }),
        ]
    );
    // With no word the command shows the one control and changes nothing.
    let (code, out, _) = fake.run(&["bedtime"]);
    assert_eq!((code, out.as_str()), (OK, "Bedtime: on, Active from 22:00 to 07:00\n"));
    assert_eq!(fake.calls("controls.set").len(), 5);
    let (code, _, err) = fake.run(&["bedtime", "late"]);
    assert_eq!(code, ERROR);
    assert!(err.contains("is not a time like 22:00"), "{err}");
    assert_eq!(fake.run(&["break", "soon"]).0, ERROR);
    assert_eq!(fake.run(&["focus", "pause"]).0, ERROR);
    assert_eq!(fake.calls("controls.set").len(), 5);
}

#[test]
fn controls_insights_list_act_and_dismiss() {
    let fake = Fake::default();
    fake.answer(
        "insights.list",
        json!({ "week_start": "2026-12-07", "week_end": "2026-12-13", "insights": [
            { "id": "limit_passed", "text": "Beta went over its limit.", "action": { "control": "block", "call": "limit.put", "params": {} } },
            { "id": "busy_hour", "text": "Most switches at noon.", "action": null } ] }),
    );
    let (code, out, _) = fake.run(&["insights"]);
    assert_eq!(code, OK);
    assert!(out.contains("limit_passed: Beta went over its limit.") && out.contains("pulse insights act limit_passed"), "{out}");
    assert!(!out.contains("act busy_hour"), "an insight with no action has no act line: {out}");
    assert_eq!(fake.run(&["insights", "act", "limit_passed"]).0, OK);
    assert_eq!(fake.run(&["insights", "dismiss", "busy_hour"]).0, OK);
    assert_eq!(fake.calls("insights.act"), vec![json!({ "id": "limit_passed" })]);
    assert_eq!(fake.calls("insights.dismiss"), vec![json!({ "id": "busy_hour" })]);
}

fn pending() -> Value {
    json!({ "requests": [ { "confirm_id": "c1", "call": "limit.put", "summary": "Set a limit of 60 minutes a day for Discord.", "requested_by": "mcp" } ] })
}

#[test]
fn controls_confirm_sends_typed_input_and_only_yes_allows() {
    for (typed, answer) in [("yes", "yes"), ("YES", "yes"), ("no", "no"), ("y", "no"), ("", "no"), ("sure", "no")] {
        let fake = Fake::default();
        fake.answer("confirm.pending", pending());
        fake.types(&[typed]);
        let (code, out, _) = fake.run(&["confirm"]);
        assert_eq!(code, OK, "{typed}");
        assert!(out.contains("An AI asks: Set a limit of 60 minutes a day for Discord."), "{out}");
        assert_eq!(fake.calls("confirm.answer"), vec![json!({ "confirm_id": "c1", "answer": answer, "input": "typed" })], "typed {typed:?}");
    }
}

#[test]
fn controls_confirm_refuses_to_read_the_answer_from_a_pipe_and_has_no_yes_switch() {
    let fake = Fake::default();
    fake.answer("confirm.pending", pending());
    // Standard input is not a terminal: no line can be typed.
    let (code, _, err) = fake.run(&["confirm"]);
    assert_eq!(code, ERROR);
    assert!(err.contains("A person must answer this by typing in a terminal"), "{err}");
    for switch in ["--yes", "-y", "--force", "yes", "--assume-yes"] {
        assert_eq!(fake.run(&["confirm", switch]).0, ERROR, "{switch}");
    }
    assert!(fake.calls("confirm.answer").is_empty(), "no answer was ever sent");
    // With nothing waiting the command says so and asks nothing.
    let none = Fake::default();
    none.answer("confirm.pending", json!({ "requests": [] }));
    let (code, out, _) = none.run(&["confirm"]);
    assert_eq!((code, out.as_str()), (OK, "No AI request is waiting for you.\n"));
    // `--json` lists and never answers.
    let (code, out, _) = fake.run(&["confirm", "--json"]);
    assert_eq!(code, OK);
    assert_eq!(serde_json::from_str::<Value>(out.trim()).expect("JSON"), pending());
    assert!(fake.calls("confirm.answer").is_empty());
}

#[test]
fn controls_help_lists_the_new_commands() {
    let (_, out, _) = Fake::default().run(&["help"]);
    for word in ["controls", "limit", "bedtime", "break", "focus", "insights", "confirm"] {
        assert!(out.lines().any(|l| l.trim_start().starts_with(word)), "{word}: {out}");
    }
}
