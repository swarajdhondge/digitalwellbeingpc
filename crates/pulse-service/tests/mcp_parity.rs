//!, intent check: the MCP server of `pulse mcp` gives the same numbers as `pulse... --json`, and both give what
//! the door gives. The real service runs in this process with a test clock and a fake helper that counts two apps; the two
//! programs of `pulse-cli` are the real ones, run as other processes on the real socket. Unix only.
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

fn cli_json(dir: &std::path::Path, args: &[&str]) -> Value {
    let out = Command::new(pulse_exe()).args(args).env("PULSE_DATA_DIR", dir).output().expect("run pulse");
    assert!(out.status.success(), "pulse {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("the JSON of --json")
}

#[test]
fn the_mcp_tools_give_the_numbers_of_the_command_and_of_the_door() {
    let rig = Rig::start("mcpp");
    let script = format!(
        "at {m} wall {u} off 60 front code \"Visual Studio Code\"\nat {m2} wall {u2} off 60 front chrome \"Google Chrome\"\n",
        m = M0,
        u = T0_UTC,
        m2 = M0 + 600_000,
        u2 = T0_UTC + 600_000
    );
    let mut bridge = Bridge::connect(&rig, &script, "1", Bridge::stage1_caps());
    bridge.pump(rig.svc());
    rig.run_to(&mut bridge, T0_UTC + 1_800_000);

    // The door, asked directly.
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let want_today = result_of(&door.call(rig.svc(), "usage.today", json!({}))).clone();
    let want_week = result_of(&door.call(rig.svc(), "usage.week", json!({}))).clone();
    let day = want_today["day"].as_str().expect("day").to_string();
    let want_apps = result_of(&door.call(rig.svc(), "usage.apps", json!({ "from": day, "to": day, "top": 5 }))).clone();
    let want_rules = result_of(&door.call(rig.svc(), "rules.get", json!({}))).clone();
    assert!(want_today["screen_seconds"].as_u64().expect("seconds") > 0, "the fake helper made some screen time: {want_today}");
    assert!(!want_apps["apps"].as_array().expect("apps").is_empty(), "{want_apps}");

    // The command, with --json.
    assert_eq!(cli_json(&rig.dir, &["today", "--json"]), want_today);

    // The MCP server, as a scripted client.
    let mut child = Command::new(pulse_exe())
        .arg("mcp")
        .env("PULSE_DATA_DIR", &rig.dir)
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
    let mut tool = |name: &str, arguments: Value| -> Value {
        let v = send(&mut stdin, &mut lines, "tools/call", json!({ "name": name, "arguments": arguments }));
        assert_ne!(v["result"]["isError"], json!(true), "{name}: {v}");
        serde_json::from_str(v["result"]["content"][0]["text"].as_str().expect("text")).expect("the tool answers JSON")
    };
    assert_eq!(tool("today", json!({})), want_today, "mcp today equals the door and `pulse today --json`");
    assert_eq!(tool("week", json!({})), want_week);
    assert_eq!(tool("apps", json!({ "top": 5 })), want_apps);
    assert_eq!(tool("goal", json!({}))["rule"], want_rules["goal"]);
    assert_eq!(tool("limits", json!({}))["limits"], want_rules["limits"]);
    println!(
        "intent check: today screen_seconds {} (door, `pulse today --json` and mcp equal); week total {}; apps {}",
        want_today["screen_seconds"], want_week["total_seconds"], want_apps["total_seconds"]
    );
    drop(tool);
    drop(stdin);
    assert!(child.wait().expect("wait").success());
    rig.stop();
}
