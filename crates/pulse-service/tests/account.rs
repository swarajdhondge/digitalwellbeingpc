#![cfg(feature = "accounts")]
//! against a fake sync server on loopback (the real server is tried in `tests/server_account.rs`, in the
//! test server). What is proved here:
//! - with no account no call leaves the PC (a listener counts the connections),
//! - the three door calls, who may make them, and that no answer and no log holds the token,
//! - the sign-in flow (code, page, poll, token kept in the data file), a refused sign-in, a sign-out, a dead token,
//! - a restart keeps the account, and a build with no server address offers nothing.

mod common;

use common::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TOKEN: &str = "TOKEN-123-NEVER-SHOWN";

fn screen(rig: &Rig) -> Loc {
    let mut t = rig.local();
    t.hello(rig.svc(), "screen");
    t
}

/// A fake server: `routes(method, path)` gives the status and the body. It counts the connections it was asked for.
struct Fake {
    base: String,
    seen: Arc<Mutex<Vec<String>>>,
    conns: Arc<AtomicUsize>,
}

fn fake(routes: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static) -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", l.local_addr().expect("addr"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let conns = Arc::new(AtomicUsize::new(0));
    let (s2, c2) = (seen.clone(), conns.clone());
    let routes = Arc::new(routes);
    std::thread::spawn(move || {
        for st in l.incoming() {
            let Ok(mut st) = st else { break };
            c2.fetch_add(1, Ordering::SeqCst);
            let (routes, seen) = (routes.clone(), s2.clone());
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 16 * 1024];
                let mut n = 0;
                loop {
                    let k = st.read(&mut buf[n..]).unwrap_or(0);
                    if k == 0 {
                        break;
                    }
                    n += k;
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    if let Some(h) = text.find("\r\n\r\n") {
                        let len = text[..h].to_ascii_lowercase().split("content-length:").nth(1).and_then(|v| v.split("\r\n").next()).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        if n >= h + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let mut parts = text.lines().next().unwrap_or("").split(' ');
                let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
                let auth = text.to_ascii_lowercase().contains(&format!("authorization: bearer {}", TOKEN.to_ascii_lowercase()));
                seen.lock().unwrap().push(format!("{method} {path}{}", if auth { " (token)" } else { "" }));
                let (status, body) = routes(&method, &path);
                let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n", body.len());
                let _ = st.write_all(head.as_bytes());
                let _ = st.write_all(body.as_bytes());
            });
        }
    });
    Fake { base, seen, conns }
}

fn status(t: &mut Loc, rig: &Rig) -> Value {
    result_of(&t.call(rig.svc(), "account.status", json!({}))).clone()
}

fn wait_status(rig: &Rig, what: &str, f: impl Fn(&Value) -> bool) -> Value {
    let mut t = screen(rig);
    let mut at = rig.utc();
    for _ in 0..80 {
        let st = status(&mut t, rig);
        if f(&st) {
            t.close();
            return st;
        }
        std::thread::sleep(Duration::from_millis(150));
        at += 6_000;
        rig.set_utc(at);
    }
    panic!("waited 12 s for: {what}; the last status was {}", status(&mut t, rig));
}

const START: &str = r#"{"user_code":"ABCD-EFGH","poll_code":"p0","page":"https://account.example/account/add-pc?code=ABCD-EFGH","expires_in_s":600,"poll_every_s":5}"#;
const NOPE: &str = r#"{"error":{"code":"not_found","message":"x"}}"#;

fn contains_token(dir: &std::path::Path) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "log" || x == "txt") || p.to_string_lossy().contains("logs") {
                if std::fs::read(&p).is_ok_and(|b| b.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes())) {
                    return true;
                }
            }
        }
    }
    false
}

