//! The account of the paid sync in the service (`spec/sync-server.md` sections 2 to 4, door E.7 `account.*`).
//!
//! The rules this file keeps:
//! - With no account, no call leaves the PC. The HTTPS client is made only inside the sign-in thread (after a person asked for a
//!   sign-in) and inside the server way (after an account is saved). `account.status` never calls the server.
//! - The service never opens a browser and never sees a password: it asks the server for a code, shows it, and polls for the
//!   token while the person signs in on the website. The token goes into the data file (`pulse_link::account_save`) and into
//!   no log, no event and no answer.
//! - The brain thread never waits for the server. The sign-in runs on a thread of its own; the server way has two.
//! - Signing out here deletes the token at once and tells the server on a thread, best effort. All data stays.

use super::linking::ServerEntry;
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_http::Client;
use pulse_link_ways::server::{self, PcStart, Poll, ServerState};
use pulse_types::account::*;
use pulse_types::error::ErrorCode;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::calls::{parse, to_value};

/// How often the service looks at a running sign-in, in ms (real clock).
const SIGN_IN_LOOK_MS: u64 = 1_000;

/// What the sign-in thread found. It holds the token for the short time between the thread and the brain, so there is no
/// `Debug` for it.
enum Outcome {
    Added { device_id: String, token: String, plan: String },
    Refused,
    Expired,
    Unreachable,
}

#[derive(Default)]
struct SignIn {
    start: Option<PcStart>,
    got_at: Option<Instant>,
    outcome: Option<Outcome>,
    cancel: bool,
}

#[derive(Default)]
struct Slot {
    signin: Option<Arc<Mutex<SignIn>>>,
    ended: Option<AccountEnded>,
}

/// The account state of the service: the server address of this build and, for each person, the running sign-in and why the
/// last one ended. The token itself is in the data file, and the way is in the link engine.
pub(crate) struct AccountEngine {
    server: Option<(String, bool)>,
    users: HashMap<[u8; 16], Slot>,
}

