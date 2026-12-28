//! Linked PCs in the service (stage 6): the door calls `link.list`, `link.remove`, `link.way_set`,
//! `alias.list` and `alias.answer`, the "which PCs" input of the read calls, and the engine that moves the envelopes of
//! `pulse-link` over the ways of `pulse-link-ways`. The sync logic is in `pulse-link`, the carriers are in
//! `pulse-link-ways`; this file only joins them to the door and to the timer of the service.
//!
//! Built here: the folder way, in user mode (in system mode the helper must carry it: `spec/linking.md` 13.2, not built).
//! Not built: the home network way (it needs the private network list of the system part, `network_private`, and the
//! presence tag), introductions, and the link events `keys`, `label` and `ways`. The events `removed`, `left`, `roster` and `server_map` are built (`pulse-link` `events.rs`). The pairing with a code is `pairing.rs`; it uses the folder way and the server way.

use super::calls::{parse, to_value};
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_link::{Kind, MemberState};
use pulse_link_ways::folder::FolderWay;
use pulse_link_ways::server::{ServerCfg, ServerWay};
use pulse_link_ways::{envelope_to, Way};
use pulse_types::error::ErrorCode;
use pulse_types::link::*;
use std::collections::HashMap;
use std::path::PathBuf;

/// How often the engine looks at the ways, in ms. The folder way is as fast as the tool of the person (13.2); 5 s is a
/// light polling of a local folder.
const TICK_MS: u64 = 5_000;
/// With the server way on, the engine looks every second: the way keeps its own queues in memory, so a look is cheap, and a
/// change reaches the other PC in seconds.
const SERVER_TICK_MS: u64 = 1_000;
/// A bundle that was not acked is sent again after this time on the folder way (spec/linking.md 13.1, a guess).
const RESEND_MS: i64 = 24 * 3_600_000;
/// How often the engine looks for alias proposals.
const ALIAS_EVERY_MS: i64 = 60_000;
/// A member that was never heard gets a resync request again after this time (4.4, a guess).
const ASK_AGAIN_MS: i64 = 60_000;

/// The random source of the ways: the file names of the folder way and the meeting ids. They are not secrets.
fn os_rng(buf: &mut [u8]) {
    if let Err(e) = pulse_store::os_random(buf) {
        eprintln!("pulse-service: the system random source failed ({e}); using the clock for a file name");
        let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
        for b in buf.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x >> 24) as u8;
        }
    }
}

pub(crate) struct FolderEntry {
    path: PathBuf,
    /// This PC's own member id: the way reads `to/<own id>/`.
    own: [u8; 16],
    pub(crate) way: FolderWay,
}

/// The server way of one person: it runs while the person has an account on this PC.
pub(crate) struct ServerEntry {
    pub(crate) way: ServerWay,
    own: [u8; 16],
    pub(crate) device_id: String,
    /// What the data file holds of the cursor and the plan, so a write happens only when one changed.
    pub(crate) saved_cursor: u64,
    pub(crate) saved_plan: Option<(String, Option<i64>)>,
}

#[derive(Default)]
pub(crate) struct UserEngine {
    pub(crate) folder: Option<FolderEntry>,
    pub(crate) server: Option<ServerEntry>,
    /// The folder way is on but cannot run now.
    folder_error: bool,
    pub(crate) next_mono: u64,
    sent_top: i64,
    pub(crate) sent_at_ms: i64,
    last_expire_day: i64,
    last_alias_ms: i64,
    last_dash_ms: i64,
    /// When each member that was never heard got our first resync request (4.4).
    pub(crate) asked: HashMap<[u8; 16], i64>,
    /// The server device that the members in `map_sent` were told about (`server_map`, spec/linking.md L11), and who was told.
    map_device: String,
    map_sent: std::collections::HashSet<[u8; 16]>,
}

/// The link state of the service: counters of controls, and the engine of each person (the ways).
#[derive(Default)]
pub(crate) struct LinkState {
    /// Linking is switched on in this data file (the link tables exist).
    pub enabled: bool,
    pub refused: u64,
    pub applied: u64,
    pub(crate) users: HashMap<[u8; 16], UserEngine>,
    /// The one pairing that runs (`pairing.rs`), the meetings that wait to be deleted, and the next look at them (monotonic ms).
    pub(super) pair: Option<super::pairing::Pairing>,
    pub(super) closing: Vec<([u8; 16], super::pairing::Meet, i64)>,
    pub(super) pair_next_mono: u64,
    /// `link.accept` held its answer: `handle_line` keeps the connection and the call id for `pair_step`.
    pub(super) pair_deferred: bool,
}

