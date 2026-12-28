//! Link events (spec/linking.md 6.6 and 12): `removed`, `roster` and `server_map`.
//!
//! An event is a small signed and locked message of kind 7 for one member. It is not state, so it is not in the outbox. Like a
//! `control`, its sealed copy waits in `link_control` and goes out again until the member acks it (the ack of a control lists the
//! id, `event_id` here). Every event is safe to receive twice.
//!
//! Who may do what (6.6): a `removed` or a roster entry takes a member away only when the sender is an active member of the same
//! person (kind self) and the member is one of the same person's PCs too. A parent's or a child's PC may only remove itself.
//! A removal is final: nothing here turns a member active again. `left` is the same for a PC that goes by itself (`leave_group`). Not built: `introduce`, `keys`, `label`, `ways` and the
//! roster in a resync answer; the roster here lists only the id, kind and state of each member.

use pulse_store::Store;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::crypto::{self, Inner, KIND_EVENT};
use crate::error::{LinkError, Result, q, qe};
use crate::member::{Kind, MemberRow, mark_left, member_by_id, members_of, remove_member, self_keys};
use crate::util::{arr, hex, i, random, s, unhex16};

/// "Member `member_id` is the server device `device_id`" (spec/linking.md L11, the smallest form). Made by the first write.
pub(crate) const MAP_TABLE: &str = "CREATE TABLE IF NOT EXISTS link_server_map (member_id BLOB NOT NULL PRIMARY KEY, device_id TEXT NOT NULL) STRICT;";

/// What `handle` found.
pub(crate) struct EventResult {
    /// Members that were active before the event and are not now.
    pub removed: Vec<[u8; 16]>,
    /// Members that were active before the event and are marked left now.
    pub left: Vec<[u8; 16]>,
    /// The id to ack, when the event had a good one.
    pub event_id: Option<[u8; 16]>,
}

fn kind_word(k: Kind) -> &'static str {
    match k {
        Kind::SelfLink => "self",
        Kind::MyParent => "parent",
        Kind::MyChild => "child",
    }
}

/// The active members of the same person's group (kind self).
fn active_self(store: &Store) -> Result<Vec<[u8; 16]>> {
    Ok(members_of(store.conn())?.into_iter().filter(|m| m.state == 1 && m.kind == Kind::SelfLink).map(|m| m.member_id).collect())
}

fn active_ids(store: &Store) -> Result<Vec<[u8; 16]>> {
    Ok(members_of(store.conn())?.into_iter().filter(|m| m.state == 1).map(|m| m.member_id).collect())
}

/// Lock one event for one member that is active: its id and the envelope. `None` for a member that is not active.
fn seal_event(store: &Store, user_uuid: &[u8; 16], to: &[u8; 16], mut body: Value, now_ms: i64) -> Result<Option<([u8; 16], Vec<u8>)>> {
    let m = member_by_id(store.conn(), to)?.ok_or_else(|| LinkError::Bad("no such member".into()))?;
    if m.state != 1 {
        return Ok(None);
    }
    let id: [u8; 16] = random()?;
    body["event_id"] = json!(hex(&id));
    let keys = self_keys(store.conn(), user_uuid)?;
    let bytes = serde_json::to_vec(&body).map_err(|e| LinkError::Bad(format!("cannot write an event: {e}")))?;
    let inner = Inner { from: keys.member_id, to: m.member_id, msg_id: random()?, sent_ms: now_ms, kind: KIND_EVENT, body: bytes };
    Ok(Some((id, crypto::seal(&keys.sign_sk, &m.kem_pk, &inner)?)))
}

