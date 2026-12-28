//! This member's keys and the other members (spec/linking.md sections 2, 3, 4.2 step 4, 12).

use pulse_store::Store;
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{LinkError, Result, q, qe};
use crate::util::{hex, os_code, random};
use crate::{crypto, schema};

/// What a member is to this PC's person (`link_member.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The same human on another PC.
    SelfLink = 1,
    /// That member is my parent (I am the child).
    MyParent = 2,
    /// That member is my child (I am the parent).
    MyChild = 3,
}

impl Kind {
    pub fn from_code(c: i64) -> Kind {
        match c {
            2 => Kind::MyParent,
            3 => Kind::MyChild,
            _ => Kind::SelfLink,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberState {
    Active = 1,
    Removed = 2,
    Left = 3,
}

/// The public part of a member: what its `hello` carries (4.2 step 3). Both sides write each other from it after the code passed.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub member_id: [u8; 16],
    pub sign_pk: Vec<u8>,
    pub kem_pk: Vec<u8>,
    pub presence: [u8; 32],
    pub suite: u8,
    /// The uuid of the PC's own device.
    pub device: [u8; 16],
    pub os: String,
    pub label: String,
    pub kind: Kind,
    pub family_on: bool,
}

impl Card {
    /// The card as JSON: what the pairing hands to the other side and what the test pairing writes to a file.
    /// Public halves only; the secret halves never leave the data file (3.2).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "member": hex(&self.member_id), "sign_pk": hex(&self.sign_pk), "kem_pk": hex(&self.kem_pk), "presence": hex(&self.presence),
            "suite": self.suite, "device": hex(&self.device), "os": self.os, "label": self.label, "family_on": self.family_on,
        })
    }

    pub fn from_json(v: &serde_json::Value) -> Result<Card> {
        let bad = |what: &str| LinkError::Bad(format!("the card has a bad `{what}`"));
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).ok_or_else(|| bad(k));
        let id16 = |k: &str| crate::util::unhex16(text(k)?).ok_or_else(|| bad(k));
        let mut presence = [0u8; 32];
        let p = crate::util::unhex(text("presence")?).ok_or_else(|| bad("presence"))?;
        if p.len() != 32 {
            return Err(bad("presence"));
        }
        presence.copy_from_slice(&p);
        Ok(Card {
            member_id: id16("member")?,
            sign_pk: crate::util::unhex(text("sign_pk")?).ok_or_else(|| bad("sign_pk"))?,
            kem_pk: crate::util::unhex(text("kem_pk")?).ok_or_else(|| bad("kem_pk"))?,
            presence,
            suite: v.get("suite").and_then(|x| x.as_u64()).and_then(|x| u8::try_from(x).ok()).ok_or_else(|| bad("suite"))?,
            device: id16("device")?,
            os: text("os")?.to_string(),
            label: text("label")?.to_string(),
            kind: Kind::SelfLink,
            family_on: v.get("family_on").and_then(|x| x.as_bool()).unwrap_or(false),
        })
    }
}

/// This PC's own keys, read from `link_self`.
pub(crate) struct SelfKeys {
    pub member_id: [u8; 16],
    pub sign_sk: Vec<u8>,
    pub kem_sk: Vec<u8>,
}

/// One row of `link_member`.
#[derive(Debug, Clone)]
pub(crate) struct MemberRow {
    pub member_id: [u8; 16],
    pub kind: Kind,
    pub state: i64,
    pub sign_pk: Vec<u8>,
    pub kem_pk: Vec<u8>,
    pub suite: i64,
    pub acked_upto: i64,
    pub acked_extra: String,
    pub needs_resync: bool,
    pub local_user_uuid: [u8; 16],
    pub reach: String,
    pub last_seen_ms: i64,
    pub last_direct_ack_ms: i64,
    /// The member's PC was in family mode when it showed its card (spec 4.5).
    pub family_on: bool,
}

pub fn is_enabled(store: &Store) -> bool {
    schema::exists(store.conn())
}

fn arr16(v: Vec<u8>) -> [u8; 16] {
    let mut a = [0u8; 16];
    if v.len() == 16 {
        a.copy_from_slice(&v);
    }
    a
}

