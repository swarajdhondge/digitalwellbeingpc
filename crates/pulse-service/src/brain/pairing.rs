//! Pairing with a code in the service (`spec/linking.md` 4.2): the door calls `link.start` and `link.accept`.
//!
//! The steps and the locks are in `pulse_link::pair` (HPKE in PSK mode, the 8 characters as the key). This file moves the blobs over
//! every way that is open (the folder and the server, `spec/linking.md` 4.3), keeps the one pairing that runs, and writes the
//! member when both sides proved that they know the code.
//!
//! One pairing runs at a time. `link.start` answers at once with the code; the other PC types it, and this PC links when the first
//! blob comes. `link.accept` answers when the two PCs are linked or the link failed: the answer is held (`LinkState::pair_deferred`)
//! and sent by `pair_step`. Every failure leaves both data files as they were (a wrong code, a second try, a code that ended).
//!
//! The folder way is open when the person set a folder; the server way is open while the person has an account on this PC. The
//! home network way is not wired in the service. A family link (a child's or a parent's PC) waits for family mode: spec 4.5
//! needs the family state of the other PC, and this build has none (`not_available`).

use super::calls::{parse, to_value};
use super::linking::{kind_word, state_word};
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_link::{Card, Kind, MemberState};
use pulse_link_ways::{MeetId, Way};
use pulse_types::envelope::Id;
use pulse_types::error::ErrorCode;
use pulse_types::link::*;
use serde_json::json;
use std::collections::HashSet;

/// How often a pairing looks at the ways, in ms of the monotonic clock. Light: one folder and one call to the server.
const PAIR_TICK_MS: u64 = 1_000;
/// The typing PC stops waiting for the other PC after this time (spec 4.2 step 5).
const TYPER_WAIT_MS: i64 = 30_000;
/// A meeting that has ended is deleted after this time, so the other side can read the last blob.
const CLOSE_AFTER_MS: i64 = 60_000;
/// A group holds at most 10 PCs (spec 4.6).
const GROUP_MAX: usize = 10;

/// The ways that a meeting can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Via {
    Folder,
    Server,
}

impl Via {
    fn word(self) -> LinkWay {
        match self {
            Via::Folder => LinkWay::Folder,
            Via::Server => LinkWay::Server,
        }
    }
}

/// A meeting on one way (a meeting id is only good on the way that made it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Meet {
    via: Via,
    id: MeetId,
}

pub(crate) enum Role {
    /// This PC shows the code (`link.start`). One meeting on each way that is open, all with the same key pair.
    Shower { meetings: Vec<Meet>, secret: Vec<u8>, expires_ms: i64 },
    /// This PC types the code (`link.accept`). One first blob went to each meeting that was found.
    Typer { meetings: Vec<Meet>, refused: HashSet<String>, deadline_ms: i64, reply: Option<(ConnId, Id)> },
}

pub(crate) struct Pairing {
    uuid: [u8; 16],
    /// The 8 characters, no dash. Never logged, never stored.
    code: String,
    role: Role,
}

/// How a pairing ended: the answer for `link.accept` and the person's state.
enum Ended {
    Linked(Box<LinkMemberInfo>),
    Failed(ErrorCode),
}

fn code_error(code: ErrorCode) -> DoorError {
    DoorError::new(code)
}

impl Brain {
    // ---- the door calls ---------------------------------------------------------------------------------------

    /// The ways of the person that are open now, the folder first.
    fn pair_open_ways(&mut self, uuid: &[u8; 16]) -> Vec<Via> {
        self.link_ensure_ways(uuid);
        let Some(e) = self.link.users.get(uuid) else { return Vec::new() };
        let mut v = Vec::new();
        if e.folder.is_some() {
            v.push(Via::Folder);
        }
        if e.server.is_some() {
            v.push(Via::Server);
        }
        v
    }

    /// One open way of the person, or none when it closed.
    fn pair_way(&mut self, uuid: &[u8; 16], via: Via) -> Option<&mut dyn Way> {
        let e = self.link.users.get_mut(uuid)?;
        match via {
            Via::Folder => e.folder.as_mut().map(|f| &mut f.way as &mut dyn Way),
            Via::Server => e.server.as_mut().map(|s| &mut s.way as &mut dyn Way),
        }
    }

