//! The server way (`spec/sync-server.md`). The sync server is one more carrier behind the one trait [`Way`]: it
//! moves locked envelopes and nothing else. It never sees a key, a row or a setting.
//!
//! Two threads do the network work, so the thread of the service never waits for the server:
//! - the inbox thread holds one long poll (`GET /v1/inbox`) and puts what comes into a queue that [`Way::take`] empties;
//! - the sender thread posts what [`Way::send`] queued (`POST /v1/messages`), with the same `idem_key` on every retry.
//!
//! The fetch is also the receipt (spec/sync-server.md 6): `after` is the highest cursor below which every message is `done`,
//! so a message that was taken but not yet applied is never receipted, and a crash does not lose it.
//!
//! How this build maps the PCs (a deviation from L10 and L11, written in `spec/sync-server.md` 13): the PC has no map from a
//! linked member to a server `device_id`. It posts every envelope to every other PC of the account (at most 10) and a
//! receiver drops what is not for one of its members (the header of spec/linking.md 5.1). The server holds locked bytes either
//! way. The price is more stored bytes, not less safety.
//!
//! Outgoing calls only, through `pulse-http` (HTTPS; plain `http://` only in a development build). With no account no
//! `ServerWay` is ever made, so no call leaves the PC.

use crate::{MAX_BLOB, MAX_ENVELOPE, MeetId, MemberId, Received, Rng, Way, WayError, WayName, envelope_to, random_hex};
use pulse_http::{Answer, Client, HttpError};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The long poll: the server holds a call up to 170 s (spec 6); this build asks for less, so a stop is seen soon.
const POLL_WAIT_S: u64 = 20;
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_TIMEOUT: Duration = Duration::from_secs(POLL_WAIT_S + 30);
const MAX_ANSWER: usize = 8 * 1024 * 1024;
const SMALL_ANSWER: usize = 256 * 1024;
/// The envelopes that wait to be sent. A full queue drops the oldest: the acks and resyncs of spec/linking.md make it up.
const OUT_CAP: usize = 500;
/// The PCs of the account are read again after this time, and after a `skipped` or a `not_found`.
const PEERS_FRESH: Duration = Duration::from_secs(30);
/// How long a call waits before it asks again while the account has no plan. Short in the tests of this crate.
#[cfg(not(test))]
const PLAN_RETRY: Duration = Duration::from_secs(30);
#[cfg(test)]
const PLAN_RETRY: Duration = Duration::from_millis(500);
const BACKOFF_MIN: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(300);

/// What the way knows about the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerState {
    /// The last call worked.
    Ok,
    /// No call has answered yet.
    Connecting,
    /// The server cannot be reached or is busy: the way retries with a back-off.
    Down,
    /// The token is not known (`unauthorized`): the PC is signed out.
    SignedOut,
    /// This PC was removed from the account (`device_removed`).
    Removed,
    /// A second PC uses this token (`clone_suspected`).
    CloneSuspected,
    /// The account has no plan that passes (`plan_required`).
    PlanRequired,
    /// The app's API version is gone (`version_too_old`).
    VersionTooOld,
}

impl ServerState {
    /// The word of the door (`account.status`).
    pub fn word(self) -> &'static str {
        match self {
            ServerState::Ok => "ok",
            ServerState::Connecting => "connecting",
            ServerState::Down => "down",
            ServerState::SignedOut => "signed_out",
            ServerState::Removed => "removed",
            ServerState::CloneSuspected => "clone_suspected",
            ServerState::PlanRequired => "plan_required",
            ServerState::VersionTooOld => "version_too_old",
        }
    }
    /// The token is dead: the service deletes it and shows "signed out".
    pub fn token_dead(self) -> bool {
        matches!(self, ServerState::SignedOut | ServerState::Removed | ServerState::CloneSuspected)
    }
}

/// An error of one call to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// No answer: the text is the kind of fault.
    Net(String),
    /// An answer with an error code (spec/sync-server.md 5).
    Api { status: u16, code: String },
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::Net(s) => write!(f, "no answer from the server ({s})"),
            Fault::Api { status, code } => write!(f, "the server answered {status} {code}"),
        }
    }
}

impl std::error::Error for Fault {}

impl From<HttpError> for Fault {
    fn from(e: HttpError) -> Self {
        Fault::Net(e.to_string())
    }
}

impl From<Fault> for WayError {
    fn from(f: Fault) -> Self {
        WayError::Unreachable(f.to_string())
    }
}

fn api_fault(a: &Answer) -> Fault {
    let code = serde_json::from_slice::<Value>(&a.body)
        .ok()
        .and_then(|v| v["error"]["code"].as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string());
    Fault::Api { status: a.status, code }
}

fn state_of(f: &Fault) -> ServerState {
    match f {
        Fault::Net(_) => ServerState::Down,
        Fault::Api { status, code } => match (*status, code.as_str()) {
            (401, "device_removed") => ServerState::Removed,
            (401, _) => ServerState::SignedOut,
            (409, "clone_suspected") => ServerState::CloneSuspected,
            (402, _) => ServerState::PlanRequired,
            (426, _) => ServerState::VersionTooOld,
            _ => ServerState::Down,
        },
    }
}

// ---- the calls ----------------------------------------------------------------------------------------------------------

fn url(base: &str, path: &str) -> String {
    format!("{}{path}", base.trim_end_matches('/'))
}

