//!, the local web address of developer mode (`spec/door.md` E.9): every check of the bridge, and the intent check (a script
//! in another language reads today's total with a key and cannot set a goal). The tests speak plain HTTP over a socket.

mod common;

use common::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind");
    l.local_addr().expect("addr").port()
}

struct Reply {
    status: u16,
    headers: String,
    body: String,
}

/// One request, with the headers as given (the test names `Host` itself).
fn http(port: u16, method: &str, path: &str, headers: &[(&str, String)], body: &str) -> Reply {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(20))).expect("timeout");
    let mut req = format!("{method} {path} HTTP/1.1\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()));
    s.write_all(req.as_bytes()).expect("write");
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Reply { status, headers: head.to_string(), body: body.to_string() }
}

struct Setup {
    rig: Rig,
    port: u16,
    key: String,
    key_id: String,
}

impl Setup {
    fn call(&self, headers: &[(&str, String)], body: Value) -> Reply {
        http(self.port, "POST", "/", headers, &body.to_string())
    }

    /// The headers of a good request.
    fn good(&self) -> Vec<(&'static str, String)> {
        vec![("Host", format!("127.0.0.1:{}", self.port)), ("Authorization", format!("Bearer {}", self.key)), ("Content-Type", "application/json".to_string())]
    }
}

fn with_bridge(name: &str) -> Setup {
    let rig = Rig::start(name);
    let svc = rig.svc();
    let mut tray = rig.local();
    tray.hello(svc, "tray");
    let made = tray.call(svc, "keys.create", json!({ "label": "script" }));
    let key = result_of(&made)["key"].as_str().expect("key").to_string();
    let key_id = result_of(&made)["id"].as_str().expect("id").to_string();
    let port = free_port();
    let r = tray.call(svc, "developer.set", json!({ "on": true, "bridge": true, "port": port }));
    assert_eq!(result_of(&r)["address"], json!(format!("127.0.0.1:{port}")), "{r}");
    tray.close();
    Setup { rig, port, key, key_id }
}

fn read_call() -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "usage.today", "params": {} })
}

#[test]
fn a_read_with_a_key_works_and_no_cors_header_is_sent() {
    let s = with_bridge("web-read");
    let r = s.call(&s.good(), read_call());
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert!(v["result"]["screen_seconds"].is_number(), "{v}");
    assert_eq!(v["id"], 1);
    assert!(!r.headers.to_lowercase().contains("access-control"), "a CORS header was sent: {}", r.headers);
    // The three session calls that tell about the service, and a text id.
    for m in ["door.describe", "status.get", "capabilities.get", "rules.get"] {
        let r = s.call(&s.good(), json!({ "jsonrpc": "2.0", "id": "x", "method": m, "params": {} }));
        assert_eq!(r.status, 200, "{m}: {}", r.body);
        assert!(serde_json::from_str::<Value>(&r.body).expect("json").get("result").is_some(), "{m}: {}", r.body);
    }
    // The same address with an Origin of the same address is fine, and `localhost` is the same host.
    let mut h = s.good();
    h.push(("Origin", format!("http://127.0.0.1:{}", s.port)));
    assert_eq!(s.call(&h, read_call()).status, 200);
    let mut h = s.good();
    h[0] = ("Host", format!("localhost:{}", s.port));
    assert_eq!(s.call(&h, read_call()).status, 200);
    s.rig.stop();
}

#[test]
fn a_wrong_host_is_refused() {
    let s = with_bridge("web-host");
    for host in ["evil.example", &format!("evil.example:{}", s.port), &format!("127.0.0.1:{}", s.port + 1), "127.0.0.1", &format!("192.168.1.2:{}", s.port)] {
        let mut h = s.good();
        h[0] = ("Host", host.to_string());
        let r = s.call(&h, read_call());
        assert_eq!(r.status, 403, "Host {host}: {}", r.body);
        assert!(!r.body.contains("result"), "{}", r.body);
    }
    s.rig.stop();
}

#[test]
fn a_foreign_origin_is_refused() {
    let s = with_bridge("web-origin");
    for origin in ["http://evil.example", "https://127.0.0.1", &format!("http://127.0.0.1:{}", s.port + 1), "null"] {
        let mut h = s.good();
        h.push(("Origin", origin.to_string()));
        let r = s.call(&h, read_call());
        assert_eq!(r.status, 403, "Origin {origin}: {}", r.body);
    }
    s.rig.stop();
}

