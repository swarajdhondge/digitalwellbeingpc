//! Build a `bundle` (spec/linking.md 6.2): the items that the outbox names, or the whole state for a resync (6.5).
//! A bundle is state, not a command: rows are closed and never change, config rows carry their change time.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};

use crate::error::{Result, qe};
use crate::member::{Kind, MemberRow, user_id_of};
use crate::schema::code;
use crate::util::hex;

/// One thing to send.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Item {
    Row { tbl: i64, dev: i64, seq: i64 },
    Tomb { dev: i64, seq: i64 },
    Setting { user: i64, key: String },
    Category { user: i64, key: String },
    Limit { user: i64, key: String },
    Alias { user: i64, key: String },
    CfgTomb { user: i64, tbl: i64, key: String },
    Imported { user: i64, dev: i64, day: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dir {
    /// Both sides are the same human: everything flows.
    Group,
    /// A child's PC to a parent's PC (7.1): rows, delete records, limits, categories, goal and rule settings, imported days.
    ChildToParent,
    /// Nothing but `control`.
    Nothing,
}

/// The direction of data that this PC sends to a member of this kind.
pub(crate) fn send_dir(k: Kind) -> Dir {
    match k {
        Kind::SelfLink => Dir::Group,
        Kind::MyParent => Dir::ChildToParent,
        Kind::MyChild => Dir::Nothing,
    }
}

/// The direction of data that this PC accepts from a member of this kind.
pub(crate) fn accept_dir(k: Kind) -> Dir {
    match k {
        Kind::SelfLink => Dir::Group,
        Kind::MyChild => Dir::ChildToParent,
        Kind::MyParent => Dir::Nothing,
    }
}

/// A class of data, for the table of 7.1.
pub(crate) enum Class<'a> {
    Rows,
    Tombstone,
    Setting(&'a str),
    Limit,
    Category,
    Alias,
    Imported,
    CfgTomb(i64),
}

pub(crate) fn flows(d: Dir, c: &Class<'_>) -> bool {
    match d {
        Dir::Group => true,
        Dir::Nothing => false,
        Dir::ChildToParent => match c {
            Class::Rows | Class::Tombstone | Class::Limit | Class::Category | Class::Imported => true,
            Class::Setting(k) => k.starts_with("goal.") || k.starts_with("rule.") || k.starts_with("hearing."),
            Class::CfgTomb(t) => *t == 8,
            Class::Alias => false,
        },
    }
}

/// A setting that may leave this PC at all (3.2): of a person, not `device.`, in the catalogue.
pub(crate) fn setting_may_travel(key: &str) -> bool {
    !key.starts_with("device.")
        && pulse_store::CATALOGUE.iter().any(|d| d.key == key && d.scope == pulse_store::Scope::User)
}

#[derive(Debug, Clone)]
pub(crate) struct Ob {
    pub id: i64,
    pub kind: i64,
    pub tbl: i64,
    pub row_dev: Option<i64>,
    pub row_seq: Option<i64>,
    pub cfg_user: Option<i64>,
    pub cfg_key: Option<String>,
}

pub(crate) fn read_outbox(conn: &Connection, after: i64, limit: i64) -> Result<Vec<Ob>> {
    let mut st = qe(
        conn.prepare("SELECT id, kind, tbl, row_dev, row_seq, cfg_user, cfg_key FROM outbox WHERE id > ?1 ORDER BY id LIMIT ?2"),
        "read the outbox",
    )?;
    let rows = qe(
        st.query_map([after, limit], |r| {
            Ok(Ob { id: r.get(0)?, kind: r.get(1)?, tbl: r.get(2)?, row_dev: r.get(3)?, row_seq: r.get(4)?, cfg_user: r.get(5)?, cfg_key: r.get(6)? })
        }),
        "read the outbox",
    )?;
    qe(rows.collect::<std::result::Result<Vec<_>, _>>(), "read the outbox")
}

fn item_of(o: &Ob) -> Option<Item> {
    match (o.kind, o.tbl) {
        (2, 1..=5) => Some(Item::Row { tbl: o.tbl, dev: o.row_dev?, seq: o.row_seq? }),
        (3, code::TBL_TOMBSTONE) => Some(Item::Tomb { dev: o.row_dev?, seq: o.row_seq? }),
        (4, code::TBL_SETTING) => Some(Item::Setting { user: o.cfg_user?, key: o.cfg_key.clone()? }),
        (4, code::TBL_CATEGORY) => Some(Item::Category { user: o.cfg_user?, key: o.cfg_key.clone()? }),
        (4, code::TBL_LIMIT) => Some(Item::Limit { user: o.cfg_user?, key: o.cfg_key.clone()? }),
        (4, code::TBL_ALIAS) => Some(Item::Alias { user: o.cfg_user?, key: o.cfg_key.clone()? }),
        (4, code::TBL_CONFIG_TOMBSTONE) => {
            let k = o.cfg_key.clone()?;
            let (t, key) = k.split_once(':')?;
            Some(Item::CfgTomb { user: o.cfg_user?, tbl: t.parse().ok()?, key: key.to_string() })
        }
        (4, code::TBL_IMPORTED) => Some(Item::Imported { user: o.cfg_user?, dev: o.row_dev?, day: o.row_seq? }),
        _ => None,
    }
}

fn app_id_of(conn: &Connection, key: &str) -> Result<Option<i64>> {
    qe(conn.query_row("SELECT id FROM app WHERE key = ?1", [key], |r| r.get(0)).optional(), "find an app")
}

/// The person and the origin device of an item, or None when the item is gone (deleted since it was queued).
fn user_and_origin(conn: &Connection, it: &Item) -> Result<Option<(i64, i64)>> {
    let one = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> Result<Option<(i64, i64)>> {
        qe(conn.query_row(sql, p, |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).optional(), "read an item")
    };
    Ok(match it {
        Item::Row { tbl, dev, seq } => {
            let name = pulse_store::UsageTable::ALL.iter().find(|t| t.code() == *tbl).map(|t| t.sql_name());
            match name {
                Some(n) => one(&format!("SELECT user_id, dev FROM {n} WHERE dev = ?1 AND seq = ?2 AND flags & 1 = 0"), &[dev, seq])?,
                None => None,
            }
        }
        Item::Tomb { dev, seq } => one("SELECT user_id, dev FROM tombstone WHERE dev = ?1 AND seq = ?2", &[dev, seq])?,
        Item::Setting { user, key } => one("SELECT user_id, changed_dev FROM setting WHERE user_id = ?1 AND key = ?2", &[user, key])?,
        Item::Category { user, key } => match app_id_of(conn, key)? {
            Some(a) => one("SELECT user_id, changed_dev FROM app_category WHERE user_id = ?1 AND app_id = ?2", &[user, &a])?,
            None => None,
        },
        Item::Limit { user, key } => match app_id_of(conn, key)? {
            Some(a) => one("SELECT user_id, changed_dev FROM app_limit WHERE user_id = ?1 AND app_id = ?2", &[user, &a])?,
            None => None,
        },
        Item::Alias { user, key } => match app_id_of(conn, key)? {
            Some(a) => one("SELECT user_id, changed_dev FROM app_alias WHERE user_id = ?1 AND app_id = ?2", &[user, &a])?,
            None => None,
        },
        Item::CfgTomb { user, tbl, key } => {
            one("SELECT user_id, changed_dev FROM config_tombstone WHERE user_id = ?1 AND tbl = ?2 AND key = ?3", &[user, tbl, key])?
        }
        Item::Imported { user, dev, day } => one("SELECT user_id, dev FROM link_imported_day WHERE user_id = ?1 AND dev = ?2 AND day = ?3", &[user, dev, day])?,
    })
}

fn class_of(it: &Item) -> Class<'_> {
    match it {
        Item::Row { .. } => Class::Rows,
        Item::Tomb { .. } => Class::Tombstone,
        Item::Setting { key, .. } => Class::Setting(key),
        Item::Category { .. } => Class::Category,
        Item::Limit { .. } => Class::Limit,
        Item::Alias { .. } => Class::Alias,
        Item::CfgTomb { tbl, .. } => Class::CfgTomb(*tbl),
        Item::Imported { .. } => Class::Imported,
    }
}