fn json_ok(a: Answer) -> Result<Value, Fault> {
    if a.status != 200 {
        return Err(api_fault(&a));
    }
    serde_json::from_slice(&a.body).map_err(|_| Fault::Net("the answer is not JSON".to_string()))
}

/// The answer of `POST /v1/pc/start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcStart {
    pub user_code: String,
    pub poll_code: String,
    pub page: String,
    pub expires_in_s: u64,
    pub poll_every_s: u64,
}

/// `POST /v1/pc/start` (no token).
pub fn pc_start(client: &Client, base: &str, label: &str, os: &str) -> Result<PcStart, Fault> {
    let body = json!({ "label": label, "os": os }).to_string();
    let j = json_ok(client.post_json(&url(base, "/v1/pc/start"), None, body.as_bytes(), SMALL_ANSWER)?)?;
    let s = |k: &str| j[k].as_str().map(str::to_string).ok_or_else(|| Fault::Net(format!("the answer has no {k}")));
    Ok(PcStart {
        user_code: s("user_code")?,
        poll_code: s("poll_code")?,
        page: s("page")?,
        expires_in_s: j["expires_in_s"].as_u64().unwrap_or(600),
        poll_every_s: j["poll_every_s"].as_u64().unwrap_or(5).clamp(1, 60),
    })
}

/// The answer of `POST /v1/pc/poll`. The token is kept out of `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub enum Poll {
    Waiting,
    Refused,
    Expired,
    Added { device_id: String, device_token: String, plan: String },
}

impl fmt::Debug for Poll {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Poll::Waiting => write!(f, "Waiting"),
            Poll::Refused => write!(f, "Refused"),
            Poll::Expired => write!(f, "Expired"),
            Poll::Added { device_id, plan, .. } => write!(f, "Added {{ device_id: {device_id}, token: <hidden>, plan: {plan} }}"),
        }
    }
}

pub fn pc_poll(client: &Client, base: &str, poll_code: &str) -> Result<Poll, Fault> {
    let body = json!({ "poll_code": poll_code }).to_string();
    let j = json_ok(client.post_json(&url(base, "/v1/pc/poll"), None, body.as_bytes(), SMALL_ANSWER)?)?;
    match j["state"].as_str() {
        Some("waiting") => Ok(Poll::Waiting),
        Some("refused") => Ok(Poll::Refused),
        Some("expired") => Ok(Poll::Expired),
        Some("added") => {
            let s = |k: &str| j[k].as_str().map(str::to_string).ok_or_else(|| Fault::Net(format!("the answer has no {k}")));
            Ok(Poll::Added { device_id: s("device_id")?, device_token: s("device_token")?, plan: j["account_plan"].as_str().unwrap_or("none").to_string() })
        }
        _ => Err(Fault::Net("the poll answer has no state".to_string())),
    }
}

/// `POST /v1/auth/google`: the `id_token` from Google, and the `poll_code` of the waiting PC. The server checks the token and adds the PC to
/// the account of the Google id. The cookie that the server sets is ignored. The token is in no log and no error text.
pub fn google_sign_in(client: &Client, base: &str, id_token: &str, poll_code: &str) -> Result<(), Fault> {
    let body = json!({ "id_token": id_token, "poll_code": poll_code }).to_string();
    let j = json_ok(client.post_json(&url(base, "/v1/auth/google"), None, body.as_bytes(), SMALL_ANSWER)?)?;
    if j["pc"] == true { Ok(()) } else { Err(Fault::Net("the server did not find the waiting PC".to_string())) }
}

/// One PC of the account, as `GET /v1/me` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub device_id: String,
    pub label: String,
    pub os: String,
    pub this: bool,
}

/// `GET /v1/me`: the plan and the PCs. The app shows nothing more of the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Me {
    pub device_id: String,
    pub plan_state: String,
    pub plan_until_s: Option<i64>,
    pub devices: Vec<Device>,
}

