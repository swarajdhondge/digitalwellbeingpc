//! Remote control and family mode across PCs (`spec/linking.md` sections 6.7, 11 and 12).
//!
//! A `control` is one of the few remote controls. It travels as a locked envelope of the sync core (`pulse-link`, kind 5)
//! and runs here as the door caller `linked_device`, through the same code as a local call, so the caller lists, the family
//! lock and the alerts of the door hold the same way. This file holds the rules of the control. The members are the
//! `link_member` rows of `pulse-link`; what waits for a PC that is off, the ids that ran, the time of the last change of each
//! rule and the notes of a start and its stop are rows of the data file too (`link_control`, `link_seen`, `link_rule_stamp`,
//! `link_control_note`; data-format 14). The ways of an earlier step carry the envelopes (`linking.rs`).

use super::change::parse_change;
use super::*;
use crate::errors::DoorError;
use pulse_core::rules::{alerts::args as alert_args, AlertDraft};
use pulse_link::{Kind, LinkError};
use pulse_types::error::ErrorCode;
use pulse_types::model::CallerKind;
use pulse_types::registry::{find_call, CallSpec};
use pulse_types::session::CallClass;
use serde::Deserialize;
use serde_json::json;

/// What the other PC is to this one (`link.start` `kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberKind {
    /// The other PC is a PC of the same person.
    SelfLink,
    /// The other PC is my parent's: I am the child there.
    Parent,
    /// The other PC is my child's: I am the parent here.
    Child,
}

impl From<MemberKind> for Kind {
    fn from(k: MemberKind) -> Kind {
        match k {
            MemberKind::SelfLink => Kind::SelfLink,
            MemberKind::Parent => Kind::MyParent,
            MemberKind::Child => Kind::MyChild,
        }
    }
}

/// A member to add: its public card (`Card::to_json`) as the other side gave it. The pairing with a code is not
/// built; until it is, a test pairing exchanges the cards of two PCs by hand.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub card: Value,
    pub kind: MemberKind,
    /// The member (32 hex digits) that introduced this one (`spec/linking.md` 4.6). Such a member is not confirmed.
    pub introduced_by: Option<String>,
}

/// One control (`spec/linking.md` 6.7). `control_id` is 32 lower-case hex digits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Control {
    pub control_id: String,
    pub call: String,
    pub params: Value,
    pub made_ms: i64,
    #[serde(default)]
    pub valid_until_ms: Option<i64>,
    #[serde(default)]
    pub stops: Option<String>,
    /// True only when a PIN session was open on the sending PC (11.3).
    #[serde(default)]
    pub pin_session: bool,
}

impl Control {
    fn to_json(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.insert("v".to_string(), json!(1));
        }
        v
    }
}

/// A sealed control that waits for a member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub control_id: String,
    pub env: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The change ran here and the alert was raised.
    Applied,
    /// A newer change of the same rule is here: this one changed nothing.
    Superseded,
    /// The control ran before: it changed nothing.
    Duplicate,
    /// The control came after its time: nothing ran, an alert says so.
    TooLate,
    /// A stop that came before its start is kept; a start that was stopped is dropped.
    Dropped,
}

pub enum LinkReq {
    /// Switch linking on for the person (once) and give this PC's public card.
    MyCard { label: String },
    AddMember(Member),
    /// Mark a member removed (a person removed it here). Also removes the members that it introduced and that no person
    /// confirmed (`spec/linking.md` 12 step 4).
    RemoveMember(String),
    /// An envelope that came from a way: apply it. For a control the answer holds the outcome and the ack.
    Receive { env: Vec<u8> },
    /// A control for a member: it is sealed and kept until the member acks it. The checks of the sending side hold.
    Queue { to: String, control: Control },
    /// What a PC with a modified program could send: a sealed control with no check of the sending side. For tests of the
    /// receiving side. Nothing is kept.
    Forge { to: String, control: Control },
    /// The sealed controls that wait for a member (they stay until its ack comes).
    Take { to: String },
    Counters,
}

