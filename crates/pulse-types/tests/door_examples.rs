//! The test of. It reads `spec/door.md`, finds every example, reads each one into its type,
//! writes it back and compares the two as JSON values (the order of keys does not matter).
//!
//! It fails when:
//! - an example has no matching type;
//! - a call, an event or a command has no example, or more than one;
//! - the round trip loses or changes a field (an unknown field is lost on the way back, so it shows; with the
//!   feature `strict` the types also refuse it when they read it);
//! - the callers written in the spec differ from the callers in the registry;
//! - a wire name of an enum is missing from the spec.

use std::collections::BTreeMap;
use std::path::PathBuf;

use pulse_types::envelope::{ErrorResponse, Response};
use pulse_types::error::ErrorCode;
use pulse_types::events::{ImportState, StopReason};
use pulse_types::helper::{HelperProof, IdleState, PollKind, SessionEvent};
use pulse_types::model::*;
use pulse_types::session::CapabilitiesResult;
use pulse_types::registry::{check_example, ExampleKind, CALLS, NOTIFICATIONS};
use pulse_types::session::Topic;
use serde_json::Value;

struct Example {
    name: String,
    kind: ExampleKind,
    json: Value,
    line: usize,
}

struct Parsed {
    examples: Vec<Example>,
    problems: Vec<String>,
    /// call name -> (callers line, family lock line)
    call_lines: BTreeMap<String, (Option<String>, Option<String>)>,
}

fn spec_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("spec").join("door.md")
}

fn read_spec() -> String {
    let path = spec_path();
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

fn parse_spec(text: &str) -> Parsed {
    let lines: Vec<&str> = text.lines().collect();
    let mut parsed = Parsed { examples: Vec::new(), problems: Vec::new(), call_lines: BTreeMap::new() };
    let mut current_call: Option<String> = None;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(rest) = line.strip_prefix("#### `") {
            if let Some(name) = rest.strip_suffix('`') {
                current_call = Some(name.to_string());
                parsed.call_lines.entry(name.to_string()).or_default();
            }
        } else if line.starts_with('#') {
            current_call = None;
        }
        if let Some(call) = &current_call {
            if let Some(v) = line.strip_prefix("Callers: ") {
                parsed.call_lines.get_mut(call).unwrap().0 = Some(v.trim().to_string());
            }
            if let Some(v) = line.strip_prefix("Family lock: ") {
                parsed.call_lines.get_mut(call).unwrap().1 = Some(v.trim().to_string());
            }
        }
        if let Some(rest) = line.strip_prefix("Example: ") {
            let words: Vec<&str> = rest.split_whitespace().collect();
            let kind = words.last().and_then(|w| ExampleKind::parse(w));
            match (words.len(), kind) {
                (2, Some(kind)) => {
                    if lines.get(i + 1).map(|l| l.trim_end()) != Some("```json") {
                        parsed.problems.push(format!("line {}: `{line}` is not followed by a ```json block", i + 1));
                    } else {
                        let start = i + 2;
                        let mut end = start;
                        while end < lines.len() && lines[end].trim_end() != "```" {
                            end += 1;
                        }
                        let body = lines[start..end].join("\n");
                        match serde_json::from_str::<Value>(&body) {
                            Ok(json) if json.is_object() => {
                                parsed.examples.push(Example { name: words[0].to_string(), kind, json, line: i + 1 })
                            }
                            Ok(_) => parsed.problems.push(format!("line {}: the example is not a JSON object", i + 1)),
                            Err(e) => parsed.problems.push(format!("line {}: the example is not valid JSON: {e}", i + 1)),
                        }
                        i = end;
                    }
                }
                _ => parsed.problems.push(format!("line {}: `{line}` is not `Example: <name> <request|response|event>`", i + 1)),
            }
        }
        i += 1;
    }
    parsed
}

fn kind_word(kind: ExampleKind) -> &'static str {
    match kind {
        ExampleKind::Request => "request",
        ExampleKind::Response => "response",
        ExampleKind::Event => "event",
    }
}