/// Lock one event for one active member and keep the sealed copy until the member acks it. A member that is not active gets nothing.
fn keep_event(store: &mut Store, user_uuid: &[u8; 16], to: &[u8; 16], body: Value, now_ms: i64) -> Result<()> {
    let Some((id, env)) = seal_event(store, user_uuid, to, body, now_ms)? else { return Ok(()) };
    store.transaction(|t| {
        q(
            t.raw().execute(
                "INSERT OR IGNORE INTO link_control(control_id, to_member, env, made_ms) VALUES (?1, ?2, ?3, ?4)",
                params![id.as_slice(), to.as_slice(), env, now_ms],
            ),
            "keep an event that waits",
        )?;
        Ok(())
    })?;
    Ok(())
}

/// This PC removed the members `removed` (`remove_member`, already done): tell every other active PC of the person. Each gets a
/// `removed` event for each member, and then a `roster` (spec/linking.md 12 step 3). The events wait until acked.
pub fn announce_removed(store: &mut Store, user_uuid: &[u8; 16], removed: &[[u8; 16]], now_ms: i64) -> Result<()> {
    let to = active_self(store)?;
    for r in removed {
        for t in &to {
            keep_event(store, user_uuid, t, json!({ "v": 1, "event": "removed", "member": hex(r), "at_ms": now_ms }), now_ms)?;
        }
    }
    let roster = roster_body(store)?;
    for t in &to {
        keep_event(store, user_uuid, t, roster.clone(), now_ms)?;
    }
    Ok(())
}

/// This PC leaves the group (spec/linking.md 12, last paragraph). It locks a `left` event for every other active PC of the person,
/// and then removes every member here. The events are not kept: the members are not active after this, so nothing sends them
/// again. The caller sends the envelopes at once, on every way that is open, and does not delete the inboxes of the members
/// before the PCs have taken them. A PC that does not hear it keeps sending to a PC that is gone, until the person removes it.
pub fn leave_group(store: &mut Store, user_uuid: &[u8; 16], now_ms: i64) -> Result<Vec<Vec<u8>>> {
    let own = self_keys(store.conn(), user_uuid)?.member_id;
    let mut envs = Vec::new();
    for t in active_self(store)? {
        if let Some((_, env)) = seal_event(store, user_uuid, &t, json!({ "v": 1, "event": "left", "member": hex(&own), "at_ms": now_ms }), now_ms)? {
            envs.push(env);
        }
    }
    for m in active_ids(store)? {
        // A member may have gone with an earlier one (introduced, not confirmed): only an active one is removed.
        if member_by_id(store.conn(), &m)?.is_some_and(|r| r.state == 1) {
            remove_member(store, &m, now_ms)?;
        }
    }
    Ok(envs)
}

fn roster_body(store: &Store) -> Result<Value> {
    let list: Vec<Value> =
        members_of(store.conn())?.iter().map(|m| json!({ "member": hex(&m.member_id), "kind": kind_word(m.kind), "state": m.state })).collect();
    Ok(json!({ "v": 1, "event": "roster", "members": list }))
}

