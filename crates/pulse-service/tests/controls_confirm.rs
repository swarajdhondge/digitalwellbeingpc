//!, the wrong way and the intent: an AI that works through `pulse mcp` never changes a control. The real service
//! runs in this process and the real `pulse mcp` program runs as another process on the real socket. With no face
//! connected, every change tool of the MCP server stays pending and changes nothing. Neither `pulse` with `input` =
//! `click`, nor an MCP client, can answer; `pulse` with `input` = `typed` can, and then the change happens (or, with `no`,
//! does not). Unix only.
#![cfg(unix)]

mod common;

use common::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The program `pulse`, built next to the program of the service (`cargo build --workspace` makes both).
fn pulse_exe() -> PathBuf {
    let service = PathBuf::from(env!("CARGO_BIN_EXE_pulse-service"));
    let exe = service.with_file_name("pulse");
    assert!(exe.is_file(), "{} is missing: run `cargo build --workspace` first", exe.display());
    exe
}

/// Run `pulse mcp`, call each tool of `calls` in order, and return the answers (as JSON).
fn mcp_calls(dir: &std::path::Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut child = Command::new(pulse_exe())
        .arg("mcp")
        .env("PULSE_DATA_DIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start pulse mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
    let mut next_id = 0;
    let mut send = |stdin: &mut std::process::ChildStdin, lines: &mut dyn Iterator<Item = std::io::Result<String>>, method: &str, params: Value| {
        next_id += 1;
        writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": next_id, "method": method, "params": params })).expect("write");
        stdin.flush().expect("flush");
        loop {
            let line = lines.next().expect("an answer").expect("read");
            let v: Value = serde_json::from_str(&line).expect("stdout holds only JSON");
            if v["id"] == json!(next_id) {
                return v;
            }
        }
    };
    send(&mut stdin, &mut lines, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } }));
    writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).expect("write");
    let answers = calls
        .iter()
        .map(|(name, arguments)| {
            let v = send(&mut stdin, &mut lines, "tools/call", json!({ "name": name, "arguments": arguments }));
            assert_ne!(v["result"]["isError"], json!(true), "{name}: {v}");
            serde_json::from_str(v["result"]["content"][0]["text"].as_str().expect("text")).expect("the tool answers JSON")
        })
        .collect();
    drop(stdin);
    assert!(child.wait().expect("wait").success());
    answers
}

#[test]
fn controls_every_mcp_change_tool_stays_pending_with_no_face_and_only_a_typed_answer_applies_it() {
    let rig = Rig::start("controls-confirm-e2e");
    let svc = rig.svc();
    // A person sets one limit with `pulse` (client kind `cli`: a change at once).
    let mut cli = rig.sock();
    cli.hello(svc, "cli");
    let r = cli.call(svc, "controls.set", json!({ "control": "time_limit", "target": "discord", "number": 60 }));
    assert!(r.get("result").is_some(), "{r}");
    let before = result_of(&cli.call(svc, "controls.get", json!({}))).clone();
    let rules_before = result_of(&cli.call(svc, "rules.get", json!({}))).clone();

    // No face is connected: only this test's `cli` connection, which subscribes to nothing. The AI asks three changes.
    let asked = mcp_calls(
        &rig.dir,
        &[
            ("ask_control", json!({ "control": "break", "enabled": true, "number": 30 })),
            ("ask_more_time", json!({ "target": "discord" })),
            ("ask_drop_limit", json!({ "target": "discord" })),
        ],
    );
    for (i, a) in asked.iter().enumerate() {
        assert_eq!(a["status"], "waiting_for_a_person", "tool {i}: {a}");
        assert_eq!(a["changed"], false, "tool {i}");
    }
    // Nothing changed, and all three wait.
    assert_eq!(result_of(&cli.call(svc, "controls.get", json!({}))), &before);
    assert_eq!(result_of(&cli.call(svc, "rules.get", json!({}))), &rules_before);
    let pending = result_of(&cli.call(svc, "confirm.pending", json!({}))).clone();
    let requests = pending["requests"].as_array().expect("requests");
    assert_eq!(requests.len(), 3, "{pending}");
    assert!(requests.iter().all(|r| r["requested_by"] == "mcp"));
    let id_of = |call: &str| requests.iter().find(|r| r["call"] == call).unwrap_or_else(|| panic!("no request for {call}: {pending}"))["confirm_id"].as_str().expect("id").to_string();
    let (set_id, drop_id) = (id_of("controls.set"), id_of("limit.delete"));

    // `cli` with `input` = `click`, and an MCP client, are both refused. The request stays.
    let r = cli.call(svc, "confirm.answer", json!({ "confirm_id": drop_id, "answer": "yes", "input": "click" }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    let mut mcp = rig.sock();
    mcp.hello(svc, "mcp");
    for input in ["click", "typed"] {
        let r = mcp.call(svc, "confirm.answer", json!({ "confirm_id": drop_id, "answer": "yes", "input": input }));
        assert_eq!(error_name(&r), "not_allowed", "mcp, {input}: {r}");
    }
    assert_eq!(result_of(&cli.call(svc, "confirm.pending", json!({})))["requests"].as_array().expect("requests").len(), 3);
    assert_eq!(result_of(&cli.call(svc, "controls.get", json!({}))), &before, "a refused answer changes nothing");

    // A person types `no` for the break (nothing changes) and `yes` for the drop (the limit goes).
    let r = cli.call(svc, "confirm.answer", json!({ "confirm_id": set_id, "answer": "no", "input": "typed" }));
    assert_eq!(result_of(&r)["outcome"], "declined", "{r}");
    assert_eq!(result_of(&cli.call(svc, "controls.get", json!({}))), &before);
    let r = cli.call(svc, "confirm.answer", json!({ "confirm_id": drop_id, "answer": "yes", "input": "typed" }));
    assert_eq!(result_of(&r)["outcome"], "approved", "{r}");
    let after = result_of(&cli.call(svc, "controls.get", json!({}))).clone();
    assert!(after["time_limits"].as_array().expect("limits").is_empty(), "the limit is gone after the typed yes: {after}");
    rig.stop();
}