pub(crate) fn my_device_uuid(conn: &Connection) -> Result<[u8; 16]> {
    let v: Vec<u8> = qe(conn.query_row("SELECT uuid FROM device WHERE flags & 1 = 1", [], |r| r.get(0)), "find this PC's device")?;
    Ok(arr16(v))
}

pub(crate) fn user_id_of(conn: &Connection, uuid: &[u8; 16]) -> Result<i64> {
    qe(conn.query_row("SELECT id FROM user WHERE uuid = ?1", [uuid.as_slice()], |r| r.get(0)), "find the person")
}

/// Switch linking on for one person: make the link tables, the outbox triggers and this member's keys (3.1). Nothing is
/// sent. Linking again for the same person changes nothing and gives the same card.
pub fn enable(store: &mut Store, user_uuid: &[u8; 16], label: &str, now_ms: i64) -> Result<Card> {
    let (member, presence): ([u8; 16], [u8; 32]) = (random()?, random()?);
    let (ssk, spk) = crypto::new_sign_keys()?;
    let (ksk, kpk) = crypto::new_kem_keys()?;
    store.transaction(|t| {
        q(schema::create(t.raw()), "make the link tables")?;
        q(
            t.raw().execute(
                "INSERT OR IGNORE INTO link_self(user_uuid, member_id, suite, sign_sk, sign_pk, kem_sk, kem_pk, presence, label, created_ms) \
                 VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![user_uuid.as_slice(), member.as_slice(), ssk, spk, ksk, kpk, presence.as_slice(), label, now_ms],
            ),
            "write this member's keys",
        )?;
        Ok(())
    })?;
    my_card(store, user_uuid)
}

/// This member's public card.
pub fn my_card(store: &Store, user_uuid: &[u8; 16]) -> Result<Card> {
    let c = store.conn();
    if !schema::exists(c) {
        return Err(LinkError::NotLinked);
    }
    let row = qe(
        c.query_row(
            "SELECT member_id, sign_pk, kem_pk, presence, suite, label FROM link_self WHERE user_uuid = ?1",
            [user_uuid.as_slice()],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, Vec<u8>>(3)?, r.get::<_, i64>(4)?, r.get::<_, String>(5)?)),
        )
        .optional(),
        "read this member's keys",
    )?
    .ok_or(LinkError::NotLinked)?;
    let os: i64 = qe(c.query_row("SELECT os FROM device WHERE flags & 1 = 1", [], |r| r.get(0)), "read the os")?;
    let mut presence = [0u8; 32];
    if row.3.len() == 32 {
        presence.copy_from_slice(&row.3);
    }
    Ok(Card {
        member_id: arr16(row.0),
        sign_pk: row.1,
        kem_pk: row.2,
        presence,
        suite: row.4 as u8,
        device: my_device_uuid(c)?,
        os: crate::util::os_name(os).to_string(),
        label: row.5,
        kind: Kind::SelfLink,
        family_on: false,
    })
}

pub(crate) fn self_keys(conn: &Connection, user_uuid: &[u8; 16]) -> Result<SelfKeys> {
    if !schema::exists(conn) {
        return Err(LinkError::NotLinked);
    }
    let r = qe(
        conn.query_row("SELECT member_id, sign_sk, kem_sk FROM link_self WHERE user_uuid = ?1", [user_uuid.as_slice()], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?))
        })
        .optional(),
        "read this member's secret keys",
    )?
    .ok_or(LinkError::NotLinked)?;
    Ok(SelfKeys { member_id: arr16(r.0), sign_sk: r.1, kem_sk: r.2 })
}

/// Write another member after the code passed (4.2 step 4): `link_member`, its device, and the outbox starts to hold
/// rows for it from now on. `kind` is what the person picked on this PC. For a self link the data is stored under this
/// person; the first sync is a `resync_request` both ways (`request_resync`).
pub fn add_member(store: &mut Store, user_uuid: &[u8; 16], card: &Card, kind: Kind, now_ms: i64) -> Result<()> {
    add_member_from(store, user_uuid, card, kind, now_ms, None)
}