/// A server device id is put into a web address: letters, digits, `-` and `_` only, at most 64.
fn device_id_ok(d: &str) -> bool {
    !d.is_empty() && d.len() <= 64 && d.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Tell the listed active PCs of the person that this PC is the server device `device_id` (L11). The caller keeps who it told.
pub fn announce_server_map(store: &mut Store, user_uuid: &[u8; 16], device_id: &str, to: &[[u8; 16]], now_ms: i64) -> Result<()> {
    if !device_id_ok(device_id) {
        return Err(LinkError::Bad("the server device id is not usable".into()));
    }
    let own = self_keys(store.conn(), user_uuid)?.member_id;
    for t in to {
        keep_event(store, user_uuid, t, json!({ "v": 1, "event": "server_map", "member": hex(&own), "device_id": device_id }), now_ms)?;
    }
    Ok(())
}

/// The server device of a member, when that member told this PC (`server_map`).
pub fn server_device_of(store: &Store, member: &[u8; 16]) -> Result<Option<String>> {
    let c = store.conn();
    let there: Option<i64> = qe(c.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'link_server_map'", [], |r| r.get(0)).optional(), "look for the server map")?;
    if there.is_none() {
        return Ok(None);
    }
    qe(c.query_row("SELECT device_id FROM link_server_map WHERE member_id = ?1", [member.as_slice()], |r| r.get(0)).optional(), "read the server map")
}

/// Remove `x` when the rules of 6.6 let `sender` do it. A member that is not active, or is this PC, or is not allowed: nothing.
fn try_remove(store: &mut Store, own: &[u8; 16], sender: &MemberRow, x: &[u8; 16], now_ms: i64) -> Result<()> {
    if x == own {
        return Ok(());
    }
    let Some(target) = member_by_id(store.conn(), x)? else { return Ok(()) };
    if target.state != 1 {
        return Ok(());
    }
    let allowed = *x == sender.member_id || (sender.kind == Kind::SelfLink && target.kind == Kind::SelfLink);
    if allowed {
        remove_member(store, x, now_ms)?;
    }
    Ok(())
}

/// Apply one event from an active, signed `sender`. A refused event changes nothing; the caller acks it all the same, so the
/// sender does not keep it for ever.
pub(crate) fn handle(store: &mut Store, user_uuid: &[u8; 16], sender: &MemberRow, body: &Value, now_ms: i64) -> Result<EventResult> {
    let event_id = s(body, "event_id").and_then(unhex16);
    let own = self_keys(store.conn(), user_uuid)?.member_id;
    let before = active_ids(store)?;
    match s(body, "event").unwrap_or("") {
        "removed" => {
            if let Some(x) = s(body, "member").and_then(unhex16) {
                try_remove(store, &own, sender, &x, now_ms)?;
            }
        }
        "left" => {
            // A PC that leaves says so about itself. It is marked left (state 3): nothing is sent to it, and nothing is taken from it.
            if s(body, "member").and_then(unhex16) == Some(sender.member_id) {
                mark_left(store, &sender.member_id, now_ms)?;
            }
        }
        "roster" => {
            // Only an active member of the same person. A roster takes members away (state removed or left, kind self); it never
            // turns one active again, and it adds nobody (introductions are not built).
            if sender.kind == Kind::SelfLink {
                for e in arr(body, "members") {
                    let (Some(x), Some(state)) = (s(e, "member").and_then(unhex16), i(e, "state")) else { continue };
                    if matches!(state, 2 | 3) && s(e, "kind") == Some("self") {
                        try_remove(store, &own, sender, &x, now_ms)?;
                    }
                }
            }
        }
        "server_map" => {
            // A PC tells which server device it is: about itself only, and only a PC of the same person.
            let about_sender = s(body, "member").and_then(unhex16) == Some(sender.member_id);
            if sender.kind == Kind::SelfLink && about_sender {
                if let Some(d) = s(body, "device_id").filter(|d| device_id_ok(d)) {
                    let (id, d) = (sender.member_id, d.to_string());
                    store.transaction(|t| {
                        q(t.raw().execute_batch(MAP_TABLE), "make the server map")?;
                        q(
                            t.raw().execute(
                                "INSERT INTO link_server_map(member_id, device_id) VALUES (?1, ?2) ON CONFLICT(member_id) DO UPDATE SET device_id = excluded.device_id",
                                params![id.as_slice(), d],
                            ),
                            "write the server map",
                        )?;
                        Ok(())
                    })?;
                }
            }
        }
        _ => {}
    }
    let after = active_ids(store)?;
    let gone: Vec<[u8; 16]> = before.into_iter().filter(|b| !after.contains(b)).collect();
    // A member that left keeps its mailbox on the server: it is its own. Only a removed member is listed for the mailbox step.
    let (mut removed, mut left) = (Vec::new(), Vec::new());
    for g in gone {
        match member_by_id(store.conn(), &g)?.map(|m| m.state) {
            Some(3) => left.push(g),
            _ => removed.push(g),
        }
    }
    Ok(EventResult { removed, left, event_id })
}