impl AccountEngine {
    pub(crate) fn new(server: Option<(String, bool)>) -> AccountEngine {
        AccountEngine { server, users: HashMap::new() }
    }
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

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn check_label(label: &str) -> Result<String, DoorError> {
    let l = label.trim();
    if l.is_empty() || l.chars().count() > 40 || l.chars().any(char::is_control) {
        return Err(DoorError::bad_field("label_bad", "label"));
    }
    Ok(l.to_string())
}

/// The sign-in thread: `pc/start`, then `pc/poll` until the person added the PC, refused, or the code died.
fn run_sign_in(slot: Arc<Mutex<SignIn>>, base: String, allow_http: bool, label: String) {
    let client = Client::new(Duration::from_secs(30), allow_http);
    let start = match server::pc_start(&client, &base, &label, this_os()) {
        Ok(s) => s,
        Err(_) => {
            lock(&slot).outcome = Some(Outcome::Unreachable);
            return;
        }
    };
    // With a Google client (a release build, or a development build with PULSE_GOOGLE_CLIENT_ID), the person signs in with Google in the
    // browser, and the id token adds this PC to the account. With none (a test setup), the page of the server does it, as before.
    let google = pulse_http::google_client();
    let (poll_code, every, end) = (start.poll_code.clone(), Duration::from_secs(start.poll_every_s), Instant::now() + Duration::from_secs(start.expires_in_s));
    {
        let mut g = lock(&slot);
        g.got_at = Some(Instant::now());
        // With Google the page is the Google address, which the Google step sets as soon as the loopback port is open.
        if google.is_none() {
            g.start = Some(start.clone());
        }
    }
    if let Some((client_id, secret)) = google {
        if let Err(o) = google_step(&slot, &client, &base, &client_id, secret.as_deref(), &start, end) {
            if let Some(o) = o {
                lock(&slot).outcome = Some(o);
            }
            return;
        }
    }
    let mut wait = Duration::from_secs(1);
    loop {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if lock(&slot).cancel {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        wait = every;
        if Instant::now() >= end {
            lock(&slot).outcome = Some(Outcome::Expired);
            return;
        }
        let out = match server::pc_poll(&client, &base, &poll_code) {
            Ok(Poll::Added { device_id, device_token, plan }) => Some(Outcome::Added { device_id, token: device_token, plan }),
            Ok(Poll::Refused) => Some(Outcome::Refused),
            Ok(Poll::Expired) => Some(Outcome::Expired),
            // Waiting, or a call that did not get through: ask again at the next turn, until the code dies.
            Ok(Poll::Waiting) | Err(_) => None,
        };
        if let Some(o) = out {
            let mut g = lock(&slot);
            if !g.cancel {
                g.outcome = Some(o);
            }
            return;
        }
    }
}

/// The Google step: the page of Google goes into the sign-in (the shell opens it), then the loopback waits for the code, the code is
/// traded for the id token, and the token goes to the server with the poll code. `Err(None)` means cancelled. The id token lives only
/// in this function: no log, no field, no error text.
fn google_step(
    slot: &Arc<Mutex<SignIn>>,
    client: &Client,
    base: &str,
    client_id: &str,
    secret: Option<&str>,
    start: &PcStart,
    end: Instant,
) -> Result<(), Option<Outcome>> {
    let poll_code = start.poll_code.as_str();
    let flow = match super::google::Flow::new() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("pulse-service: the loopback port for the Google sign-in could not open ({:?})", e.kind());
            return Err(Some(Outcome::Unreachable));
        }
    };
    // The page that the shell opens is the Google address; there is no code to show.
    lock(slot).start = Some(PcStart { page: flow.auth_url(client_id), user_code: String::new(), ..start.clone() });
    let code = match flow.wait_code(end, &|| lock(slot).cancel) {
        Ok(c) => c,
        Err(super::google::Stop::Cancelled) => return Err(None),
        Err(super::google::Stop::Refused) => return Err(Some(Outcome::Refused)),
        Err(super::google::Stop::TimedOut) => return Err(Some(Outcome::Expired)),
        Err(super::google::Stop::Io) => return Err(Some(Outcome::Unreachable)),
    };
    // Google's token call is always HTTPS, whatever the setting for the server of a test setup.
    let https = Client::new(Duration::from_secs(30), false);
    let form = super::google::token_form(client_id, secret, &code, &flow.verifier, flow.port);
    let answer = https.request("POST", pulse_http::GOOGLE_TOKEN_URL, &[("Content-Type", "application/x-www-form-urlencoded")], Some(form.as_bytes()), 64 * 1024);
    let id_token = match answer {
        Ok(a) if a.status == 200 => super::google::id_token_of(&a.body),
        Ok(a) => {
            eprintln!("pulse-service: Google refused the code (status {})", a.status);
            None
        }
        Err(e) => {
            eprintln!("pulse-service: the Google token call failed ({e})");
            return Err(Some(Outcome::Unreachable));
        }
    };
    let Some(id_token) = id_token else { return Err(Some(Outcome::Refused)) };
    match server::google_sign_in(client, base, &id_token, poll_code) {
        Ok(()) => Ok(()),
        Err(server::Fault::Net(_)) => Err(Some(Outcome::Unreachable)),
        Err(e) => {
            eprintln!("pulse-service: the server did not take the Google sign-in ({e})");
            Err(Some(Outcome::Refused))
        }
    }
}

fn plain_not_available(why: &str) -> DoorError {
    let mut e = DoorError::new(ErrorCode::NotAvailable);
    e.detail = Some(why.to_string());
    e
}

impl Brain {
    fn account_slot(&mut self, uuid: &[u8; 16]) -> &mut Slot {
        self.account.users.entry(*uuid).or_default()
    }

