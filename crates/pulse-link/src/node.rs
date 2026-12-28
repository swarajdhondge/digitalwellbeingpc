//! Send, receive, acks, resync and the 30 day rule (spec/linking.md 6.3, 6.5, 8.5, 8.6). The functions take the time
//! as an argument and return envelopes as bytes: a way carries them. There is no network code here.

use pulse_store::Store;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::apply::{ApplyReport, apply_bundle};
use crate::bundle::{assemble, read_outbox, resync_items, select_items};
use crate::crypto::{self, Fault, Inner, KIND_ACK, KIND_BUNDLE, KIND_CONTROL, KIND_EVENT, KIND_NOTE, KIND_RESYNC_REQUEST};
use crate::error::{LinkError, Result, q, qe};
use crate::member::{MemberRow, member_by_id, members_of, self_keys};
use crate::schema::AWAY_DAYS;
use crate::util::{arr, depth, hex, i, random, s, unhex16};

/// A bundle body stays under this size, so that its envelope fits in 1 MiB (spec/linking.md 5.1). Larger state goes in
/// more bundles (the split of 5.4 is not built).
const BODY_MAX: usize = 512 * 1024;
const OUTBOX_CHUNK: i64 = 200;
const RESYNC_CHUNK: usize = 200;
const REACH_WINDOW_MS: i64 = 6 * 3_600_000;
const DAY_MS: i64 = 86_400_000;
/// How long `link_seen` keeps an id (spec 2, 8.5). A message sent longer ago than this is refused: its id may be gone.
const SEEN_DAYS: i64 = 60;

/// What `receive` did with an envelope.
#[derive(Debug)]
pub enum Received {
    /// Refused. The text is the kind of fault only (5.2).
    Dropped(&'static str),
    /// A bundle was applied (or was a repeat). `replies` are envelopes for the sender: the ack, and a resync request
    /// when the member had been away.
    Applied { report: ApplyReport, replies: Vec<Vec<u8>> },
    /// An ack moved the member's `acked_upto`.
    Acked,
    /// A resync request was answered. `replies` are the bundles.
    ResyncAnswered { replies: Vec<Vec<u8>> },
    /// A `control` (6.7) from an active member. What it means is for the caller to decide; `replies` are envelopes for the
    /// sender that the core made on the way (a resync request for a member that was away).
    Control { from: [u8; 16], kind: crate::member::Kind, body: Value, replies: Vec<Vec<u8>> },
    /// A note (`seal_note`) from an active member. What it means is for the caller to decide.
    Note { from: [u8; 16], kind: crate::member::Kind, body: Value, replies: Vec<Vec<u8>> },
    /// A link event (6.6) was handled and acked (also one that was refused). `removed` are the members that it took away from this
    /// PC's active list: the caller closes their ways and, with an account, their mailbox. `left` are the members that left by themselves:
    /// the caller closes their ways, and leaves their mailbox alone.
    Event { removed: Vec<[u8; 16]>, left: Vec<[u8; 16]>, replies: Vec<Vec<u8>> },
}

fn fault_text(f: Fault) -> &'static str {
    match f {
        Fault::Format => "format",
        Fault::Suite => "suite",
        Fault::NotForMe => "not for this member",
        Fault::Lock => "lock",
        Fault::Padding => "padding",
        Fault::Inner => "inner part",
        Fault::Signature => "signature",
    }
}

fn seal_to(store: &Store, user_uuid: &[u8; 16], m: &MemberRow, kind: u8, body: &Value, now_ms: i64) -> Result<Vec<u8>> {
    let keys = self_keys(store.conn(), user_uuid)?;
    let body = serde_json::to_vec(body).map_err(|e| LinkError::Bad(format!("cannot write a message: {e}")))?;
    let inner = Inner { from: keys.member_id, to: m.member_id, msg_id: random()?, sent_ms: now_ms, kind, body };
    crypto::seal(&keys.sign_sk, &m.kem_pk, &inner)
}

fn reach_list(store: &Store, now_ms: i64) -> Result<Vec<String>> {
    Ok(members_of(store.conn())?
        .iter()
        .filter(|m| m.state == 1 && m.last_seen_ms > 0 && now_ms - m.last_seen_ms <= REACH_WINDOW_MS)
        .map(|m| hex(&m.member_id))
        .collect())
}

fn top_outbox(store: &Store) -> Result<i64> {
    qe(store.conn().query_row("SELECT COALESCE(max(id), 0) FROM outbox", [], |r| r.get(0)), "read the outbox")
}

