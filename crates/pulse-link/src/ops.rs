//! What the door and the screens need from the link tables: the member list with the facts of
//! `link.list`, the ways that a person switched on, the devices that count for "this PC" and for "all my PCs", and the
//! alias groups of section 10. Plain reads and small writes over the tables of `schema.rs`; no network code.

use std::collections::{BTreeMap, BTreeSet};

use pulse_store::Store;
use rusqlite::{OptionalExtension, params};

use crate::clock::next_changed_ms;
use crate::error::{LinkError, Result, q, qe};
use crate::member::{Kind, MemberState};
use crate::schema;
use crate::util::{hex, os_name, unhex16};

/// One member with the facts that `link.list` shows.
#[derive(Debug, Clone)]
pub struct MemberInfo {
    pub member_id: [u8; 16],
    pub kind: Kind,
    pub state: MemberState,
    pub label: String,
    pub os: String,
    /// 0 when nothing was heard from it.
    pub last_seen_ms: i64,
    /// Outbox rows and controls that wait for this member's ack.
    pub waiting: i64,
    /// The local `dev` of the PC that this member speaks for.
    pub dev: Option<i64>,
    pub introduced_by: Option<[u8; 16]>,
    pub confirmed: bool,
    /// An answer to a resync request of this PC came from the member (the first sync of 4.4 is done).
    pub first_sync: bool,
    /// The member's PC was in family mode when it showed its card (spec 4.5).
    pub family_on: bool,
}

fn state_of(c: i64) -> MemberState {
    match c {
        2 => MemberState::Removed,
        3 => MemberState::Left,
        _ => MemberState::Active,
    }
}

fn arr16(v: Vec<u8>) -> [u8; 16] {
    let mut a = [0u8; 16];
    if v.len() == 16 {
        a.copy_from_slice(&v);
    }
    a
}

/// Every member of this PC, in the order they were added. No member when linking was never switched on.
pub fn member_infos(store: &Store) -> Result<Vec<MemberInfo>> {
    let c = store.conn();
    if !schema::exists(c) {
        return Ok(Vec::new());
    }
    let mut st = qe(
        c.prepare(
            "SELECT m.member_id, m.kind, m.state, m.label, m.os, m.last_seen_ms, m.acked_upto, d.dev, m.introduced_by, m.confirmed, m.first_sync, m.family_on \
             FROM link_member m LEFT JOIN link_device d ON d.member_id = m.member_id ORDER BY m.added_ms, m.member_id",
        ),
        "list the members",
    )?;
    let rows = qe(
        st.query_map([], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, Option<Vec<u8>>>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, i64>(10)?,
                r.get::<_, i64>(11)?,
            ))
        }),
        "list the members",
    )?;
    let mut out = Vec::new();
    for r in rows {
        let (id, kind, state, label, os, last, acked, dev, intro, confirmed, first, family) = qe(r, "list the members")?;
        let member_id = arr16(id);
        let state = state_of(state);
        let waiting = if state == MemberState::Active {
            let rows: i64 = qe(c.query_row("SELECT count(*) FROM outbox WHERE id > ?1", [acked], |r| r.get(0)), "count the waiting rows")?;
            let ctl: i64 = qe(c.query_row("SELECT count(*) FROM link_control WHERE to_member = ?1", [member_id.as_slice()], |r| r.get(0)), "count the waiting controls")?;
            rows + ctl
        } else {
            0
        };
        out.push(MemberInfo {
            member_id,
            kind: Kind::from_code(kind),
            state,
            label,
            os,
            last_seen_ms: last,
            waiting,
            dev,
            introduced_by: intro.map(arr16),
            confirmed: confirmed != 0,
            first_sync: first != 0,
            family_on: family != 0,
        });
    }
    Ok(out)
}

/// This member's id, or `None` when linking is not switched on for the person.
pub fn my_member_id(store: &Store, user_uuid: &[u8; 16]) -> Result<Option<[u8; 16]>> {
    let c = store.conn();
    if !schema::exists(c) {
        return Ok(None);
    }
    let v: Option<Vec<u8>> = qe(c.query_row("SELECT member_id FROM link_self WHERE user_uuid = ?1", [user_uuid.as_slice()], |r| r.get(0)).optional(), "read this member")?;
    Ok(v.map(arr16))
}

/// The label of this PC (its `device` row).
pub fn this_pc_label(store: &Store) -> Result<String> {
    let l: Option<String> = qe(
        store.conn().query_row("SELECT label FROM device WHERE flags & 1 = 1", [], |r| r.get::<_, Option<String>>(0)),
        "read the label of this PC",
    )?;
    Ok(l.filter(|s| !s.is_empty()).unwrap_or_else(|| "This PC".to_string()))
}

/// The devices that mean "this PC": flag 1 and flag 2 (spec/linking.md 3.4 step 2).
pub fn own_devs(store: &Store) -> Result<Vec<i64>> {
    let c = store.conn();
    let mut st = qe(c.prepare("SELECT dev FROM device WHERE flags & 3 != 0 ORDER BY dev"), "list this PC's devices")?;
    let rows = qe(st.query_map([], |r| r.get::<_, i64>(0)), "list this PC's devices")?;
    qe(rows.collect::<std::result::Result<Vec<_>, _>>(), "list this PC's devices")
}

