#![cfg(feature = "linking")]
//! Pairing with a code (`spec/linking.md` 4.2): `link.start` and `link.accept` over the folder way, in two services in one process.
//! The right code links both PCs. A wrong code, a second try and a code that ended fail closed: nothing is written on either PC.

mod common;

use common::*;
use pulse_service::LocalConn;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

const ACCEPT_ID: i64 = 7;

fn client(rig: &Rig, kind: &str) -> Loc {
    let mut t = rig.local();
    t.hello(rig.svc(), kind);
    t
}

/// A PC with the folder way on in `folder`.
fn pc(name: &str, folder: &Path) -> Rig {
    let rig = Rig::start(name);
    let mut t = client(&rig, "screen");
    let r = t.call(rig.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": folder.to_string_lossy() }));
    assert_eq!(result_of(&r)["state"], "ok", "{r}");
    t.close();
    rig
}

fn members(rig: &Rig) -> Vec<Value> {
    let mut t = client(rig, "screen");
    let r = t.call(rig.svc(), "link.list", json!({}));
    t.close();
    result_of(&r)["members"].as_array().expect("members").clone()
}

fn own_member(rig: &Rig) -> String {
    let mut t = client(rig, "screen");
    let r = t.call(rig.svc(), "link.list", json!({}));
    t.close();
    result_of(&r)["own_member"].as_str().expect("own member").to_string()
}

/// `link.accept` holds its answer, so the test sends it on a connection of its own and reads the answer later.
fn accept(rig: &Rig, code: &str) -> LocalConn {
    let c = rig.svc().attach_local(rig.me());
    c.send(&json!({ "jsonrpc": "2.0", "id": 1, "method": "hello", "params": { "door_version": 1, "client": "screen", "client_version": "3.0.0" } }).to_string());
    rig.svc().sync();
    c.drain();
    c.send(&json!({ "jsonrpc": "2.0", "id": ACCEPT_ID, "method": "link.accept", "params": { "code": code, "kind": "self" } }).to_string());
    rig.svc().sync();
    c
}

/// Let the services look at the folder as the timer does, until the held answer comes. Returns it and the time.
fn wait_answer(c: &LocalConn, rigs: &[&Rig], from_ms: i64) -> (Value, i64) {
    let mut at = from_ms;
    for _ in 0..30 {
        at += 6_000;
        for r in rigs {
            r.set_utc(at);
        }
        while let Some(v) = c.recv(Duration::from_millis(20)) {
            if v["id"] == json!(ACCEPT_ID) {
                return (v, at);
            }
        }
    }
    panic!("link.accept never answered");
}

fn steps(rigs: &[&Rig], from_ms: i64, n: i64) -> i64 {
    let mut at = from_ms;
    for _ in 0..n {
        at += 6_000;
        for r in rigs {
            r.set_utc(at);
        }
    }
    at
}

fn files_of(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).expect("read the folder").flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

fn meeting_files(dir: &Path) -> Vec<PathBuf> {
    files_of(dir).into_iter().filter(|p| p.extension().is_some_and(|e| e == "plm")).collect()
}

fn start(rig: &Rig) -> String {
    let mut t = client(rig, "screen");
    let r = t.call(rig.svc(), "link.start", json!({ "kind": "self" }));
    t.close();
    assert!(r.get("result").is_some(), "{r}");
    assert_eq!(result_of(&r)["ways"], json!(["folder"]));
    result_of(&r)["code"].as_str().expect("code").to_string()
}

/// The code of the same letters with one letter changed (still a good code).
fn wrong(code: &str) -> String {
    let mut c: Vec<char> = code.chars().collect();
    let last = c.len() - 1;
    c[last] = if c[last] == 'A' { 'C' } else { 'A' };
    c.into_iter().collect()
}

#[test]
fn the_right_code_links_two_pcs() {
    let folder = test_dir("pair-ok-folder");
    let (a, b) = (pc("pair-ok-a", &folder), pc("pair-ok-b", &folder));
    let code = start(&a);
    assert_eq!(code.len(), 9);
    assert_eq!(&code[4..5], "-");
    assert!(members(&a).is_empty() && members(&b).is_empty(), "nothing is linked before the code is typed");
    // The person types it in small letters and with no dash.
    let typed = code.replace('-', "").to_lowercase();
    let c = accept(&b, &typed);
    let (answer, at) = wait_answer(&c, &[&a, &b], T0_UTC);
    let member = result_of(&answer);
    assert_eq!(member["kind"], "self", "{answer}");
    assert_eq!(member["state"], "active");
    assert_eq!(member["member"], own_member(&a), "B names A by A's own member id");
    let ma = members(&a);
    let mb = members(&b);
    assert_eq!((ma.len(), mb.len()), (1, 1), "both PCs hold the other");
    assert_eq!(ma[0]["member"], own_member(&b));
    assert_eq!(mb[0]["member"], own_member(&a));
    // The meeting is deleted; no file holds the code.
    steps(&[&a, &b], at, 14);
    assert!(meeting_files(&folder).is_empty(), "meeting files are left: {:?}", meeting_files(&folder));
    let letters = code.replace('-', "");
    for f in files_of(&folder) {
        let bytes = std::fs::read(&f).expect("read");
        assert!(!bytes.windows(8).any(|w| w == letters.as_bytes()), "the code is in {}", f.display());
    }
    // A second try with the code that worked: no PC shows it, so it fails at once and changes nothing.
    let third = pc("pair-ok-c", &folder);
    let mut t = client(&third, "screen");
    let r = t.call(third.svc(), "link.accept", json!({ "code": code, "kind": "self" }));
    assert_eq!(error_name(&r), "code_expired", "{r}");
    assert!(members(&third).is_empty());
    assert_eq!(members(&a).len(), 1);
    t.close();
    third.stop();
    a.stop();
    b.stop();
}

#[test]
fn a_wrong_code_fails_closed_and_kills_the_code() {
    let folder = test_dir("pair-wrong-folder");
    let (a, b) = (pc("pair-wrong-a", &folder), pc("pair-wrong-b", &folder));
    let code = start(&a);
    let c = accept(&b, &wrong(&code));
    let (answer, at) = wait_answer(&c, &[&a, &b], T0_UTC);
    assert_eq!(error_name(&answer), "code_wrong", "{answer}");
    assert!(members(&a).is_empty(), "A wrote nothing");
    assert!(members(&b).is_empty(), "B wrote nothing");
    // The one try is used: the right code does not work any more.
    let c = accept(&b, &code);
    let (answer, at) = if let Some(v) = c.recv(Duration::from_millis(50)) { (v, at) } else { wait_answer(&c, &[&a, &b], at) };
    assert!(answer.get("error").is_some(), "the right code worked after a wrong try: {answer}");
    assert!(["code_expired", "code_wrong", "no_way"].contains(&error_name(&answer)), "{answer}");
    steps(&[&a, &b], at, 14);
    assert!(members(&a).is_empty() && members(&b).is_empty(), "nothing was written after the second try");
    // A shows a new code and that one works.
    let code2 = start(&a);
    assert_ne!(code, code2);
    let c = accept(&b, &code2);
    let (answer, _) = wait_answer(&c, &[&a, &b], at + 100_000);
    assert!(answer.get("result").is_some(), "{answer}");
    a.stop();
    b.stop();
}

#[test]
fn a_code_that_ended_is_dead() {
    let folder = test_dir("pair-ended-folder");
    let (a, b) = (pc("pair-ended-a", &folder), pc("pair-ended-b", &folder));
    let code = start(&a);
    // 11 minutes later A has ended the code and deleted the meeting.
    let at = steps(&[&a], T0_UTC, 110);
    assert!(meeting_files(&folder).is_empty(), "the meeting is still in the folder: {:?}", meeting_files(&folder));
    b.set_utc(at);
    let mut t = client(&b, "screen");
    let r = t.call(b.svc(), "link.accept", json!({ "code": code, "kind": "self" }));
    assert_eq!(error_name(&r), "code_expired", "{r}");
    t.close();
    assert!(members(&a).is_empty() && members(&b).is_empty());
    a.stop();
    b.stop();
}

#[test]
fn nobody_answers_in_30_seconds() {
    let folder = test_dir("pair-silent-folder");
    let (a, b) = (pc("pair-silent-a", &folder), pc("pair-silent-b", &folder));
    let code = start(&a);
    let c = accept(&b, &code);
    // Only B looks at the folder: A never opens the first blob.
    let (answer, _) = wait_answer(&c, &[&b], T0_UTC);
    assert_eq!(error_name(&answer), "no_way", "{answer}");
    assert!(members(&a).is_empty() && members(&b).is_empty());
    a.stop();
    b.stop();
}

#[test]
fn only_a_person_on_the_screen_or_the_command_pairs() {
    let folder = test_dir("pair-callers-folder");
    let a = pc("pair-callers-a", &folder);
    for kind in ["tray", "mcp", "tool", "dashboard"] {
        let mut o = client(&a, kind);
        assert_eq!(error_name(&o.call(a.svc(), "link.start", json!({ "kind": "self" }))), "not_allowed", "{kind}");
        assert_eq!(error_name(&o.call(a.svc(), "link.accept", json!({ "code": "KQTM-RXCF", "kind": "self" }))), "not_allowed", "{kind}");
        o.close();
    }
    let mut t = client(&a, "screen");
    // A family link waits for family mode. A code that cannot be one is wrong before anything is sent.
    assert_eq!(error_name(&t.call(a.svc(), "link.start", json!({ "kind": "child" }))), "not_available");
    assert_eq!(error_name(&t.call(a.svc(), "link.accept", json!({ "code": "KQTM-RXCF", "kind": "parent" }))), "not_available");
    assert_eq!(error_name(&t.call(a.svc(), "link.accept", json!({ "code": "KQTM-RXC", "kind": "self" }))), "code_wrong");
    assert_eq!(error_name(&t.call(a.svc(), "link.accept", json!({ "code": "KQTM-RXC1", "kind": "self" }))), "code_wrong");
    // No meeting in the folder.
    assert_eq!(error_name(&t.call(a.svc(), "link.accept", json!({ "code": "KQTM-RXCF", "kind": "self" }))), "code_expired");
    // The home network way and a typed address are not built.
    assert_eq!(error_name(&t.call(a.svc(), "link.start", json!({ "kind": "self", "ways": ["home_network"] }))), "no_way");
    assert_eq!(error_name(&t.call(a.svc(), "link.accept", json!({ "code": "KQTM-RXCF", "kind": "self", "address": "192.168.0.2" }))), "no_way");
    t.close();
    a.stop();
    // A PC with no way on cannot show a code.
    let none = Rig::start("pair-callers-none");
    let mut t = client(&none, "screen");
    assert_eq!(error_name(&t.call(none.svc(), "link.start", json!({ "kind": "self" }))), "no_way");
    assert_eq!(error_name(&t.call(none.svc(), "link.accept", json!({ "code": "KQTM-RXCF", "kind": "self" }))), "no_way");
    t.close();
    none.stop();
}