    fn account_sync_word(&self, uuid: &[u8; 16]) -> AccountSync {
        match self.link.users.get(uuid).and_then(|e| e.server.as_ref()).map(|s| s.way.state()) {
            None => AccountSync::Off,
            Some(ServerState::Ok) => AccountSync::Ok,
            Some(ServerState::Connecting) => AccountSync::Connecting,
            Some(ServerState::PlanRequired) => AccountSync::PlanRequired,
            Some(ServerState::VersionTooOld) => AccountSync::VersionTooOld,
            // A dead token is handled at the next look (the account is deleted); until then it is a fault of the link.
            Some(ServerState::Down | ServerState::SignedOut | ServerState::Removed | ServerState::CloneSuspected) => AccountSync::Down,
        }
    }

    fn account_status_result(&self, m: Moment) -> Result<AccountStatusResult, DoorError> {
        let uuid = self.link_uuid()?;
        let acct = pulse_link::account_load(&self.store, &uuid).map_err(|e| self.link_fault("could not read the account", e))?;
        let slot = self.account.users.get(&uuid);
        let signin = slot.and_then(|s| s.signin.as_ref());
        let (state, sign_in) = if acct.is_some() {
            (AccountState::SignedIn, None)
        } else if let Some(si) = signin {
            let g = lock(si);
            let info = match (&g.start, g.got_at) {
                (Some(s), Some(at)) => {
                    let left = Duration::from_secs(s.expires_in_s).saturating_sub(at.elapsed());
                    Some(AccountSignIn {
                        user_code: s.user_code.clone(),
                        page: s.page.clone(),
                        expires: Stamp { utc_ms: m.utc_ms + left.as_millis() as i64, offset_min: m.offset_min },
                    })
                }
                _ => None,
            };
            (AccountState::SigningIn, info)
        } else {
            (AccountState::SignedOut, None)
        };
        let plan = acct.as_ref().map(|a| AccountPlan {
            state: a.plan_state.clone(),
            until: a.plan_until_s.map(|s| Stamp { utc_ms: s.saturating_mul(1000), offset_min: m.offset_min }),
        });
        let pcs = self.link.users.get(&uuid).and_then(|e| e.server.as_ref()).filter(|s| s.way.plan().is_some()).map(|s| u32::try_from(s.way.peer_count()).unwrap_or(u32::MAX));
        Ok(AccountStatusResult {
            available: self.account.server.is_some(),
            state,
            sync: if acct.is_some() { self.account_sync_word(&uuid) } else { AccountSync::Off },
            sign_in,
            plan,
            pcs,
            ended: slot.and_then(|s| s.ended),
        })
    }

    pub(crate) fn account_status_call(&self, m: Moment) -> CallResult {
        to_value(&self.account_status_result(m)?)
    }

    pub(crate) fn account_sign_in_call(&mut self, params: Value, m: Moment) -> CallResult {
        let p: AccountSignInParams = parse(params)?;
        if let Some(l) = &p.label {
            check_label(l)?;
        }
        let Some((base, allow_http)) = self.account.server.clone() else {
            return Err(plain_not_available("this build has no sync server address"));
        };
        let uuid = self.link_uuid()?;
        if pulse_link::account_load(&self.store, &uuid).map_err(|e| self.link_fault("could not read the account", e))?.is_some() {
            return Err(DoorError::bad_params("already_signed_in"));
        }
        let label = match p.label {
            Some(l) => check_label(&l)?,
            None => check_label(&pulse_link::this_pc_label(&self.store).map_err(|e| self.link_fault("could not read the label of this PC", e))?)?,
        };
        // A new sign-in replaces one that still runs: the old thread stops at its next look.
        let slot = self.account_slot(&uuid);
        if let Some(old) = slot.signin.take() {
            lock(&old).cancel = true;
        }
        slot.ended = None;
        let si = Arc::new(Mutex::new(SignIn::default()));
        slot.signin = Some(si.clone());
        let spawned = std::thread::Builder::new().name("pulse-sign-in".into()).spawn(move || run_sign_in(si, base, allow_http, label));
        if let Err(e) = spawned {
            self.log.error("could not start the sign-in thread", Some(&e));
            self.account_slot(&uuid).signin = None;
            return Err(DoorError::internal());
        }
        to_value(&self.account_status_result(m)?)
    }

