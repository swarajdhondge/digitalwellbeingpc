//! The `control` message (spec/linking.md 6.7): one of the few remote controls, locked for one member.
//!
//! This file holds the envelope and the small state that a control needs: the sealed copy that waits for a PC that is off
//! (`link_control`), the ids that ran (`link_seen`), the time of the last change of each rule (`link_rule_stamp`) and the
//! notes about a start and its stop (`link_control_note`). What a control means, and whether it may run, is the door's
//! job (the service); nothing here knows a call name.

use pulse_store::Store;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::crypto::{self, Inner, KIND_ACK, KIND_CONTROL};
use crate::error::{LinkError, Result, q, qe};
use crate::member::{member_by_id, self_keys};
use crate::util::{hex, random, unhex16};

/// The notes of `link_control_note`.
pub const NOTE_STARTED: i64 = 1;
pub const NOTE_EARLY_STOP: i64 = 2;

fn id_of(control: &Value) -> Result<[u8; 16]> {
    control.get("control_id").and_then(|v| v.as_str()).and_then(unhex16).ok_or_else(|| LinkError::Bad("a control needs a control_id of 32 hex digits".into()))
}

/// Lock `control` (the JSON of 6.7) for one active member and keep the sealed copy until the member acks it. Returns the
/// envelope. A second call with the same `control_id` keeps the first copy and returns a new envelope of the same body.
pub fn send_control(store: &mut Store, user_uuid: &[u8; 16], to: &[u8; 16], control: &Value, now_ms: i64) -> Result<Vec<u8>> {
    let id = id_of(control)?;
    let env = seal_control(store, user_uuid, to, control, now_ms)?;
    store.transaction(|t| {
        q(
            t.raw().execute(
                "INSERT OR IGNORE INTO link_control(control_id, to_member, env, made_ms) VALUES (?1, ?2, ?3, ?4)",
                params![id.as_slice(), to.as_slice(), env, now_ms],
            ),
            "keep a control that waits",
        )?;
        Ok(())
    })?;
    Ok(env)
}

/// Lock a control without keeping it: what a PC with a modified program could send. For tests of the receiving side.
pub fn seal_control(store: &Store, user_uuid: &[u8; 16], to: &[u8; 16], control: &Value, now_ms: i64) -> Result<Vec<u8>> {
    let m = member_by_id(store.conn(), to)?.ok_or_else(|| LinkError::Bad("no such member".into()))?;
    if m.state != 1 {
        return Err(LinkError::Bad("the member is removed".into()));
    }
    let keys = self_keys(store.conn(), user_uuid)?;
    let body = serde_json::to_vec(control).map_err(|e| LinkError::Bad(format!("cannot write a control: {e}")))?;
    let inner = Inner { from: keys.member_id, to: m.member_id, msg_id: random()?, sent_ms: now_ms, kind: KIND_CONTROL, body };
    crypto::seal(&keys.sign_sk, &m.kem_pk, &inner)
}

/// The sealed controls that wait for a member: (control id as 32 hex digits, envelope), oldest first.
pub fn waiting_controls(store: &Store, to: &[u8; 16]) -> Result<Vec<(String, Vec<u8>)>> {
    let c = store.conn();
    let mut st = qe(c.prepare("SELECT control_id, env FROM link_control WHERE to_member = ?1 ORDER BY n"), "read the waiting controls")?;
    let rows = qe(st.query_map([to.as_slice()], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))), "read the waiting controls")?;
    let mut out = Vec::new();
    for r in rows {
        let (id, env) = qe(r, "read the waiting controls")?;
        out.push((hex(&id), env));
    }
    Ok(out)
}

/// How many controls wait, for all members.
pub fn waiting_count(store: &Store) -> Result<i64> {
    qe(store.conn().query_row("SELECT count(*) FROM link_control", [], |r| r.get(0)), "count the waiting controls")
}

/// The member acked a control, or the person removed the member: forget the sealed copy.
pub fn forget_control(store: &mut Store, control_id: &[u8; 16]) -> Result<()> {
    store.transaction(|t| {
        q(t.raw().execute("DELETE FROM link_control WHERE control_id = ?1", [control_id.as_slice()]), "forget a control")?;
        Ok(())
    })?;
    Ok(())
}