    fn pair_check_kind(kind: LinkKind) -> Result<(), DoorError> {
        if kind != LinkKind::SelfLink {
            // Spec 4.5: a family link needs the family state of both PCs, which this build does not have. Fail closed.
            let mut e = DoorError::new(ErrorCode::NotAvailable);
            e.detail = Some("A family link waits for family mode.".to_string());
            return Err(e);
        }
        Ok(())
    }

    fn pair_group_full(&self) -> Result<bool, DoorError> {
        let n = pulse_link::member_infos(&self.store).map_err(|e| self.link_fault("could not read the members", e))?.iter().filter(|m| m.state == MemberState::Active).count();
        Ok(n + 1 >= GROUP_MAX)
    }

    /// `link.start`: make a code and open a meeting on every way that is open (and that `ways` allows).
    pub(crate) fn link_start_call(&mut self, params: Value) -> CallResult {
        let p: LinkStartParams = parse(params)?;
        Self::pair_check_kind(p.kind)?;
        let uuid = self.link_uuid()?;
        if !self.link.enabled {
            return Err(code_error(ErrorCode::NoWay));
        }
        let ways: Vec<Via> = self.pair_open_ways(&uuid).into_iter().filter(|v| p.ways.as_ref().is_none_or(|w| w.contains(&v.word()))).collect();
        if ways.is_empty() {
            return Err(code_error(ErrorCode::NoWay));
        }
        if self.link.pair.as_ref().is_some_and(|x| matches!(x.role, Role::Typer { .. })) {
            return Err(DoorError::busy(1_000));
        }
        if self.pair_group_full()? {
            return Err(code_error(ErrorCode::LinkLimit));
        }
        self.pair_end_silently();
        let mut card = pulse_link::my_card(&self.store, &uuid).map_err(|e| self.link_fault("could not read this member", e))?;
        card.family_on = self.user.family.on;
        let code = pulse_link::new_code().map_err(|e| self.link_fault("could not make a code", e))?;
        let clean = pulse_link::clean_code(&code).ok_or_else(DoorError::internal)?;
        let (secret, public) = pulse_link::new_meeting_keys().map_err(|e| self.link_fault("could not make the meeting keys", e))?;
        let m = self.now();
        let log = self.log.clone();
        let offer = pulse_link::offer_blob(&public, &card.label, &card.os);
        let mut meetings: Vec<Meet> = Vec::new();
        for via in ways {
            let Some(way) = self.pair_way(&uuid, via) else { continue };
            let id = match way.meet_open() {
                Ok(id) => id,
                Err(e) => {
                    log.warning(&format!("the {via:?} way could not open a meeting: {e}"));
                    continue;
                }
            };
            match way.meet_send(&id, &offer) {
                Ok(()) => meetings.push(Meet { via, id }),
                Err(e) => {
                    log.warning(&format!("the {via:?} way could not write the offer: {e}"));
                    way.meet_close(&id);
                }
            }
        }
        if meetings.is_empty() {
            return Err(code_error(ErrorCode::NoWay));
        }
        let shown: Vec<LinkWay> = meetings.iter().map(|x| x.via.word()).collect();
        let expires_ms = m.utc_ms + pulse_link::CODE_LIFETIME_MS;
        self.link.pair = Some(Pairing { uuid, code: clean, role: Role::Shower { meetings, secret, expires_ms } });
        self.link.pair_next_mono = 0;
        self.log.info("a pairing code was made");
        to_value(&LinkStartResult { code, expires_at: Stamp { utc_ms: expires_ms, offset_min: m.offset_min }, ways: shown })
    }