/// Build the bundles that wait for each active member (6.2). One envelope per bundle, with the member id it is for.
/// Call again after acks: an unacked range is sent again (the way decides how often, 13.1).
pub fn send_pending(store: &mut Store, user_uuid: &[u8; 16], now_ms: i64) -> Result<Vec<([u8; 16], Vec<u8>)>> {
    let keys = self_keys(store.conn(), user_uuid)?;
    let reach = reach_list(store, now_ms)?;
    let mut out = Vec::new();
    for m in members_of(store.conn())? {
        if m.state != 1 || m.needs_resync {
            continue;
        }
        let mut after = m.acked_upto;
        let mut range_start = m.acked_upto + 1;
        let mut sent_any = false;
        let mut last_seen_id = m.acked_upto;
        loop {
            let mut n = OUTBOX_CHUNK;
            let (obs, items, body_bytes) = loop {
                let obs = read_outbox(store.conn(), after, n)?;
                if obs.is_empty() {
                    break (obs, Vec::new(), Vec::new());
                }
                let items = select_items(store.conn(), &m, &obs)?;
                let last = obs.last().map(|o| o.id).unwrap_or(after);
                let body = assemble(store.conn(), keys.member_id, &items, Some((range_start, last)), None, &reach)?;
                let bytes = serde_json::to_vec(&body).map_err(|e| LinkError::Bad(format!("cannot write a bundle: {e}")))?;
                if bytes.len() > BODY_MAX && n > 1 {
                    n = (n / 2).max(1);
                    continue;
                }
                break (obs, items, bytes);
            };
            let Some(last) = obs.last().map(|o| o.id) else { break };
            after = last;
            last_seen_id = last;
            if items.is_empty() {
                continue; // nothing in this chunk is for this member; its range joins the next one
            }
            let inner = Inner { from: keys.member_id, to: m.member_id, msg_id: random()?, sent_ms: now_ms, kind: KIND_BUNDLE, body: body_bytes };
            out.push((m.member_id, crypto::seal(&keys.sign_sk, &m.kem_pk, &inner)?));
            sent_any = true;
            range_start = last + 1;
        }
        if !sent_any && last_seen_id > m.acked_upto {
            // Everything waiting was filtered out for this member: nothing to send, so nothing to ack.
            store.transaction(|t| {
                q(t.raw().execute("UPDATE link_member SET acked_upto = ?2 WHERE member_id = ?1", params![m.member_id.as_slice(), last_seen_id]), "move acked_upto")?;
                Ok(())
            })?;
        }
    }
    prune_outbox(store)?;
    Ok(out)
}

/// A resync request (6.5) for one member: "send me everything from `from_day` on".
pub fn request_resync(store: &Store, user_uuid: &[u8; 16], member: &[u8; 16], reason: &str, from_day: i64, now_ms: i64) -> Result<Vec<u8>> {
    let m = member_by_id(store.conn(), member)?.ok_or_else(|| LinkError::Bad("no such member".into()))?;
    let body = json!({ "v": 1, "id": hex(&random::<16>()?), "from_day": from_day, "reason": reason, "devices": null });
    seal_to(store, user_uuid, &m, KIND_RESYNC_REQUEST, &body, now_ms)
}

fn answer_resync(store: &Store, user_uuid: &[u8; 16], m: &MemberRow, req: &Value, now_ms: i64) -> Result<Vec<Vec<u8>>> {
    let keys = self_keys(store.conn(), user_uuid)?;
    let id = s(req, "id").unwrap_or("").to_string();
    let from_day = i(req, "from_day").unwrap_or(0);
    let reach = reach_list(store, now_ms)?;
    let items = resync_items(store.conn(), m, from_day)?;
    let mut out = Vec::new();
    let mut at = 0usize;
    let mut number = 0i64;
    while at < items.len() || (items.is_empty() && number == 0) {
        let mut n = RESYNC_CHUNK.min(items.len().saturating_sub(at)).max(if items.is_empty() { 0 } else { 1 });
        let bytes = loop {
            let body = assemble(store.conn(), keys.member_id, &items[at..at + n], None, Some((&id, number)), &reach)?;
            let bytes = serde_json::to_vec(&body).map_err(|e| LinkError::Bad(format!("cannot write a bundle: {e}")))?;
            if bytes.len() > BODY_MAX && n > 1 {
                n /= 2;
                continue;
            }
            break bytes;
        };
        let inner = Inner { from: keys.member_id, to: m.member_id, msg_id: random()?, sent_ms: now_ms, kind: KIND_BUNDLE, body: bytes };
        out.push(crypto::seal(&keys.sign_sk, &m.kem_pk, &inner)?);
        at += n;
        number += 1;
        if items.is_empty() {
            break;
        }
    }
    Ok(out)
}