/// The PCs of the same person that a read may name: active members of kind `self`, as (member id, dev). A child's or a
/// parent's PC is another person's and is never in this list.
pub fn self_pcs(store: &Store) -> Result<Vec<([u8; 16], i64)>> {
    Ok(member_infos(store)?
        .into_iter()
        .filter(|m| m.state == MemberState::Active && m.kind == Kind::SelfLink)
        .filter_map(|m| m.dev.map(|d| (m.member_id, d)))
        .collect())
}

/// The devices of every member of `kind` (any state), for code that keeps their rows apart.
pub fn member_hex(id: &[u8; 16]) -> String {
    hex(id)
}

pub fn member_from_hex(s: &str) -> Option<[u8; 16]> {
    unhex16(s)
}

/// One way that a person switched on or off (`link_way`): 1 folder, 2 home network, 3 server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WayRow {
    pub way: i64,
    pub on: bool,
    /// The folder path, or the port.
    pub config: String,
}

pub const WAY_FOLDER: i64 = 1;
pub const WAY_HOME: i64 = 2;

pub fn ways(store: &Store, user_uuid: &[u8; 16]) -> Result<Vec<WayRow>> {
    let c = store.conn();
    if !schema::exists(c) {
        return Ok(Vec::new());
    }
    let mut st = qe(c.prepare("SELECT way, on_, config FROM link_way WHERE user_uuid = ?1 ORDER BY way"), "read the ways")?;
    let rows = qe(st.query_map([user_uuid.as_slice()], |r| Ok(WayRow { way: r.get(0)?, on: r.get::<_, i64>(1)? != 0, config: r.get(2)? })), "read the ways")?;
    qe(rows.collect::<std::result::Result<Vec<_>, _>>(), "read the ways")
}

pub fn set_way(store: &mut Store, user_uuid: &[u8; 16], way: i64, on: bool, config: &str) -> Result<()> {
    if !schema::exists(store.conn()) {
        return Err(LinkError::NotLinked);
    }
    store.transaction(|t| {
        q(
            t.raw().execute(
                "INSERT INTO link_way(user_uuid, way, on_, config) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(user_uuid, way) DO UPDATE SET on_ = excluded.on_, config = excluded.config",
                params![user_uuid.as_slice(), way, on as i64, config],
            ),
            "write a way",
        )?;
        Ok(())
    })?;
    Ok(())
}

/// The ids of the members that a way carries for: active members of this PC.
pub fn active_member_ids(store: &Store) -> Result<Vec<[u8; 16]>> {
    Ok(member_infos(store)?.into_iter().filter(|m| m.state == MemberState::Active).map(|m| m.member_id).collect())
}

// ---- aliases (spec/linking.md 10) ------------------------------------------------------------------------------

/// One app key of an alias group, with the system of the PC that used it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasApp {
    pub key: String,
    pub name: String,
    pub os: String,
    /// The label of the PC that used the key last.
    pub pc: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasGroup {
    /// The smallest app key of the group (byte order).
    pub group: String,
    /// 1 proposed, 2 confirmed, 3 refused.
    pub state: i64,
    pub apps: Vec<AliasApp>,
}

pub const ALIAS_PROPOSED: i64 = 1;
pub const ALIAS_CONFIRMED: i64 = 2;
pub const ALIAS_REFUSED: i64 = 3;

/// The system and the label of the PC that used an app last.
fn app_pc(c: &rusqlite::Connection, app_id: i64) -> Result<(String, String)> {
    let row: Option<(i64, Option<String>)> = qe(
        c.query_row(
            "SELECT d.os, d.label FROM day_app a JOIN device d ON d.dev = a.dev WHERE a.app_id = ?1 ORDER BY a.day DESC, d.flags & 1 DESC LIMIT 1",
            [app_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional(),
        "read the PC of an app",
    )?;
    Ok(row.map(|(o, l)| (os_name(o).to_string(), l.unwrap_or_default())).unwrap_or_default())
}

/// The alias groups of a person: every group with its apps. A group is the rows with one `group_key` and one state.
pub fn alias_groups(store: &Store, user: i64) -> Result<Vec<AliasGroup>> {
    let c = store.conn();
    if !schema::exists(c) {
        return Ok(Vec::new());
    }
    let mut st = qe(
        c.prepare("SELECT x.group_key, x.state, a.id, a.key, a.name FROM app_alias x JOIN app a ON a.id = x.app_id WHERE x.user_id = ?1 ORDER BY x.group_key, a.key"),
        "read the alias groups",
    )?;
    let rows = qe(st.query_map([user], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))), "read the alias groups")?;
    let mut map: BTreeMap<(String, i64), Vec<AliasApp>> = BTreeMap::new();
    for r in rows {
        let (group, state, id, key, name) = qe(r, "read the alias groups")?;
        let (os, pc) = app_pc(c, id)?;
        map.entry((group, state)).or_default().push(AliasApp { key, name, os, pc });
    }
    Ok(map.into_iter().map(|((group, state), apps)| AliasGroup { group, state, apps }).collect())
}