impl LinkState {
    pub(crate) fn new(store: &Store) -> LinkState {
        LinkState { enabled: crate::LINKING_ON && pulse_link::is_enabled(store), ..LinkState::default() }
    }
}

/// The PCs that a read covers (`pcs` of `usage.*`, door E.2): their local device numbers.
#[derive(Debug, Clone)]
pub(crate) struct PcScope {
    pub devs: Vec<i64>,
    /// This PC is one of them: its open rows count.
    pub own: bool,
    /// More than one PC: the screen time is the union of their intervals.
    pub joint: bool,
}

fn plain_not_available(why: &str) -> DoorError {
    let mut e = DoorError::new(ErrorCode::NotAvailable);
    e.detail = Some(why.to_string());
    e
}

pub(super) fn kind_word(k: Kind) -> LinkKind {
    match k {
        Kind::SelfLink => LinkKind::SelfLink,
        Kind::MyParent => LinkKind::Parent,
        Kind::MyChild => LinkKind::Child,
    }
}

pub(super) fn state_word(s: MemberState) -> LinkMemberState {
    match s {
        MemberState::Active => LinkMemberState::Active,
        MemberState::Removed => LinkMemberState::Removed,
        MemberState::Left => LinkMemberState::Left,
    }
}

fn alias_group(g: pulse_link::AliasGroup) -> AliasGroup {
    AliasGroup {
        group: g.group,
        state: match g.state {
            pulse_link::ALIAS_CONFIRMED => AliasState::Confirmed,
            pulse_link::ALIAS_REFUSED => AliasState::Refused,
            _ => AliasState::Proposed,
        },
        apps: g.apps.into_iter().map(|a| AliasApp { app: a.key, name: a.name, os: a.os, pc: a.pc }).collect(),
    }
}

impl Brain {
    // ---- the door calls ---------------------------------------------------------------------------------------

    pub(crate) fn link_list(&self, m: Moment) -> CallResult {
        let uuid = self.link_uuid()?;
        let infos = pulse_link::member_infos(&self.store).map_err(|e| self.link_fault("could not read the members", e))?;
        let ways = self.link_way_infos(&uuid)?;
        let on: Vec<LinkWay> = ways.iter().filter(|w| w.on && w.state == LinkWayState::Ok).map(|w| w.way).collect();
        let members = infos
            .into_iter()
            .map(|i| LinkMemberInfo {
                member: pulse_link::member_hex(&i.member_id),
                label: i.label,
                os: i.os,
                kind: kind_word(i.kind),
                state: state_word(i.state),
                last_seen: (i.last_seen_ms > 0).then_some(Stamp { utc_ms: i.last_seen_ms, offset_min: m.offset_min }),
                ways: if i.state == MemberState::Active { on.clone() } else { Vec::new() },
                waiting: u32::try_from(i.waiting).unwrap_or(u32::MAX),
            })
            .collect();
        let own_member = pulse_link::my_member_id(&self.store, &uuid).map_err(|e| self.link_fault("could not read this member", e))?.map(|id| pulse_link::member_hex(&id));
        to_value(&LinkListResult { members, ways, own_member })
    }

    pub(super) fn link_way_infos(&self, uuid: &[u8; 16]) -> Result<Vec<LinkWayInfo>, DoorError> {
        let rows = pulse_link::ways(&self.store, uuid).map_err(|e| self.link_fault("could not read the ways", e))?;
        let folder_on = rows.iter().any(|r| r.way == pulse_link::WAY_FOLDER && r.on);
        let folder_ok = self.link.users.get(uuid).is_some_and(|e| e.folder.is_some());
        Ok(vec![
            LinkWayInfo {
                way: LinkWay::Folder,
                on: folder_on,
                state: if !folder_on {
                    LinkWayState::Off
                } else if folder_ok {
                    LinkWayState::Ok
                } else {
                    LinkWayState::Error
                },
            },
            // The home network way is not wired to a network list in this build.
            LinkWayInfo { way: LinkWay::HomeNetwork, on: false, state: LinkWayState::Off },
        ])
    }