#[test]
fn with_no_account_no_call_leaves_the_pc() {
    let f = fake(|_, _| (404, NOPE.to_string()));
    let rig = Rig::start_with("acct-none", |c| c.sync_server = Some((f.base.clone(), true)));
    let mut t = screen(&rig);
    let st = status(&mut t, &rig);
    assert_eq!((st["available"].as_bool(), st["state"].as_str(), st["sync"].as_str()), (Some(true), Some("signed_out"), Some("off")));
    assert!(st["sign_in"].is_null() && st["plan"].is_null() && st["pcs"].is_null() && st["ended"].is_null());
    // Linking over a folder runs next to it, and a sign-out with nobody signed in changes nothing.
    let shared = test_dir("acct-none-folder");
    let r = t.call(rig.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": shared.to_string_lossy() }));
    assert_eq!(result_of(&r)["state"], "ok");
    let out = t.call(rig.svc(), "account.sign_out", json!({}));
    assert_eq!(result_of(&out)["state"], "signed_out");
    let mut at = rig.utc();
    for _ in 0..40 {
        at += 6_000;
        rig.set_utc(at);
        let _ = status(&mut t, &rig);
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(f.conns.load(Ordering::SeqCst), 0, "a PC with no account made a connection to the server");
    t.close();
    rig.stop();
    // The same after a restart of the service.
    let dir = {
        let r2 = Rig::start_with("acct-none-2", |c| c.sync_server = Some((f.base.clone(), true)));
        let mut t2 = screen(&r2);
        let _ = status(&mut t2, &r2);
        t2.close();
        let d = r2.dir.clone();
        r2.stop();
        d
    };
    let _ = dir;
    assert_eq!(f.conns.load(Ordering::SeqCst), 0);
}

#[test]
fn a_build_with_no_server_address_offers_nothing() {
    let rig = Rig::start_with("acct-noserver", |c| c.sync_server = None);
    let mut t = screen(&rig);
    let st = status(&mut t, &rig);
    assert_eq!((st["available"].as_bool(), st["state"].as_str()), (Some(false), Some("signed_out")));
    let r = t.call(rig.svc(), "account.sign_in", json!({}));
    assert_eq!(error_name(&r), "not_available", "{r}");
    t.close();
    rig.stop();
}

#[test]
fn only_a_person_signs_in_and_out() {
    let rig = Rig::start_with("acct-who", |c| c.sync_server = None);
    let svc = rig.svc();
    for kind in ["mcp", "dashboard", "tool", "tray"] {
        let mut c = rig.local();
        c.hello(svc, kind);
        for call in ["account.sign_in", "account.sign_out"] {
            assert_eq!(error_name(&c.call(svc, call, json!({}))), "not_allowed", "{kind} {call}");
        }
        // The state is a read: an AI may read it. A dashboard may not (it can show the sign-in code).
        if kind == "dashboard" {
            assert_eq!(error_name(&c.call(svc, "account.status", json!({}))), "not_allowed", "{kind} status");
        } else if kind != "tray" {
            assert!(c.call(svc, "account.status", json!({})).get("result").is_some(), "{kind} status");
        }
    }
    let mut s = screen(&rig);
    assert_eq!(error_name(&s.call(svc, "account.sign_in", json!({ "label": "" }))), "bad_params");
    assert_eq!(error_name(&s.call(svc, "account.sign_in", json!({ "label": "x".repeat(41) }))), "bad_params");
    rig.stop();
}

#[test]
fn a_person_signs_in_keeps_the_account_across_a_restart_and_signs_out() {
    let polls = Arc::new(AtomicUsize::new(0));
    let p2 = polls.clone();
    let f = fake(move |m, path| match (m, path) {
        ("POST", "/v1/pc/start") => (200, START.to_string()),
        ("POST", "/v1/pc/poll") => {
            if p2.fetch_add(1, Ordering::SeqCst) < 1 {
                (200, r#"{"state":"waiting"}"#.to_string())
            } else {
                (200, format!(r#"{{"state":"added","device_id":"d1","device_token":"{TOKEN}","account_plan":"active"}}"#))
            }
        }
        ("GET", p) if p.starts_with("/v1/me") => (200, r#"{"device_id":"d1","plan":{"state":"active","until_s":1900000000},"devices":[{"device_id":"d1","this":true,"label":"PC 1","os":"linux"},{"device_id":"d2","label":"PC 2","os":"windows"}]}"#.to_string()),
        ("GET", p) if p.starts_with("/v1/inbox") => (200, r#"{"messages":[],"next_cursor":"0","more":false}"#.to_string()),
        ("POST", "/v1/me/sign-out") => (200, r#"{"ok":true}"#.to_string()),
        _ => (404, NOPE.to_string()),
    });
    let rig = Rig::start_with("acct-flow", |c| c.sync_server = Some((f.base.clone(), true)));
    let mut t = screen(&rig);
    let r = t.call(rig.svc(), "account.sign_in", json!({ "label": "PC 1" }));
    assert_eq!(result_of(&r)["state"], "signing_in", "{r}");
    // The code and the page come from the server answer. The page is shown as the server gave it.
    let st = wait_status(&rig, "the code", |s| s["sign_in"].is_object());
    assert_eq!((st["sign_in"]["user_code"].as_str(), st["state"].as_str()), (Some("ABCD-EFGH"), Some("signing_in")));
    assert!(st["sign_in"]["page"].as_str().is_some_and(|p| p.starts_with("https://account.example/")));
    let again = t.call(rig.svc(), "account.sign_in", json!({}));
    assert_eq!(result_of(&again)["state"], "signing_in", "a second sign-in replaces the first");
    // The person adds the PC on the website: the next poll gets the token, the service keeps it and the sync starts.
    let st = wait_status(&rig, "signed in", |s| s["state"] == "signed_in");
    assert_eq!(st["plan"]["state"], "active");
    let st = wait_status(&rig, "the plan and the PCs of the server", |s| s["pcs"] == 1 && s["sync"] == "ok");
    assert_eq!(st["plan"]["until"]["utc_ms"], 1_900_000_000_000i64);
    // No answer of the door holds the token, and nothing in the data folder's logs.
    for call in ["account.status", "link.list", "status.get"] {
        let r = t.call(rig.svc(), call, json!({}));
        assert!(!r.to_string().contains(TOKEN), "{call} shows the token");
    }
    assert!(f.seen.lock().unwrap().iter().any(|l| l.starts_with("GET /v1/inbox") && l.ends_with("(token)")), "the sync calls carry the token");
    // A restart keeps the account: it is in the data file.
    t.close();
    let dir = rig.dir.clone();
    rig.stop();
    let rig = Rig::start_in(&dir, T0_UTC, |c| c.sync_server = Some((f.base.clone(), true)));
    let st = wait_status(&rig, "signed in after a restart", |s| s["state"] == "signed_in");
    assert_eq!(st["plan"]["state"], "active");
    // Signing out deletes the token here at once, tells the server, and keeps the data.
    let mut t = screen(&rig);
    let out = t.call(rig.svc(), "account.sign_out", json!({}));
    assert_eq!((result_of(&out)["state"].as_str(), result_of(&out)["sync"].as_str()), (Some("signed_out"), Some("off")));
    for _ in 0..50 {
        if f.seen.lock().unwrap().iter().any(|l| l.starts_with("POST /v1/me/sign-out") && l.ends_with("(token)")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(f.seen.lock().unwrap().iter().any(|l| l.starts_with("POST /v1/me/sign-out") && l.ends_with("(token)")), "the server was told");
    t.close();
    let dir = rig.dir.clone();
    assert!(!contains_token(&dir), "the token is in a log or text file of the data folder");
    rig.stop();
    let rig = Rig::start_in(&dir, T0_UTC, |c| c.sync_server = Some((f.base.clone(), true)));
    let mut t = screen(&rig);
    assert_eq!(status(&mut t, &rig)["state"], "signed_out", "signed out stays signed out after a restart");
    t.close();
    rig.stop();
}

#[test]
fn a_refused_sign_in_and_a_dead_token_end_with_a_reason_and_keep_the_data() {
    // A sign-in that the person refuses on the website.
    let f = fake(|m, path| match (m, path) {
        ("POST", "/v1/pc/start") => (200, START.to_string()),
        ("POST", "/v1/pc/poll") => (200, r#"{"state":"refused"}"#.to_string()),
        _ => (404, NOPE.to_string()),
    });
    let rig = Rig::start_with("acct-refused", |c| c.sync_server = Some((f.base.clone(), true)));
    let mut t = screen(&rig);
    t.call(rig.svc(), "account.sign_in", json!({}));
    let st = wait_status(&rig, "refused", |s| s["ended"] == "refused");
    assert_eq!(st["state"], "signed_out");
    t.close();
    rig.stop();
    // A token that the server no longer knows: the PC is signed out here, and says why.
    let gone = Arc::new(AtomicUsize::new(0));
    let g2 = gone.clone();
    let f = fake(move |m, path| match (m, path) {
        ("POST", "/v1/pc/start") => (200, START.to_string()),
        ("POST", "/v1/pc/poll") => (200, format!(r#"{{"state":"added","device_id":"d1","device_token":"{TOKEN}","account_plan":"active"}}"#)),
        ("GET", p) if p.starts_with("/v1/me") || p.starts_with("/v1/inbox") => {
            if g2.load(Ordering::SeqCst) == 1 {
                (401, r#"{"error":{"code":"device_removed","message":"x"}}"#.to_string())
            } else {
                (200, r#"{"device_id":"d1","plan":{"state":"active"},"devices":[{"device_id":"d1","this":true}],"messages":[],"next_cursor":"0","more":false}"#.to_string())
            }
        }
        _ => (404, NOPE.to_string()),
    });
    let rig = Rig::start_with("acct-dead", |c| c.sync_server = Some((f.base.clone(), true)));
    let mut t = screen(&rig);
    let shared = test_dir("acct-dead-folder");
    t.call(rig.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": shared.to_string_lossy() }));
    t.call(rig.svc(), "account.sign_in", json!({}));
    wait_status(&rig, "signed in", |s| s["state"] == "signed_in");
    gone.store(1, Ordering::SeqCst);
    let st = wait_status(&rig, "signed out by the server", |s| s["state"] == "signed_out");
    assert_eq!(st["ended"], "removed", "{st}");
    // The folder way is still on: removal on the server never unlinks (spec/sync-server.md L8).
    let l = result_of(&t.call(rig.svc(), "link.list", json!({}))).clone();
    assert_eq!(l["ways"][0], json!({ "way": "folder", "on": true, "state": "ok" }));
    t.close();
    rig.stop();
}