#[derive(Debug, PartialEq)]
pub enum LinkAnswer {
    Done,
    Card(Value),
    /// What `Receive` did: the outcome of a control (none for other messages) and the envelopes for the sender.
    Handled { outcome: Option<Outcome>, replies: Vec<Vec<u8>> },
    Env(Vec<u8>),
    Taken(Vec<Waiting>),
    Counters { refused: u64, applied: u64, waiting: usize },
}

/// What the service did with one envelope: the outcome (an error when it was refused) and the envelopes to send back.
pub(crate) struct Handled {
    pub outcome: Result<Option<Outcome>, DoorError>,
    pub replies: Vec<Vec<u8>>,
    /// The envelope was a good message from an active member (also a control that was refused): the way may delete it. False
    /// for an envelope that could not be opened or came from a stranger or a removed member.
    pub consumed: bool,
}

/// The calls that may run from another PC: the change calls whose callers list `linked_device` (door H). A read is not
/// among them: there is no remote read (`spec/linking.md` 11.1).
fn remote_spec(call: &str) -> Option<&'static CallSpec> {
    find_call(call).filter(|s| s.class == CallClass::Change && s.callers.contains(&CallerKind::LinkedDevice))
}

/// A short label of the change, for the alert. It shows the change and nothing more.
fn what_of(c: &Control) -> String {
    let p = &c.params;
    match c.call.as_str() {
        "limit.put" => format!("{}, {} minutes a day", p["app"].as_str().unwrap_or(""), p["daily_minutes"]),
        "limit.delete" => format!("{}, limit removed", p["app"].as_str().unwrap_or("")),
        "focus.start" => format!("focus session, {} minutes", p["minutes"]),
        "focus.stop" => "focus session stopped".to_string(),
        other => other.to_string(),
    }
}

/// The rule that a control changes, for the "last change wins" rule. Controls of one rule share a key.
fn rule_key(c: &Control) -> Option<String> {
    match c.call.as_str() {
        "limit.put" | "limit.delete" => Some(format!("limit:{}", c.params["app"].as_str().unwrap_or(""))),
        "focus.start" | "focus.stop" => None,
        other => Some(other.to_string()),
    }
}

fn id_of(text: &str) -> Option<[u8; 16]> {
    pulse_link::member_from_hex(text)
}

impl Brain {
    /// A fault of the link store inside a call: log it, answer `internal` (or `bad_params` for a thing the caller got wrong).
    pub(crate) fn link_fault(&self, what: &str, e: LinkError) -> DoorError {
        match e {
            LinkError::Bad(reason) => {
                self.log.warning(&format!("{what}: {reason}"));
                DoorError::bad_params("link_refused")
            }
            LinkError::NotLinked => DoorError::not_allowed("not_linked"),
            other => {
                self.log.error(what, Some(&other));
                DoorError::internal()
            }
        }
    }

    pub(crate) fn link_uuid(&self) -> Result<[u8; 16], DoorError> {
        pulse_link::user_uuid(&self.store, self.user.store_id).map_err(|e| self.link_fault("could not read the person", e))
    }

