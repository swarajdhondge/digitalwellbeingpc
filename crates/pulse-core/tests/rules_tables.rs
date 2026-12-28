//! The table runner of the rules. It reads every file of `tests/rules-tables/`, drives the counting core,
//! the fake system part and all rule engines with the events and the calls of the table, and compares what the rules
//! did (alerts, commands, rows, values to save) with the `expect` block. The format is in
//! `tests/rules-tables/README.md`.

mod common;
mod rules_common;

use pulse_core::counting::Moment;
use pulse_core::time::{format_local, parse_local};
use rules_common::rig::{Call, Obs, RulesRig};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug)]
#[allow(dead_code)]
struct Table {
    name: String,
    start: Moment,
    until_mono: u64,
    crash: Option<(u64, Moment)>,
    log_notes: bool,
    script: String,
    calls: Vec<Call>,
    expect: Vec<String>,
    old_windows: Vec<(String, String, i64, i64)>,
}

fn num(h: &BTreeMap<String, String>, k: &str) -> Result<i64, String> {
    h.get(k).ok_or_else(|| format!("header key `{k}` is missing"))?.parse::<i64>().map_err(|_| format!("`{k}` is not a number"))
}

fn parse_table(file_name: &str, text: &str) -> Result<Table, String> {
    let mut header: BTreeMap<String, String> = BTreeMap::new();
    let mut events: Vec<&str> = Vec::new();
    let mut expect_lines: Vec<&str> = Vec::new();
    let mut section = 0;
    for line in text.lines() {
        let t = line.trim();
        match (section, t) {
            (0, "events:") => section = 1,
            (1, "expect:") => section = 2,
            (0, _) => {
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                let (k, v) = t.split_once(':').ok_or_else(|| format!("header line without a colon: `{t}`"))?;
                if header.insert(k.trim().to_string(), v.trim().to_string()).is_some() {
                    return Err(format!("header key `{}` twice", k.trim()));
                }
            }
            (1, _) => events.push(line),
            _ => expect_lines.push(line),
        }
    }
    let name = header.get("table").ok_or("header key `table` is missing")?.clone();
    if format!("{name}.table") != file_name {
        return Err(format!("the table name `{name}` does not match the file name `{file_name}`"));
    }
    for k in ["about", "vs_2x"] {
        if header.get(k).is_none_or(|v| v.is_empty()) {
            return Err(format!("header key `{k}` is missing"));
        }
    }
    let start = Moment { mono_ms: num(&header, "start_mono")? as u64, utc_ms: num(&header, "start_wall")?, offset_min: num(&header, "start_off")? as i32 };
    let crash = match header.get("crash_mono") {
        Some(c) => Some((
            c.parse::<u64>().map_err(|_| "crash_mono is not a number".to_string())?,
            Moment { mono_ms: num(&header, "restart_mono")? as u64, utc_ms: num(&header, "restart_wall")?, offset_min: num(&header, "restart_off")? as i32 },
        )),
        None => None,
    };
    // The events block: `at` lines for the fake, `call` lines for the door, `repeat` lines that make many `at` lines.
    let mut at_lines: Vec<(u64, usize, String)> = Vec::new();
    let mut calls: Vec<Call> = Vec::new();
    for (i, l) in events.iter().enumerate() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let words: Vec<&str> = t.split_whitespace().collect();
        match words[0] {
            "at" => {
                let mono: u64 = words.get(1).and_then(|w| w.parse().ok()).ok_or_else(|| format!("`{t}`: `at` needs a number"))?;
                at_lines.push((mono, i, t.to_string()));
            }
            "call" => {
                let mono: u64 = words.get(1).and_then(|w| w.parse().ok()).ok_or_else(|| format!("`{t}`: `call` needs a time"))?;
                let verb = words.get(2).ok_or_else(|| format!("`{t}`: `call` needs a name"))?.to_string();
                let mut args = BTreeMap::new();
                for w in &words[3..] {
                    let (k, v) = w.split_once('=').ok_or_else(|| format!("`{t}`: `{w}` is not key=value"))?;
                    args.insert(k.to_string(), v.to_string());
                }
                calls.push(Call { mono_ms: mono, verb, args });
            }
            "repeat" => {
                if words.len() < 5 {
                    return Err(format!("`{t}`: expected `repeat <from> <to> <step> <step text>`"));
                }
                let (from, to, step): (u64, u64, u64) = (
                    words[1].parse().map_err(|_| format!("`{t}`: bad from"))?,
                    words[2].parse().map_err(|_| format!("`{t}`: bad to"))?,
                    words[3].parse().map_err(|_| format!("`{t}`: bad step"))?,
                );
                let rest = words[4..].join(" ");
                let mut at = from;
                while at <= to {
                    let wall = start.utc_ms + (at as i64 - start.mono_ms as i64);
                    at_lines.push((at, i, format!("at {at} wall {wall} off {} {rest}", start.offset_min)));
                    at += step;
                }
            }
            other => return Err(format!("unknown line `{other}` in the events block")),
        }
    }
    at_lines.sort_by_key(|(m, i, _)| (*m, *i));
    calls.sort_by_key(|c| c.mono_ms);
    let script = at_lines.iter().map(|(_, _, t)| t.clone()).collect::<Vec<_>>().join("\n");
    let mut expect = Vec::new();
    let mut old_windows = Vec::new();
    for l in expect_lines {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let words: Vec<&str> = t.split_whitespace().collect();
        if words[0] == "old_window" {
            if words.len() != 5 {
                return Err(format!("`{t}`: expected `old_window <alert|clear> <kind> <from> <to>`"));
            }
            old_windows.push((words[1].to_string(), words[2].to_string(), parse_local(words[3])?.0, parse_local(words[4])?.0));
        } else {
            expect.push(words.join(" "));
        }
    }
    Ok(Table {
        name,
        start,
        until_mono: num(&header, "until_mono")? as u64,
        crash,
        log_notes: header.get("log_notes").is_some_and(|v| v == "on"),
        script,
        calls,
        expect,
        old_windows,
    })
}