    /// `link.accept`: send the first blob to every meeting that is open, on every way that is open. The answer comes later (`pair_step`).
    pub(crate) fn link_accept_call(&mut self, params: Value) -> CallResult {
        let p: LinkAcceptParams = parse(params)?;
        Self::pair_check_kind(p.kind)?;
        if p.way.as_ref().is_some_and(|w| *w != LinkWay::Folder && *w != LinkWay::Server) || p.address.is_some() {
            return Err(code_error(ErrorCode::NoWay));
        }
        // A code that cannot be one of ours is wrong before anything is sent.
        let clean = pulse_link::clean_code(&p.code).ok_or_else(|| code_error(ErrorCode::CodeWrong))?;
        let uuid = self.link_uuid()?;
        if !self.link.enabled {
            return Err(code_error(ErrorCode::NoWay));
        }
        let ways: Vec<Via> = self.pair_open_ways(&uuid).into_iter().filter(|v| p.way.as_ref().is_none_or(|w| *w == v.word())).collect();
        if ways.is_empty() {
            return Err(code_error(ErrorCode::NoWay));
        }
        if self.link.pair.is_some() {
            return Err(DoorError::busy(1_000));
        }
        if self.pair_group_full()? {
            return Err(code_error(ErrorCode::LinkLimit));
        }
        let mut card = pulse_link::my_card(&self.store, &uuid).map_err(|e| self.link_fault("could not read this member", e))?;
        card.family_on = self.user.family.on;
        let plain = serde_json::to_vec(&json!({ "v": 1, "card": card.to_json(), "kind": "self" })).map_err(|_| DoorError::internal())?;
        let m = self.now();
        let log = self.log.clone();
        let mut sent: Vec<Meet> = Vec::new();
        let mut looked = 0;
        for via in ways {
            let Some(way) = self.pair_way(&uuid, via) else { continue };
            let found = match way.meet_find() {
                Ok(f) => f,
                Err(e) => {
                    log.warning(&format!("the {via:?} way could not look for a meeting: {e}"));
                    continue;
                }
            };
            looked += 1;
            for id in found {
                let blobs = match way.meet_take(&id) {
                    Ok(b) => b,
                    Err(e) => {
                        log.warning(&format!("the {via:?} way could not read a meeting: {e}"));
                        continue;
                    }
                };
                let Some((key, _text)) = blobs.iter().find_map(|b| pulse_link::parse_offer(b)) else { continue };
                let first = match pulse_link::seal_first(&clean, &id.0, &key, &plain) {
                    Ok(b) => b,
                    Err(e) => {
                        log.error("could not lock the first pairing blob", Some(&e));
                        continue;
                    }
                };
                match way.meet_send(&id, &first) {
                    Ok(()) => sent.push(Meet { via, id }),
                    Err(e) => log.warning(&format!("the {via:?} way could not write the first blob: {e}")),
                }
            }
        }
        if sent.is_empty() {
            if looked == 0 {
                // No open way could be asked.
                return Err(code_error(ErrorCode::NoWay));
            }
            // No PC shows a meeting that is still good: it ended after 10 minutes, or nobody started one on these ways.
            return Err(code_error(ErrorCode::CodeExpired));
        }
        self.link.pair = Some(Pairing {
            uuid,
            code: clean,
            role: Role::Typer { meetings: sent, refused: HashSet::new(), deadline_ms: m.utc_ms + TYPER_WAIT_MS, reply: None },
        });
        self.link.pair_next_mono = 0;
        self.link.pair_deferred = true;
        self.log.info("a pairing code was typed");
        Ok(Value::Null)
    }

    /// `handle_line` calls this when `link.accept` held its answer: it keeps the connection and the call id for `pair_step`.
    pub(crate) fn pair_hold_reply(&mut self, conn: ConnId, id: Id) {
        match self.link.pair.as_mut().map(|p| &mut p.role) {
            Some(Role::Typer { reply, .. }) => *reply = Some((conn, id)),
            _ => self.reply_error(conn, Some(id), DoorError::internal()),
        }
    }

    // ---- the steps --------------------------------------------------------------------------------------------

    /// True while a pairing or a meeting that waits to be deleted needs the timer.
    pub(crate) fn pair_active(&self) -> bool {
        self.link.pair.is_some() || !self.link.closing.is_empty()
    }

    /// The pairing ends without an answer: a new `link.start` replaced it.
    fn pair_end_silently(&mut self) {
        let Some(p) = self.link.pair.take() else { return };
        if let Role::Shower { meetings, .. } = &p.role {
            for meeting in meetings {
                self.pair_close_now(&p.uuid, meeting);
            }
        }
    }