fn norm_name(n: &str) -> String {
    n.chars().filter(|c| !c.is_whitespace()).flat_map(|c| c.to_lowercase()).collect()
}

/// Pulse proposes (10): two app keys with the same display name (without case and spaces), used on PCs of two systems,
/// and not yet in a group, get a proposal. Writes `app_alias` rows with state 1; they sync like any config. Returns how
/// many apps got a proposal. Never confirms anything.
pub fn propose_aliases(store: &mut Store, user: i64, now_ms: i64) -> Result<usize> {
    let c = store.conn();
    if !schema::exists(c) {
        return Ok(0);
    }
    let mut st = qe(
        c.prepare(
            "SELECT DISTINCT a.id, a.key, a.name, d.os FROM day_app x JOIN app a ON a.id = x.app_id JOIN device d ON d.dev = x.dev \
             WHERE x.user_id = ?1 AND a.id NOT IN (SELECT app_id FROM app_alias WHERE user_id = ?1)",
        ),
        "look for apps with one name",
    )?;
    let rows = qe(st.query_map([user], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))), "look for apps with one name")?;
    // name -> (os set, apps)
    let mut by_name: BTreeMap<String, (BTreeSet<i64>, BTreeMap<String, i64>)> = BTreeMap::new();
    for r in rows {
        let (id, key, name, os) = qe(r, "look for apps with one name")?;
        let e = by_name.entry(norm_name(&name)).or_default();
        e.0.insert(os);
        e.1.insert(key, id);
    }
    drop(st);
    let dev = store.dev();
    let mut made = 0usize;
    let groups: Vec<BTreeMap<String, i64>> = by_name.into_values().filter(|(os, apps)| os.len() >= 2 && apps.len() >= 2).map(|(_, apps)| apps).collect();
    for apps in groups {
        let at = next_changed_ms(store.conn(), user, now_ms)?;
        let group = apps.keys().next().cloned().unwrap_or_default();
        store.transaction(|t| {
            for id in apps.values() {
                q(
                    t.raw().execute(
                        "INSERT OR IGNORE INTO app_alias(user_id, app_id, group_key, state, changed_ms, changed_dev) VALUES (?1, ?2, ?3, 1, ?4, ?5)",
                        params![user, id, group, at, dev],
                    ),
                    "write an alias proposal",
                )?;
            }
            Ok(())
        })?;
        made += apps.len();
    }
    Ok(made)
}

/// The person answers (10): the apps are one app (state 2) or not (state 3). The group key is the smallest app key of
/// the answer; rows of the same apps in an older group are moved to it. Returns the group.
pub fn answer_alias(store: &mut Store, user: i64, keys: &[String], same: bool, now_ms: i64) -> Result<AliasGroup> {
    if keys.len() < 2 {
        return Err(LinkError::Bad("an alias needs two apps or more".into()));
    }
    let mut ids: BTreeMap<String, i64> = BTreeMap::new();
    for k in keys {
        let id: Option<i64> = qe(store.conn().query_row("SELECT id FROM app WHERE key = ?1", [k.as_str()], |r| r.get(0)).optional(), "find an app")?;
        ids.insert(k.clone(), id.ok_or_else(|| LinkError::Bad("app_unknown".into()))?);
    }
    let group = ids.keys().next().cloned().unwrap_or_default();
    let state = if same { ALIAS_CONFIRMED } else { ALIAS_REFUSED };
    let at = next_changed_ms(store.conn(), user, now_ms)?;
    let dev = store.dev();
    store.transaction(|t| {
        for id in ids.values() {
            q(
                t.raw().execute(
                    "INSERT INTO app_alias(user_id, app_id, group_key, state, changed_ms, changed_dev) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                     ON CONFLICT(user_id, app_id) DO UPDATE SET group_key = excluded.group_key, state = excluded.state, \
                       changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                    params![user, id, group, state, at, dev],
                ),
                "write an alias answer",
            )?;
        }
        Ok(())
    })?;
    let apps = ids
        .iter()
        .map(|(k, id)| {
            let name: String = qe(store.conn().query_row("SELECT name FROM app WHERE id = ?1", [id], |r| r.get(0)), "read an app name")?;
            let (os, pc) = app_pc(store.conn(), *id)?;
            Ok(AliasApp { key: k.clone(), name, os, pc })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(AliasGroup { group, state, apps })
}

/// The uuid of a local person (`user.uuid`): the link tables name the person by it (spec/linking.md 2).
pub fn user_uuid(store: &Store, user_id: i64) -> Result<[u8; 16]> {
    let v: Vec<u8> = qe(store.conn().query_row("SELECT uuid FROM user WHERE id = ?1", [user_id], |r| r.get(0)), "read the uuid of a person")?;
    Ok(arr16(v))
}

/// The highest id in the outbox (0 when it is empty): the caller sees whether something new waits.
pub fn outbox_top(store: &Store) -> Result<i64> {
    qe(store.conn().query_row("SELECT COALESCE(max(id), 0) FROM outbox", [], |r| r.get(0)), "read the outbox")
}
