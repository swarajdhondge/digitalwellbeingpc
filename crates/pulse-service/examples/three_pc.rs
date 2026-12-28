//! One PC of "3 PCs on 3 systems with one account". TEST ONLY.
//!
//!     three_pc <server url> <session cookie, or @file with it> <role a|b|c> <own seconds> <sum of the three seeds> [data folder]
//!
//! The account origin that the page API wants as `Origin` comes from `PULSE_TEST_SERVER_ORIGIN` (as in `tests/server_account.rs`).
//! `PULSE_THREE_PC_ROLES` is the number of PCs of the run: 3 (default; roles a, b, c) or 2 (roles a and b; the proof of two networks,
//! an earlier step). `PULSE_THREE_PC_LIMIT_FROM` (a role letter, optional) is the an earlier step proof: when every PC sees the sum, that role puts a limit
//! (`limit.put`) on every other PC through the server, and each other PC waits for the alert `linked_change` and prints its seconds.
//! The program prints `RESULT seed to joint total: N s` (seconds from its own seed to the joint total of all its PCs).
//! `PULSE_THREE_PC_WAIT_S` is the time limit of each wait (default 900). `smoke.py --mode shared-account` makes the account, pays,
//! and prints the cookie of that test account. Three of these programs (any systems, any networks) share it, one for each role.
//!
//! What one program does (its own process, its own data folder, the real clock):
//!   1. Writes one screen row of `<own seconds>` into its data folder and starts the service with the server way on.
//!   2. Signs the PC in the way a person does: the code of the service is approved with the cookie.
//!   3. Links with the other PCs by the product pairing, `link.start` and `link.accept` through the door, on the server way only (no
//!      folder is set, so the meeting is on the meeting place of the account). Each pair of roles links once: the lower role shows
//!      the code, the other types it (a-b, a-c, b-c). A person would read the code from one screen and type it on the other; here a
//!      courier device ("courier-<role>", added to the account with the cookie and removed at the end) carries the code and the
//!      "ready", "done" and "limit_sent" notes over a second meeting place of the account (at most 16 KiB a message, 10 minutes of
//!      life: start the programs within a few minutes of each other). The courier carries no card and no key. NOTE: that note
//!      shows the code to the server, which the product never does (spec/linking.md 4.2); it is a test channel only.
//!   4. Waits until the joint day totals (`usage.range`, `pcs` = `all`) equal the sum of the three seeds. The rows of the roles do
//!      not overlap (role a, b, c: the 1st, 8th and 15th hour of yesterday UTC), so the union is the sum.
//!   5. Tells the others it is done and waits until they are done too (a PC that stops early would not pass its rows on).
//!
//! The result is the exit code: 0 only when the total on this PC equals the sum. The cookie is a secret of a throw-away test
//! account: it is never printed.

use pulse_http::Client;
use pulse_link_ways::server::{self, Poll};
use pulse_service::brain::remote::{Control, LinkReq};
use pulse_service::config::{Config, ZoneSource};
use pulse_service::Running;
use pulse_store::{Key, NewDetail, NewRow, OpenParams, Store};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The key of the tests (the same as `tests/common`).
const KEY: Key = [
    0x21, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09,
    0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x20,
];
const HOUR: i64 = 3_600_000;
const DAY: i64 = 86_400_000;
const ROLES: [&str; 3] = ["a", "b", "c"];
/// The app key of the remote limit: a marker word, so the dump of the server can be searched for it (box 7.18: the server holds only the
/// sealed control, never this word).
const LIMIT_APP: &str = "zqlimit7001";

/// What the other PCs said through the meeting place.
#[derive(Default)]
struct Seen {
    /// The codes that were shown: (from role, to role, code).
    codes: Vec<(String, String, String)>,
    present: Vec<String>,
    /// How many pairings are finished (each typer says so once).
    pairs_done: usize,
    done: Vec<String>,
    ready: Vec<String>,
    /// The sender's wall clock (ms) when it put the limit on, from its message `limit_sent`.
    limit_at: Option<i64>,
}