#[test]
fn no_key_a_wrong_key_and_a_revoked_key_are_refused() {
    let s = with_bridge("web-key");
    let host = ("Host", format!("127.0.0.1:{}", s.port));
    let none = s.call(&[host.clone()], read_call());
    assert_eq!(none.status, 401, "{}", none.body);
    let wrong = s.call(&[host.clone(), ("Authorization", "Bearer pulse_rk_wrong".to_string())], read_call());
    assert_eq!(wrong.status, 401);
    let basic = s.call(&[host.clone(), ("Authorization", format!("Basic {}", s.key))], read_call());
    assert_eq!(basic.status, 401);
    assert_eq!(s.call(&s.good(), read_call()).status, 200);
    // The person revokes the key: the very next request is refused.
    let mut tray = s.rig.local();
    tray.hello(s.rig.svc(), "tray");
    let r = tray.call(s.rig.svc(), "keys.revoke", json!({ "id": s.key_id }));
    assert!(r.get("result").is_some(), "{r}");
    assert_eq!(s.call(&s.good(), read_call()).status, 401);
    // A new key works at once.
    let made = tray.call(s.rig.svc(), "keys.create", json!({ "label": "again" }));
    let key2 = result_of(&made)["key"].as_str().expect("key").to_string();
    let r = s.call(&[host, ("Authorization", format!("Bearer {key2}"))], read_call());
    assert_eq!(r.status, 200, "{}", r.body);
    tray.close();
    s.rig.stop();
}

#[test]
fn a_call_that_is_not_a_read_is_refused() {
    let s = with_bridge("web-write");
    for (method, params) in [
        ("goal.set", json!({ "minutes": 120 })),
        ("limit.put", json!({ "app": "discord", "daily_minutes": 30, "enabled": true, "enforcement": "warn" })),
        ("settings.set", json!({ "language": "de" })),
        ("developer.set", json!({ "on": false })),
        ("keys.create", json!({ "label": "mine" })),
        ("keys.list", json!({})),
        ("keys.revoke", json!({ "id": s.key_id })),
        ("events.subscribe", json!({ "topics": ["usage.changed"] })),
        ("hello", json!({ "door_version": 1, "client": "screen", "client_version": "1" })),
        ("link.start", json!({ "kind": "self" })),
        ("service.stop", json!({})),
        ("no.such_call", json!({})),
    ] {
        let r = s.call(&s.good(), json!({ "jsonrpc": "2.0", "id": 3, "method": method, "params": params }));
        assert_eq!(r.status, 405, "{method}: {}", r.body);
        assert!(!r.body.contains("\"result\""), "{method}: {}", r.body);
    }
    // Other HTTP methods and other paths.
    assert_eq!(http(s.port, "GET", "/", &s.good(), "").status, 405);
    assert_eq!(http(s.port, "OPTIONS", "/", &s.good(), "").status, 405);
    assert_eq!(http(s.port, "POST", "/other", &s.good(), &read_call().to_string()).status, 404);
    // Not JSON-RPC.
    assert_eq!(s.call(&s.good(), json!([1, 2])).status, 400);
    assert_eq!(http(s.port, "POST", "/", &s.good(), "not json").status, 400);
    assert_eq!(s.call(&s.good(), json!({ "jsonrpc": "2.0", "method": "usage.today" })).status, 400);
    // The goal did not change.
    let mut tray = s.rig.local();
    tray.hello(s.rig.svc(), "tray");
    let rules = tray.call(s.rig.svc(), "rules.get", json!({}));
    assert_ne!(result_of(&rules)["goal"]["minutes"], json!(120), "{rules}");
    tray.close();
    s.rig.stop();
}