pub fn me(client: &Client, base: &str, token: &str) -> Result<Me, Fault> {
    let j = json_ok(client.get(&url(base, "/v1/me"), Some(token), SMALL_ANSWER)?)?;
    let devices = j["devices"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|d| {
                    Some(Device {
                        device_id: d["device_id"].as_str()?.to_string(),
                        label: d["label"].as_str().unwrap_or("").to_string(),
                        os: d["os"].as_str().unwrap_or("").to_string(),
                        this: d["this"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Me {
        device_id: j["device_id"].as_str().unwrap_or("").to_string(),
        plan_state: j["plan"]["state"].as_str().unwrap_or("none").to_string(),
        plan_until_s: j["plan"]["until_s"].as_i64(),
        devices,
    })
}

/// `POST /v1/me/sign-out`: this PC leaves the account and its token dies.
pub fn sign_out(client: &Client, base: &str, token: &str) -> Result<(), Fault> {
    json_ok(client.post_json(&url(base, "/v1/me/sign-out"), Some(token), b"{}", SMALL_ANSWER)?).map(|_| ())
}

/// `DELETE /v1/devices/{id}`: the mailbox half of removing another PC (spec/sync-server.md L8).
pub fn remove_device(client: &Client, base: &str, token: &str, device_id: &str) -> Result<(), Fault> {
    json_ok(client.delete(&url(base, &format!("/v1/devices/{device_id}")), Some(token), SMALL_ANSWER)?).map(|_| ())
}

// ---- base64 (standard, with padding): the one use in this crate, so no library --------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let t = text.as_bytes();
    if t.len() % 4 != 0 {
        return None;
    }
    let val = |c: u8| B64.iter().position(|x| *x == c).map(|p| p as u32);
    let mut out = Vec::with_capacity(t.len() / 4 * 3);
    for (i, q) in t.chunks(4).enumerate() {
        let last = (i + 1) * 4 == t.len();
        let pad = q.iter().rev().take_while(|c| **c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for (k, c) in q.iter().enumerate() {
            n <<= 6;
            if k < 4 - pad {
                n |= val(*c)?;
            }
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

// ---- the way ------------------------------------------------------------------------------------------------------------

/// What the service gives the way. The token is not shown by `Debug`.
#[derive(Clone)]
pub struct ServerCfg {
    pub base: String,
    pub token: String,
    pub device_id: String,
    pub allow_http: bool,
    /// The cursor below which this PC has everything (the service keeps it in the data file between starts).
    pub cursor: u64,
}

impl fmt::Debug for ServerCfg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServerCfg {{ base: {}, device_id: {}, token: <hidden>, cursor: {} }}", self.base, self.device_id, self.cursor)
    }
}

struct Out {
    env: Vec<u8>,
    idem: String,
}

struct Inner {
    state: ServerState,
    incoming: VecDeque<Received>,
    /// Cursors that were fetched and are not `done`.
    pending: BTreeSet<u64>,
    fetched: u64,
    /// The highest cursor that the service has kept in the data file. The receipt never goes above it: a stop between the receipt
    /// and the save would restart with a lower cursor, and the server would answer 409 `clone_suspected`.
    saved: u64,
    out: VecDeque<Out>,
    peers: Vec<String>,
    peers_at: Option<Instant>,
    plan: Option<(String, Option<i64>)>,
    recovered: bool,
    resync: bool,
    dropped_out: u64,
}

impl Inner {
    fn passed(&self) -> u64 {
        match self.pending.first() {
            Some(min) => min.saturating_sub(1),
            None => self.fetched,
        }
    }

    /// What the poll tells the server was received: what is done, and no more than what the data file holds.
    fn receipt(&self) -> u64 {
        self.passed().min(self.saved)
    }

    fn set_state(&mut self, s: ServerState) {
        if s == self.state {
            return;
        }
        if s == ServerState::Ok {
            // Back after a fault: the service sends again what waits (the acks of the other PCs may have been missed).
            self.recovered = true;
            if self.state == ServerState::PlanRequired {
                // L5: a plan came back; the messages of the gap are gone or not, so ask the PCs to send again.
                self.resync = true;
            }
        }
        self.state = s;
    }
}

struct Shared {
    stop: AtomicBool,
    m: Mutex<Inner>,
    cv: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A poisoned lock means a thread of the way panicked: keep going with the data it left (it is a queue).
        self.m.lock().unwrap_or_else(|p| p.into_inner())
    }
}

pub struct ServerWay {
    shared: Arc<Shared>,
    own: Vec<MemberId>,
    rng: Rng,
    short: Client,
    base: String,
    token: String,
    meet_after: HashMap<String, u64>,
}

impl Drop for ServerWay {
    fn drop(&mut self) {
        // The threads see the flag at their next turn (a long poll ends within its wait time) and end.
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.cv.notify_all();
    }
}

impl ServerWay {
    /// Start the way for the members `own` of this PC. It makes two threads and returns at once.
    pub fn start(cfg: &ServerCfg, own: Vec<MemberId>, rng: Rng) -> ServerWay {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            m: Mutex::new(Inner {
                state: ServerState::Connecting,
                incoming: VecDeque::new(),
                pending: BTreeSet::new(),
                fetched: cfg.cursor,
                saved: cfg.cursor,
                out: VecDeque::new(),
                peers: Vec::new(),
                peers_at: None,
                plan: None,
                recovered: false,
                resync: false,
                dropped_out: 0,
            }),
            cv: Condvar::new(),
        });
        {
            let (s, c, o) = (shared.clone(), cfg.clone(), own.clone());
            std::thread::Builder::new().name("pulse-server-inbox".into()).spawn(move || inbox_loop(&s, &c, &o)).map_or_else(
                |e| eprintln!("pulse-link-ways: cannot start the inbox thread of the server way: {e}"),
                drop,
            );
        }
        {
            let (s, c) = (shared.clone(), cfg.clone());
            std::thread::Builder::new().name("pulse-server-send".into()).spawn(move || send_loop(&s, &c)).map_or_else(
                |e| eprintln!("pulse-link-ways: cannot start the sender thread of the server way: {e}"),
                drop,
            );
        }
        ServerWay { shared, own, rng, short: Client::new(CALL_TIMEOUT, cfg.allow_http), base: cfg.base.clone(), token: cfg.token.clone(), meet_after: HashMap::new() }
    }

    pub fn state(&self) -> ServerState {
        self.shared.lock().state
    }

    /// The cursor to keep in the data file: every message up to it is done.
    pub fn cursor(&self) -> u64 {
        self.shared.lock().passed()
    }

    /// The service has kept the cursor `c` in the data file: the receipt may go up to it.
    pub fn saved(&self, c: u64) {
        let mut g = self.shared.lock();
        g.saved = g.saved.max(c);
    }

    /// The plan the last `GET /v1/me` showed: its state word and its end (seconds since 1970), when it has one.
    pub fn plan(&self) -> Option<(String, Option<i64>)> {
        self.shared.lock().plan.clone()
    }

    /// The other PCs of the account that the last read of the list showed.
    pub fn peer_count(&self) -> usize {
        self.shared.lock().peers.len()
    }

    /// Envelopes that wait to be sent.
    pub fn queued(&self) -> usize {
        self.shared.lock().out.len()
    }

    /// Two flags that are read once: (the server is reachable again, the PCs must send everything again, L5).
    pub fn take_flags(&self) -> (bool, bool) {
        let mut g = self.shared.lock();
        let f = (g.recovered, g.resync);
        g.recovered = false;
        g.resync = false;
        f
    }

    /// Envelopes dropped because the queue was full, since the start.
    pub fn dropped(&self) -> u64 {
        self.shared.lock().dropped_out
    }

    fn short_get(&self, path: &str) -> Result<Value, WayError> {
        Ok(json_ok(self.short.get(&url(&self.base, path), Some(&self.token), MAX_ANSWER).map_err(Fault::from)?)?)
    }

    fn short_post(&self, path: &str, body: &Value) -> Result<Value, WayError> {
        Ok(json_ok(self.short.post_json(&url(&self.base, path), Some(&self.token), body.to_string().as_bytes(), SMALL_ANSWER).map_err(Fault::from)?)?)
    }
}

fn sleep_or_stop(s: &Shared, d: Duration) {
    let end = Instant::now() + d;
    while !s.stop.load(Ordering::SeqCst) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(200)));
    }
}