impl Seen {
    fn absorb(&mut self, msgs: &[Value]) {
        for m in msgs {
            let Some(r) = m["role"].as_str().map(str::to_string) else { continue };
            match m["t"].as_str() {
                Some("code") => {
                    if let (Some(to), Some(code)) = (m["to"].as_str(), m["code"].as_str()) {
                        self.codes.push((r, to.to_string(), code.to_string()));
                    }
                }
                Some("present") => self.present.push(r),
                Some("pair_done") => self.pairs_done += 1,
                Some("done") => self.done.push(r),
                Some("ready") => self.ready.push(r),
                Some("limit_sent") => self.limit_at = m["at_ms"].as_i64(),
                _ => {}
            }
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn fail(msg: &str) -> ! {
    println!("THREE_PC FAIL: {msg}");
    std::process::exit(1);
}

fn this_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

struct Site {
    c: Client,
    base: String,
    origin: String,
    cookie: String,
}

impl Site {
    /// The person presses "Add this PC" on the page for the code that a PC shows.
    fn approve(&self, user_code: &str) {
        let hs = [("origin", self.origin.as_str()), ("cookie", self.cookie.as_str())];
        let body = json!({ "user_code": user_code, "yes": true }).to_string();
        let r = self.c.request("POST", &format!("{}/account/api/pc/approve", self.base), &hs, Some(body.as_bytes()), 1 << 20);
        match r {
            Ok(a) if a.status == 200 => {}
            Ok(a) => fail(&format!("approve answered {}: {}", a.status, String::from_utf8_lossy(&a.body))),
            Err(e) => fail(&format!("approve: {e}")),
        }
    }
}

/// A device of the account that only carries the notes of the test (the meeting place needs a device token).
struct Courier {
    c: Client,
    base: String,
    token: String,
    meet: Option<String>,
    after: i64,
}

impl Courier {
    fn join(site: &Site, role: &str, limit: Duration) -> Courier {
        let start = server::pc_start(&site.c, &site.base, &format!("courier-{role}"), this_os()).unwrap_or_else(|e| fail(&format!("courier pc/start: {e:?}")));
        site.approve(&start.user_code);
        let end = Instant::now() + limit;
        loop {
            match server::pc_poll(&site.c, &site.base, &start.poll_code) {
                Ok(Poll::Added { device_token, .. }) => return Courier { c: Client::new(Duration::from_secs(30), true), base: site.base.clone(), token: device_token, meet: None, after: 0 },
                Ok(Poll::Waiting) => {}
                Ok(other) => fail(&format!("the courier was not added: {other:?}")),
                Err(e) => println!("courier poll: {e:?} (will try again)"),
            }
            if Instant::now() > end {
                fail("the courier was not added in time");
            }
            std::thread::sleep(Duration::from_secs(start.poll_every_s.min(2)));
        }
    }

    fn json(&self, a: Result<pulse_http::Answer, pulse_http::HttpError>, what: &str) -> Option<Value> {
        match a {
            Ok(a) if a.status == 200 => serde_json::from_slice(&a.body).ok(),
            Ok(a) => {
                println!("{what}: status {}", a.status);
                None
            }
            Err(e) => {
                println!("{what}: {e}");
                None
            }
        }
    }

    /// Find the meeting place of the test; the role `a` makes it when there is none. Every role must call this before role `a` shows
    /// its first code: the pairing makes its own meeting places in the same list, and this takes the newest.
    fn open_meet(&mut self, role: &str, limit: Duration) {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            let l = self.json(self.c.get(&format!("{}/v1/meet", self.base), Some(&self.token), 1 << 16), "meet list");
            let found = l.as_ref().and_then(|v| v["meets"].as_array()).and_then(|a| a.first()).and_then(|m| m["meet_id"].as_str()).map(str::to_string);
            if let Some(id) = found {
                self.meet = Some(id);
                return;
            }
            if role == "a" {
                let m = self.json(self.c.post_json(&format!("{}/v1/meet", self.base), Some(&self.token), b"{}", 1 << 16), "meet make");
                if let Some(id) = m.as_ref().and_then(|v| v["meet_id"].as_str()) {
                    self.meet = Some(id.to_string());
                    return;
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        fail("no meeting place in time (role a must run, and within 10 minutes of the others)");
    }

    fn send(&self, msg: &Value) {
        let Some(m) = &self.meet else { return };
        let body = json!({ "data": server::b64_encode(msg.to_string().as_bytes()) }).to_string();
        let a = self.c.post_json(&format!("{}/v1/meet/{m}", self.base), Some(&self.token), body.as_bytes(), 1 << 16);
        if self.json(a, "meet post").is_none() {
            fail("could not post to the meeting place");
        }
    }

    /// The new messages of the other roles. A gone meeting place gives `None`.
    fn take(&mut self) -> Option<Vec<Value>> {
        let m = self.meet.clone()?;
        let a = self.c.get(&format!("{}/v1/meet/{m}?after={}&wait=0", self.base, self.after), Some(&self.token), 1 << 22);
        let j = self.json(a, "meet read")?;
        self.after = j["next_n"].as_i64().unwrap_or(self.after);
        Some(j["messages"].as_array().into_iter().flatten().filter_map(|m| serde_json::from_slice(&server::b64_decode(m["data"].as_str()?)?).ok()).collect())
    }

    /// The PCs of the account that are not couriers.
    fn pcs(&self) -> usize {
        server::me(&self.c, &self.base, &self.token).map_or(0, |m| m.devices.iter().filter(|d| !d.label.starts_with("courier-")).count())
    }

    fn leave(&self) {
        if let Err(e) = server::sign_out(&self.c, &self.base, &self.token) {
            println!("the courier could not sign out: {e:?}");
        }
    }
}

struct Door {
    conn: pulse_service::LocalConn,
    next: i64,
}

impl Door {
    fn new(svc: &Running) -> Door {
        let mut d = Door { conn: svc.attach_local(pulse_service::os::own_identity().expect("own identity")), next: 1 };
        d.call("hello", json!({ "door_version": 1, "client": "screen", "client_version": "3.0.0" }));
        d
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.conn.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string());
        let end = Instant::now() + Duration::from_secs(45);
        while Instant::now() < end {
            if let Some(v) = self.conn.recv(Duration::from_millis(200)) {
                if v.get("id") == Some(&json!(id)) {
                    return v;
                }
            }
        }
        fail(&format!("no answer to {method}"));
    }
}

fn write_row(dir: &Path, start_ms: i64, secs: i64) {
    let mut store = Store::open(dir, &OpenParams::new(now_ms(), pulse_service::os::os_code(), "three-pc").with_fixed_key(KEY)).expect("open the data file");
    let own = pulse_service::os::own_identity().expect("own identity");
    let user = store.user_for_system(own.sys_kind, &own.sys_id, now_ms()).expect("the person").id;
    store
        .transaction(|t| t.save_closed_row(&NewRow { user, start_ms, off_min: 0, detail: NewDetail::Screen }, start_ms + secs * 1000, 0, None, None))
        .expect("write a screen row");
    store.close().expect("close the data file");
}

fn total(door: &mut Door) -> (i64, Value) {
    let today = pulse_store::local_day(now_ms(), 0);
    let r = door.call("usage.range", json!({ "from": pulse_store::day_text(today - 2), "to": pulse_store::day_text(today), "pcs": ["all"] }));
    (r["result"]["total_seconds"].as_i64().unwrap_or(-1), r["result"]["days"].clone())
}

/// an earlier step: `from` puts a limit on every other PC through the server (and says when, by its wall clock); every other PC waits for a NEW
/// alert `linked_change` and prints how long after the call it saw it. The two clocks are of two machines (both kept by NTP, so the
/// number has about 1 s of error). Returns true when this PC did its part.
fn remote_limit(svc: &Running, courier: &mut Courier, seen: &mut Seen, door: &mut Door, role: &str, from: &str, others: &[String], limit: Duration) -> bool {
    let end = Instant::now() + limit;
    // The alerts of this kind that exist before the limit comes (a link or a sign-in may raise one): only a NEW one counts.
    let count_alerts = |door: &mut Door| {
        let r = door.call("alerts.recent", json!({ "limit": 100 }));
        r["result"]["alerts"].as_array().map_or(0, |a| a.iter().filter(|x| x["kind"] == "linked_change").count())
    };
    let before = count_alerts(door);
    courier.send(&json!({ "t": "ready", "role": role }));
    if role == from {
        while seen.ready.len() < others.len() {
            match courier.take() {
                Some(m) => seen.absorb(&m),
                None => return false_with("the meeting place ended before the other PCs were ready"),
            }
            if Instant::now() > end {
                return false_with(&format!("the other PCs were not ready (ready: {:?})", seen.ready));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let make_control = |n: i64| Control {
            control_id: format!("{:032x}", (now_ms() as u128) * 1000 + n as u128),
            call: "limit.put".to_string(),
            params: json!({ "app": LIMIT_APP, "daily_minutes": 45, "enforcement": "block" }),
            made_ms: now_ms(),
            valid_until_ms: None,
            stops: None,
            pin_session: false,
        };
        let began = Instant::now();
        let at_ms = now_ms();
        for (i, to) in others.iter().enumerate() {
            let to = to.clone();
            if let Err(e) = svc.link(LinkReq::Queue { to, control: make_control(i as i64) }) {
                return false_with(&format!("queue limit.put: {e:?}"));
            }
        }
        courier.send(&json!({ "t": "limit_sent", "role": role, "at_ms": at_ms }));
        println!("RESULT remote limit queued on {role} for {} other PC(s) in {} ms; the alert is read on the other PCs", others.len(), began.elapsed().as_millis());
        return true;
    }
    // Wait for the alert and for the sender's message (which holds the time of its call). The alert may be there before the message
    // is read: the meeting place is read once a second.
    let mut alert_ms: Option<i64> = None;
    while Instant::now() < end && (alert_ms.is_none() || seen.limit_at.is_none()) {
        if alert_ms.is_none() && count_alerts(door) > before {
            alert_ms = Some(now_ms());
        }
        if seen.limit_at.is_none() {
            match courier.take() {
                Some(m) => seen.absorb(&m),
                None => return false_with("the meeting place ended before the limit message came"),
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    match (alert_ms, seen.limit_at) {
        (Some(alert), Some(at)) => {
            println!(
                "RESULT remote limit alert on {role}: seen {} ms after the call of {from} (the wall clocks of the two machines, both kept by NTP, so about 1 s of error; bar of the card 10 s)",
                alert - at
            );
            true
        }
        (None, _) => false_with("no new alert linked_change for the remote limit"),
        (_, None) => false_with("the sender's message with the time of its call did not come"),
    }
}

/// The active members of this PC (their ids), from `link.list`.
fn members(door: &mut Door) -> Vec<String> {
    let r = door.call("link.list", json!({}));
    r["result"]["members"].as_array().into_iter().flatten().filter(|m| m["state"] == "active").filter_map(|m| m["member"].as_str().map(str::to_string)).collect()
}

/// Every pair of roles links once with the real `link.start` and `link.accept` (the lower role shows the code, the other types it).
/// Role `a` starts only when every other role has said that it is present (so every courier found the test's meeting place before
/// the pairing made its own). Returns the member ids of the other PCs; ends the program when a pairing fails.
fn pair_all(door: &mut Door, courier: &mut Courier, seen: &mut Seen, role: &str, n_roles: usize, limit: Duration) -> Vec<String> {
    let end = Instant::now() + limit;
    let wait = |courier: &mut Courier, seen: &mut Seen, what: &str, done: &dyn Fn(&Seen) -> bool| {
        while !done(seen) {
            match courier.take() {
                Some(m) => seen.absorb(&m),
                None => fail(&format!("the meeting place of the test ended while {role} waited for {what} (10 minutes: start the programs closer together)")),
            }
            if Instant::now() > end {
                fail(&format!("{role} waited too long for {what}"));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    };
    if role == "a" {
        wait(courier, seen, "the other PCs to be present", &|s| s.present.len() >= n_roles - 1);
    }
    // One pairing at a time over the whole account: a meeting that another pair has open would also get this PC's first blob, and
    // that fails closed on the other side (spec/linking.md 4.3). So a code is shown only when every earlier pairing is finished.
    let mut k = 0;
    for (i, x) in ROLES[..n_roles].iter().enumerate() {
        for y in &ROLES[i + 1..n_roles] {
            k += 1;
            if role == *x {
                wait(courier, seen, "the earlier pairings", &|s| s.pairs_done >= k - 1);
                let before = members(door).len();
                let r = door.call("link.start", json!({ "kind": "self" }));
                let Some(code) = r["result"]["code"].as_str() else { fail(&format!("link.start for {y}: {r}")) };
                if r["result"]["ways"] != json!(["server"]) {
                    fail(&format!("the meeting should be on the server way only: {r}"));
                }
                courier.send(&json!({ "t": "code", "role": role, "to": y, "code": code }));
                loop {
                    if members(door).len() > before {
                        break;
                    }
                    if Instant::now() > end {
                        fail(&format!("{y} did not link with {x} in time"));
                    }
                    if let Some(m) = courier.take() {
                        seen.absorb(&m);
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            } else if role == *y {
                wait(courier, seen, &format!("the code of {x}"), &|s| s.codes.iter().any(|c| c.0 == *x && c.1 == role));
                let code = seen.codes.iter().find(|c| c.0 == *x && c.1 == role).map(|c| c.2.clone()).unwrap_or_default();
                let r = door.call("link.accept", json!({ "code": code, "kind": "self" }));
                if r.get("result").is_none() || r["result"].is_null() {
                    fail(&format!("link.accept with the code of {x}: {r}"));
                }
                courier.send(&json!({ "t": "pair_done", "role": role, "x": x }));
                seen.pairs_done += 1; // the meeting place never gives a PC its own notes back
            }
        }
    }
    let others = members(door);
    if others.len() != n_roles - 1 {
        fail(&format!("{role} holds {} linked PC(s), want {}", others.len(), n_roles - 1));
    }
    others
}

fn false_with(msg: &str) -> bool {
    println!("THREE_PC limit step failed: {msg}");
    false
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 6 || a.len() > 7 || !ROLES.contains(&a[3].as_str()) {
        eprintln!("usage: three_pc <server url> <session cookie or @file> <role a|b|c> <own seconds> <sum of the three seeds> [data folder]");
        std::process::exit(2);
    }
    let (base, role) = (a[1].trim_end_matches('/').to_string(), a[3].clone());
    let cookie = match a[2].strip_prefix('@') {
        Some(p) => std::fs::read_to_string(p).unwrap_or_else(|e| fail(&format!("cannot read the cookie file: {e}"))).trim().to_string(),
        None => a[2].clone(),
    };
    let secs: i64 = a[4].parse().unwrap_or_else(|_| fail("own seconds is not a number"));
    let want: i64 = a[5].parse().unwrap_or_else(|_| fail("the sum is not a number"));
    if !(1..=7 * 3600).contains(&secs) {
        fail("own seconds must be 1 to 25200 (7 hours: the roles must not overlap)");
    }
    let origin = std::env::var("PULSE_TEST_SERVER_ORIGIN").unwrap_or_else(|_| fail("PULSE_TEST_SERVER_ORIGIN is not set"));
    let n_roles: usize = std::env::var("PULSE_THREE_PC_ROLES").ok().map_or(3, |v| v.parse().unwrap_or(0));
    if !(2..=3).contains(&n_roles) || ROLES.iter().position(|r| *r == a[3]).unwrap_or(0) >= n_roles {
        fail("PULSE_THREE_PC_ROLES must be 2 or 3, and the role must be one of the first that many (a, b, c)");
    }
    let limit_from = std::env::var("PULSE_THREE_PC_LIMIT_FROM").ok();
    if limit_from.as_deref().is_some_and(|r| !ROLES[..n_roles].contains(&r)) {
        fail("PULSE_THREE_PC_LIMIT_FROM must be one of the roles of the run");
    }
    let limit = Duration::from_secs(std::env::var("PULSE_THREE_PC_WAIT_S").ok().and_then(|s| s.parse().ok()).unwrap_or(900));
    let dir = a.get(6).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("pulse-three-pc-{role}-{}", std::process::id())));
    std::fs::create_dir_all(&dir).expect("make the data folder");
    let site = Site { c: Client::new(Duration::from_secs(30), true), base: base.clone(), origin, cookie };

    // 1. The row of this role (1st, 8th or 15th hour of yesterday) and the service.
    let idx = ROLES.iter().position(|r| *r == role).unwrap_or(0) as i64;
    let yesterday = pulse_store::local_day(now_ms(), 0) - 1;
    write_row(&dir, yesterday * DAY + idx * 7 * HOUR + HOUR, secs);
    let mut cfg = Config::user_mode(dir.clone());
    cfg.zone = ZoneSource::Fixed(0);
    cfg.fixed_key = Some(KEY);
    cfg.sync_server = Some((base.clone(), true));
    let svc = pulse_service::start(cfg).expect("the service starts");
    let mut door = Door::new(&svc);
    let seeded_at = Instant::now();
    println!("THREE_PC {role} ({}): own {secs} s, want {want} s, server {base}", this_os());

    // 2. The courier of the test: it carries the codes and the notes, nothing else.
    let mut courier = Courier::join(&site, &role, limit);
    courier.open_meet(&role, limit);
    let mut seen = Seen::default();
    courier.send(&json!({ "t": "present", "role": role }));

    // 3. Sign in the way a person does.
    let r = door.call("account.sign_in", json!({ "label": format!("PC {role} {}", this_os()) }));
    if r["result"]["state"] != "signing_in" {
        fail(&format!("account.sign_in: {r}"));
    }
    let end = Instant::now() + limit;
    let mut approved = false;
    loop {
        let st = door.call("account.status", json!({}))["result"].clone();
        if !approved {
            if let Some(code) = st["sign_in"]["user_code"].as_str() {
                // A build with the Google client (a release build made with PULSE_GOOGLE_DESKTOP_SECRET) signs in with Google and shows
                // no code: it cannot be approved by the test page. Say so, do not send an empty code.
                if code.is_empty() {
                    fail("this build signs in with Google and shows no code: build three_pc without PULSE_GOOGLE_DESKTOP_SECRET (a test build)");
                }
                site.approve(code);
                approved = true;
            }
        }
        if st["state"] == "signed_in" {
            break;
        }
        if Instant::now() > end {
            fail(&format!("did not sign in in time: {st}"));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    println!("THREE_PC {role}: signed in");

    // 3b. Link with the other PCs by the product pairing, one pair at a time (no folder is set: the server way carries it).
    let others = pair_all(&mut door, &mut courier, &mut seen, &role, n_roles, limit);
    println!("THREE_PC {role}: linked with {} PC(s) by the code, through the server", others.len());

    // 4. Wait for the three rows.
    let began = Instant::now();
    let (mut got, mut days);
    loop {
        (got, days) = total(&mut door);
        if got == want || began.elapsed() > limit {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    let pcs = courier.pcs();
    let st = door.call("account.status", json!({}))["result"].clone();
    println!("THREE_PC {role}: total {got} s, want {want} s, after {} s, account PCs (not couriers) {pcs}, sync {}, plan {}, days {days}", began.elapsed().as_secs(), st["sync"], st["plan"]["state"]);
    let mut ok = got == want && pcs >= n_roles;
    if got == want {
        println!("RESULT seed to joint total on {role}: {} s (from the start of this PC with its own seed to the total of all {n_roles} PCs)", seeded_at.elapsed().as_secs());
    }
    if ok {
        if let Some(from) = limit_from.as_deref() {
            ok = remote_limit(&svc, &mut courier, &mut seen, &mut door, &role, from, &others, limit);
        }
    }

    // 5. Tell the others, wait for them, leave the account of the courier.
    courier.send(&json!({ "t": "done", "role": role }));
    let end = Instant::now() + limit.min(Duration::from_secs(300));
    while seen.done.len() < n_roles - 1 && Instant::now() < end {
        match courier.take() {
            Some(msgs) => seen.absorb(&msgs),
            None => {
                // The meeting place ended (10 minutes). The others have what they need or they time out themselves: give them a moment.
                std::thread::sleep(Duration::from_secs(30));
                break;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    println!("THREE_PC {role}: done from the others: {:?}", seen.done);
    courier.leave();
    door.conn.close();
    svc.stop();
    if ok {
        println!("THREE_PC PASS: {role} sees {got} s = the sum of the three seeds");
        std::process::exit(0);
    }
    fail(&format!("{role} sees {got} s, want {want} s, account PCs {pcs}"));
}