    pub(crate) fn link_request(&mut self, req: LinkReq) -> Result<LinkAnswer, DoorError> {
        match req {
            LinkReq::MyCard { label } => {
                let uuid = self.link_uuid()?;
                let m = self.now();
                let card = pulse_link::enable(&mut self.store, &uuid, &label, m.utc_ms).map_err(|e| self.link_fault("could not switch linking on", e))?;
                self.link.enabled = true;
                Ok(LinkAnswer::Card(card.to_json()))
            }
            LinkReq::AddMember(m) => {
                let uuid = self.link_uuid()?;
                let now = self.now();
                let card = pulse_link::Card::from_json(&m.card).map_err(|e| self.link_fault("the card of the new member is bad", e))?;
                let intro = match &m.introduced_by {
                    Some(t) => Some(id_of(t).ok_or_else(|| DoorError::bad_params("introduced_by"))?),
                    None => None,
                };
                pulse_link::add_member_from(&mut self.store, &uuid, &card, m.kind.into(), now.utc_ms, intro).map_err(|e| self.link_fault("could not add a member", e))?;
                Ok(LinkAnswer::Done)
            }
            LinkReq::RemoveMember(id) => {
                self.link_remove_one(&id)?;
                Ok(LinkAnswer::Done)
            }
            LinkReq::Receive { env } => {
                let h = self.link_handle(&env);
                h.outcome.map(|outcome| LinkAnswer::Handled { outcome, replies: h.replies })
            }
            LinkReq::Queue { to, control } => {
                let uuid = self.link_uuid()?;
                let to = id_of(&to).ok_or_else(|| DoorError::not_allowed("unknown_member"))?;
                let member = self.link_member(&to)?;
                if member.state != pulse_link::MemberState::Active {
                    self.link.refused += 1;
                    return Err(DoorError::not_allowed("member_removed"));
                }
                let Some(spec) = remote_spec(&control.call) else {
                    self.link.refused += 1;
                    return Err(DoorError::not_allowed("not_remote"));
                };
                // The parent's side: a locked rule of a child needs the PIN session here (spec 11.3).
                if member.kind == Kind::MyChild && spec.family_lock && !control.pin_session {
                    self.link.refused += 1;
                    return Err(DoorError::new(ErrorCode::PinRequired));
                }
                let now = self.now();
                pulse_link::send_control(&mut self.store, &uuid, &to, &control.to_json(), now.utc_ms).map_err(|e| self.link_fault("could not seal a control", e))?;
                Ok(LinkAnswer::Done)
            }
            LinkReq::Forge { to, control } => {
                let uuid = self.link_uuid()?;
                let to = id_of(&to).ok_or_else(|| DoorError::not_allowed("unknown_member"))?;
                let now = self.now();
                let env = pulse_link::seal_control(&self.store, &uuid, &to, &control.to_json(), now.utc_ms).map_err(|e| self.link_fault("could not seal a control", e))?;
                Ok(LinkAnswer::Env(env))
            }
            LinkReq::Take { to } => {
                let to = id_of(&to).ok_or_else(|| DoorError::not_allowed("unknown_member"))?;
                let member = self.link_member(&to)?;
                if member.state != pulse_link::MemberState::Active {
                    return Err(DoorError::not_allowed("member_removed"));
                }
                let list = pulse_link::waiting_controls(&self.store, &to).map_err(|e| self.link_fault("could not read the waiting controls", e))?;
                Ok(LinkAnswer::Taken(list.into_iter().map(|(control_id, env)| Waiting { control_id, env }).collect()))
            }
            LinkReq::Counters => {
                let waiting = pulse_link::waiting_count(&self.store).map_err(|e| self.link_fault("could not count the waiting controls", e))?;
                Ok(LinkAnswer::Counters { refused: self.link.refused, applied: self.link.applied, waiting: usize::try_from(waiting).unwrap_or(0) })
            }
        }
    }

    /// One member by id, from the link tables.
    pub(crate) fn link_member(&self, id: &[u8; 16]) -> Result<pulse_link::MemberInfo, DoorError> {
        let all = pulse_link::member_infos(&self.store).map_err(|e| self.link_fault("could not read the members", e))?;
        all.into_iter().find(|m| &m.member_id == id).ok_or_else(|| DoorError::not_allowed("unknown_member"))
    }

    /// Remove one member and what that takes with it (`spec/linking.md` 12). Its folder goes too.
    ///
    /// A person removes one PC of the group from this PC (spec/linking.md 12 steps 3 and 5): the other PCs of the person are told
    /// (`removed` and a roster, kept until acked) and the mailbox of the PC on the server is deleted. A PC that leaves the group
    /// does not come here: `pulse_link::leave_group`.
    pub(crate) fn link_remove_one(&mut self, id_text: &str) -> Result<(), DoorError> {
        let id = id_of(id_text).ok_or_else(|| DoorError::not_allowed("unknown_member"))?;
        let member = self.link_member(&id)?;
        if member.state != pulse_link::MemberState::Active {
            return Err(DoorError::not_allowed("member_removed"));
        }
        let now = self.now();
        let before = self.link_active_ids()?;
        pulse_link::remove_member(&mut self.store, &id, now.utc_ms).map_err(|e| self.link_fault("could not remove a member", e))?;
        self.link_forget_ways_of_removed();
        // The members that went with it (the ones it introduced and nobody confirmed) are told too.
        let after = self.link_active_ids()?;
        let removed: Vec<[u8; 16]> = before.into_iter().filter(|b| !after.contains(b)).collect();
        let uuid = self.link_uuid()?;
        pulse_link::announce_removed(&mut self.store, &uuid, &removed, now.utc_ms).map_err(|e| self.link_fault("could not tell the other PCs about a removal", e))?;
        if let Some(e) = self.link.users.get_mut(&uuid) {
            e.next_mono = 0; // look at the ways at the next step: the events go out at once
        }
        self.link_server_forget(&removed);
        Ok(())
    }