    pub(crate) fn link_remove_call(&mut self, params: Value) -> CallResult {
        let p: LinkRemoveParams = parse(params)?;
        let uuid = self.link_uuid()?;
        let id = pulse_link::member_from_hex(&p.member).ok_or_else(|| DoorError::bad_field("member_unknown", "member"))?;
        let own = pulse_link::my_member_id(&self.store, &uuid).map_err(|e| self.link_fault("could not read this member", e))?;
        let members = pulse_link::member_infos(&self.store).map_err(|e| self.link_fault("could not read the members", e))?;
        if own == Some(id) {
            // This PC leaves the group: it tells the other PCs of the person (`left`), and every member is removed here
            // (spec/linking.md 12, last paragraph). The inboxes of the members stay, so that they can take the event.
            let now = self.now();
            let envs = pulse_link::leave_group(&mut self.store, &uuid, now.utc_ms).map_err(|e| self.link_fault("could not leave the group", e))?;
            for env in envs {
                self.link_send_env(&uuid, &env);
            }
        } else {
            if !members.iter().any(|m| m.member_id == id && m.state == MemberState::Active) {
                return Err(DoorError::bad_field("member_unknown", "member"));
            }
            self.link_remove_one(&p.member)?;
        }
        to_value(&LinkRemoveResult { removed: true })
    }

    pub(crate) fn link_way_set_call(&mut self, params: Value) -> CallResult {
        let p: LinkWaySetParams = parse(params)?;
        let uuid = self.link_uuid()?;
        match p.way {
            LinkWay::Folder => {
                // In system mode the service never opens a path that a person controls: the helper does (13.2). Not built.
                if self.run_mode == RunMode::System {
                    return Err(plain_not_available("the folder way is carried by the helper in system mode"));
                }
                let m = self.now();
                if p.on {
                    let folder = p.folder.clone().ok_or_else(|| DoorError::bad_field("folder_missing", "folder"))?;
                    let path = PathBuf::from(&folder);
                    if !path.is_absolute() {
                        return Err(DoorError::bad_field("folder_bad", "folder"));
                    }
                    if !self.link.enabled {
                        let label = pulse_link::this_pc_label(&self.store).map_err(|e| self.link_fault("could not read the label of this PC", e))?;
                        pulse_link::enable(&mut self.store, &uuid, &label, m.utc_ms).map_err(|e| self.link_fault("could not switch linking on", e))?;
                        self.link.enabled = true;
                    }
                    // The folder must be one that the service can write now.
                    let own = pulse_link::my_member_id(&self.store, &uuid).map_err(|e| self.link_fault("could not read this member", e))?.unwrap_or([0; 16]);
                    if let Err(e) = FolderWay::new(&path, vec![own], os_rng) {
                        self.log.warning(&format!("the folder for the folder way is not usable: {e}"));
                        return Err(DoorError::bad_field("folder_bad", "folder"));
                    }
                    pulse_link::set_way(&mut self.store, &uuid, pulse_link::WAY_FOLDER, true, &folder).map_err(|e| self.link_fault("could not save the way", e))?;
                } else if self.link.enabled {
                    let old = pulse_link::ways(&self.store, &uuid).map_err(|e| self.link_fault("could not read the ways", e))?;
                    let config = old.iter().find(|w| w.way == pulse_link::WAY_FOLDER).map(|w| w.config.clone()).unwrap_or_default();
                    pulse_link::set_way(&mut self.store, &uuid, pulse_link::WAY_FOLDER, false, &config).map_err(|e| self.link_fault("could not save the way", e))?;
                }
                self.link_ensure_ways(&uuid);
                if let Some(e) = self.link.users.get_mut(&uuid) {
                    e.next_mono = 0; // look at the way at the next step
                }
                let info = self.link_way_infos(&uuid)?.into_iter().find(|w| w.way == LinkWay::Folder).ok_or_else(DoorError::internal)?;
                to_value(&info)
            }
            LinkWay::HomeNetwork => {
                if p.on {
                    return Err(plain_not_available("the home network way needs the list of private networks of this PC, which this build does not have"));
                }
                to_value(&LinkWayInfo { way: LinkWay::HomeNetwork, on: false, state: LinkWayState::Off })
            }
            // The server way is not a setting: it runs while the person has an account on this PC.
            LinkWay::Server => Err(plain_not_available("the server way runs while this PC is signed in to the account")),
            LinkWay::Unknown => Err(DoorError::bad_field("way_unknown", "way")),
        }
    }