/// The ack of one control, for the member that sent it ("I handled it": it ran or was refused).
pub fn ack_control(store: &Store, user_uuid: &[u8; 16], to: &[u8; 16], control_id: &[u8; 16], now_ms: i64) -> Result<Vec<u8>> {
    let m = member_by_id(store.conn(), to)?.ok_or_else(|| LinkError::Bad("no such member".into()))?;
    let keys = self_keys(store.conn(), user_uuid)?;
    let body = json!({ "v": 1, "acked": [], "resync": [], "controls": [hex(control_id)] });
    let body = serde_json::to_vec(&body).map_err(|e| LinkError::Bad(format!("cannot write an ack: {e}")))?;
    let inner = Inner { from: keys.member_id, to: m.member_id, msg_id: random()?, sent_ms: now_ms, kind: KIND_ACK, body };
    crypto::seal(&keys.sign_sk, &m.kem_pk, &inner)
}

/// Whether a control ran (or was refused) here before: its id is in `link_seen`.
pub fn control_seen(store: &Store, control_id: &[u8; 16]) -> Result<bool> {
    let n: Option<i64> = qe(store.conn().query_row("SELECT 1 FROM link_seen WHERE msg_id = ?1", [control_id.as_slice()], |r| r.get(0)).optional(), "look for a seen control")?;
    Ok(n.is_some())
}

pub fn mark_control_seen(store: &mut Store, control_id: &[u8; 16], now_ms: i64) -> Result<()> {
    store.transaction(|t| {
        q(
            t.raw().execute("INSERT OR IGNORE INTO link_seen(msg_id, seen_ms) VALUES (?1, ?2)", params![control_id.as_slice(), now_ms]),
            "mark a control seen",
        )?;
        Ok(())
    })?;
    Ok(())
}

/// The `made_ms` of the newest control that changed a rule, or `None`.
pub fn rule_stamp(store: &Store, rule: &str) -> Result<Option<i64>> {
    qe(store.conn().query_row("SELECT made_ms FROM link_rule_stamp WHERE rule = ?1", [rule], |r| r.get(0)).optional(), "read a rule stamp")
}

pub fn set_rule_stamp(store: &mut Store, rule: &str, made_ms: i64) -> Result<()> {
    store.transaction(|t| {
        q(
            t.raw().execute(
                "INSERT INTO link_rule_stamp(rule, made_ms) VALUES (?1, ?2) ON CONFLICT(rule) DO UPDATE SET made_ms = excluded.made_ms",
                params![rule, made_ms],
            ),
            "write a rule stamp",
        )?;
        Ok(())
    })?;
    Ok(())
}

pub fn control_note(store: &Store, control_id: &[u8; 16]) -> Result<Option<i64>> {
    qe(store.conn().query_row("SELECT note FROM link_control_note WHERE control_id = ?1", [control_id.as_slice()], |r| r.get(0)).optional(), "read a control note")
}

pub fn set_control_note(store: &mut Store, control_id: &[u8; 16], note: i64) -> Result<()> {
    store.transaction(|t| {
        q(
            t.raw().execute(
                "INSERT INTO link_control_note(control_id, note) VALUES (?1, ?2) ON CONFLICT(control_id) DO UPDATE SET note = excluded.note",
                params![control_id.as_slice(), note],
            ),
            "write a control note",
        )?;
        Ok(())
    })?;
    Ok(())
}

pub fn clear_control_note(store: &mut Store, control_id: &[u8; 16]) -> Result<()> {
    store.transaction(|t| {
        q(t.raw().execute("DELETE FROM link_control_note WHERE control_id = ?1", [control_id.as_slice()]), "clear a control note")?;
        Ok(())
    })?;
    Ok(())
}

/// Lock a note (a small JSON message that is not state, for example a dashboard of) for one active member. It is not
/// kept: the caller keeps what it needs to send again. The member is any active member; the caller decides who may get it.
pub fn seal_note(store: &Store, user_uuid: &[u8; 16], to: &[u8; 16], note: &Value, now_ms: i64) -> Result<Vec<u8>> {
    let m = member_by_id(store.conn(), to)?.ok_or_else(|| LinkError::Bad("no such member".into()))?;
    if m.state != 1 {
        return Err(LinkError::Bad("the member is removed".into()));
    }
    let keys = self_keys(store.conn(), user_uuid)?;
    let body = serde_json::to_vec(note).map_err(|e| LinkError::Bad(format!("cannot write a note: {e}")))?;
    let inner = Inner { from: keys.member_id, to: m.member_id, msg_id: random()?, sent_ms: now_ms, kind: crypto::KIND_NOTE, body };
    crypto::seal(&keys.sign_sk, &m.kem_pk, &inner)
}