    fn link_active_ids(&self) -> Result<Vec<[u8; 16]>, DoorError> {
        let infos = pulse_link::member_infos(&self.store).map_err(|e| self.link_fault("could not read the members", e))?;
        Ok(infos.into_iter().filter(|m| m.state == pulse_link::MemberState::Active).map(|m| m.member_id).collect())
    }

    /// The mailbox half of removing a PC (spec/sync-server.md L8): the server deletes the device of each removed PC, when this PC
    /// has an account and knows the device (`server_map`, spec/linking.md L11). Best effort on a thread, like the sign-out. A PC
    /// with no known device is named in the log: the person removes it on the website.
    pub(crate) fn link_server_forget(&mut self, removed: &[[u8; 16]]) {
        let Ok(uuid) = self.link_uuid() else { return };
        let account = match pulse_link::account_load(&self.store, &uuid) {
            Ok(Some(a)) => a,
            Ok(None) => return,
            Err(e) => {
                self.log.error("could not read the account to remove a PC from the server", Some(&e));
                return;
            }
        };
        for id in removed {
            let device = match pulse_link::server_device_of(&self.store, id) {
                Ok(Some(d)) => d,
                Ok(None) => {
                    self.log.warning("a removed PC told this PC no server device; it stays on the account until it is removed on the website");
                    continue;
                }
                Err(e) => {
                    self.log.error("could not read the server device of a removed PC", Some(&e));
                    continue;
                }
            };
            if device == account.device_id {
                continue;
            }
            let (server, token) = (account.server.clone(), account.token.clone());
            let allow_http = server.starts_with("http://");
            let spawned = std::thread::Builder::new().name("pulse-remove-device".into()).spawn(move || {
                let client = pulse_http::Client::new(std::time::Duration::from_secs(20), allow_http);
                if let Err(e) = pulse_link_ways::server::remove_device(&client, &server, &token, &device) {
                    eprintln!("pulse-service: the server did not remove a PC ({e}); remove it on the website");
                }
            });
            if let Err(e) = spawned {
                self.log.error("could not start the thread that removes a PC from the server", Some(&e));
            }
        }
    }