/// The member that owns a local device number: None for a device of this PC (flag 1 or 2).
pub(crate) fn owner_of_dev(conn: &Connection, dev: i64) -> Result<Option<[u8; 16]>> {
    let v: Option<Vec<u8>> = qe(conn.query_row("SELECT member_id FROM link_device WHERE dev = ?1", [dev], |r| r.get(0)).optional(), "find a device's owner")?;
    Ok(v.and_then(|b| b.try_into().ok()))
}

fn reach_of(m: &MemberRow) -> BTreeSet<String> {
    serde_json::from_str::<Vec<String>>(&m.reach).unwrap_or_default().into_iter().collect()
}

/// Which of the queued items go to member `m` (7.1 and 7.3). `resync` skips the forwarding rules: a member that asks
/// for everything gets everything, also what it made itself.
pub(crate) fn select_items(conn: &Connection, m: &MemberRow, obs: &[Ob]) -> Result<Vec<Item>> {
    let person = user_id_of(conn, &m.local_user_uuid)?;
    let dir = send_dir(m.kind);
    let all = crate::member::members_of(conn)?;
    let mut out: Vec<Item> = Vec::new();
    for o in obs {
        let Some(it) = item_of(o) else { continue };
        if !flows(dir, &class_of(&it)) {
            continue;
        }
        if let Item::Setting { key, .. } = &it {
            if !setting_may_travel(key) {
                continue;
            }
        }
        let Some((user, origin_dev)) = user_and_origin(conn, &it)? else { continue };
        if user != person {
            continue;
        }
        if let Some(origin) = owner_of_dev(conn, origin_dev)? {
            // Not this PC's own: forwarding (7.3). Never back to its origin; never from a removed origin;
            // never to a member that the origin reached directly in the last 6 hours.
            if origin == m.member_id {
                continue;
            }
            match all.iter().find(|x| x.member_id == origin) {
                Some(om) if om.state == 1 => {
                    if reach_of(om).contains(&hex(&m.member_id)) {
                        continue;
                    }
                }
                _ => continue,
            }
        }
        if !out.contains(&it) {
            out.push(it);
        }
    }
    Ok(out)
}