/// `add_member` for a member that another member introduced (4.6): `introduced_by` is that member. Such a member counts as
/// not confirmed until a person sees it (`confirm_member`); removing the introducer removes it too (12 step 4).
pub fn add_member_from(store: &mut Store, user_uuid: &[u8; 16], card: &Card, kind: Kind, now_ms: i64, introduced_by: Option<[u8; 16]>) -> Result<()> {
    self_keys(store.conn(), user_uuid)?;
    if card.suite != crypto::SUITE_1 {
        return Err(LinkError::Bad(format!("suite {} is not built; only suite 1 is", card.suite)));
    }
    let my_dev = my_device_uuid(store.conn())?;
    if card.device == my_dev {
        return Err(LinkError::Bad("this PC is already in the group under another account (spec/linking.md 3.4 step 5)".into()));
    }
    let top: i64 = qe(store.conn().query_row("SELECT COALESCE(max(id), 0) FROM outbox", [], |r| r.get(0)), "read the outbox")?;
    store.transaction(|t| {
        q(
            t.raw().execute(
                "INSERT INTO link_member(member_id, user_uuid, kind, state, sign_pk, kem_pk, presence, suite, family_on, label, os, \
                   added_ms, acked_upto, local_user_uuid, introduced_by, confirmed) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?2, ?13, ?14)",
                params![
                    card.member_id.as_slice(), user_uuid.as_slice(), kind as i64, card.sign_pk, card.kem_pk, card.presence.as_slice(),
                    card.suite as i64, card.family_on as i64, card.label, card.os, now_ms, top,
                    introduced_by.as_ref().map(|b| b.as_slice()), introduced_by.is_none() as i64
                ],
            ),
            "write the new member",
        )?;
        let dev = ensure_device_row(t.raw(), &card.device, os_code(&card.os), &card.label, now_ms)?;
        q(
            t.raw().execute(
                "INSERT OR REPLACE INTO link_device(dev, member_id) VALUES (?1, ?2)",
                params![dev, card.member_id.as_slice()],
            ),
            "write the member's device",
        )?;
        Ok(())
    })?;
    Ok(())
}

/// Make the `device` row of another PC (flag 4, "a device of a linked member") if it is not there. Returns its local `dev`.
pub(crate) fn ensure_device_row(c: &Connection, uuid: &[u8; 16], os: i64, label: &str, now_ms: i64) -> pulse_store::Result<i64> {
    if let Some(d) = q(c.query_row("SELECT dev FROM device WHERE uuid = ?1", [uuid.as_slice()], |r| r.get::<_, i64>(0)).optional(), "look for a device")? {
        return Ok(d);
    }
    q(
        c.execute(
            "INSERT INTO device(uuid, label, os, created_ms, flags) VALUES (?1, ?2, ?3, ?4, 4)",
            params![uuid.as_slice(), label, os, now_ms],
        ),
        "add a device",
    )?;
    Ok(c.last_insert_rowid())
}

pub(crate) fn member_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MemberRow> {
    Ok(MemberRow {
        member_id: arr16(r.get(0)?),
        kind: Kind::from_code(r.get(1)?),
        state: r.get(2)?,
        sign_pk: r.get(3)?,
        kem_pk: r.get(4)?,
        suite: r.get(5)?,
        acked_upto: r.get(6)?,
        acked_extra: r.get(7)?,
        needs_resync: r.get::<_, i64>(8)? != 0,
        local_user_uuid: arr16(r.get(9)?),
        reach: r.get(10)?,
        last_seen_ms: r.get(11)?,
        last_direct_ack_ms: r.get(12)?,
        family_on: r.get::<_, i64>(13)? != 0,
    })
}

pub(crate) const MEMBER_COLS: &str = "member_id, kind, state, sign_pk, kem_pk, suite, acked_upto, acked_extra, needs_resync, local_user_uuid, reach, last_seen_ms, last_direct_ack_ms, family_on";