    /// Open an envelope that came from a way and handle it. A control runs through the door; every outcome of a control,
    /// also a refusal, is acked, so the sender does not keep it for ever.
    pub(crate) fn link_handle(&mut self, env: &[u8]) -> Handled {
        let uuid = match self.link_uuid() {
            Ok(u) => u,
            Err(e) => return Handled { outcome: Err(e), replies: Vec::new(), consumed: false },
        };
        let m = self.now();
        let today = local_day(m.utc_ms, m.offset_min);
        let got = match pulse_link::receive_family(&mut self.store, &uuid, m.utc_ms, today, env, self.user.family.on) {
            Ok(g) => g,
            Err(e) => {
                self.link.refused += 1;
                return Handled { outcome: Err(self.link_fault("could not apply a link message", e)), replies: Vec::new(), consumed: false };
            }
        };
        use pulse_link::Received as R;
        match got {
            R::Dropped(why) => {
                self.link.refused += 1;
                let reason = match why {
                    "sender removed" => "member_removed",
                    "unknown sender" => "unknown_member",
                    _ => "dropped",
                };
                Handled { outcome: Err(DoorError::not_allowed(reason)), replies: Vec::new(), consumed: false }
            }
            R::Applied { report, replies } => {
                if report.rows_new > 0 || report.rows_deleted > 0 || report.tombstones_new > 0 {
                    self.maybe_usage_changed(m, false);
                }
                // A goal, limit or rule that came in a bundle is in the data file: the engines read it now, the screens hear of it,
                // and the person is told which PC changed it (spec 8.4, 11.1).
                if report.rule_changes > 0 {
                    self.link_rules_arrived(&report.sender, m);
                }
                Handled { outcome: Ok(None), replies, consumed: true }
            }
            R::Acked => Handled { outcome: Ok(None), replies: Vec::new(), consumed: true },
            R::ResyncAnswered { replies } => Handled { outcome: Ok(None), replies, consumed: true },
            R::Event { removed, left, replies } => {
                if !removed.is_empty() || !left.is_empty() {
                    // Another PC of the person removed these, or they left: their folders go. A removed PC loses its mailbox too
                    // (12 steps 3 and 5); a PC that left keeps its own.
                    self.link_forget_ways_of_removed();
                }
                if !removed.is_empty() {
                    self.link_server_forget(&removed);
                }
                Handled { outcome: Ok(None), replies, consumed: true }
            }
            R::Note { from, kind, body, replies } => {
                let result = self.dashboards_from_note(&from, kind, &body, m);
                if result.is_err() {
                    self.link.refused += 1;
                }
                Handled { outcome: result.map(|()| None), replies, consumed: true }
            }
            R::Control { from, kind, body, mut replies } => {
                let result = self.link_run_control(&from, kind, &body);
                if result.is_err() {
                    self.link.refused += 1;
                }
                if let Some(cid) = body.get("control_id").and_then(|v| v.as_str()).and_then(id_of) {
                    match pulse_link::ack_control(&self.store, &uuid, &from, &cid, m.utc_ms) {
                        Ok(ack) => replies.push(ack),
                        Err(e) => self.log.error("could not make the ack of a control", Some(&e)),
                    }
                }
                Handled { outcome: result.map(Some), replies, consumed: true }
            }
        }
    }

    /// The rules of this person changed by a bundle of member `from`.
    fn link_rules_arrived(&mut self, from: &[u8; 16], m: Moment) {
        if let Err(e) = self.reload_engines(self.user.store_id, m) {
            self.log.error(&format!("could not load the rules that another PC sent: {e:?}"), None);
            return;
        }
        let rules = self.rules_at(m);
        self.emit(Topic::RulesChanged, &RulesChanged { rules, changed_by: CallerKind::LinkedDevice });
        let label = self.link_member(from).map(|x| x.label).unwrap_or_default();
        self.raise_link_alert(AlertKind::LinkedChange, "Link_ChangeTitle", "Link_ChangeBody", &label, "a goal, limit or rule", m);
    }

    fn link_seen(&mut self, id: &[u8; 16], now_ms: i64) -> Result<(), DoorError> {
        pulse_link::mark_control_seen(&mut self.store, id, now_ms).map_err(|e| self.link_fault("could not note a control", e))
    }

    fn link_read<T>(&self, r: Result<T, LinkError>) -> Result<T, DoorError> {
        r.map_err(|e| self.link_fault("could not read the state of a control", e))
    }