fn backoff(tries: u32) -> Duration {
    (BACKOFF_MIN * 2u32.saturating_pow(tries.min(8))).min(BACKOFF_MAX)
}

/// The long poll of the inbox.
fn inbox_loop(s: &Shared, cfg: &ServerCfg, own: &[MemberId]) {
    let client = Client::new(POLL_TIMEOUT, cfg.allow_http);
    let mut tries = 0u32;
    while !s.stop.load(Ordering::SeqCst) {
        let (after, quiet) = {
            let g = s.lock();
            (g.receipt(), g.pending.is_empty())
        };
        // With messages that wait for the service the poll is short, so it does not return the same ones for ever.
        let wait = if quiet { POLL_WAIT_S } else { 0 };
        let u = url(&cfg.base, &format!("/v1/inbox?after={after}&wait={wait}&max=50"));
        let a = match client.get(&u, Some(&cfg.token), MAX_ANSWER) {
            Ok(a) => a,
            Err(e) => {
                s.lock().set_state(ServerState::Down);
                eprintln!("pulse-link-ways: the inbox call failed ({e}); trying again");
                sleep_or_stop(s, backoff(tries));
                tries += 1;
                continue;
            }
        };
        if s.stop.load(Ordering::SeqCst) {
            return;
        }
        if a.status != 200 {
            let f = api_fault(&a);
            if let Fault::Api { status: 410, .. } = f {
                // The messages after our cursor are gone (30 days, or a full store): start from the new cursor and ask for a resync.
                let next = serde_json::from_slice::<Value>(&a.body).ok().and_then(|v| v["error"]["next_cursor"].as_str().or(v["next_cursor"].as_str()).and_then(|x| x.parse::<u64>().ok()));
                let mut g = s.lock();
                g.pending.clear();
                g.incoming.clear();
                g.fetched = next.unwrap_or(g.fetched.max(after));
                g.resync = true;
                g.set_state(ServerState::Ok);
                continue;
            }
            let st = state_of(&f);
            s.lock().set_state(st);
            if st.token_dead() || st == ServerState::VersionTooOld {
                return; // the service sees the state, drops the token and makes a new way after a new sign-in
            }
            let wait = if st == ServerState::PlanRequired { PLAN_RETRY } else { backoff(tries) };
            tries += 1;
            sleep_or_stop(s, wait);
            continue;
        }
        tries = 0;
        let Ok(j) = serde_json::from_slice::<Value>(&a.body) else {
            eprintln!("pulse-link-ways: the inbox answer is not JSON");
            sleep_or_stop(s, backoff(1));
            continue;
        };
        {
            let mut g = s.lock();
            g.set_state(ServerState::Ok);
            for m in j["messages"].as_array().into_iter().flatten() {
                let Some(c) = m["cursor"].as_str().and_then(|x| x.parse::<u64>().ok()) else { continue };
                if c <= g.fetched {
                    continue; // already queued or done: the server returns an unreceipted message again
                }
                g.fetched = g.fetched.max(c);
                let Some(bytes) = m["data"].as_str().and_then(b64_decode) else { continue };
                match envelope_to(&bytes) {
                    Some(to) if own.contains(&to) => {
                        g.pending.insert(c);
                        g.incoming.push_back(Received { to, env: bytes, token: c.to_string() });
                    }
                    // Not for a member of this PC (it was posted to every PC of the account): nothing to do with it.
                    _ => {}
                }
            }
            if let Some(n) = j["next_cursor"].as_str().and_then(|x| x.parse::<u64>().ok()) {
                // Only up to the first message that is still pending: `passed` never goes above a pending cursor.
                g.fetched = g.fetched.max(n);
            }
        }
        if !quiet || j["messages"].as_array().is_none_or(Vec::is_empty) && j["more"] != true {
            // Either we asked for no wait (messages are with the service) or the call came back empty at once: do not spin.
            sleep_or_stop(s, Duration::from_millis(if quiet { 200 } else { 700 }));
        }
    }
}