pub(crate) fn members_of(conn: &Connection) -> Result<Vec<MemberRow>> {
    let mut st = qe(conn.prepare(&format!("SELECT {MEMBER_COLS} FROM link_member ORDER BY added_ms, member_id")), "list the members")?;
    let rows = qe(st.query_map([], member_row), "list the members")?;
    qe(rows.collect::<std::result::Result<Vec<_>, _>>(), "list the members")
}

pub(crate) fn member_by_id(conn: &Connection, id: &[u8; 16]) -> Result<Option<MemberRow>> {
    qe(
        conn.query_row(&format!("SELECT {MEMBER_COLS} FROM link_member WHERE member_id = ?1"), [id.as_slice()], member_row).optional(),
        "read a member",
    )
}

/// The members of this PC as (member id in hex, kind, state, label), for the screens and the tests.
pub fn members(store: &Store) -> Result<Vec<(String, Kind, MemberState, String)>> {
    let c = store.conn();
    if !schema::exists(c) {
        return Ok(Vec::new());
    }
    let mut st = qe(c.prepare("SELECT member_id, kind, state, label FROM link_member ORDER BY added_ms, member_id"), "list the members")?;
    let rows = qe(
        st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?))),
        "list the members",
    )?;
    let mut out = Vec::new();
    for r in rows {
        let (m, k, s, l) = qe(r, "list the members")?;
        out.push((
            hex(&m),
            Kind::from_code(k),
            match s {
                2 => MemberState::Removed,
                3 => MemberState::Left,
                _ => MemberState::Active,
            },
            l,
        ));
    }
    Ok(out)
}

/// Remove a member (section 12 steps 1 and 2, the local part): mark it removed, stop sending to it and drop its waiting
/// outbox rows and its waiting controls. A removed member is removed for ever. Every member that it introduced and that no
/// person confirmed is removed with it (step 4). The `removed` event and the roster to the other members are not built.
pub fn remove_member(store: &mut Store, member: &[u8; 16], now_ms: i64) -> Result<()> {
    store.transaction(|t| {
        let n = q(
            t.raw().execute("UPDATE link_member SET state = 2, removed_ms = ?2 WHERE member_id = ?1 AND state = 1", params![member.as_slice(), now_ms]),
            "mark a member removed",
        )?;
        if n == 0 {
            return Err(pulse_store::StoreError::BadArgument("no active member with that id".into()));
        }
        q(
            t.raw().execute(
                "UPDATE link_member SET state = 2, removed_ms = ?2 WHERE introduced_by = ?1 AND confirmed = 0 AND state = 1",
                params![member.as_slice(), now_ms],
            ),
            "remove the members that it introduced",
        )?;
        q(
            t.raw().execute(
                "DELETE FROM link_control WHERE to_member IN (SELECT member_id FROM link_member WHERE state != 1)",
                [],
            ),
            "drop the waiting controls of removed members",
        )?;
        Ok(())
    })?;
    crate::node::prune_outbox(store)
}

/// A member says that it leaves the group (spec/linking.md 6.6 `left`): mark it left (state 3), stop sending to it and drop what waits
/// for it. Unlike a removal it takes nobody else with it.
pub(crate) fn mark_left(store: &mut Store, member: &[u8; 16], now_ms: i64) -> Result<()> {
    store.transaction(|t| {
        q(t.raw().execute("UPDATE link_member SET state = 3, removed_ms = ?2 WHERE member_id = ?1 AND state = 1", params![member.as_slice(), now_ms]), "mark a member left")?;
        q(
            t.raw().execute("DELETE FROM link_control WHERE to_member IN (SELECT member_id FROM link_member WHERE state != 1)", []),
            "drop the waiting controls of members that left",
        )?;
        Ok(())
    })?;
    crate::node::prune_outbox(store)
}

/// A person saw the member in the list: it is confirmed (4.6 step 4).
pub fn confirm_member(store: &mut Store, member: &[u8; 16]) -> Result<()> {
    store.transaction(|t| {
        q(t.raw().execute("UPDATE link_member SET confirmed = 1 WHERE member_id = ?1", params![member.as_slice()]), "confirm a member")?;
        Ok(())
    })?;
    Ok(())
}