    /// Run a control that came from member `from`. A refusal changes nothing, here or on any other PC.
    fn link_run_control(&mut self, from: &[u8; 16], kind: Kind, body: &Value) -> Result<Outcome, DoorError> {
        let c: Control = serde_json::from_value(body.clone()).map_err(|_| DoorError::bad_params("control"))?;
        let cid = id_of(&c.control_id).ok_or_else(|| DoorError::bad_params("control_id"))?;
        let member = self.link_member(from)?;
        if member.state != pulse_link::MemberState::Active {
            return Err(DoorError::not_allowed("member_removed"));
        }
        let spec = remote_spec(&c.call).ok_or_else(|| DoorError::not_allowed("not_remote"))?;
        if self.link_read(pulse_link::control_seen(&self.store, &cid))? {
            return Ok(Outcome::Duplicate);
        }
        // The child's PC: a locked rule from a parent needs the PIN session on the parent's side (spec 11.2).
        if kind == Kind::MyParent && spec.family_lock && !c.pin_session {
            return Err(DoorError::new(ErrorCode::PinRequired));
        }
        // Family mode (spec 4.5): a locked rule from a self member whose PC is not in family mode is the child's own second PC
        // reaching round the lock. It needs no PIN there, so it is refused here.
        if kind == Kind::SelfLink && spec.family_lock && self.user.family.on && !member.family_on {
            return Err(DoorError::not_allowed("family_lock"));
        }
        let now = self.now();
        if let Some(valid) = c.valid_until_ms {
            if now.utc_ms > valid {
                self.link_seen(&cid, now.utc_ms)?;
                self.raise_link_alert(AlertKind::LinkedLate, "Link_LateTitle", "Link_LateBody", &member.label, "", now);
                return Ok(Outcome::TooLate);
            }
        }
        // A stop names the start that it ends (spec 6.7).
        if c.call == "focus.stop" {
            if let Some(start) = c.stops.as_deref().map(|s| id_of(s).ok_or_else(|| DoorError::bad_params("stops"))).transpose()? {
                let start_seen = self.link_read(pulse_link::control_seen(&self.store, &start))?;
                let note = self.link_read(pulse_link::control_note(&self.store, &start))?;
                if !start_seen {
                    self.link_seen(&cid, now.utc_ms)?;
                    pulse_link::set_control_note(&mut self.store, &start, pulse_link::NOTE_EARLY_STOP).map_err(|e| self.link_fault("could not note a stop", e))?;
                    return Ok(Outcome::Dropped);
                }
                if note != Some(pulse_link::NOTE_STARTED) {
                    self.link_seen(&cid, now.utc_ms)?;
                    return Ok(Outcome::Dropped);
                }
            }
        }
        if c.call == "focus.start" {
            let note = self.link_read(pulse_link::control_note(&self.store, &cid))?;
            if note == Some(pulse_link::NOTE_EARLY_STOP) {
                self.link_seen(&cid, now.utc_ms)?;
                pulse_link::clear_control_note(&mut self.store, &cid).map_err(|e| self.link_fault("could not clear a note", e))?;
                return Ok(Outcome::Dropped);
            }
        }
        let key = rule_key(&c);
        if let Some(k) = &key {
            let stamp = self.link_read(pulse_link::rule_stamp(&self.store, k))?;
            if stamp.is_some_and(|t| t > c.made_ms) {
                self.link_seen(&cid, now.utc_ms)?;
                return Ok(Outcome::Superseded);
            }
        }
        let change = parse_change(spec.name, c.params.clone())?;
        self.link_seen(&cid, now.utc_ms)?;
        self.execute(CallerKind::LinkedDevice, change)?;
        if let Some(k) = key {
            pulse_link::set_rule_stamp(&mut self.store, &k, c.made_ms).map_err(|e| self.link_fault("could not note a rule change", e))?;
        }
        if c.call == "focus.start" {
            pulse_link::set_control_note(&mut self.store, &cid, pulse_link::NOTE_STARTED).map_err(|e| self.link_fault("could not note a start", e))?;
        }
        self.link.applied += 1;
        let body = if kind == Kind::MyParent { "Link_ParentChangeBody" } else { "Link_ChangeBody" };
        self.raise_link_alert(AlertKind::LinkedChange, "Link_ChangeTitle", body, &member.label, &what_of(&c), now);
        Ok(Outcome::Applied)
    }

    fn raise_link_alert(&mut self, kind: AlertKind, title: &'static str, body: &'static str, from_label: &str, what: &str, m: Moment) {
        let draft = AlertDraft {
            kind,
            title_key: title,
            body_key: body,
            args: alert_args(&[("pc", from_label.to_string()), ("what", what.to_string())]),
            click: ClickTarget::ShowOnly,
            toast: true,
            sound: false,
            buttons: Vec::new(),
        };
        self.raise_draft(draft, m);
    }
}