    pub(crate) fn account_sign_out_call(&mut self, m: Moment) -> CallResult {
        let uuid = self.link_uuid()?;
        let acct = pulse_link::account_load(&self.store, &uuid).map_err(|e| self.link_fault("could not read the account", e))?;
        let slot = self.account_slot(&uuid);
        if let Some(old) = slot.signin.take() {
            lock(&old).cancel = true;
        }
        slot.ended = None;
        if let Some(a) = acct {
            // The token is deleted here first: whatever the server says, this PC no longer syncs.
            pulse_link::account_clear(&mut self.store, &uuid).map_err(|e| self.link_fault("could not sign out", e))?;
            if let Some(e) = self.link.users.get_mut(&uuid) {
                e.server = None;
            }
            self.log.info("signed out of the sync account on this PC");
            // The server is told on a thread (best effort): a PC that is offline is signed out here all the same.
            let allow_http = a.server.starts_with("http://");
            let spawned = std::thread::Builder::new().name("pulse-sign-out".into()).spawn(move || {
                let client = Client::new(Duration::from_secs(20), allow_http);
                if let Err(e) = server::sign_out(&client, &a.server, &a.token) {
                    eprintln!("pulse-service: the server was not told about the sign-out ({e}); the token is deleted here");
                }
            });
            if let Err(e) = spawned {
                self.log.error("could not start the sign-out thread", Some(&e));
            }
        }
        to_value(&self.account_status_result(m)?)
    }

    /// The moment of the next look at a running sign-in, for the one timer (real clock only).
    pub(crate) fn account_wake(&self) -> Option<u64> {
        if !self.clock.is_real() {
            return None;
        }
        let uuid = self.link_uuid().ok()?;
        self.account.users.get(&uuid)?.signin.as_ref()?;
        Some(self.now().mono_ms + SIGN_IN_LOOK_MS)
    }