fn run_table(t: &Table) -> Result<usize, String> {
    let mut rig = RulesRig::new(&t.script, t.calls.clone(), t.start);
    rig.log_notes = t.log_notes;
    rig.start(t.start);
    if let Some((crash_mono, restart)) = &t.crash {
        rig.run_until(*crash_mono);
        let rules = rig.rules_now();
        rig.crash();
        rig.restart(*restart, &rules);
    }
    rig.run_until(t.until_mono);
    rig.stop();
    let mut observed: Vec<String> = rig.obs.iter().map(|o| o.text.clone()).collect();
    if t.expect.iter().any(|l| l.starts_with("wakes ")) {
        observed.push(format!("wakes {}", rig.wakes));
    }
    let mut problems = Vec::new();
    if observed != t.expect {
        problems.push(format!("expected:\n      {}\n    observed:\n      {}", t.expect.join("\n      "), observed.join("\n      ")));
    }
    for (what, kind, from, to) in &t.old_windows {
        let first: Option<&Obs> = rig.obs.iter().find(|o| o.what == what.as_str() && o.kind == *kind);
        match first {
            None => problems.push(format!("old_window {what} {kind}: Pulse 3 did no such thing")),
            Some(o) => {
                if o.utc_ms < *from || o.utc_ms > *to {
                    problems.push(format!(
                        "old_window {what} {kind}: Pulse 3 at {} is outside the window {} to {}",
                        format_local(o.utc_ms, t.start.offset_min),
                        format_local(*from, t.start.offset_min),
                        format_local(*to, t.start.offset_min)
                    ));
                }
                if to - from > 60_000 {
                    problems.push(format!("old_window {what} {kind}: the window is longer than the longest check of 2.x (60 s)"));
                }
            }
        }
    }
    if problems.is_empty() { Ok(t.expect.len() + t.old_windows.len()) } else { Err(problems.join("\n    ")) }
}

fn table_files(prefix: &str) -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("rules-tables");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.expect("a directory entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "table"))
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(prefix)))
        .collect();
    files.sort();
    files
}

/// Run every table whose name starts with `prefix`; at least `min` must exist.
fn run_group(prefix: &str, min: usize) {
    let files = table_files(prefix);
    assert!(files.len() >= min, "expected at least {min} `{prefix}` tables, found {}", files.len());
    let mut failures = Vec::new();
    let mut compared = 0;
    for f in &files {
        let file_name = f.file_name().unwrap().to_string_lossy().to_string();
        let text = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("cannot read {file_name}: {e}"));
        match parse_table(&file_name, &text).and_then(|t| run_table(&t)) {
            Ok(n) => compared += n,
            Err(e) => failures.push(format!("{file_name}:\n    {e}")),
        }
    }
    assert!(failures.is_empty(), "{} of {} tables failed:\n{}", failures.len(), files.len(), failures.join("\n"));
    eprintln!("{prefix} tables: {}, lines compared: {compared}", files.len());
}

mod rules {
    use super::*;

    #[test]
    fn goal_tables_pass() {
        run_group("goal-", 3);
    }

    #[test]
    fn limits_tables_pass() {
        run_group("limits-", 4);
    }

    #[test]
    fn breaks_tables_pass() {
        run_group("breaks-", 3);
    }

    #[test]
    fn winddown_tables_pass() {
        run_group("winddown-", 3);
    }

    #[test]
    fn focus_tables_pass() {
        run_group("focus-", 3);
    }

    #[test]
    fn sound_tables_pass() {
        run_group("sound-", 3);
    }

    #[test]
    fn alert_tables_pass() {
        run_group("alerts-", 4);
    }

    #[test]
    fn quiet_hour_tables_pass() {
        run_group("quiet-", 2);
    }

    /// The table format is read exactly: a wrong table is an error, not a pass.
    #[test]
    fn a_broken_table_is_refused() {
        assert!(parse_table("x.table", "table: y\n").is_err(), "the name must match the file");
        assert!(parse_table("x.table", "table: x\n").is_err(), "the other keys are required");
        let ok = "table: x\nabout: a\nvs_2x: b\nstart_mono: 1\nstart_wall: 2\nstart_off: 60\nuntil_mono: 3\nevents:\nexpect:\n";
        assert!(parse_table("x.table", ok).is_ok());
        assert!(parse_table("x.table", &ok.replace("events:\n", "events:\nnonsense\n")).is_err());
        assert!(parse_table("x.table", &ok.replace("events:\n", "events:\ncall 5 goal.set minutes\n")).is_err());
    }
}