/// Add the ranges of an ack to the member's `acked_upto` when they join up (6.3).
fn merge_acked(upto: i64, extra: &str, new: &[(i64, i64)]) -> (i64, String) {
    let mut ranges: Vec<(i64, i64)> = serde_json::from_str::<Vec<(i64, i64)>>(extra).unwrap_or_default();
    ranges.extend_from_slice(new);
    ranges.sort();
    let mut upto = upto;
    let mut keep = Vec::new();
    for (a, b) in ranges {
        if a <= upto + 1 {
            upto = upto.max(b);
        } else {
            keep.push((a, b));
        }
    }
    (upto, serde_json::to_string(&keep).unwrap_or_else(|_| "[]".into()))
}

/// Delete the outbox rows that every active member has acked, or that cannot be delivered because the member needs a
/// resync (6.3, 8.6).
pub(crate) fn prune_outbox(store: &mut Store) -> Result<()> {
    let lowest: Option<i64> = qe(
        store.conn().query_row("SELECT min(acked_upto) FROM link_member WHERE state = 1 AND needs_resync = 0", [], |r| r.get(0)),
        "find the lowest ack",
    )?;
    let cut = lowest.unwrap_or(i64::MAX);
    store.transaction(|t| {
        q(t.raw().execute("DELETE FROM outbox WHERE id <= ?1", [cut]), "prune the outbox")?;
        Ok(())
    })?;
    Ok(())
}

/// Mark members that have not acked for 30 days (and have rows waiting) as needing a resync, and stop holding rows
/// for them (8.6). Returns how many were marked. Call it once a day.
pub fn expire_away(store: &mut Store, now_ms: i64) -> Result<usize> {
    let top = top_outbox(store)?;
    let mut n = 0;
    for m in members_of(store.conn())? {
        if m.state != 1 || m.needs_resync || top <= m.acked_upto {
            continue;
        }
        let since = m.last_direct_ack_ms.max(m.last_seen_ms).max(0);
        let added: i64 = qe(
            store.conn().query_row("SELECT added_ms FROM link_member WHERE member_id = ?1", [m.member_id.as_slice()], |r| r.get(0)),
            "read a member",
        )?;
        if now_ms - since.max(added) > AWAY_DAYS * DAY_MS {
            store.transaction(|t| {
                q(t.raw().execute("UPDATE link_member SET needs_resync = 1 WHERE member_id = ?1", [m.member_id.as_slice()]), "mark a member away")?;
                Ok(())
            })?;
            n += 1;
        }
    }
    prune_outbox(store)?;
    Ok(n)
}

/// Open an envelope, check it, and handle it. `today` is this PC's local day number (for the safety copy after a delete).
/// This PC is not in family mode (see [`receive_family`]).
pub fn receive(store: &mut Store, user_uuid: &[u8; 16], now_ms: i64, today: i64, env: &[u8]) -> Result<Received> {
    receive_family(store, user_uuid, now_ms, today, env, false)
}