    /// One look at the account of the current person: a sign-in that ended, the state of the server way, the plan and the cursor
    /// that go into the data file, and a token that the server killed. True when something changed.
    pub(crate) fn account_step(&mut self, _now: u64) -> bool {
        let Ok(uuid) = self.link_uuid() else { return false };
        let m = self.now();
        let mut did = false;
        // 1. A sign-in that ended.
        let outcome = self.account.users.get(&uuid).and_then(|s| s.signin.clone()).and_then(|si| lock(&si).outcome.take());
        if let Some(o) = outcome {
            did = true;
            self.account_slot(&uuid).signin = None;
            match o {
                Outcome::Added { device_id, token, plan } => {
                    let base = self.account.server.as_ref().map(|s| s.0.clone()).unwrap_or_default();
                    let account = pulse_link::Account { server: base, device_id, token, cursor: 0, plan_state: plan, plan_until_s: None, added_ms: m.utc_ms };
                    if let Err(e) = pulse_link::account_save(&mut self.store, &uuid, &account) {
                        self.log.error("could not keep the account", Some(&e));
                        self.account_slot(&uuid).ended = Some(AccountEnded::Unreachable);
                    } else {
                        self.log.info("signed in to the sync account on this PC");
                        if !self.link.enabled {
                            match pulse_link::this_pc_label(&self.store).and_then(|l| pulse_link::enable(&mut self.store, &uuid, &l, m.utc_ms)) {
                                Ok(_) => self.link.enabled = true,
                                Err(e) => self.log.error("could not switch linking on after the sign-in", Some(&e)),
                            }
                        }
                        self.link_ensure_ways(&uuid);
                        if let Some(e) = self.link.users.get_mut(&uuid) {
                            e.next_mono = 0;
                        }
                    }
                }
                Outcome::Refused => self.account_slot(&uuid).ended = Some(AccountEnded::Refused),
                Outcome::Expired => self.account_slot(&uuid).ended = Some(AccountEnded::Expired),
                Outcome::Unreachable => self.account_slot(&uuid).ended = Some(AccountEnded::Unreachable),
            }
        }
        // 2. The server way: a dead token, the flags, what to keep.
        let (state, flags, cursor, plan) = match self.link.users.get(&uuid).and_then(|e| e.server.as_ref()) {
            Some(ServerEntry { way, .. }) => (way.state(), way.take_flags(), way.cursor(), way.plan()),
            None => return did,
        };
        if state.token_dead() {
            let why = match state {
                ServerState::Removed => AccountEnded::Removed,
                ServerState::CloneSuspected => AccountEnded::Clone,
                _ => AccountEnded::SignedOutByServer,
            };
            // The token is dead on the server: delete it here. All data stays; self-linking goes on.
            if let Err(e) = pulse_link::account_clear(&mut self.store, &uuid) {
                self.log.error("could not delete a dead token", Some(&e));
            }
            if let Some(e) = self.link.users.get_mut(&uuid) {
                e.server = None;
            }
            self.account_slot(&uuid).ended = Some(why);
            self.log.warning("the sync server no longer accepts the token of this PC; signed out here");
            return true;
        }
        let (recovered, resync) = flags;
        if recovered {
            // The server is back: send again what waits, and ask the members for what we missed (spec/linking.md 4.4).
            if let Some(e) = self.link.users.get_mut(&uuid) {
                e.sent_at_ms = 0;
                e.asked.clear();
                e.next_mono = 0;
            }
            did = true;
        }
        if resync {
            // L5: the server dropped messages for this PC (30 days, a full store, or a plan that came back).
            match pulse_link::member_infos(&self.store) {
                Ok(members) => {
                    for member in members.iter().filter(|x| x.state == pulse_link::MemberState::Active) {
                        match pulse_link::request_resync(&self.store, &uuid, &member.member_id, "gap", 0, m.utc_ms) {
                            Ok(env) => {
                                self.link_send_env(&uuid, &env);
                            }
                            Err(e) => self.log.error("could not make a resync request", Some(&e)),
                        }
                    }
                }
                Err(e) => self.log.error("could not read the members", Some(&e)),
            }
            did = true;
        }
        // Keep the cursor and the plan when one changed.
        let (saved_cursor, saved_plan) = self.link.users.get(&uuid).and_then(|e| e.server.as_ref()).map(|s| (s.saved_cursor, s.saved_plan.clone())).unwrap_or_default();
        if cursor != saved_cursor || plan.is_some() && plan != saved_plan {
            let (pstate, puntil) = match &plan {
                Some((s, u)) => (s.clone(), *u),
                None => ("none".to_string(), None),
            };
            let keep_plan = plan.is_some();
            let res = match pulse_link::account_load(&self.store, &uuid) {
                Ok(Some(a)) => {
                    let (ps, pu) = if keep_plan { (pstate.as_str(), puntil) } else { (a.plan_state.as_str(), a.plan_until_s) };
                    pulse_link::account_update_state(&mut self.store, &uuid, cursor, ps, pu)
                }
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(e) = res {
                self.log.error("could not keep the cursor of the sync account", Some(&e));
            } else if let Some(s) = self.link.users.get_mut(&uuid).and_then(|e| e.server.as_mut()) {
                s.saved_cursor = cursor;
                // The way may tell the server now: a stop from here on restarts at this cursor or a higher one.
                s.way.saved(cursor);
                if keep_plan {
                    s.saved_plan = plan;
                }
            }
        }
        did
    }
}