#[test]
fn it_listens_on_the_loopback_address_only_and_closes_with_developer_mode() {
    let s = with_bridge("web-address");
    #[cfg(target_os = "linux")]
    {
        // The system test of the card: read the listening sockets of the system. The port may be on 127.0.0.1 only.
        let table = std::fs::read_to_string("/proc/net/tcp").expect("/proc/net/tcp");
        let want = format!(":{:04X}", s.port);
        let lines: Vec<&str> = table.lines().filter(|l| l.split_whitespace().nth(1).is_some_and(|a| a.ends_with(&want)) && l.split_whitespace().nth(3) == Some("0A")).collect();
        assert!(!lines.is_empty(), "no listening socket on port {}: {table}", s.port);
        for l in lines {
            assert!(l.split_whitespace().nth(1).is_some_and(|a| a.starts_with("0100007F")), "the web address listens on another address: {l}");
        }
        let v6 = std::fs::read_to_string("/proc/net/tcp6").unwrap_or_default();
        assert!(!v6.lines().any(|l| l.split_whitespace().nth(1).is_some_and(|a| a.ends_with(&want)) && l.split_whitespace().nth(3) == Some("0A")), "listening on IPv6");
    }
    let mut tray = s.rig.local();
    tray.hello(s.rig.svc(), "tray");
    let list = tray.call(s.rig.svc(), "keys.list", json!({}));
    assert_eq!(result_of(&list)["address"], json!(format!("127.0.0.1:{}", s.port)));
    // Developer mode off: the address closes, and a key does nothing.
    let r = tray.call(s.rig.svc(), "developer.set", json!({ "on": false }));
    assert!(result_of(&r).get("address").is_none(), "{r}");
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(("127.0.0.1", s.port)).is_ok() && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(TcpStream::connect(("127.0.0.1", s.port)).is_err(), "the address is still open after developer mode went off");
    // On again with the web address still switched on: it opens on the same port. A port in use is refused.
    let r = tray.call(s.rig.svc(), "developer.set", json!({ "on": true }));
    assert_eq!(result_of(&r)["address"], json!(format!("127.0.0.1:{}", s.port)), "{r}");
    assert_eq!(s.call(&s.good(), read_call()).status, 200);
    let busy = TcpListener::bind("127.0.0.1:0").expect("bind");
    let busy_port = busy.local_addr().expect("addr").port();
    let r = tray.call(s.rig.svc(), "developer.set", json!({ "on": true, "port": busy_port }));
    assert_eq!(error_name(&r), "bad_params", "{r}");
    assert_eq!(error_name(&tray.call(s.rig.svc(), "developer.set", json!({ "on": true, "port": 80 }))), "bad_params");
    tray.close();
    s.rig.stop();
}

#[test]
fn the_web_address_is_off_unless_the_person_switches_it_on() {
    let rig = Rig::start("web-off");
    let mut tray = rig.local();
    tray.hello(rig.svc(), "tray");
    let r = tray.call(rig.svc(), "developer.set", json!({ "on": true }));
    assert!(result_of(&r).get("address").is_none(), "developer mode alone opens no port: {r}");
    let r = tray.call(rig.svc(), "keys.list", json!({}));
    assert!(result_of(&r).get("address").is_none());
    // A tool, an AI and a dashboard cannot switch it on.
    for kind in ["tool", "mcp", "dashboard"] {
        let mut o = rig.local();
        o.hello(rig.svc(), kind);
        assert_eq!(error_name(&o.call(rig.svc(), "developer.set", json!({ "on": true, "bridge": true }))), "not_allowed", "{kind}");
        o.close();
    }
    tray.close();
    rig.stop();
}

/// The intent check of the card: a ten-line script in another language reads today's total through the bridge with a key, and fails
/// to set a goal.
#[test]
fn a_script_in_another_language_reads_and_cannot_write() {
    let python = ["python3", "python"].into_iter().find(|p| std::process::Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success()));
    let Some(python) = python else {
        panic!("python is not on this machine: the script of the intent check cannot run");
    };
    let s = with_bridge("web-script");
    let script = r#"
import http.client, json, os, sys
c = http.client.HTTPConnection("127.0.0.1", int(os.environ["PULSE_PORT"]))
h = {"Authorization": "Bearer " + os.environ["PULSE_KEY"], "Content-Type": "application/json"}
def call(method, params):
    c.request("POST", "/", json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}), h)
    r = c.getresponse(); return r.status, json.loads(r.read())
st, body = call("usage.today", {})
print("read", st, "screen_seconds" in body["result"])
st, body = call("goal.set", {"minutes": 99})
print("write", st)
"#;
    let out = std::process::Command::new(python)
        .arg("-I")
        .arg("-c")
        .arg(script)
        .env("PULSE_PORT", s.port.to_string())
        .env("PULSE_KEY", &s.key)
        .output()
        .expect("run the script");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "the script failed: {text} {}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("read 200 True"), "{text}");
    assert!(text.contains("write 405"), "{text}");
    s.rig.stop();
}