/// Read the PCs of the account (and the plan) when the list is old.
fn refresh_peers(s: &Shared, client: &Client, cfg: &ServerCfg, force: bool) -> Result<(), Fault> {
    {
        let g = s.lock();
        if !force && g.peers_at.is_some_and(|t| t.elapsed() < PEERS_FRESH) {
            return Ok(());
        }
    }
    let m = me(client, &cfg.base, &cfg.token)?;
    let mut g = s.lock();
    g.peers = m.devices.into_iter().filter(|d| !d.this && d.device_id != cfg.device_id).map(|d| d.device_id).take(10).collect();
    g.peers_at = Some(Instant::now());
    g.plan = Some((m.plan_state, m.plan_until_s));
    Ok(())
}

/// Post what waits.
fn send_loop(s: &Shared, cfg: &ServerCfg) {
    let client = Client::new(CALL_TIMEOUT, cfg.allow_http);
    let mut tries = 0u32;
    while !s.stop.load(Ordering::SeqCst) {
        let item = {
            let mut g = s.lock();
            if g.out.is_empty() {
                let (g2, _) = s.cv.wait_timeout(g, Duration::from_millis(1000)).unwrap_or_else(|p| p.into_inner());
                g = g2;
            }
            g.out.front().map(|o| (o.env.clone(), o.idem.clone()))
        };
        // Keep the plan and the list of PCs fresh also when nothing is sent: the screen shows the plan.
        match refresh_peers(s, &client, cfg, false) {
            Ok(()) => {}
            Err(f) => {
                let st = state_of(&f);
                s.lock().set_state(st);
                if st.token_dead() || st == ServerState::VersionTooOld {
                    return;
                }
                if item.is_some() || st != ServerState::Ok {
                    sleep_or_stop(s, if st == ServerState::PlanRequired { PLAN_RETRY } else { backoff(tries) });
                    tries += 1;
                }
                continue;
            }
        }
        let Some((env, idem)) = item else { continue };
        let peers = s.lock().peers.clone();
        if peers.is_empty() {
            // No other PC in the account: nothing to post. The PCs that join later get a full resync (spec/linking.md 4.4).
            s.lock().out.pop_front();
            continue;
        }
        let body = json!({ "to": peers, "idem_key": idem, "data": b64_encode(&env) }).to_string();
        let a = match client.post_json(&url(&cfg.base, "/v1/messages"), Some(&cfg.token), body.as_bytes(), SMALL_ANSWER) {
            Ok(a) => a,
            Err(e) => {
                s.lock().set_state(ServerState::Down);
                eprintln!("pulse-link-ways: a send failed ({e}); trying again");
                sleep_or_stop(s, backoff(tries));
                tries += 1;
                continue;
            }
        };
        if a.status == 200 {
            tries = 0;
            let mut g = s.lock();
            g.set_state(ServerState::Ok);
            g.out.pop_front();
            if serde_json::from_slice::<Value>(&a.body).ok().is_some_and(|v| v["skipped"].as_array().is_some_and(|x| !x.is_empty())) {
                g.peers_at = None; // a PC is gone: read the list again
            }
            continue;
        }
        let f = api_fault(&a);
        match &f {
            Fault::Api { status: 413, .. } | Fault::Api { status: 400, .. } => {
                // A message the server will never take: drop it (a bug or a message over 1 MiB), keep the rest.
                eprintln!("pulse-link-ways: the server refused a message ({f}); it is dropped");
                s.lock().out.pop_front();
            }
            Fault::Api { status: 404, .. } => {
                let mut g = s.lock();
                g.peers_at = None; // no valid recipient: the list is old
                g.out.pop_front();
            }
            _ => {
                let st = state_of(&f);
                s.lock().set_state(st);
                if st.token_dead() || st == ServerState::VersionTooOld {
                    return;
                }
                sleep_or_stop(s, if st == ServerState::PlanRequired { PLAN_RETRY } else { backoff(tries) });
                tries += 1;
            }
        }
    }
}

impl Way for ServerWay {
    fn name(&self) -> WayName {
        WayName::Server
    }

    fn live(&self) -> bool {
        true
    }

    fn send(&mut self, to: MemberId, env: &[u8]) -> Result<(), WayError> {
        if env.len() > MAX_ENVELOPE {
            return Err(WayError::TooBig);
        }
        if envelope_to(env) != Some(to) {
            return Err(WayError::NotAnEnvelope);
        }
        let mut g = self.shared.lock();
        if g.state.token_dead() {
            return Err(WayError::Off);
        }
        if g.out.len() >= OUT_CAP {
            g.out.pop_front();
            g.dropped_out += 1;
        }
        let idem = random_hex(self.rng, 16);
        g.out.push_back(Out { env: env.to_vec(), idem });
        drop(g);
        self.shared.cv.notify_all();
        Ok(())
    }

    fn take(&mut self) -> Result<Vec<Received>, WayError> {
        let mut g = self.shared.lock();
        Ok(g.incoming.drain(..).collect())
    }

    fn done(&mut self, r: &Received) -> Result<(), WayError> {
        if let Ok(c) = r.token.parse::<u64>() {
            self.shared.lock().pending.remove(&c);
        }
        Ok(())
    }