/// The whole state of one person, as items, for a resync answer (6.5): the rows from `from_day` on, every delete
/// record, config row, config tombstone, alias and imported day.
pub(crate) fn resync_items(conn: &Connection, m: &MemberRow, from_day: i64) -> Result<Vec<Item>> {
    let person = user_id_of(conn, &m.local_user_uuid)?;
    let dir = send_dir(m.kind);
    let mut out = Vec::new();
    let col = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> Result<Vec<Vec<Sql>>> {
        let mut st = qe(conn.prepare(sql), "read the state for a resync")?;
        let n = st.column_count();
        let rows = qe(
            st.query_map(p, |r| (0..n).map(|i| r.get::<_, Sql>(i)).collect::<rusqlite::Result<Vec<_>>>()),
            "read the state for a resync",
        )?;
        qe(rows.collect::<std::result::Result<Vec<_>, _>>(), "read the state for a resync")
    };
    let int = |v: &Sql| if let Sql::Integer(i) = v { *i } else { 0 };
    let text = |v: &Sql| if let Sql::Text(s) = v { s.clone() } else { String::new() };
    if flows(dir, &Class::Rows) {
        for t in pulse_store::UsageTable::ALL {
            for r in col(
                &format!("SELECT dev, seq FROM {} WHERE user_id = ?1 AND day >= ?2 AND flags & 1 = 0 ORDER BY dev, seq", t.sql_name()),
                &[&person, &from_day],
            )? {
                out.push(Item::Row { tbl: t.code(), dev: int(&r[0]), seq: int(&r[1]) });
            }
        }
    }
    if flows(dir, &Class::Tombstone) {
        for r in col("SELECT dev, seq FROM tombstone WHERE user_id = ?1 ORDER BY dev, seq", &[&person])? {
            out.push(Item::Tomb { dev: int(&r[0]), seq: int(&r[1]) });
        }
    }
    for r in col("SELECT key FROM setting WHERE user_id = ?1 ORDER BY key", &[&person])? {
        let k = text(&r[0]);
        if setting_may_travel(&k) && flows(dir, &Class::Setting(&k)) {
            out.push(Item::Setting { user: person, key: k });
        }
    }
    for (sql, mk) in [
        ("SELECT a.key FROM app_category c JOIN app a ON a.id = c.app_id WHERE c.user_id = ?1 ORDER BY a.key", 0),
        ("SELECT a.key FROM app_limit c JOIN app a ON a.id = c.app_id WHERE c.user_id = ?1 ORDER BY a.key", 1),
        ("SELECT a.key FROM app_alias c JOIN app a ON a.id = c.app_id WHERE c.user_id = ?1 ORDER BY a.key", 2),
    ] {
        let cls = match mk {
            0 => Class::Category,
            1 => Class::Limit,
            _ => Class::Alias,
        };
        if !flows(dir, &cls) {
            continue;
        }
        if mk == 2 && !crate::schema::exists(conn) {
            continue;
        }
        for r in col(sql, &[&person])? {
            let k = text(&r[0]);
            out.push(match mk {
                0 => Item::Category { user: person, key: k },
                1 => Item::Limit { user: person, key: k },
                _ => Item::Alias { user: person, key: k },
            });
        }
    }
    for r in col("SELECT tbl, key FROM config_tombstone WHERE user_id = ?1 ORDER BY tbl, key", &[&person])? {
        let t = int(&r[0]);
        if flows(dir, &Class::CfgTomb(t)) {
            out.push(Item::CfgTomb { user: person, tbl: t, key: text(&r[1]) });
        }
    }
    if flows(dir, &Class::Imported) {
        for r in col("SELECT dev, day FROM link_imported_day WHERE user_id = ?1 ORDER BY dev, day", &[&person])? {
            out.push(Item::Imported { user: person, dev: int(&r[0]), day: int(&r[1]) });
        }
    }
    Ok(out)
}