/// [`receive`] on a PC that says whether it is in family mode. In family mode a bundle from a self member that is not in family mode
/// brings its rows only: its config and its delete records are dropped (spec 4.5, 7.1).
pub fn receive_family(store: &mut Store, user_uuid: &[u8; 16], now_ms: i64, today: i64, env: &[u8], local_family_on: bool) -> Result<Received> {
    let keys = self_keys(store.conn(), user_uuid)?;
    let opened = match crypto::open(&keys.member_id, &keys.kem_sk, env) {
        Ok(o) => o,
        Err(f) => return Ok(Received::Dropped(fault_text(f))),
    };
    let Some(sender) = member_by_id(store.conn(), &opened.inner.from)? else { return Ok(Received::Dropped("unknown sender")) };
    if sender.state != 1 {
        return Ok(Received::Dropped("sender removed"));
    }
    if (crypto::SUITE_1 as i64) < sender.suite {
        return Ok(Received::Dropped("suite lower than the pair's"));
    }
    if opened.verify(&sender.sign_pk).is_err() {
        return Ok(Received::Dropped("signature"));
    }
    let body: Value = match serde_json::from_slice(&opened.inner.body) {
        Ok(v) if depth(&v) <= 32 => v,
        _ => return Ok(Received::Dropped("body")),
    };
    // A message that is too old is refused for every kind: its id may no longer be in `link_seen` (spec 8.5,.
    if opened.inner.sent_ms < now_ms - SEEN_DAYS * DAY_MS {
        return Ok(Received::Dropped("too old"));
    }
    // A repeat is refused before anything else happens. A bundle checks its own id when it is applied, and a control has its
    // `control_id`: it must be handled again so that the ack is sent again.
    if matches!(opened.inner.kind, KIND_ACK | KIND_RESYNC_REQUEST | KIND_NOTE) {
        let id = opened.inner.msg_id;
        let fresh = store.transaction(|t| {
            let seen: Option<i64> = q(t.raw().query_row("SELECT 1 FROM link_seen WHERE msg_id = ?1", [id.as_slice()], |r| r.get(0)).optional(), "look for a seen message")?;
            if seen.is_some() {
                return Ok(false);
            }
            q(t.raw().execute("INSERT INTO link_seen(msg_id, seen_ms) VALUES (?1, ?2)", params![id.as_slice(), now_ms]), "mark a message seen")?;
            Ok(true)
        })?;
        if !fresh {
            return Ok(Received::Dropped("repeat"));
        }
    }
    // A member that was away comes back: it gets a resync request from this side too, and its answer joins up (8.6).
    let mut replies: Vec<Vec<u8>> = Vec::new();
    if sender.needs_resync {
        let top = top_outbox(store)?;
        store.transaction(|t| {
            q(t.raw().execute("UPDATE link_member SET needs_resync = 0, acked_upto = ?2 WHERE member_id = ?1", params![sender.member_id.as_slice(), top]), "bring a member back")?;
            Ok(())
        })?;
        replies.push(request_resync(store, user_uuid, &sender.member_id, "was_away", 0, now_ms)?);
    }
    let sender = member_by_id(store.conn(), &sender.member_id)?.unwrap_or(sender);
    match opened.inner.kind {
        KIND_BUNDLE => {
            let report = apply_bundle(store, user_uuid, &sender, &opened.inner.msg_id, &body, now_ms, today, local_family_on)?;
            let mut acked = Vec::new();
            if let Some(a) = body.get("outbox").and_then(|x| x.as_array()) {
                if let (Some(f), Some(l)) = (a.first().and_then(|x| x.as_i64()), a.get(1).and_then(|x| x.as_i64())) {
                    acked.push(json!([f, l]));
                }
            }
            let resync: Vec<Value> = body.get("resync").filter(|r| r.is_object()).cloned().into_iter().collect();
            let ack = json!({ "v": 1, "acked": acked, "resync": resync });
            replies.push(seal_to(store, user_uuid, &sender, KIND_ACK, &ack, now_ms)?);
            Ok(Received::Applied { report, replies })
        }
        KIND_ACK => {
            let ranges: Vec<(i64, i64)> = arr(&body, "acked")
                .iter()
                .filter_map(|r| {
                    let a = r.as_array()?;
                    Some((a.first()?.as_i64()?, a.get(1)?.as_i64()?))
                })
                .collect();
            let (upto, extra) = merge_acked(sender.acked_upto, &sender.acked_extra, &ranges);
            let controls: Vec<[u8; 16]> = arr(&body, "controls").iter().filter_map(|c| c.as_str().and_then(unhex16)).collect();
            store.transaction(|t| {
                for c in &controls {
                    q(t.raw().execute("DELETE FROM link_control WHERE control_id = ?1 AND to_member = ?2", params![c.as_slice(), sender.member_id.as_slice()]), "forget an acked control")?;
                }
                q(
                    t.raw().execute(
                        "UPDATE link_member SET acked_upto = ?2, acked_extra = ?3, last_direct_ack_ms = ?4, last_seen_ms = ?4 WHERE member_id = ?1",
                        params![sender.member_id.as_slice(), upto, extra, now_ms],
                    ),
                    "move acked_upto",
                )?;
                Ok(())
            })?;
            prune_outbox(store)?;
            Ok(Received::Acked)
        }
        KIND_RESYNC_REQUEST => {
            store.transaction(|t| {
                q(t.raw().execute("UPDATE link_member SET last_seen_ms = ?2 WHERE member_id = ?1", params![sender.member_id.as_slice(), now_ms]), "note that the member was heard")?;
                Ok(())
            })?;
            let mut out = replies;
            out.extend(answer_resync(store, user_uuid, &sender, &body, now_ms)?);
            Ok(Received::ResyncAnswered { replies: out })
        }
        KIND_CONTROL => {
            store.transaction(|t| {
                q(t.raw().execute("UPDATE link_member SET last_seen_ms = ?2 WHERE member_id = ?1", params![sender.member_id.as_slice(), now_ms]), "note that the member was heard")?;
                Ok(())
            })?;
            Ok(Received::Control { from: sender.member_id, kind: sender.kind, body, replies })
        }
        KIND_NOTE => {
            store.transaction(|t| {
                q(t.raw().execute("UPDATE link_member SET last_seen_ms = ?2 WHERE member_id = ?1", params![sender.member_id.as_slice(), now_ms]), "note that the member was heard")?;
                Ok(())
            })?;
            Ok(Received::Note { from: sender.member_id, kind: sender.kind, body, replies })
        }
        KIND_EVENT => {
            let done = crate::events::handle(store, user_uuid, &sender, &body, now_ms)?;
            let mut out = replies;
            if let Some(id) = done.event_id {
                out.push(crate::control::ack_control(store, user_uuid, &sender.member_id, &id, now_ms)?);
            }
            Ok(Received::Event { removed: done.removed, left: done.left, replies: out })
        }
        _ => Ok(Received::Dropped("kind not built")),
    }
}
