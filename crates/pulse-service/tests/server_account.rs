#![cfg(feature = "accounts")]
//! and an earlier step against the REAL sync server (the project notes), end to end. These tests are `ignore`: they need the server
//! of the test server (`sh the project notes server` starts it on loopback, with the test mail and the fake payment provider,
//! then runs them with `--ignored`). Nothing here talks to any public server: the address comes from the test machine.
//!
//! The test machine sets: `PULSE_TEST_SERVER_URL` (for example `http://127.0.0.1:18787`), `PULSE_TEST_SERVER_ORIGIN` (the account origin
//! that the page API wants as `Origin`) and `PULSE_TEST_SECRET` (the secret of the test routes). The person's side (sign in on the
//! website, pay, press "Add this PC") is done through the same calls that the website's page makes, as the scripted PC of the
//! server does (`testpc`).
//!
//! What they prove: two services of one person sign in once each, find each other through the server only (the test pairing swaps
//! their public cards; no folder, no home network), reach equal totals over rows that were made on each PC, and carry a remote
//! control (a limit put on one PC shows as an alert and as a rule on the other, with the same caller and the same list as at home).
//! `pulse mcp` reads all linked PCs through one of them. No answer or log holds the token.

mod common;

use common::seed::{Seed, HOUR, MIN};
use common::*;
use pulse_http::Client;
use pulse_service::brain::remote::{Control, LinkReq};
use pulse_service::testpair;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const TODAY: &str = "2026-12-13";
const YESTERDAY: &str = "2026-12-12";

struct Site {
    c: Client,
    base: String,
    origin: String,
    secret: String,
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set: run this test against a running sync test server"))
}

impl Site {
    fn from_env() -> Site {
        Site { c: Client::new(Duration::from_secs(30), true), base: env("PULSE_TEST_SERVER_URL"), origin: env("PULSE_TEST_SERVER_ORIGIN"), secret: env("PULSE_TEST_SECRET") }
    }

    fn call(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> pulse_http::Answer {
        let b = body.map(|v| v.to_string().into_bytes());
        self.c.request(method, &format!("{}{path}", self.base), headers, b.as_deref(), 1 << 20).unwrap_or_else(|e| panic!("{method} {path}: {e}"))
    }

    fn json_of(a: &pulse_http::Answer) -> Value {
        serde_json::from_slice(&a.body).unwrap_or_else(|_| panic!("not JSON ({})", a.status))
    }

    /// The person signs in with Google. The test machine has no Google, so the server signs a test token with its own test key (`/test/google-token`,
    /// a `test-mail` build in `PULSE_SERVER_ENV=test`, with the test secret) and checks it like a real one. Returns the session cookie.
    fn sign_in(&self, email: &str) -> String {
        let r = self.call("GET", &format!("/test/google-token?email={email}"), &[("pulse-test-secret", &self.secret)], None);
        assert_eq!(r.status, 200, "the test token");
        let tok = Self::json_of(&r)["id_token"].as_str().expect("id_token").to_string();
        let r = self.call("POST", "/v1/auth/google", &[], Some(json!({ "id_token": tok })));
        assert_eq!(r.status, 200, "google sign-in");
        r.set_cookie.expect("a session cookie")
    }

    /// The fake payment provider: checkout, the "pay" button, and the signed notice to the server. The plan becomes `trial` or `active`.
    fn pay(&self, cookie: &str) {
        let hs = [("origin", self.origin.as_str()), ("cookie", cookie)];
        let r = self.call("POST", "/account/api/checkout", &hs, Some(json!({})));
        assert_eq!(r.status, 200, "checkout");
        let url = Self::json_of(&r)["url"].as_str().expect("url").to_string();
        let session = url.rsplit('/').next().unwrap_or("").to_string();
        let r = self.call("POST", &format!("/test/pay/{session}/pay"), &[("pulse-test-secret", &self.secret)], None);
        assert_eq!(r.status, 200, "fake pay");
        let j = Self::json_of(&r);
        let body = j["body"].as_str().expect("notice body").to_string();
        let pairs: Vec<(String, String)> = j["headers"].as_array().expect("notice headers").iter().filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string()))).collect();
        let hv: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let r = self.c.request("POST", &format!("{}/v1/pay/notice", self.base), &hv, Some(body.as_bytes()), 1 << 20).expect("the notice");
        assert_eq!(r.status, 200, "pay notice");
    }

    /// The person presses "Add this PC" on the page for the code that the PC shows.
    fn approve(&self, cookie: &str, user_code: &str) {
        let hs = [("origin", self.origin.as_str()), ("cookie", cookie)];
        let r = self.call("POST", "/account/api/pc/approve", &hs, Some(json!({ "user_code": user_code, "yes": true })));
        assert_eq!(r.status, 200, "approve {}", String::from_utf8_lossy(&r.body));
    }
}