/// Collects what a bundle names: the items' JSON and the small tables behind them.
struct Acc<'a> {
    conn: &'a Connection,
    my_member: [u8; 16],
    devices: BTreeMap<String, Value>,
    apps: BTreeMap<String, String>,
    sites: BTreeSet<String>,
    audio: BTreeSet<(String, i64)>,
    rows: BTreeMap<&'static str, Vec<Value>>,
    tombstones: Vec<Value>,
    settings: Vec<Value>,
    limits: Vec<Value>,
    categories: Vec<Value>,
    aliases: Vec<Value>,
    cfg_tombs: Vec<Value>,
    imported: Vec<Value>,
}

impl<'a> Acc<'a> {
    fn dev(&mut self, dev: i64) -> Result<String> {
        let (uuid, os, label): (Vec<u8>, i64, Option<String>) = qe(
            self.conn.query_row("SELECT uuid, os, label FROM device WHERE dev = ?1", [dev], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))),
            "read a device",
        )?;
        let u = hex(&uuid);
        if !self.devices.contains_key(&u) {
            let owner = owner_of_dev(self.conn, dev)?.unwrap_or(self.my_member);
            self.devices.insert(
                u.clone(),
                json!({ "uuid": u, "os": crate::util::os_name(os), "label": label.unwrap_or_default(), "member": hex(&owner) }),
            );
        }
        Ok(u)
    }

    fn app(&mut self, id: i64) -> Result<String> {
        let (k, n): (String, String) = qe(self.conn.query_row("SELECT key, name FROM app WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))), "read an app")?;
        self.apps.insert(k.clone(), n);
        Ok(k)
    }

    fn add(&mut self, it: &Item) -> Result<()> {
        let c = self.conn;
        match it {
            Item::Row { tbl, dev, seq } => {
                let du = self.dev(*dev)?;
                let (name, sql): (&'static str, String) = match tbl {
                    1 => ("app_use", "SELECT day, start_ms, end_ms, off_min, flags, app_id FROM app_use WHERE dev = ?1 AND seq = ?2".into()),
                    2 => ("screen_seg", "SELECT day, start_ms, end_ms, off_min, flags FROM screen_seg WHERE dev = ?1 AND seq = ?2".into()),
                    3 => ("web_use", "SELECT day, start_ms, end_ms, off_min, flags, app_id, site_id FROM web_use WHERE dev = ?1 AND seq = ?2".into()),
                    4 => ("sound_use", "SELECT day, start_ms, end_ms, off_min, flags, audio_id, avg_vol, max_spl, listen_ms, harm_ms, was_harmful FROM sound_use WHERE dev = ?1 AND seq = ?2".into()),
                    _ => ("focus_session", "SELECT day, start_ms, end_ms, off_min, flags, planned_min, level, completed, warnings, overrides FROM focus_session WHERE dev = ?1 AND seq = ?2".into()),
                };
                let g = |r: &rusqlite::Row<'_>, i: usize| r.get::<_, i64>(i);
                let base = |r: &rusqlite::Row<'_>| -> rusqlite::Result<serde_json::Map<String, Value>> {
                    let mut m = serde_json::Map::new();
                    m.insert("dev".into(), json!(du));
                    m.insert("seq".into(), json!(seq));
                    m.insert("day".into(), json!(g(r, 0)?));
                    m.insert("start_ms".into(), json!(g(r, 1)?));
                    m.insert("end_ms".into(), json!(g(r, 2)?));
                    m.insert("off_min".into(), json!(g(r, 3)?));
                    m.insert("flags".into(), json!(g(r, 4)?));
                    Ok(m)
                };
                let (mut m, extra): (serde_json::Map<String, Value>, Vec<Sql>) = qe(
                    c.query_row(&sql, [dev, seq], |r| {
                        let m = base(r)?;
                        let n = r.as_ref().column_count();
                        let extra = (5..n).map(|i| r.get::<_, Sql>(i)).collect::<rusqlite::Result<Vec<_>>>()?;
                        Ok((m, extra))
                    }),
                    "read a row",
                )?;
                let int = |v: &Sql| if let Sql::Integer(i) = v { *i } else { 0 };
                let real = |v: &Sql| match v {
                    Sql::Real(f) => *f,
                    Sql::Integer(i) => *i as f64,
                    _ => 0.0,
                };
                match tbl {
                    1 => {
                        let k = self.app(int(&extra[0]))?;
                        m.insert("app".into(), json!(k));
                    }
                    3 => {
                        let k = self.app(int(&extra[0]))?;
                        let h: String = qe(c.query_row("SELECT host FROM site WHERE id = ?1", [int(&extra[1])], |r| r.get(0)), "read a site")?;
                        self.sites.insert(h.clone());
                        m.insert("app".into(), json!(k));
                        m.insert("site".into(), json!(h));
                    }
                    4 => {
                        let (n, t): (String, i64) = qe(c.query_row("SELECT name, type FROM audio_device WHERE id = ?1", [int(&extra[0])], |r| Ok((r.get(0)?, r.get(1)?))), "read an audio device")?;
                        self.audio.insert((n.clone(), t));
                        m.insert("audio".into(), json!(n));
                        m.insert("audio_type".into(), json!(t));
                        m.insert("avg_vol".into(), json!(real(&extra[1])));
                        m.insert("max_spl".into(), json!(real(&extra[2])));
                        m.insert("listen_ms".into(), json!(int(&extra[3])));
                        m.insert("harm_ms".into(), json!(int(&extra[4])));
                        m.insert("was_harmful".into(), json!(int(&extra[5])));
                    }
                    5 => {
                        for (i, k) in ["planned_min", "level", "completed", "warnings", "overrides"].iter().enumerate() {
                            m.insert((*k).into(), json!(int(&extra[i])));
                        }
                    }
                    _ => {}
                }
                self.rows.entry(name).or_default().push(Value::Object(m));
            }
            Item::Tomb { dev, seq } => {
                let r: (i64, i64, i64, Option<i64>, Option<i64>, Option<i64>, Option<i64>, i64, i64) = qe(
                    c.query_row(
                        "SELECT scope_dev, kind, tbl, row_dev, row_seq, day_from, day_to, made_ms, reason FROM tombstone WHERE dev = ?1 AND seq = ?2",
                        [dev, seq],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
                    ),
                    "read a delete record",
                )?;
                let du = self.dev(*dev)?;
                let scope = if r.0 == 0 { "all".to_string() } else { self.dev(r.0)? };
                let row_dev = match r.3 {
                    Some(d) => Some(self.dev(d)?),
                    None => None,
                };
                self.tombstones.push(json!({
                    "dev": du, "seq": seq, "scope": scope, "kind": r.1, "tbl": r.2, "row_dev": row_dev, "row_seq": r.4,
                    "day_from": r.5, "day_to": r.6, "made_ms": r.7, "reason": r.8
                }));
            }
            Item::Setting { user, key } => {
                let (v, ms, d): (Sql, i64, i64) = qe(
                    c.query_row("SELECT value, changed_ms, changed_dev FROM setting WHERE user_id = ?1 AND key = ?2", rusqlite::params![user, key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))),
                    "read a setting",
                )?;
                let du = self.dev(d)?;
                let jv = match v {
                    Sql::Integer(i) => json!(i),
                    Sql::Real(f) => json!(f),
                    Sql::Text(t) => json!(t),
                    _ => Value::Null,
                };
                self.settings.push(json!({ "key": key, "value": jv, "changed_ms": ms, "changed_dev": du }));
            }
            Item::Category { user, key } => {
                let a = app_id_of(c, key)?.ok_or_else(|| crate::error::LinkError::Bad("a category's app is gone".into()))?;
                let (cat, src, ms, d): (i64, i64, i64, i64) = qe(
                    c.query_row("SELECT category, source, changed_ms, changed_dev FROM app_category WHERE user_id = ?1 AND app_id = ?2", [user, &a], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))),
                    "read a category",
                )?;
                let k = self.app(a)?;
                let du = self.dev(d)?;
                self.categories.push(json!({ "app": k, "category": cat, "source": src, "changed_ms": ms, "changed_dev": du }));
            }
            Item::Limit { user, key } => {
                let a = app_id_of(c, key)?.ok_or_else(|| crate::error::LinkError::Bad("a limit's app is gone".into()))?;
                let r: [Sql; 12] = qe(
                    c.query_row(
                        "SELECT enabled, daily_min, sched_on, sched_sh, sched_sm, sched_eh, sched_em, level, remind_min, changed_ms, changed_dev, 0 FROM app_limit WHERE user_id = ?1 AND app_id = ?2",
                        [user, &a],
                        |r| {
                            let mut o: [Sql; 12] = std::array::from_fn(|_| Sql::Null);
                            for (i, x) in o.iter_mut().enumerate() {
                                *x = r.get(i)?;
                            }
                            Ok(o)
                        },
                    ),
                    "read a limit",
                )?;
                let n = |i: usize| if let Sql::Integer(x) = &r[i] { json!(x) } else { Value::Null };
                let d = if let Sql::Integer(x) = &r[10] { *x } else { 0 };
                let k = self.app(a)?;
                let du = self.dev(d)?;
                self.limits.push(json!({
                    "app": k, "enabled": n(0), "daily_min": n(1), "sched_on": n(2), "sched_sh": n(3), "sched_sm": n(4),
                    "sched_eh": n(5), "sched_em": n(6), "level": n(7), "remind_min": n(8), "changed_ms": n(9), "changed_dev": du
                }));
            }
            Item::Alias { user, key } => {
                let a = app_id_of(c, key)?.ok_or_else(|| crate::error::LinkError::Bad("an alias's app is gone".into()))?;
                let (g, s, ms, d): (String, i64, i64, i64) = qe(
                    c.query_row("SELECT group_key, state, changed_ms, changed_dev FROM app_alias WHERE user_id = ?1 AND app_id = ?2", [user, &a], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))),
                    "read an alias",
                )?;
                let k = self.app(a)?;
                let du = self.dev(d)?;
                self.aliases.push(json!({ "app": k, "group_key": g, "state": s, "changed_ms": ms, "changed_dev": du }));
            }
            Item::CfgTomb { user, tbl, key } => {
                let (ms, d): (i64, i64) = qe(
                    c.query_row("SELECT changed_ms, changed_dev FROM config_tombstone WHERE user_id = ?1 AND tbl = ?2 AND key = ?3", rusqlite::params![user, tbl, key], |r| Ok((r.get(0)?, r.get(1)?))),
                    "read a config removal",
                )?;
                let du = self.dev(d)?;
                self.cfg_tombs.push(json!({ "tbl": tbl, "key": key, "changed_ms": ms, "changed_dev": du }));
            }
            Item::Imported { user, dev, day } => {
                let ms: i64 = qe(
                    c.query_row("SELECT imp_ms FROM link_imported_day WHERE user_id = ?1 AND dev = ?2 AND day = ?3", [user, dev, day], |r| r.get(0)),
                    "read an imported day",
                )?;
                let du = self.dev(*dev)?;
                self.imported.push(json!({ "dev": du, "day": day, "imp_ms": ms }));
            }
        }
        Ok(())
    }
}