    fn pair_close_now(&mut self, uuid: &[u8; 16], meeting: &Meet) {
        if let Some(way) = self.pair_way(uuid, meeting.via) {
            way.meet_close(&meeting.id);
        }
    }

    fn pair_close_later(&mut self, uuid: [u8; 16], meeting: Meet, now_ms: i64) {
        self.link.closing.push((uuid, meeting, now_ms + CLOSE_AFTER_MS));
    }

    /// One look at the pairing that runs. Called from the loop of the service; true when something happened.
    pub(crate) fn pair_step(&mut self, now: u64) -> bool {
        if !self.pair_active() || now < self.link.pair_next_mono {
            return false;
        }
        self.link.pair_next_mono = now + PAIR_TICK_MS;
        let m = self.now();
        let mut did = false;
        // Meetings that ended and wait for the other side to read the last blob.
        let due: Vec<([u8; 16], Meet)> = self.link.closing.iter().filter(|c| c.2 <= m.utc_ms).map(|c| (c.0, c.1.clone())).collect();
        if !due.is_empty() {
            self.link.closing.retain(|c| c.2 > m.utc_ms);
            for (uuid, meeting) in due {
                self.pair_close_now(&uuid, &meeting);
            }
            did = true;
        }
        let Some(p) = self.link.pair.take() else { return did };
        let kept = match p.role {
            Role::Shower { .. } => self.pair_step_shower(p, m),
            Role::Typer { .. } => self.pair_step_typer(p, m),
        };
        self.link.pair = kept;
        true
    }

    /// The PC that shows the code: the code ends, or the first blob comes (the one try).
    fn pair_step_shower(&mut self, p: Pairing, m: Moment) -> Option<Pairing> {
        let Role::Shower { meetings, secret, expires_ms } = &p.role else { return Some(p) };
        let (meetings, secret, expires_ms) = (meetings.clone(), secret.clone(), *expires_ms);
        if m.utc_ms >= expires_ms {
            for meeting in &meetings {
                self.pair_close_now(&p.uuid, meeting);
            }
            self.log.info("a pairing code ended");
            return None;
        }
        let log = self.log.clone();
        let mut first: Option<(Meet, Vec<u8>)> = None;
        let mut read = 0;
        for meeting in &meetings {
            let Some(way) = self.pair_way(&p.uuid, meeting.via) else { continue };
            match way.meet_take(&meeting.id) {
                Ok(blobs) => {
                    read += 1;
                    if first.is_none() {
                        first = blobs.into_iter().find(|b| pulse_link::blob_kind(b) == Some(pulse_link::KIND_FIRST)).map(|b| (meeting.clone(), b));
                    }
                }
                Err(e) => log.warning(&format!("the {:?} way could not read a meeting: {e}", meeting.via)),
            }
        }
        if read == 0 && meetings.iter().all(|x| self.pair_way(&p.uuid, x.via).is_none()) {
            // Every way went away: the code cannot work any more.
            log.warning("the ways closed while a code was shown");
            return None;
        }
        let Some((meeting, first)) = first else { return Some(p) };
        // The one try of this code: from here on every meeting is closed, whatever happens.
        let outcome = match pulse_link::open_first(&p.code, &meeting.id.0, &secret, &first) {
            Some(plain) => self.pair_accept_first(&p, &meeting, &plain, m),
            None => Err(ErrorCode::CodeWrong),
        };
        match outcome {
            Ok(()) => {
                self.log.info("a PC was linked with the code that this PC showed");
                self.pair_announce();
            }
            Err(code) => {
                self.log.warning(&format!("a pairing code failed ({})", code.wire_name()));
                // The refusal goes to every meeting: the other PC sent its first blob to each one it found.
                for other in &meetings {
                    if let Some(way) = self.pair_way(&p.uuid, other.via) {
                        if let Err(e) = way.meet_send(&other.id, &pulse_link::refusal_blob()) {
                            log.warning(&format!("the {:?} way could not write the refusal: {e}", other.via));
                        }
                    }
                }
            }
        }
        for other in meetings {
            self.pair_close_later(p.uuid, other, m.utc_ms);
        }
        None
    }