#[test]
fn every_example_round_trips_through_its_type() {
    let parsed = parse_spec(&read_spec());
    let mut problems = parsed.problems;
    let mut seen: BTreeMap<(String, &'static str), usize> = BTreeMap::new();

    for ex in &parsed.examples {
        *seen.entry((ex.name.clone(), kind_word(ex.kind))).or_default() += 1;
        match check_example(&ex.name, ex.kind, &ex.json) {
            Err(e) => problems.push(format!("line {}: {} {}: {e}", ex.line, ex.name, kind_word(ex.kind))),
            Ok(back) => {
                if back != ex.json {
                    problems.push(format!(
                        "line {}: {} {}: the round trip changed the example.\n  before: {}\n  after:  {}",
                        ex.line,
                        ex.name,
                        kind_word(ex.kind),
                        ex.json,
                        back
                    ));
                }
            }
        }
    }

    // Every type has exactly one example.
    let mut expected: Vec<(String, &'static str)> = Vec::new();
    for call in CALLS {
        expected.push((call.name.to_string(), "request"));
        expected.push((call.name.to_string(), "response"));
    }
    for note in NOTIFICATIONS {
        expected.push((note.name.to_string(), "event"));
    }
    expected.push(("error".to_string(), "response"));
    for key in &expected {
        match seen.get(key) {
            None => problems.push(format!("no example for `{}` {}", key.0, key.1)),
            Some(1) => {}
            Some(n) => problems.push(format!("{n} examples for `{}` {} (it must be exactly one)", key.0, key.1)),
        }
    }

    println!("door examples checked: {}", parsed.examples.len());
    println!("door types with an example: {}", expected.len());
    assert!(problems.is_empty(), "the spec and the types disagree:\n{}", problems.join("\n"));
    assert_eq!(parsed.examples.len(), expected.len());
}

fn split_list(line: &str) -> Vec<String> {
    line.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

#[test]
fn callers_in_the_spec_match_the_registry() {
    let parsed = parse_spec(&read_spec());
    let mut problems = Vec::new();
    for call in CALLS {
        let Some((callers, lock)) = parsed.call_lines.get(call.name) else {
            problems.push(format!("the spec has no section `#### `{}`", call.name));
            continue;
        };
        let want: Vec<String> = call.callers.iter().map(|c| c.wire_name().to_string()).collect();
        match callers {
            None => problems.push(format!("`{}` has no `Callers:` line", call.name)),
            Some(line) => {
                if split_list(line) != want {
                    problems.push(format!("`{}`: spec says callers `{line}`, registry says `{}`", call.name, want.join(", ")));
                }
            }
        }
        let want_lock = if call.family_lock { "yes" } else { "no" };
        match lock {
            None => problems.push(format!("`{}` has no `Family lock:` line", call.name)),
            Some(line) => {
                if line != want_lock {
                    problems.push(format!("`{}`: spec says family lock `{line}`, registry says `{want_lock}`", call.name));
                }
            }
        }
    }
    for name in parsed.call_lines.keys() {
        if !CALLS.iter().any(|c| c.name == name) && !NOTIFICATIONS.iter().any(|n| n.name == name) {
            problems.push(format!("the spec has a section for `{name}` that has no type"));
        }
    }
    assert!(problems.is_empty(), "callers differ:\n{}", problems.join("\n"));
}

fn all_mentioned(text: &str, what: &str, names: Vec<&'static str>) {
    let missing: Vec<&str> = names.into_iter().filter(|n| !text.contains(&format!("`{n}`"))).collect();
    assert!(missing.is_empty(), "the spec does not mention these {what} in backticks: {missing:?}");
}

#[test]
fn every_word_of_the_wire_is_in_the_spec() {
    let text = read_spec();
    all_mentioned(&text, "error codes", ErrorCode::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "capability items", CapabilityItem::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "topics", Topic::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "alert kinds", AlertKind::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "click targets", ClickTarget::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "client kinds", ClientKind::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "caller kinds", CallerKind::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "run modes", RunMode::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "helper proofs", HelperProof::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "idle states", IdleState::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "session events", SessionEvent::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "poll kinds", PollKind::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "import states", ImportState::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "stop reasons", StopReason::ALL.iter().map(|v| v.wire_name()).collect());
    all_mentioned(&text, "commands", NOTIFICATIONS.iter().filter(|n| n.name.starts_with("do.")).map(|n| n.name).collect());
}

#[test]
fn the_constants_in_the_spec_match_the_code() {
    let text = read_spec();
    let constants: [(&str, String); 6] = [
        ("DOOR_VERSION", pulse_types::DOOR_VERSION.to_string()),
        ("MAX_LINE_BYTES", pulse_types::MAX_LINE_BYTES.to_string()),
        ("EVENT_BUFFER", pulse_types::EVENT_BUFFER.to_string()),
        ("CONFIRM_EXPIRY_SECONDS", pulse_types::CONFIRM_EXPIRY_SECONDS.to_string()),
        ("USAGE_CHANGED_MIN_INTERVAL_MS", pulse_types::USAGE_CHANGED_MIN_INTERVAL_MS.to_string()),
        ("MAX_RANGE_DAYS", pulse_types::MAX_RANGE_DAYS.to_string()),
    ];
    for (name, value) in constants {
        let ok = text.lines().any(|l| l.contains(name) && l.contains(&value));
        assert!(ok, "no line of the spec holds both `{name}` and `{value}`");
    }
}

#[test]
fn the_spec_has_no_em_dash() {
    let text = read_spec();
    assert!(!text.contains('\u{2014}'), "spec/door.md holds an em dash");
}

/// Finding 3 of the: every `sys.*` call carries `mono_ms`, and no stamp does.
#[test]
fn every_helper_call_carries_the_monotonic_time_and_no_stamp_does() {
    let parsed = parse_spec(&read_spec());
    let mut problems = Vec::new();
    let mut checked = 0;
    for ex in &parsed.examples {
        if ex.name.starts_with("sys.") && ex.kind == ExampleKind::Request {
            checked += 1;
            match ex.json["params"]["mono_ms"].as_u64() {
                Some(_) => {}
                None => problems.push(format!("line {}: {} has no `mono_ms` number", ex.line, ex.name)),
            }
        }
        // A stamp has exactly `utc_ms` and `offset_min`.
        visit_stamps(&ex.json, &mut |obj| {
            if obj.contains_key("utc_ms") && obj.len() != 2 {
                problems.push(format!("line {}: {} has a stamp with a third field", ex.line, ex.name));
            }
        });
    }
    assert!(checked >= 9, "only {checked} sys.* requests were checked");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

fn visit_stamps(v: &Value, f: &mut dyn FnMut(&serde_json::Map<String, Value>)) {
    match v {
        Value::Object(map) => {
            f(map);
            map.values().for_each(|x| visit_stamps(x, f));
        }
        Value::Array(list) => list.iter().for_each(|x| visit_stamps(x, f)),
        _ => {}
    }
}

/// Door B, rule 5: a word that this build does not know reads as `Unknown`. This holds in every build.
#[test]
fn a_word_that_the_build_does_not_know_reads_as_unknown() {
    let message = serde_json::json!({
        "jsonrpc": "2.0", "id": 3,
        "result": { "items": [
            { "item": "a_future_item", "state": "maybe", "reason": null, "missing": null },
            { "item": "tray", "state": "yes", "reason": null, "missing": null } ] } });
    let got: Response<CapabilitiesResult> = serde_json::from_value(message).expect("an unknown word must be read");
    assert_eq!(got.result.items[0].item, CapabilityItem::Unknown);
    assert_eq!(got.result.items[0].state, CapabilityState::Unknown);
    assert_eq!(got.result.items[1].item, CapabilityItem::Tray);
    // It is written back as a word that every build reads as unknown.
    let back = serde_json::to_value(&got).unwrap();
    assert_eq!(back["result"]["items"][0]["item"], "unknown");

    let error = serde_json::json!({
        "jsonrpc": "2.0", "id": 4,
        "error": { "code": -32100, "name": "a_future_error", "message": "Something new." } });
    let got: ErrorResponse = serde_json::from_value(error).expect("an unknown error name must be read");
    assert_eq!(got.error.name, ErrorCode::Unknown);
    assert!(got.error.is_consistent());
    assert_eq!(got.error.code, -32100, "the number that came on the wire stays");
}

/// Door B, rule 4, the normal build: a field that this build does not know is ignored.
#[cfg(not(feature = "strict"))]
#[test]
fn a_face_ignores_a_field_it_does_not_know() {
    let message = serde_json::json!({
        "jsonrpc": "2.0", "id": 3, "from_release_n_plus_1": true,
        "result": { "new_field": 1, "items": [
            { "item": "tray", "state": "yes", "reason": null, "missing": null, "added_later": "x" } ] } });
    let got: Response<CapabilitiesResult> = serde_json::from_value(message).expect("an unknown field must be ignored");
    assert_eq!(got.result.items.len(), 1);
    assert_eq!(got.result.items[0].item, CapabilityItem::Tray);
    // The spec examples read the same way when a field is added to each of them.
    let parsed = parse_spec(&read_spec());
    for ex in &parsed.examples {
        let mut json = ex.json.clone();
        json.as_object_mut().unwrap().insert("added_in_release_n_plus_1".to_string(), Value::Bool(true));
        if let Some(params) = json.get_mut("params").and_then(Value::as_object_mut) {
            params.insert("added_in_release_n_plus_1".to_string(), Value::Bool(true));
        }
        if let Some(result) = json.get_mut("result").and_then(Value::as_object_mut) {
            result.insert("added_in_release_n_plus_1".to_string(), Value::Bool(true));
        }
        let back = check_example(&ex.name, ex.kind, &json).unwrap_or_else(|e| panic!("line {}: {} {e}", ex.line, ex.name));
        assert_eq!(back, ex.json, "line {}: {}: the added field must be dropped and nothing else may change", ex.line, ex.name);
    }
}

/// The test build with the feature `strict` (the test script runs the crate with it): unknown fields are refused.
#[cfg(feature = "strict")]
#[test]
fn strict_mode_refuses_a_field_it_does_not_know() {
    let message = serde_json::json!({
        "jsonrpc": "2.0", "id": 3,
        "result": { "items": [ { "item": "tray", "state": "yes", "reason": null, "missing": null } ], "new_field": 1 } });
    let got = serde_json::from_value::<Response<CapabilitiesResult>>(message);
    assert!(got.is_err(), "strict mode must refuse an unknown field");
}