/// Make the JSON body of a bundle from items (they exist; the caller filtered them).
pub(crate) fn assemble(
    conn: &Connection,
    my_member: [u8; 16],
    items: &[Item],
    outbox: Option<(i64, i64)>,
    resync: Option<(&str, i64)>,
    reach: &[String],
) -> Result<Value> {
    let mut a = Acc {
        conn,
        my_member,
        devices: BTreeMap::new(),
        apps: BTreeMap::new(),
        sites: BTreeSet::new(),
        audio: BTreeSet::new(),
        rows: BTreeMap::new(),
        tombstones: vec![],
        settings: vec![],
        limits: vec![],
        categories: vec![],
        aliases: vec![],
        cfg_tombs: vec![],
        imported: vec![],
    };
    for it in items {
        a.add(it)?;
    }
    let mut rows = serde_json::Map::new();
    for t in ["app_use", "screen_seg", "web_use", "sound_use", "focus_session"] {
        rows.insert(t.into(), Value::Array(a.rows.remove(t).unwrap_or_default()));
    }
    Ok(json!({
        "v": 1, "person": "self",
        "outbox": outbox.map(|(f, l)| json!([f, l])),
        "resync": resync.map(|(id, n)| json!({ "id": id, "n": n })),
        "reach": reach,
        "devices": a.devices.into_values().collect::<Vec<_>>(),
        "imported_days": a.imported,
        "apps": a.apps.into_iter().map(|(k, n)| json!({ "key": k, "name": n })).collect::<Vec<_>>(),
        "sites": a.sites.into_iter().map(|h| json!({ "host": h })).collect::<Vec<_>>(),
        "audio": a.audio.into_iter().map(|(n, t)| json!({ "name": n, "type": t })).collect::<Vec<_>>(),
        "rows": rows,
        "tombstones": a.tombstones, "settings": a.settings, "limits": a.limits, "categories": a.categories,
        "aliases": a.aliases, "config_tombstones": a.cfg_tombs, "dashboards": []
    }))
}