    /// The first blob opened: check the card, write the member and answer with the second blob.
    fn pair_accept_first(&mut self, p: &Pairing, meeting: &Meet, plain: &[u8], m: Moment) -> Result<(), ErrorCode> {
        let card = self.pair_read_hello(plain)?;
        let mut my_card = pulse_link::my_card(&self.store, &p.uuid).map_err(|e| {
            self.log.error("could not read this member", Some(&e));
            ErrorCode::Internal
        })?;
        my_card.family_on = self.user.family.on;
        let second = pulse_link::seal_second(
            &p.code,
            &meeting.id.0,
            &card.kem_pk,
            &serde_json::to_vec(&json!({ "v": 1, "card": my_card.to_json(), "kind": "self" })).map_err(|_| ErrorCode::Internal)?,
        )
        .map_err(|e| {
            self.log.error("could not lock the second pairing blob", Some(&e));
            ErrorCode::Internal
        })?;
        self.pair_write_member(&p.uuid, &card, m)?;
        let log = self.log.clone();
        if let Some(way) = self.pair_way(&p.uuid, meeting.via) {
            if let Err(e) = way.meet_send(&meeting.id, &second) {
                // The member is written, but the other PC cannot read the answer: say so, and the person links again.
                log.warning(&format!("the {:?} way could not write the second blob: {e}", meeting.via));
            }
        }
        Ok(())
    }

    /// The card of a first or second blob. Self links only: the other PC must say `self` too.
    fn pair_read_hello(&self, plain: &[u8]) -> Result<Card, ErrorCode> {
        let v: Value = serde_json::from_slice(plain).map_err(|_| ErrorCode::CodeWrong)?;
        if v.get("v").and_then(Value::as_i64) != Some(1) || v.get("kind").and_then(Value::as_str) != Some("self") {
            return Err(ErrorCode::CodeWrong);
        }
        Card::from_json(v.get("card").ok_or(ErrorCode::CodeWrong)?).map_err(|e| {
            self.log.warning(&format!("the card of a pairing is bad: {e}"));
            ErrorCode::CodeWrong
        })
    }

    /// Write the other PC as a member. A group of 10, a PC that is already in the group and a suite that is not built fail here.
    fn pair_write_member(&mut self, uuid: &[u8; 16], card: &Card, m: Moment) -> Result<(), ErrorCode> {
        let full = pulse_link::member_infos(&self.store).map(|v| v.iter().filter(|x| x.state == MemberState::Active).count() + 1 >= GROUP_MAX).unwrap_or(true);
        if full {
            return Err(ErrorCode::LinkLimit);
        }
        if let Err(e) = pulse_link::add_member(&mut self.store, uuid, card, Kind::SelfLink, m.utc_ms) {
            self.log.warning(&format!("a pairing could not write the member: {e}"));
            return Err(ErrorCode::CodeWrong);
        }
        if let Some(e) = self.link.users.get_mut(uuid) {
            e.next_mono = 0; // the first sync (4.4) starts at the next step
        }
        self.link_ensure_ways(uuid);
        Ok(())
    }