    pub(crate) fn alias_list_call(&self) -> CallResult {
        let groups = pulse_link::alias_groups(&self.store, self.user.store_id).map_err(|e| self.link_fault("could not read the alias groups", e))?;
        let (mut answered, mut open) = (Vec::new(), Vec::new());
        for g in groups {
            if g.state == pulse_link::ALIAS_PROPOSED {
                open.push(alias_group(g));
            } else {
                answered.push(alias_group(g));
            }
        }
        to_value(&AliasListResult { groups: answered, proposals: open })
    }

    pub(crate) fn alias_answer_call(&mut self, params: Value) -> CallResult {
        let p: AliasAnswerParams = parse(params)?;
        if p.apps.len() < 2 {
            return Err(DoorError::bad_field("apps_too_few", "apps"));
        }
        if !self.link.enabled {
            return Err(DoorError::not_allowed("not_linked"));
        }
        let m = self.now();
        let g = match pulse_link::answer_alias(&mut self.store, self.user.store_id, &p.apps, p.same, m.utc_ms) {
            Ok(g) => g,
            Err(pulse_link::LinkError::Bad(r)) if r == "app_unknown" => return Err(DoorError::bad_field("app_unknown", "apps")),
            Err(e) => return Err(self.link_fault("could not save the alias answer", e)),
        };
        to_value(&alias_group(g))
    }

    // ---- "which PCs" of the read calls ------------------------------------------------------------------------

    /// The devices that mean "this PC".
    pub(crate) fn scope_this_pc(&self) -> Result<PcScope, StoreError> {
        let devs = pulse_link::own_devs(&self.store).map_err(link_to_store)?;
        Ok(PcScope { devs, own: true, joint: false })
    }

    /// The `pcs` input of `usage.*` (door E.2). No input is this PC. `"all"` is this PC and every active PC of the same
    /// person. Any other entry is a member id of such a PC, or this PC's own member id. A child's or a parent's PC, a removed
    /// member and anything else give `pc_unknown`: they are another person's data or no data at all.
    pub(crate) fn resolve_pcs(&self, pcs: Option<&[String]>) -> Result<PcScope, DoorError> {
        let fault = |e: pulse_link::LinkError| self.link_fault("could not read the linked PCs", e);
        let own_devs = pulse_link::own_devs(&self.store).map_err(fault)?;
        let Some(list) = pcs else { return Ok(PcScope { devs: own_devs, own: true, joint: false }) };
        if list.is_empty() {
            return Err(DoorError::bad_field("pc_unknown", "pcs"));
        }
        let others = pulse_link::self_pcs(&self.store).map_err(fault)?;
        let own_id = pulse_link::my_member_id(&self.store, &self.link_uuid()?).map_err(fault)?;
        let (mut devs, mut own) = (Vec::new(), false);
        for entry in list {
            if entry == "all" {
                own = true;
                devs.extend(others.iter().map(|(_, d)| *d));
            } else if let Some(id) = pulse_link::member_from_hex(entry) {
                if own_id == Some(id) {
                    own = true;
                } else if let Some((_, d)) = others.iter().find(|(m, _)| *m == id) {
                    devs.push(*d);
                } else {
                    return Err(DoorError::bad_field("pc_unknown", "pcs"));
                }
            } else {
                return Err(DoorError::bad_field("pc_unknown", "pcs"));
            }
        }
        if own {
            devs.extend(own_devs);
        }
        devs.sort_unstable();
        devs.dedup();
        let joint = devs.len() > 1;
        Ok(PcScope { devs, own, joint })
    }

    // ---- the engine ------------------------------------------------------------------------------------------