    fn failed(&mut self, r: &Received) -> Result<(), WayError> {
        // The envelope cannot be opened here. It is dropped (the sender sends again until it is acked, spec/linking.md 6.3).
        eprintln!("pulse-link-ways: an envelope from the server could not be opened; dropped");
        self.done(r)
    }

    fn meet_open(&mut self) -> Result<MeetId, WayError> {
        let j = self.short_post("/v1/meet", &json!({}))?;
        j["meet_id"].as_str().map(|s| MeetId(s.to_string())).ok_or_else(|| WayError::Unreachable("the meet answer has no id".to_string()))
    }

    fn meet_find(&mut self) -> Result<Vec<MeetId>, WayError> {
        let j = self.short_get("/v1/meet")?;
        Ok(j["meets"].as_array().into_iter().flatten().filter_map(|m| m["meet_id"].as_str().map(|s| MeetId(s.to_string()))).collect())
    }

    fn meet_send(&mut self, m: &MeetId, blob: &[u8]) -> Result<(), WayError> {
        if blob.len() > MAX_BLOB {
            return Err(WayError::TooBig);
        }
        self.short_post(&format!("/v1/meet/{}", m.0), &json!({ "data": b64_encode(blob) })).map(|_| ())
    }

    fn meet_take(&mut self, m: &MeetId) -> Result<Vec<Vec<u8>>, WayError> {
        let after = self.meet_after.get(&m.0).copied().unwrap_or(0);
        let j = self.short_get(&format!("/v1/meet/{}?after={after}&wait=0", m.0))?;
        if let Some(n) = j["next_n"].as_u64() {
            self.meet_after.insert(m.0.clone(), n);
        }
        Ok(j["messages"].as_array().into_iter().flatten().filter_map(|x| x["data"].as_str().and_then(b64_decode)).collect())
    }

    fn meet_close(&mut self, m: &MeetId) {
        let r = self.short.delete(&url(&self.base, &format!("/v1/meet/{}", m.0)), Some(&self.token), SMALL_ANSWER);
        if let Err(e) = r {
            eprintln!("pulse-link-ways: could not close the meeting place: {e}");
        }
        self.meet_after.remove(&m.0);
    }
}

impl ServerWay {
    /// The members of this PC that the way takes envelopes for.
    pub fn members(&self) -> &[MemberId] {
        &self.own
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env, rng};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn base64_round_trips_and_refuses_bad_text() {
        for n in 0..40usize {
            let data: Vec<u8> = (0..n).map(|i| (i * 7 + 3) as u8).collect();
            let t = b64_encode(&data);
            assert_eq!(b64_decode(&t).unwrap(), data, "{n}");
            assert_eq!(t.len() % 4, 0);
        }
        assert_eq!(b64_encode(b"Man"), "TWFu");
        assert_eq!(b64_encode(b"Ma"), "TWE=");
        assert_eq!(b64_encode(b"M"), "TQ==");
        assert!(b64_decode("TWE").is_none(), "length");
        assert!(b64_decode("TW=u").is_none(), "padding in the middle");
        assert!(b64_decode("T!Fu").is_none(), "letter");
        assert!(b64_decode("====").is_none());
    }

    #[test]
    fn faults_map_to_states() {
        let api = |status, code: &str| Fault::Api { status, code: code.to_string() };
        assert_eq!(state_of(&api(401, "device_removed")), ServerState::Removed);
        assert_eq!(state_of(&api(401, "unauthorized")), ServerState::SignedOut);
        assert_eq!(state_of(&api(402, "plan_required")), ServerState::PlanRequired);
        assert_eq!(state_of(&api(409, "clone_suspected")), ServerState::CloneSuspected);
        assert_eq!(state_of(&api(426, "version_too_old")), ServerState::VersionTooOld);
        assert_eq!(state_of(&api(503, "server_busy")), ServerState::Down);
        assert_eq!(state_of(&Fault::Net("x".into())), ServerState::Down);
        assert!(ServerState::SignedOut.token_dead() && ServerState::Removed.token_dead() && !ServerState::PlanRequired.token_dead());
    }

    #[test]
    fn the_config_never_shows_the_token() {
        let c = ServerCfg { base: "https://x".into(), token: "SECRET-TOKEN-VALUE".into(), device_id: "d".into(), allow_http: false, cursor: 3 };
        assert!(!format!("{c:?}").contains("SECRET-TOKEN-VALUE"));
        let p = Poll::Added { device_id: "d".into(), device_token: "SECRET-TOKEN-VALUE".into(), plan: "none".into() };
        assert!(!format!("{p:?}").contains("SECRET-TOKEN-VALUE"));
    }

    /// A tiny fake server on loopback for the way: it answers by path. Returns the address and a list of the request lines.
    fn fake(routes: impl Fn(&str, &str, &str) -> (u16, String) + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        let routes = Arc::new(routes);
        std::thread::spawn(move || {
            for stream in l.incoming() {
                let Ok(mut st) = stream else { break };
                let routes = routes.clone();
                let log = log2.clone();
                std::thread::spawn(move || {
                    let mut buf = vec![0u8; 64 * 1024];
                    let mut n = 0;
                    // Read the head and the body (the body is small in these tests).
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
                    let line = text.lines().next().unwrap_or("").to_string();
                    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                    let mut parts = line.split(' ');
                    let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
                    log.lock().unwrap().push(format!("{method} {path} {body}"));
                    let (status, out) = routes(&method, &path, &body);
                    let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n", out.len());
                    let _ = st.write_all(head.as_bytes());
                    let _ = st.write_all(out.as_bytes());
                });
            }
        });
        (addr, log)
    }