    /// The PC that types the code: read the second blob, or the refusal, or give up.
    fn pair_step_typer(&mut self, p: Pairing, m: Moment) -> Option<Pairing> {
        let Role::Typer { meetings, refused, deadline_ms, reply } = &p.role else { return Some(p) };
        let (meetings, mut refused, deadline_ms, reply) = (meetings.clone(), refused.clone(), *deadline_ms, reply.clone());
        let log = self.log.clone();
        let secret = match pulse_link::my_kem_secret(&self.store, &p.uuid) {
            Ok(s) => s,
            Err(e) => {
                log.error("could not read this member's key", Some(&e));
                return self.pair_end_typer(p, &meetings, reply, Ended::Failed(ErrorCode::Internal), m);
            }
        };
        let mut second: Option<(Meet, Vec<u8>)> = None;
        for meeting in &meetings {
            let blobs = match self.pair_way(&p.uuid, meeting.via) {
                Some(way) => match way.meet_take(&meeting.id) {
                    Ok(b) => b,
                    Err(e) => {
                        log.warning(&format!("the {:?} way could not read a meeting: {e}", meeting.via));
                        continue;
                    }
                },
                // The way closed (for example a sign-out): the other ways go on until the 30 seconds end.
                None => continue,
            };
            for blob in blobs {
                match pulse_link::blob_kind(&blob) {
                    Some(pulse_link::KIND_SECOND) if second.is_none() => second = Some((meeting.clone(), blob)),
                    Some(pulse_link::KIND_REFUSED) => {
                        refused.insert(meeting.id.0.clone());
                    }
                    _ => {}
                }
            }
        }
        if let Some((meeting, blob)) = second {
            // The second blob is the only one that is tried. If it does not open, nothing is written.
            let ended = match pulse_link::open_second(&p.code, &meeting.id.0, &secret, &blob) {
                Some(plain) => match self.pair_read_hello(&plain).and_then(|card| self.pair_write_member(&p.uuid, &card, m).map(|()| card)) {
                    Ok(card) => match self.pair_member_info(&card, m) {
                        Some(info) => Ended::Linked(Box::new(info)),
                        None => Ended::Failed(ErrorCode::Internal),
                    },
                    Err(code) => Ended::Failed(code),
                },
                None => Ended::Failed(ErrorCode::CodeWrong),
            };
            return self.pair_end_typer(p, &meetings, reply, ended, m);
        }
        if refused.len() >= meetings.len() {
            return self.pair_end_typer(p, &meetings, reply, Ended::Failed(ErrorCode::CodeWrong), m);
        }
        if m.utc_ms >= deadline_ms {
            return self.pair_end_typer(p, &meetings, reply, Ended::Failed(ErrorCode::NoWay), m);
        }
        let mut p = p;
        if let Role::Typer { refused: r, .. } = &mut p.role {
            *r = refused;
        }
        Some(p)
    }

    /// The typing side is done: answer `link.accept` and delete the meetings.
    fn pair_end_typer(&mut self, p: Pairing, meetings: &[Meet], reply: Option<(ConnId, Id)>, ended: Ended, _m: Moment) -> Option<Pairing> {
        for meeting in meetings {
            self.pair_close_now(&p.uuid, meeting);
        }
        match &ended {
            Ended::Linked(_) => {
                self.log.info("a PC was linked with the code that was typed here");
                self.pair_announce();
            }
            Ended::Failed(code) => self.log.warning(&format!("a typed code failed ({})", code.wire_name())),
        }
        if let Some((conn, id)) = reply {
            match ended {
                Ended::Linked(info) => match serde_json::to_value(&*info) {
                    Ok(v) => self.reply_ok(conn, id, v),
                    Err(_) => self.reply_error(conn, Some(id), DoorError::internal()),
                },
                Ended::Failed(code) => self.reply_error(conn, Some(id), DoorError::new(code)),
            }
            self.flush_events();
        }
        None
    }

    /// Tell the faces that a PC was linked (`link.changed`).
    fn pair_announce(&mut self) {
        let n = pulse_link::member_infos(&self.store).map(|v| v.iter().filter(|x| x.state == MemberState::Active).count()).unwrap_or(0);
        self.emit(Topic::LinkChanged, &LinkChanged { members: u32::try_from(n).unwrap_or(u32::MAX) });
    }

    /// The member that a card made, as `link.list` shows it.
    fn pair_member_info(&self, card: &Card, m: Moment) -> Option<LinkMemberInfo> {
        let infos = pulse_link::member_infos(&self.store).ok()?;
        let i = infos.into_iter().find(|i| i.member_id == card.member_id)?;
        // The same ways that `link.list` shows for an active member.
        let ways = self.link_way_infos(&self.link_uuid().ok()?).ok()?.into_iter().filter(|w| w.on && w.state == LinkWayState::Ok).map(|w| w.way).collect();
        Some(LinkMemberInfo {
            member: pulse_link::member_hex(&i.member_id),
            label: i.label,
            os: i.os,
            kind: kind_word(i.kind),
            state: state_word(i.state),
            last_seen: (i.last_seen_ms > 0).then_some(Stamp { utc_ms: i.last_seen_ms, offset_min: m.offset_min }),
            ways,
            waiting: u32::try_from(i.waiting).unwrap_or(u32::MAX),
        })
    }
}