    /// The moment of the next look at the ways, for the one timer. Nothing when no way is on.
    pub(crate) fn link_wake(&self) -> Option<u64> {
        if !self.link.enabled || !self.clock.is_real() {
            return None;
        }
        let pair = self.pair_active().then_some(self.link.pair_next_mono);
        let uuid = self.link_uuid().ok()?;
        let e = self.link.users.get(&uuid);
        let ways = e.and_then(|e| (e.folder.is_some() || e.server.is_some()).then_some(e.next_mono));
        match (pair, ways) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Make the ways of the person match `link_way` and the members: open the folder way, close it, or open it again when
    /// the folder or the members changed.
    pub(crate) fn link_ensure_ways(&mut self, uuid: &[u8; 16]) {
        if !self.link.enabled {
            return;
        }
        let rows = match pulse_link::ways(&self.store, uuid) {
            Ok(r) => r,
            Err(e) => {
                self.log.error("could not read the ways", Some(&e));
                return;
            }
        };
        let own = match pulse_link::my_member_id(&self.store, uuid) {
            Ok(Some(o)) => o,
            Ok(None) => return,
            Err(e) => {
                self.log.error("could not read this member", Some(&e));
                return;
            }
        };
        let want = rows.iter().find(|r| r.way == pulse_link::WAY_FOLDER && r.on).map(|r| PathBuf::from(&r.config));
        let user_mode = self.run_mode != RunMode::System;
        let log = self.log.clone();
        // The server way runs while the person has an account, and only then: with no account no object of it
        // exists, so no call can leave the PC.
        let account = match pulse_link::account_load(&self.store, uuid) {
            Ok(a) => a,
            Err(e) => {
                log.error("could not read the account", Some(&e));
                None
            }
        };
        let eng = self.link.users.entry(*uuid).or_default();
        match account {
            Some(a) => {
                let same = eng.server.as_ref().is_some_and(|x| x.device_id == a.device_id && x.own == own);
                if !same {
                    let cfg = ServerCfg { base: a.server.clone(), token: a.token.clone(), device_id: a.device_id.clone(), allow_http: a.server.starts_with("http://"), cursor: a.cursor };
                    eng.server = Some(ServerEntry { way: ServerWay::start(&cfg, vec![own], os_rng), own, device_id: a.device_id, saved_cursor: a.cursor, saved_plan: None });
                }
            }
            None => eng.server = None,
        }
        match want {
            Some(path) if user_mode => {
                let same = eng.folder.as_ref().is_some_and(|f| f.path == path && f.own == own);
                if !same {
                    match FolderWay::new(&path, vec![own], os_rng) {
                        Ok(way) => {
                            eng.folder = Some(FolderEntry { path, own, way });
                            eng.folder_error = false;
                        }
                        Err(e) => {
                            log.warning(&format!("the folder way cannot open its folder: {e}"));
                            eng.folder = None;
                            eng.folder_error = true;
                        }
                    }
                }
            }
            _ => {
                eng.folder = None;
                eng.folder_error = false;
            }
        }
    }

    /// The person removed a member: its folder on the way goes (spec/linking.md 13.2).
    pub(crate) fn link_forget_ways_of_removed(&mut self) {
        let Ok(uuid) = self.link_uuid() else { return };
        let removed: Vec<[u8; 16]> = match pulse_link::member_infos(&self.store) {
            Ok(v) => v.into_iter().filter(|m| m.state != MemberState::Active).map(|m| m.member_id).collect(),
            Err(e) => {
                self.log.error("could not read the members", Some(&e));
                return;
            }
        };
        let log = self.log.clone();
        if let Some(f) = self.link.users.get_mut(&uuid).and_then(|e| e.folder.as_mut()) {
            for id in removed {
                if let Err(e) = f.way.remove_member_folder(&id) {
                    log.warning(&format!("could not delete the folder of a removed member: {e}"));
                }
            }
        }
    }

    /// Send one envelope on the ways that are open. True when a way took it.
    pub(crate) fn link_send_env(&mut self, uuid: &[u8; 16], env: &[u8]) -> bool {
        let Some(to) = envelope_to(env) else { return false };
        let log = self.log.clone();
        let Some(eng) = self.link.users.get_mut(uuid) else { return false };
        let mut sent = false;
        if let Some(f) = eng.folder.as_mut() {
            match f.way.send(to, env) {
                Ok(()) => sent = true,
                Err(e) => log.warning(&format!("the folder way could not send: {e}")),
            }
        }
        if let Some(sv) = eng.server.as_mut() {
            match sv.way.send(to, env) {
                Ok(()) => sent = true,
                // A dead token: the account step signs this PC out; the envelope stays in the outbox of pulse-link.
                Err(pulse_link_ways::WayError::Off) => {}
                Err(e) => log.warning(&format!("the server way could not take an envelope: {e}")),
            }
        }
        sent
    }

    /// One look at the ways for the current person: take what came, apply it, answer, send what waits. Called from the loop of
    /// the service; true when something happened.
    pub(crate) fn link_step(&mut self, now: u64) -> bool {
        let paired = self.pair_step(now);
        self.link_step_ways(now) || paired
    }

    fn link_step_ways(&mut self, now: u64) -> bool {
        if !self.link.enabled {
            return false;
        }
        let Ok(uuid) = self.link_uuid() else { return false };
        match self.link.users.get(&uuid) {
            Some(e) if e.next_mono > now => return false,
            Some(_) => {}
            None => self.link_ensure_ways(&uuid),
        }
        if self.link.users.get(&uuid).is_none_or(|e| e.folder.is_none() && e.server.is_none()) {
            return false;
        }
        self.link_ensure_ways(&uuid);
        let m = self.now();
        let mut did = false;
        // 1. What came in, from the folder and from the server.
        let mut taken: Vec<(bool, pulse_link_ways::Received)> = Vec::new();
        let log = self.log.clone();
        if let Some(eng) = self.link.users.get_mut(&uuid) {
            if let Some(f) = eng.folder.as_mut() {
                match f.way.take() {
                    Ok(v) => taken.extend(v.into_iter().map(|r| (false, r))),
                    Err(e) => log.warning(&format!("the folder way could not read: {e}")),
                }
            }
            if let Some(sv) = eng.server.as_mut() {
                match sv.way.take() {
                    Ok(v) => taken.extend(v.into_iter().map(|r| (true, r))),
                    Err(e) => log.warning(&format!("the server way could not read: {e}")),
                }
            }
        }
        for (from_server, r) in taken {
            let h = self.link_handle(&r.env);
            did = true;
            for reply in h.replies {
                self.link_send_env(&uuid, &reply);
            }
            let ok = h.consumed;
            if let Some(eng) = self.link.users.get_mut(&uuid) {
                if from_server {
                    if let Some(sv) = eng.server.as_mut() {
                        let res = if ok { sv.way.done(&r) } else { sv.way.failed(&r) };
                        if let Err(e) = res {
                            log.warning(&format!("the server way could not close a message: {e}"));
                        }
                    }
                } else if let Some(f) = eng.folder.as_mut() {
                    let res = if ok { f.way.done(&r) } else { f.way.failed(&r) };
                    if let Err(e) = res {
                        log.warning(&format!("the folder way could not close a file: {e}"));
                    }
                }
            }
        }
        // 2. A member that was away for 30 days gets a resync (8.6): once a day.
        let day = local_day(m.utc_ms, m.offset_min);
        if self.link.users.get(&uuid).is_some_and(|e| e.last_expire_day != day) {
            if let Err(e) = pulse_link::expire_away(&mut self.store, m.utc_ms) {
                self.log.error("could not look for members that are away", Some(&e));
            }
            if let Some(e) = self.link.users.get_mut(&uuid) {
                e.last_expire_day = day;
            }
        }
        // 3. Pulse proposes aliases (10).
        if self.link.users.get(&uuid).is_some_and(|e| m.utc_ms - e.last_alias_ms >= ALIAS_EVERY_MS) {
            if let Err(e) = pulse_link::propose_aliases(&mut self.store, self.user.store_id, m.utc_ms) {
                self.log.error("could not look for alias proposals", Some(&e));
            }
            if let Some(e) = self.link.users.get_mut(&uuid) {
                e.last_alias_ms = m.utc_ms;
            }
        }
        // 3b. Dashboards of this person go to their other PCs.
        if self.link.users.get(&uuid).is_some_and(|e| m.utc_ms - e.last_dash_ms >= super::dashboards::SYNC_EVERY_MS) {
            did |= self.dashboards_sync_step(&uuid, m.utc_ms);
            if let Some(e) = self.link.users.get_mut(&uuid) {
                e.last_dash_ms = m.utc_ms;
            }
        }
        // 4. The first sync (4.4): a member that never answered a resync request gets one, until it answers.
        match pulse_link::member_infos(&self.store) {
            Ok(members) => {
                for member in members.iter().filter(|x| x.state == MemberState::Active && !x.first_sync) {
                    let due = self.link.users.get(&uuid).is_some_and(|e| e.asked.get(&member.member_id).is_none_or(|t| m.utc_ms - t >= ASK_AGAIN_MS));
                    if !due {
                        continue;
                    }
                    match pulse_link::request_resync(&self.store, &uuid, &member.member_id, "new_link", 0, m.utc_ms) {
                        Ok(env) => {
                            if self.link_send_env(&uuid, &env) {
                                did = true;
                                if let Some(e) = self.link.users.get_mut(&uuid) {
                                    e.asked.insert(member.member_id, m.utc_ms);
                                }
                            }
                        }
                        Err(e) => self.log.error("could not make a resync request", Some(&e)),
                    }
                }
            }
            Err(e) => self.log.error("could not read the members", Some(&e)),
        }
        // 4b. With an account, the other PCs of the person are told which server device this PC is, once each (L11). They need it
        // to delete this PC's mailbox when it is removed.
        let device = self.link.users.get(&uuid).and_then(|e| e.server.as_ref().map(|s| s.device_id.clone()));
        if let Some(device) = device {
            if let Some(e) = self.link.users.get_mut(&uuid) {
                if e.map_device != device {
                    e.map_device = device.clone();
                    e.map_sent.clear();
                }
            }
            match pulse_link::member_infos(&self.store) {
                Ok(members) => {
                    let todo: Vec<[u8; 16]> = members
                        .iter()
                        .filter(|x| x.state == MemberState::Active && x.kind == Kind::SelfLink)
                        .map(|x| x.member_id)
                        .filter(|id| self.link.users.get(&uuid).is_some_and(|e| !e.map_sent.contains(id)))
                        .collect();
                    if !todo.is_empty() {
                        match pulse_link::announce_server_map(&mut self.store, &uuid, &device, &todo, m.utc_ms) {
                            Ok(()) => {
                                if let Some(e) = self.link.users.get_mut(&uuid) {
                                    e.map_sent.extend(todo);
                                }
                            }
                            Err(e) => self.log.error("could not make the server map for the other PCs", Some(&e)),
                        }
                    }
                }
                Err(e) => self.log.error("could not read the members", Some(&e)),
            }
        }
        // 5. Controls that wait, and bundles: sent when something new waits, and again after the resend time.
        let mut all_sent = true;
        match pulse_link::member_infos(&self.store) {
            Ok(members) => {
                for member in members.iter().filter(|x| x.state == MemberState::Active) {
                    match pulse_link::waiting_controls(&self.store, &member.member_id) {
                        Ok(list) => {
                            for (_, env) in list {
                                if self.link_send_env(&uuid, &env) {
                                    did = true;
                                } else {
                                    all_sent = false;
                                }
                            }
                        }
                        Err(e) => self.log.error("could not read the waiting controls", Some(&e)),
                    }
                }
            }
            Err(e) => self.log.error("could not read the members", Some(&e)),
        }
        let top = pulse_link::outbox_top(&self.store).unwrap_or(0);
        let due = self.link.users.get(&uuid).is_some_and(|e| top > e.sent_top || m.utc_ms - e.sent_at_ms >= RESEND_MS);
        if due {
            match pulse_link::send_pending(&mut self.store, &uuid, m.utc_ms) {
                Ok(out) => {
                    let mut sent = true;
                    for (_, env) in out {
                        if self.link_send_env(&uuid, &env) {
                            did = true;
                        } else {
                            sent = false;
                        }
                    }
                    if sent && all_sent {
                        if let Some(e) = self.link.users.get_mut(&uuid) {
                            e.sent_top = top;
                            e.sent_at_ms = m.utc_ms;
                        }
                    }
                }
                Err(e) => self.log.error("could not build the bundles", Some(&e)),
            }
        }
        if let Some(e) = self.link.users.get_mut(&uuid) {
            e.next_mono = now + if e.server.is_some() { SERVER_TICK_MS } else { TICK_MS };
        }
        did
    }
}

fn link_to_store(e: pulse_link::LinkError) -> StoreError {
    match e {
        pulse_link::LinkError::Store(s) => s,
        other => StoreError::BadArgument(other.to_string()),
    }
}