    fn cfg(base: &str) -> ServerCfg {
        ServerCfg { base: base.to_string(), token: "tok".to_string(), device_id: "me".to_string(), allow_http: true, cursor: 0 }
    }

    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        for _ in 0..100 {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("waited 10 s for: {what}");
    }

    #[test]
    fn it_receives_for_its_members_only_and_receipts_after_done() {
        let mine = [1u8; 16];
        let other = [2u8; 16];
        let a = b64_encode(&env(mine, 100, 7));
        let b = b64_encode(&env(other, 100, 8));
        let after_log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let al = after_log.clone();
        let (addr, _log) = fake(move |_m, path, _b| {
            if path == "/v1/me" || path.starts_with("/v1/me?") {
                return (200, r#"{"device_id":"me","plan":{"state":"active"},"devices":[{"device_id":"me","this":true,"label":"a","os":"linux"}]}"#.into());
            }
            if let Some(q) = path.strip_prefix("/v1/inbox?after=") {
                let after: u64 = q.split('&').next().unwrap().parse().unwrap();
                al.lock().unwrap().push(after.to_string());
                // Two messages, cursors 1 (for the other member) and 2 (for mine). The server returns them again until receipted.
                let msgs: Vec<String> = [(1u64, &b), (2u64, &a)]
                    .iter()
                    .filter(|(c, _)| *c > after)
                    .map(|(c, d)| format!(r#"{{"cursor":"{c}","message_id":"m{c}","from":"x","stored_hour_s":0,"data":"{d}"}}"#))
                    .collect();
                return (200, format!(r#"{{"messages":[{}],"next_cursor":"2","more":false}}"#, msgs.join(",")));
            }
            (404, r#"{"error":{"code":"not_found","message":"x"}}"#.into())
        });
        let mut way = ServerWay::start(&cfg(&addr), vec![mine], rng);
        let mut got = Vec::new();
        wait_for("the message for my member", || {
            got.extend(way.take().unwrap());
            !got.is_empty()
        });
        assert_eq!(got.len(), 1, "the message for the other member is dropped");
        assert_eq!(got[0].to, mine);
        assert_eq!(way.state(), ServerState::Ok);
        // Not done yet: the cursor stays below the pending message (cursor 2), so the server is not told it was received.
        assert_eq!(way.cursor(), 1);
        way.done(&got[0]).unwrap();
        assert_eq!(way.cursor(), 2);
        // The server is told only after the service has kept the cursor (a stop in between must not lower it).
        std::thread::sleep(Duration::from_millis(400));
        assert!(!after_log.lock().unwrap().iter().any(|a| a == "2"), "no receipt before the cursor is saved");
        way.saved(2);
        wait_for("a poll with the receipt", || after_log.lock().unwrap().iter().any(|a| a == "2"));
        assert!(way.take().unwrap().is_empty(), "no message is taken twice");
    }

    #[test]
    fn it_posts_to_every_other_pc_with_one_idem_key_and_drops_when_alone() {
        let mine = [1u8; 16];
        let posted: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let p2 = posted.clone();
        let (addr, _log) = fake(move |m, path, body| {
            if path == "/v1/me" || path.starts_with("/v1/me?") {
                return (200, r#"{"device_id":"me","plan":{"state":"trial","until_s":99},"devices":[{"device_id":"me","this":true},{"device_id":"p1"},{"device_id":"p2"}]}"#.into());
            }
            if path.starts_with("/v1/inbox") {
                return (200, r#"{"messages":[],"next_cursor":"0","more":false}"#.into());
            }
            if m == "POST" && path == "/v1/messages" {
                p2.lock().unwrap().push(body.to_string());
                return (200, r#"{"message_id":"e4","skipped":[]}"#.into());
            }
            (404, r#"{"error":{"code":"not_found","message":"x"}}"#.into())
        });
        let mut way = ServerWay::start(&cfg(&addr), vec![mine], rng);
        let e = env(mine, 300, 9);
        way.send(mine, &e).unwrap();
        wait_for("the post", || !posted.lock().unwrap().is_empty());
        let v: Value = serde_json::from_str(&posted.lock().unwrap()[0]).unwrap();
        assert_eq!(v["to"], json!(["p1", "p2"]), "every PC but this one");
        assert_eq!(b64_decode(v["data"].as_str().unwrap()).unwrap(), e);
        assert_eq!(v["idem_key"].as_str().unwrap().len(), 32);
        assert_eq!(way.plan(), Some(("trial".to_string(), Some(99))));
        wait_for("the queue is empty", || way.queued() == 0);
        // Wrong envelopes are refused at the door of the way.
        assert!(matches!(way.send(mine, &[0u8; 30]), Err(WayError::NotAnEnvelope)));
        assert!(matches!(way.send(mine, &vec![0u8; MAX_ENVELOPE + 1]), Err(WayError::TooBig)));
    }

    #[test]
    fn a_plan_error_is_a_state_and_a_dead_token_stops_the_way() {
        let mine = [1u8; 16];
        let code = Arc::new(Mutex::new(("402", "plan_required")));
        let c2 = code.clone();
        let (addr, _log) = fake(move |_m, path, _b| {
            let (status, name) = *c2.lock().unwrap();
            if (path == "/v1/me" || path.starts_with("/v1/me?")) || path.starts_with("/v1/inbox") {
                return (status.parse().unwrap(), format!(r#"{{"error":{{"code":"{name}","message":"x"}}}}"#));
            }
            (404, r#"{"error":{"code":"not_found","message":"x"}}"#.into())
        });
        let mut way = ServerWay::start(&cfg(&addr), vec![mine], rng);
        wait_for("plan_required", || way.state() == ServerState::PlanRequired);
        *code.lock().unwrap() = ("401", "device_removed");
        wait_for("removed", || way.state() == ServerState::Removed);
        assert!(way.state().token_dead());
        assert!(matches!(way.send(mine, &env(mine, 100, 1)), Err(WayError::Off)), "a dead token takes no more envelopes");
    }

    #[test]
    fn cursor_expired_asks_for_a_resync() {
        let mine = [1u8; 16];
        let (addr, _log) = fake(move |_m, path, _b| {
            if path == "/v1/me" || path.starts_with("/v1/me?") {
                return (200, r#"{"device_id":"me","plan":{"state":"active"},"devices":[{"device_id":"me","this":true}]}"#.into());
            }
            if path.starts_with("/v1/inbox?after=0") {
                return (410, r#"{"error":{"code":"cursor_expired","message":"x","next_cursor":"57"}}"#.into());
            }
            if path.starts_with("/v1/inbox") {
                return (200, r#"{"messages":[],"next_cursor":"57","more":false}"#.into());
            }
            (404, r#"{"error":{"code":"not_found","message":"x"}}"#.into())
        });
        let way = ServerWay::start(&cfg(&addr), vec![mine], rng);
        wait_for("the resync flag", || way.take_flags().1);
        wait_for("the new cursor", || way.cursor() == 57);
    }

    #[test]
    fn the_meeting_place_calls_follow_the_spec() {
        let mine = [1u8; 16];
        let (addr, log) = fake(move |m, path, _b| {
            if path == "/v1/me" || path.starts_with("/v1/me?") {
                return (200, r#"{"device_id":"me","plan":{"state":"active"},"devices":[{"device_id":"me","this":true}]}"#.into());
            }
            if path.starts_with("/v1/inbox") {
                return (200, r#"{"messages":[],"next_cursor":"0","more":false}"#.into());
            }
            match (m, path) {
                ("POST", "/v1/meet") => (200, r#"{"meet_id":"abc","expires_s":1}"#.into()),
                ("GET", "/v1/meet") => (200, r#"{"meets":[{"meet_id":"abc","expires_s":1}]}"#.into()),
                ("POST", "/v1/meet/abc") => (200, r#"{"n":1}"#.into()),
                ("GET", p) if p.starts_with("/v1/meet/abc?after=0") => (200, format!(r#"{{"messages":[{{"n":2,"from":"x","data":"{}"}}],"next_n":3}}"#, b64_encode(b"hi"))),
                ("GET", p) if p.starts_with("/v1/meet/abc?after=3") => (200, r#"{"messages":[],"next_n":3}"#.into()),
                ("DELETE", "/v1/meet/abc") => (200, r#"{"ok":true}"#.into()),
                _ => (404, r#"{"error":{"code":"not_found","message":"x"}}"#.into()),
            }
        });
        let mut way = ServerWay::start(&cfg(&addr), vec![mine], rng);
        let id = way.meet_open().unwrap();
        assert_eq!(way.meet_find().unwrap(), vec![id.clone()]);
        way.meet_send(&id, b"blob").unwrap();
        assert_eq!(way.meet_take(&id).unwrap(), vec![b"hi".to_vec()]);
        assert!(way.meet_take(&id).unwrap().is_empty(), "the next call asks after n 3");
        way.meet_close(&id);
        assert!(log.lock().unwrap().iter().any(|l| l.starts_with("DELETE /v1/meet/abc")));
    }

    #[test]
    fn sign_in_calls_parse_the_answers() {
        let (addr, _log) = fake(move |_m, path, _b| match path {
            "/v1/pc/start" => (200, r#"{"user_code":"ABCD-EFGH","poll_code":"pp","page":"https://x/account/add-pc?code=ABCD-EFGH","expires_in_s":600,"poll_every_s":5}"#.into()),
            "/v1/pc/poll" => (200, r#"{"state":"added","device_id":"d1","device_token":"t1","account_plan":"trial"}"#.into()),
            "/v1/me" => (402, r#"{"error":{"code":"plan_required","message":"x"}}"#.into()),
            _ => (404, r#"{"error":{"code":"not_found","message":"x"}}"#.into()),
        });
        let c = Client::new(Duration::from_secs(5), true);
        let s = pc_start(&c, &addr, "PC 1", "linux").unwrap();
        assert_eq!((s.user_code.as_str(), s.poll_every_s), ("ABCD-EFGH", 5));
        assert_eq!(pc_poll(&c, &addr, "pp").unwrap(), Poll::Added { device_id: "d1".into(), device_token: "t1".into(), plan: "trial".into() });
        assert_eq!(me(&c, &addr, "t").unwrap_err(), Fault::Api { status: 402, code: "plan_required".into() });
    }
}