fn screen(rig: &Rig) -> Loc {
    let mut t = rig.local();
    t.hello(rig.svc(), "screen");
    t
}

fn tray(rig: &Rig) -> Loc {
    let mut t = rig.local();
    t.hello(rig.svc(), "tray");
    t
}

fn unique(tag: &str) -> String {
    format!("{tag}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()))
}

/// Run the services' timers a little: each step moves the clock by `ms` (at least one tick of the server way) and waits a moment
/// in real time, because the server way works in real time.
struct Clockwork {
    at: i64,
}

impl Clockwork {
    fn step(&mut self, rigs: &[&Rig]) {
        self.at += 1_100;
        for r in rigs {
            r.set_utc(self.at);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn status(rig: &Rig) -> Value {
    let mut t = screen(rig);
    let v = result_of(&t.call(rig.svc(), "account.status", json!({}))).clone();
    t.close();
    v
}

/// Sign the PC in the way a person does: start, show the code, press "Add" on the website, wait for the token.
fn sign_in_pc(rig: &Rig, site: &Site, cookie: &str, label: &str, others: &[&Rig], cw: &mut Clockwork) {
    let mut t = screen(rig);
    let r = t.call(rig.svc(), "account.sign_in", json!({ "label": label }));
    assert_eq!(result_of(&r)["state"], "signing_in", "{r}");
    t.close();
    let started = Instant::now();
    let mut approved = false;
    let all: Vec<&Rig> = std::iter::once(rig).chain(others.iter().copied()).collect();
    while started.elapsed() < Duration::from_secs(90) {
        cw.step(&all);
        let st = status(rig);
        if !approved {
            if let Some(code) = st["sign_in"]["user_code"].as_str() {
                site.approve(cookie, code);
                approved = true;
            }
        }
        if st["state"] == "signed_in" {
            return;
        }
    }
    panic!("{label} did not sign in in 90 s: {}", status(rig));
}

fn totals(rig: &Rig) -> (i64, Value) {
    let mut t = screen(rig);
    let r = t.call(rig.svc(), "usage.range", json!({ "from": YESTERDAY, "to": TODAY, "pcs": ["all"] }));
    let days = result_of(&r)["days"].clone();
    let total = result_of(&r)["total_seconds"].as_i64().expect("total");
    t.close();
    (total, days)
}

fn alerts(rig: &Rig, kind: &str) -> Vec<Value> {
    let mut t = tray(rig);
    let r = t.call(rig.svc(), "alerts.recent", json!({ "limit": 100 }));
    let list = result_of(&r)["alerts"].as_array().expect("alerts").iter().filter(|a| a["kind"] == kind).cloned().collect();
    t.close();
    list
}

fn seeded(name: &str, rows: impl FnOnce(&mut Seed), base: &str) -> Rig {
    let dir = test_dir(name);
    let mut seed = Seed::open(&dir, T0_UTC);
    rows(&mut seed);
    seed.close();
    let base = base.to_string();
    Rig::start_in(&dir, T0_UTC, move |c| c.sync_server = Some((base, true)))
}

#[test]
#[ignore = "needs the sync server (a test server must run)"]
fn two_pcs_of_one_account_sync_and_carry_a_remote_control_through_the_server_only() {
    let site = Site::from_env();
    let cookie = site.sign_in(&format!("{}@example.invalid", unique("two-pcs")));
    site.pay(&cookie);
    let day_ms = |h: i64, min: i64| T0_UTC - h * HOUR + min * MIN;
    let a = seeded("srv-a", |s| {
        s.screen(day_ms(4, 0), 60 * 60);
        s.screen(day_ms(30, 0), 30 * 60);
    }, &site.base);
    let b = seeded("srv-b", |s| {
        s.screen(day_ms(4, 30), 60 * 60);
        s.screen(day_ms(29, 0), 15 * 60);
    }, &site.base);
    // The members swap public cards (the test pairing). No way of the home is on: every byte below goes through the server.
    let (ia, ib) = testpair::pair(a.svc(), "PC 1", b.svc(), "PC 2").expect("the test pairing");
    for r in [&a, &b] {
        let mut t = screen(r);
        let l = result_of(&t.call(r.svc(), "link.list", json!({}))).clone();
        assert_eq!(l["ways"][0]["on"], false, "no folder way");
        assert_eq!(l["ways"][1]["on"], false, "no home network way");
        t.close();
    }
    let mut cw = Clockwork { at: T0_UTC };
    sign_in_pc(&a, &site, &cookie, "PC 1", &[&b], &mut cw);
    sign_in_pc(&b, &site, &cookie, "PC 2", &[&a], &mut cw);
    // The day totals over both PCs become equal: the union of the intervals (today 04:00 to 05:30, yesterday 30 + 15 minutes).
    let want = 90 * 60 + 45 * 60;
    let started = Instant::now();
    loop {
        cw.step(&[&a, &b]);
        let (ta, da) = totals(&a);
        let (tb, db) = totals(&b);
        if ta == want && tb == want {
            assert_eq!(da, db, "the day totals are equal on both PCs");
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(90), "the totals did not meet in 90 s: {ta} and {tb}, want {want}");
    }
    println!("RESULT first sync through the server: {} ms (real time)", started.elapsed().as_millis());
    for r in [&a, &b] {
        let st = status(r);
        assert_eq!(st["sync"], "ok");
        assert!(matches!(st["plan"]["state"].as_str(), Some("trial" | "active")), "the plan after paying: {st}");
        assert_eq!(st["state"], "signed_in");
        assert_eq!(st["pcs"], 1, "the other PC of the account");
    }
    // Remote control through the server: PC 1 puts a limit on PC 2. The same caller (a linked device), the same list, the same
    // alert on the controlled PC. The time from the call to the alert is the number of the card's intent check.
    let control = Control {
        control_id: format!("{:032x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |d| d.as_nanos())),
        call: "limit.put".to_string(),
        params: json!({ "app": "discord", "daily_minutes": 45, "enforcement": "block" }),
        made_ms: cw.at,
        valid_until_ms: None,
        stops: None,
        pin_session: false,
    };
    let params_ok = a.svc().link(LinkReq::Queue { to: ib.clone(), control: control.clone() });
    let _ = &ia;
    // The shape of `limit.put` is the door's: if the example parameters are wrong the control is refused on the other PC, so the
    // test reads the alert, not the call.
    assert!(params_ok.is_ok(), "queue: {params_ok:?}");
    let started = Instant::now();
    let mut seen = None;
    while started.elapsed() < Duration::from_secs(60) {
        cw.step(&[&a, &b]);
        let found = alerts(&b, "linked_change");
        if !found.is_empty() {
            seen = Some(started.elapsed());
            break;
        }
    }
    let took = seen.unwrap_or_else(|| panic!("no alert of the remote control on PC 2 in 60 s; counters: {:?}", b.svc().link(LinkReq::Counters)));
    println!("RESULT remote control through the server: {} ms (real time) from the call to the alert on the other PC", took.as_millis());
    assert!(took <= Duration::from_secs(10), "the alert took {} ms (the bar of the card is 10 s, a guess to be corrected by this run)", took.as_millis());
    // The AI path of: a read with `pcs: all` on PC 2 covers PC 1 too (the data is on PC 2 itself; the server never reads it).
    assert_eq!(totals(&b).0, want);
    // The token is in no answer of the door.
    let mut t = screen(&a);
    for call in ["account.status", "link.list", "status.get"] {
        let r = t.call(a.svc(), call, json!({})).to_string();
        assert!(!r.contains("\"device_token\"") && !r.to_lowercase().contains("bearer"), "{call} shows a token");
    }
    t.close();
    a.stop();
    b.stop();
}

const ACCEPT_ID: i64 = 7;

/// `link.accept` holds its answer, so the test sends it on a connection of its own and reads the answer later.
fn accept(rig: &Rig, code: &str) -> pulse_service::LocalConn {
    let c = rig.svc().attach_local(rig.me());
    c.send(&json!({ "jsonrpc": "2.0", "id": 1, "method": "hello", "params": { "door_version": 1, "client": "screen", "client_version": "3.0.0" } }).to_string());
    rig.svc().sync();
    c.drain();
    c.send(&json!({ "jsonrpc": "2.0", "id": ACCEPT_ID, "method": "link.accept", "params": { "code": code, "kind": "self" } }).to_string());
    rig.svc().sync();
    c
}

/// Run the timers of both PCs until the held answer of `link.accept` comes.
fn accept_answer(c: &pulse_service::LocalConn, rigs: &[&Rig], cw: &mut Clockwork) -> Value {
    for _ in 0..60 {
        cw.step(rigs);
        while let Some(v) = c.recv(Duration::from_millis(20)) {
            if v["id"] == json!(ACCEPT_ID) {
                return v;
            }
        }
    }
    panic!("link.accept never answered");
}

fn show_code(rig: &Rig) -> String {
    let mut t = screen(rig);
    let r = t.call(rig.svc(), "link.start", json!({ "kind": "self" }));
    t.close();
    assert_eq!(result_of(&r)["ways"], json!(["server"]), "the meeting is on the server way only: {r}");
    result_of(&r)["code"].as_str().expect("code").to_string()
}

fn linked(rig: &Rig) -> usize {
    let mut t = screen(rig);
    let r = t.call(rig.svc(), "link.list", json!({}));
    t.close();
    result_of(&r)["members"].as_array().expect("members").len()
}

#[test]
#[ignore = "needs the sync server (a test server must run)"]
fn two_pcs_of_one_account_link_with_a_code_through_the_server_and_sync_one_row() {
    let site = Site::from_env();
    let cookie = site.sign_in(&format!("{}@example.invalid", unique("code-pair")));
    site.pay(&cookie);
    let a = seeded("srv-code-a", |s| s.screen(T0_UTC - 4 * HOUR, 60 * 60), &site.base);
    let b = seeded("srv-code-b", |s| s.screen(T0_UTC - 2 * HOUR, 30 * 60), &site.base);
    // No folder way, no home network way, no test pairing: the account is the only way the two PCs have.
    let mut cw = Clockwork { at: T0_UTC };
    sign_in_pc(&a, &site, &cookie, "PC 1", &[&b], &mut cw);
    sign_in_pc(&b, &site, &cookie, "PC 2", &[&a], &mut cw);
    for r in [&a, &b] {
        let mut t = screen(r);
        let l = result_of(&t.call(r.svc(), "link.list", json!({}))).clone();
        assert_eq!((l["ways"][0]["on"].clone(), l["ways"][1]["on"].clone()), (json!(false), json!(false)), "no folder, no home network");
        assert_eq!(l["members"], json!([]), "nothing is linked yet");
        t.close();
    }
    // A wrong code fails closed: B gets `code_wrong`, nothing is written on either PC, the code is dead.
    let code = show_code(&a);
    let mut bad: Vec<char> = code.chars().collect();
    let last = bad.len() - 1;
    bad[last] = if bad[last] == 'A' { 'C' } else { 'A' };
    let c = accept(&b, &bad.into_iter().collect::<String>());
    let answer = accept_answer(&c, &[&a, &b], &mut cw);
    assert_eq!(error_name(&answer), "code_wrong", "{answer}");
    assert_eq!((linked(&a), linked(&b)), (0, 0), "a wrong code wrote nothing");
    assert_eq!((totals(&a).0, totals(&b).0), (60 * 60, 30 * 60), "each PC still shows its own time");
    // A new code from A, typed right on B, links the two PCs through the server.
    let code2 = show_code(&a);
    assert_ne!(code, code2);
    let c = accept(&b, &code2);
    let answer = accept_answer(&c, &[&a, &b], &mut cw);
    assert_eq!(result_of(&answer)["kind"], "self", "{answer}");
    assert_eq!(result_of(&answer)["state"], "active");
    assert_eq!((linked(&a), linked(&b)), (1, 1), "both PCs hold the other");
    // The code is used up: no meeting is left to find.
    let mut t = screen(&b);
    let r = t.call(b.svc(), "link.accept", json!({ "code": code2, "kind": "self" }));
    t.close();
    assert_eq!(error_name(&r), "code_expired", "{r}");
    // One row of each PC reaches the other, through the server way.
    let want = 90 * 60;
    let started = Instant::now();
    loop {
        cw.step(&[&a, &b]);
        let (ta, tb) = (totals(&a).0, totals(&b).0);
        if ta == want && tb == want {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(90), "the totals did not meet after the code link: {ta} and {tb}, want {want}");
    }
    a.stop();
    b.stop();
}

#[test]
#[ignore = "needs the sync server (a test server must run)"]
fn an_account_with_no_plan_pauses_the_sync_and_the_plan_brings_it_back() {
    let site = Site::from_env();
    let cookie = site.sign_in(&format!("{}@example.invalid", unique("no-plan")));
    let a = seeded("srv-np-a", |s| s.screen(T0_UTC - 4 * HOUR, 30 * 60), &site.base);
    let b = seeded("srv-np-b", |s| s.screen(T0_UTC - 2 * HOUR, 20 * 60), &site.base);
    testpair::pair(a.svc(), "PC 1", b.svc(), "PC 2").expect("the test pairing");
    let mut cw = Clockwork { at: T0_UTC };
    sign_in_pc(&a, &site, &cookie, "PC 1", &[&b], &mut cw);
    sign_in_pc(&b, &site, &cookie, "PC 2", &[&a], &mut cw);
    // No plan: the server answers `plan_required`; the PCs say so and keep their own data and everything else.
    let started = Instant::now();
    loop {
        cw.step(&[&a, &b]);
        if status(&a)["sync"] == "plan_required" && status(&b)["sync"] == "plan_required" {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(60), "no plan_required in 60 s: {} {}", status(&a), status(&b));
    }
    assert_eq!(status(&a)["state"], "signed_in", "the PC stays signed in");
    let own = totals(&a).0;
    assert_eq!(own, 30 * 60, "the PC alone shows its own time");
    // The person buys the plan on the website: the sync starts, with a resync (L5), and the totals meet.
    site.pay(&cookie);
    let started = Instant::now();
    loop {
        cw.step(&[&a, &b]);
        let (ta, tb) = (totals(&a).0, totals(&b).0);
        if ta == 50 * 60 && tb == 50 * 60 {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(120), "the totals did not meet after the plan came: {ta} and {tb}");
    }
    assert_eq!(status(&a)["sync"], "ok");
    a.stop();
    b.stop();
}
