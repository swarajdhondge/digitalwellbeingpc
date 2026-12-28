//! insight candidates on real data (a probe, not product code). It runs only inside a test setup:
//! Windows Sandbox (the user is WDAGUtilityAccount) or a test machine that sets PULSE_ROOM. On a host it stops.
//!
//!     insights_probe --src <folder with Pulse and Digital Wellbeing> --work <empty folder> --out <results folder>
//!
//! `--out` gets `summary.md`, `result.json` (counts only) and the folder the project notes (real names; it stays where the tool ran).
//! Read `insights.rs` for the rules.

#[allow(dead_code)]
#[path = "insights.rs"]
mod insights;

use serde_json::json;
use std::path::PathBuf;

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
}

/// The name of the test machine this run is in, or None on a host.
fn room_name() -> Option<String> {
    if std::env::var("USERNAME").is_ok_and(|u| u == "WDAGUtilityAccount") {
        return Some("Windows Sandbox".to_string());
    }
    std::env::var("PULSE_ROOM").ok().filter(|r| !r.is_empty())
}

fn main() {
    let Some(room) = room_name() else {
        eprintln!("refused: this is not a test room (decision D4: no tool runs on a host)");
        std::process::exit(2);
    };
    println!("room: {room}");
    let (Some(src), Some(work), Some(out)) = (arg("--src"), arg("--work"), arg("--out")) else {
        eprintln!("usage: insights_probe --src <folder> --work <folder> --out <folder>");
        std::process::exit(2);
    };
    let (src, work, out) = (PathBuf::from(src), PathBuf::from(work), PathBuf::from(out));
    std::fs::create_dir_all(&out).expect("make the results folder");
    let result = insights::run(&src, &work, &out, &room);
    let text = match &result {
        Ok(v) => serde_json::to_string_pretty(v).expect("json"),
        Err(e) => json!({ "pass": false, "room": room, "error": e }).to_string(),
    };
    std::fs::write(out.join("result.json"), format!("{text}\n")).expect("write the result");
    println!("{text}");
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}
