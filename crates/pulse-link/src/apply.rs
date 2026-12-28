//! Apply a `bundle` in one transaction (spec/linking.md sections 8 and 9). A message is a state, not a command:
//! a row that exists is left alone, a config row wins only when it is later, a delete record covers what it names.
//! So a message that comes twice, late or out of order changes nothing wrong (rule 1).

use std::collections::HashMap;

use pulse_store::{FocusStats, NewDetail, NewRow, RowId, SettingValue, SoundStats, Store, StoreError, Tx, When, flags, local_day};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

use crate::bundle::{Class, accept_dir, flows, setting_may_travel};
use crate::error::{Result, q};
use crate::member::{Kind, MemberRow, ensure_device_row, self_keys};
use crate::util::{arr, i, os_code, s, unhex16};

/// What one applied message did. The log keeps these counts and never the data (D7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    /// The message id was applied before: nothing was changed.
    pub repeat: bool,
    pub rows_new: u64,
    pub rows_known: u64,
    /// Items that broke a rule of 3.2, 8.1 or the interval rules (counted by kind of fault, never logged in full).
    pub dropped: u64,
    pub tombstones_new: u64,
    /// Usage rows removed by delete records of other PCs.
    pub rows_deleted: u64,
    pub config_applied: u64,
    /// Config changes that changed one of the few controls: the screen raises the alert `linked_change` (11.1).
    pub rule_changes: u64,
    /// The member that sent the bundle (the alert names it).
    pub sender: [u8; 16],
}

type SResult<T> = std::result::Result<T, StoreError>;

fn newer(a_ms: i64, a_uuid: &[u8], b_ms: i64, b_uuid: &[u8]) -> bool {
    (a_ms, a_uuid) > (b_ms, b_uuid)
}

/// Map the devices of a bundle to local `dev` numbers, or None when the device breaks the owner rules of 8.1 step 1.
fn map_devices(tx: &Transaction<'_>, sender: &MemberRow, my_member: &[u8; 16], body: &Value, now_ms: i64, rep: &mut ApplyReport) -> SResult<HashMap<String, Option<i64>>> {
    let known: Vec<([u8; 16], i64)> = {
        let mut st = q(tx.prepare("SELECT member_id, state FROM link_member"), "list members")?;
        let rows = q(st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))), "list members")?;
        let mut v = Vec::new();
        for r in rows {
            let (m, st) = q(r, "list members")?;
            if let Ok(a) = <[u8; 16]>::try_from(m) {
                v.push((a, st));
            }
        }
        v
    };
    let mut map = HashMap::new();
    for d in arr(body, "devices") {
        let (Some(u), Some(owner_hex)) = (s(d, "uuid"), s(d, "member")) else { rep.dropped += 1; continue };
        let (Some(uuid), Some(owner)) = (unhex16(u), unhex16(owner_hex)) else { rep.dropped += 1; continue };
        let os = os_code(s(d, "os").unwrap_or(""));
        let label = s(d, "label").unwrap_or("");
        // Who may own it: the sender; or, in a self group, another member of the group, or this PC.
        let owner_state = known.iter().find(|(m, _)| *m == owner).map(|(_, st)| *st);
        let owner_ok = owner == sender.member_id
            || (sender.kind == Kind::SelfLink && (owner == *my_member || owner_state.is_some()));
        let existing: Option<(i64, i64)> = q(
            tx.query_row("SELECT dev, flags FROM device WHERE uuid = ?1", [uuid.as_slice()], |r| Ok((r.get(0)?, r.get(1)?))).optional(),
            "look for a device",
        )?;
        let mapped = match existing {
            Some((_, f)) if f & 1 == 1 => None, // this PC's own device: only this PC makes those rows
            Some((dev, f)) if f & 2 == 2 => Some(dev), // an earlier file of this PC: taken back
            Some((dev, _)) => {
                let o: Option<Vec<u8>> = q(tx.query_row("SELECT member_id FROM link_device WHERE dev = ?1", [dev], |r| r.get(0)).optional(), "find an owner")?;
                match o {
                    Some(o) if o == owner => Some(dev),
                    _ => None, // a device keeps the owner it has
                }
            }
            None if owner_ok => {
                let dev = ensure_device_row(tx, &uuid, os, label, now_ms)?;
                q(tx.execute("INSERT OR REPLACE INTO link_device(dev, member_id) VALUES (?1, ?2)", params![dev, owner.as_slice()]), "write a device owner")?;
                Some(dev)
            }
            None => None,
        };
        // Items whose origin member was removed are dropped, also when an active member forwards them (7.3).
        let mapped = match (mapped, owner_state) {
            (Some(_), Some(2)) | (Some(_), Some(3)) if owner != sender.member_id => None,
            (m, _) => m,
        };
        if mapped.is_none() {
            rep.dropped += 1;
        }
        map.insert(u.to_string(), mapped);
    }
    Ok(map)
}

fn covered(tx: &Transaction<'_>, user: i64, tbl: i64, dev: i64, seq: i64, day: i64, start_ms: i64) -> SResult<bool> {
    let n: Option<i64> = q(
        tx.query_row(
            "SELECT 1 FROM tombstone WHERE user_id = ?1 AND ( \
               (kind = 2 AND (tbl = 0 OR tbl = ?2) AND (scope_dev = 0 OR scope_dev = ?3) AND ?4 BETWEEN day_from AND day_to AND ?5 < made_ms) \
               OR (kind = 1 AND tbl = ?2 AND row_dev = ?3 AND row_seq = ?6)) LIMIT 1",
            params![user, tbl, dev, day, start_ms, seq],
            |r| r.get(0),
        )
        .optional(),
        "look for a delete record",
    )?;
    Ok(n.is_some())
}

fn apply_tombstones(t: &mut Tx<'_>, user: i64, body: &Value, devmap: &HashMap<String, Option<i64>>, rep: &mut ApplyReport) -> SResult<()> {
    for d in arr(body, "tombstones") {
        let dev = s(d, "dev").and_then(|u| devmap.get(u).copied().flatten());
        let (Some(dev), Some(seq), Some(kind), Some(tbl), Some(made), Some(reason)) =
            (dev, i(d, "seq"), i(d, "kind"), i(d, "tbl"), i(d, "made_ms"), i(d, "reason"))
        else { rep.dropped += 1; continue };
        let scope: Option<i64> = match s(d, "scope") {
            Some("all") => Some(0),
            Some(u) => devmap.get(u).copied().flatten(),
            None => None,
        };
        let Some(scope) = scope else { rep.dropped += 1; continue };
        if !(kind == 1 || kind == 2) || !(0..=5).contains(&tbl) {
            rep.dropped += 1;
            continue;
        }
        let row_dev = s(d, "row_dev").and_then(|u| devmap.get(u).copied().flatten());
        let row_seq = i(d, "row_seq");
        let (from, to) = (i(d, "day_from"), i(d, "day_to"));
        if kind == 2 && (from.is_none() || to.is_none()) || kind == 1 && (row_dev.is_none() || row_seq.is_none()) {
            rep.dropped += 1;
            continue;
        }
        let existing: Option<(i64, i64)> = q(
            t.raw().query_row("SELECT day_to, made_ms FROM tombstone WHERE dev = ?1 AND seq = ?2", [dev, seq], |r| Ok((r.get(0)?, r.get(1)?))).optional(),
            "look for a delete record",
        )?;
        match existing {
            None => {
                q(
                    t.raw().execute(
                        "INSERT INTO tombstone(dev, seq, user_id, scope_dev, kind, tbl, row_dev, row_seq, day_from, day_to, made_ms, reason) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                        params![dev, seq, user, scope, kind, tbl, row_dev, row_seq, from, to, made, reason],
                    ),
                    "store a delete record",
                )?;
                rep.tombstones_new += 1;
            }
            Some((old_to, _)) if reason == 4 && kind == 2 && to.unwrap_or(0) > old_to => {
                // A retention record grows in place: the larger `day_to` and the `made_ms` that goes with it (8.3).
                q(
                    t.raw().execute("UPDATE tombstone SET day_to = ?3, made_ms = ?4 WHERE dev = ?1 AND seq = ?2", params![dev, seq, to, made]),
                    "grow a retention record",
                )?;
            }
            Some(_) => continue,
        }
        if kind == 2 {
            let (n, _open) = t.delete_covered(user, tbl, if scope == 0 { None } else { Some(scope) }, from.unwrap_or(0), to.unwrap_or(0), made, reason == 3)?;
            rep.rows_deleted += n;
        } else if let (Some(rd), Some(rs)) = (row_dev, row_seq) {
            for table in pulse_store::UsageTable::ALL {
                if tbl != 0 && tbl != table.code() {
                    continue;
                }
                let day: Option<i64> = q(
                    t.raw().query_row(&format!("SELECT day FROM {} WHERE dev = ?1 AND seq = ?2 AND user_id = ?3", table.sql_name()), params![rd, rs, user], |r| r.get(0)).optional(),
                    "find a row to delete",
                )?;
                if let Some(day) = day {
                    q(t.raw().execute(&format!("DELETE FROM {} WHERE dev = ?1 AND seq = ?2", table.sql_name()), [rd, rs]), "delete a row")?;
                    t.recount_day(user, day, rd)?;
                    rep.rows_deleted += 1;
                }
            }
        }
    }
    Ok(())
}

fn apply_rows(t: &mut Tx<'_>, user: i64, body: &Value, devmap: &HashMap<String, Option<i64>>, rep: &mut ApplyReport) -> SResult<()> {
    let names: HashMap<&str, &str> = arr(body, "apps").iter().filter_map(|a| Some((s(a, "key")?, s(a, "name")?))).collect();
    let rows = body.get("rows");
    let tables = [("app_use", 1i64), ("screen_seg", 2), ("web_use", 3), ("sound_use", 4), ("focus_session", 5)];
    for (name, tbl) in tables {
        let list = rows.map(|r| arr(r, name)).unwrap_or(&[]);
        for r in list {
            let dev = s(r, "dev").and_then(|u| devmap.get(u).copied().flatten());
            let (Some(dev), Some(seq), Some(day), Some(start), Some(end), Some(off), Some(fl)) =
                (dev, i(r, "seq"), i(r, "day"), i(r, "start_ms"), i(r, "end_ms"), i(r, "off_min"), i(r, "flags"))
            else { rep.dropped += 1; continue };
            if fl & flags::OPEN != 0 || !(1..=1_099_511_627_775).contains(&seq) || !(-1440..=1440).contains(&off) || local_day(start, off as i32) != day {
                rep.dropped += 1;
                continue;
            }
            if covered(t.raw(), user, tbl, dev, seq, day, start)? {
                rep.dropped += 1; // a delete record covers it: deleted data stays deleted
                continue;
            }
            let mut sound = None;
            let mut focus = None;
            let detail = match tbl {
                1 => {
                    let Some(k) = s(r, "app") else { rep.dropped += 1; continue };
                    NewDetail::App { app_id: t.app_id(k, names.get(k).copied().unwrap_or(k), "")? }
                }
                2 => NewDetail::Screen,
                3 => {
                    let (Some(k), Some(h)) = (s(r, "app"), s(r, "site")) else { rep.dropped += 1; continue };
                    NewDetail::Web { app_id: t.app_id(k, names.get(k).copied().unwrap_or(k), "")?, site_id: t.site_id(h)? }
                }
                4 => {
                    let (Some(n), Some(ty)) = (s(r, "audio"), i(r, "audio_type")) else { rep.dropped += 1; continue };
                    sound = Some(SoundStats {
                        avg_vol: r.get("avg_vol").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        max_spl: r.get("max_spl").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        listen_ms: i(r, "listen_ms").unwrap_or(0),
                        harm_ms: i(r, "harm_ms").unwrap_or(0),
                        was_harmful: i(r, "was_harmful").unwrap_or(0) != 0,
                    });
                    NewDetail::Sound { audio_id: t.audio_id(n, ty)? }
                }
                _ => {
                    focus = Some(FocusStats {
                        planned_min: i(r, "planned_min").unwrap_or(0),
                        level: i(r, "level").unwrap_or(0),
                        completed: i(r, "completed").unwrap_or(0) != 0,
                        warnings: i(r, "warnings").unwrap_or(0),
                        overrides: i(r, "overrides").unwrap_or(0),
                    });
                    NewDetail::Focus { planned_min: i(r, "planned_min").unwrap_or(0), level: i(r, "level").unwrap_or(0) }
                }
            };
            let n = NewRow { user, start_ms: start, off_min: off as i32, detail };
            match t.save_foreign_row(RowId { dev, seq }, &n, end, fl, sound, focus) {
                Ok(true) => rep.rows_new += 1,
                Ok(false) => rep.rows_known += 1,
                Err(StoreError::ReversedInterval { .. }) | Err(StoreError::TooLong { .. }) => rep.dropped += 1,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

fn limit_int(v: &Value, k: &str, lo: i64, hi: i64) -> Option<i64> {
    i(v, k).filter(|x| (lo..=hi).contains(x))
}

/// The row of a live config table and the removal row of the same key, as (changed_ms, device uuid) pairs.
fn live_version(tx: &Transaction<'_>, table: &str, user: i64, app: i64) -> SResult<Option<(i64, Vec<u8>)>> {
    q(
        tx.query_row(
            &format!("SELECT l.changed_ms, d.uuid FROM {table} l JOIN device d ON d.dev = l.changed_dev WHERE l.user_id = ?1 AND l.app_id = ?2"),
            [user, app],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional(),
        "read a config row",
    )
}

fn tomb_version(tx: &Transaction<'_>, user: i64, tbl: i64, key: &str) -> SResult<Option<(i64, Vec<u8>)>> {
    q(
        tx.query_row(
            "SELECT l.changed_ms, d.uuid FROM config_tombstone l JOIN device d ON d.dev = l.changed_dev WHERE l.user_id = ?1 AND l.tbl = ?2 AND l.key = ?3",
            params![user, tbl, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional(),
        "read a config removal",
    )
}

fn apply_config(t: &mut Tx<'_>, user: i64, dir: crate::bundle::Dir, body: &Value, devmap: &HashMap<String, Option<i64>>, rep: &mut ApplyReport) -> SResult<()> {
    let names: HashMap<&str, &str> = arr(body, "apps").iter().filter_map(|a| Some((s(a, "key")?, s(a, "name")?))).collect();
    let dev_of = |v: &Value| -> Option<(i64, Vec<u8>)> {
        let u = s(v, "changed_dev")?;
        let dev = devmap.get(u).copied().flatten()?;
        Some((dev, unhex16(u)?.to_vec()))
    };
    // Settings.
    for v in arr(body, "settings") {
        let (Some(key), Some(ms), Some((dev, du))) = (s(v, "key"), i(v, "changed_ms"), dev_of(v)) else { rep.dropped += 1; continue };
        if !setting_may_travel(key) || !flows(dir, &Class::Setting(key)) {
            rep.dropped += 1;
            continue;
        }
        let def = pulse_store::CATALOGUE.iter().find(|d| d.key == key).expect("setting_may_travel found it");
        let val = match v.get("value") {
            Some(Value::Null) | None => None,
            Some(Value::Number(n)) if n.is_i64() => Some(SettingValue::Int(n.as_i64().unwrap_or(0))),
            Some(Value::Number(n)) => Some(SettingValue::Real(n.as_f64().unwrap_or(0.0))),
            Some(Value::String(x)) => Some(SettingValue::Text(x.clone())),
            _ => { rep.dropped += 1; continue }
        };
        let Ok(val) = def.check(val) else { rep.dropped += 1; continue };
        let old: Option<(i64, Vec<u8>)> = q(
            t.raw().query_row("SELECT s.changed_ms, d.uuid FROM setting s JOIN device d ON d.dev = s.changed_dev WHERE s.user_id = ?1 AND s.key = ?2", params![user, key], |r| Ok((r.get(0)?, r.get(1)?))).optional(),
            "read a setting",
        )?;
        if let Some((oms, ou)) = &old {
            if !newer(ms, &du, *oms, ou) {
                continue;
            }
        }
        let (iv, rv, tv): (Option<i64>, Option<f64>, Option<String>) = match val {
            None => (None, None, None),
            Some(SettingValue::Int(x)) => (Some(x), None, None),
            Some(SettingValue::Real(x)) => (None, Some(x), None),
            Some(SettingValue::Text(x)) => (None, None, Some(x)),
        };
        q(
            t.raw().execute(
                "INSERT INTO setting(user_id, key, value, changed_ms, changed_dev) VALUES (?1, ?2, COALESCE(?3, ?4, ?5), ?6, ?7) \
                 ON CONFLICT(user_id, key) DO UPDATE SET value = excluded.value, changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                params![user, key, iv, rv, tv, ms, dev],
            ),
            "write a setting",
        )?;
        rep.config_applied += 1;
        if key.starts_with("goal.") || key.starts_with("rule.") || key.starts_with("hearing.") {
            rep.rule_changes += 1;
        }
    }
    // Categories.
    for v in arr(body, "categories") {
        let (Some(key), Some(cat), Some(src), Some(ms), Some((dev, du))) = (s(v, "app"), i(v, "category"), i(v, "source"), i(v, "changed_ms"), dev_of(v)) else { rep.dropped += 1; continue };
        if !flows(dir, &Class::Category) || !(0..=2).contains(&cat) {
            rep.dropped += 1;
            continue;
        }
        let app = t.app_id(key, names.get(key).copied().unwrap_or(key), "")?;
        if let Some((oms, ou)) = live_version(t.raw(), "app_category", user, app)? {
            if !newer(ms, &du, oms, &ou) {
                continue;
            }
        }
        q(
            t.raw().execute(
                "INSERT INTO app_category(user_id, app_id, category, source, changed_ms, changed_dev) VALUES (?1,?2,?3,?4,?5,?6) \
                 ON CONFLICT(user_id, app_id) DO UPDATE SET category = excluded.category, source = excluded.source, changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                params![user, app, cat, src, ms, dev],
            ),
            "write a category",
        )?;
        rep.config_applied += 1;
    }
    // Config removals first, so that an older "put" in the same message loses to a later removal.
    for v in arr(body, "config_tombstones") {
        let (Some(tbl), Some(key), Some(ms), Some((dev, du))) = (i(v, "tbl"), s(v, "key"), i(v, "changed_ms"), dev_of(v)) else { rep.dropped += 1; continue };
        if !(tbl == 8 || tbl == 11) || !flows(dir, &Class::CfgTomb(tbl)) {
            rep.dropped += 1;
            continue;
        }
        if let Some((oms, ou)) = tomb_version(t.raw(), user, tbl, key)? {
            if !newer(ms, &du, oms, &ou) {
                continue;
            }
        }
        q(
            t.raw().execute(
                "INSERT INTO config_tombstone(user_id, tbl, key, changed_ms, changed_dev) VALUES (?1,?2,?3,?4,?5) \
                 ON CONFLICT(user_id, tbl, key) DO UPDATE SET changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                params![user, tbl, key, ms, dev],
            ),
            "write a config removal",
        )?;
        rep.config_applied += 1;
        // The removal wins over the live row when it is later.
        let table = if tbl == 8 { "app_limit" } else { "app_alias" };
        let app: Option<i64> = q(t.raw().query_row("SELECT id FROM app WHERE key = ?1", [key], |r| r.get(0)).optional(), "find an app")?;
        if let Some(app) = app {
            if let Some((lms, lu)) = live_version(t.raw(), table, user, app)? {
                if newer(ms, &du, lms, &lu) {
                    q(t.raw().execute(&format!("DELETE FROM {table} WHERE user_id = ?1 AND app_id = ?2"), [user, app]), "remove a config row")?;
                    if tbl == 8 {
                        rep.rule_changes += 1;
                    }
                }
            }
        }
    }
    // Limits.
    for v in arr(body, "limits") {
        let (Some(key), Some(ms), Some((dev, du))) = (s(v, "app"), i(v, "changed_ms"), dev_of(v)) else { rep.dropped += 1; continue };
        let (Some(en), Some(dm), Some(so), Some(sh), Some(sm), Some(eh), Some(em), Some(lv)) = (
            limit_int(v, "enabled", 0, 1), limit_int(v, "daily_min", 0, 1440), limit_int(v, "sched_on", 0, 1), limit_int(v, "sched_sh", 0, 23),
            limit_int(v, "sched_sm", 0, 59), limit_int(v, "sched_eh", 0, 23), limit_int(v, "sched_em", 0, 59), limit_int(v, "level", 0, 2),
        ) else { rep.dropped += 1; continue };
        let remind = v.get("remind_min").and_then(|x| x.as_i64());
        if !flows(dir, &Class::Limit) {
            rep.dropped += 1;
            continue;
        }
        if let Some((tms, tu)) = tomb_version(t.raw(), user, 8, key)? {
            if !newer(ms, &du, tms, &tu) {
                continue; // a later removal beats this "put"
            }
        }
        let app = t.app_id(key, names.get(key).copied().unwrap_or(key), "")?;
        if let Some((oms, ou)) = live_version(t.raw(), "app_limit", user, app)? {
            if !newer(ms, &du, oms, &ou) {
                continue;
            }
        }
        q(
            t.raw().execute(
                "INSERT INTO app_limit(user_id, app_id, enabled, daily_min, sched_on, sched_sh, sched_sm, sched_eh, sched_em, level, remind_min, changed_ms, changed_dev) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13) ON CONFLICT(user_id, app_id) DO UPDATE SET enabled = excluded.enabled, \
                 daily_min = excluded.daily_min, sched_on = excluded.sched_on, sched_sh = excluded.sched_sh, sched_sm = excluded.sched_sm, \
                 sched_eh = excluded.sched_eh, sched_em = excluded.sched_em, level = excluded.level, remind_min = excluded.remind_min, \
                 changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                params![user, app, en, dm, so, sh, sm, eh, em, lv, remind, ms, dev],
            ),
            "write a limit",
        )?;
        rep.config_applied += 1;
        rep.rule_changes += 1;
    }
    // Aliases.
    for v in arr(body, "aliases") {
        let (Some(key), Some(gk), Some(st), Some(ms), Some((dev, du))) = (s(v, "app"), s(v, "group_key"), i(v, "state"), i(v, "changed_ms"), dev_of(v)) else { rep.dropped += 1; continue };
        if !flows(dir, &Class::Alias) || !(1..=3).contains(&st) {
            rep.dropped += 1;
            continue;
        }
        if let Some((tms, tu)) = tomb_version(t.raw(), user, 11, key)? {
            if !newer(ms, &du, tms, &tu) {
                continue;
            }
        }
        let app = t.app_id(key, names.get(key).copied().unwrap_or(key), "")?;
        if let Some((oms, ou)) = live_version(t.raw(), "app_alias", user, app)? {
            if !newer(ms, &du, oms, &ou) {
                continue;
            }
        }
        q(
            t.raw().execute(
                "INSERT INTO app_alias(user_id, app_id, group_key, state, changed_ms, changed_dev) VALUES (?1,?2,?3,?4,?5,?6) \
                 ON CONFLICT(user_id, app_id) DO UPDATE SET group_key = excluded.group_key, state = excluded.state, changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                params![user, app, gk, st, ms, dev],
            ),
            "write an alias",
        )?;
        rep.config_applied += 1;
    }
    // Imported 2.x days.
    for v in arr(body, "imported_days") {
        let dev = s(v, "dev").and_then(|u| devmap.get(u).copied().flatten());
        let (Some(dev), Some(day), Some(imp)) = (dev, i(v, "day"), i(v, "imp_ms")) else { rep.dropped += 1; continue };
        if !flows(dir, &Class::Imported) || !(0..=86_400_000).contains(&imp) {
            rep.dropped += 1;
            continue;
        }
        let old: Option<i64> = q(t.raw().query_row("SELECT imp_ms FROM link_imported_day WHERE user_id = ?1 AND dev = ?2 AND day = ?3", [user, dev, day], |r| r.get(0)).optional(), "read an imported day")?;
        if old == Some(imp) {
            continue; // writing the same value would queue it again
        }
        t.set_imported_ms(user, day, dev, imp)?;
        q(
            t.raw().execute(
                "INSERT INTO link_imported_day(user_id, dev, day, imp_ms) VALUES (?1,?2,?3,?4) ON CONFLICT(user_id, dev, day) DO UPDATE SET imp_ms = excluded.imp_ms",
                params![user, dev, day, imp],
            ),
            "write an imported day",
        )?;
        rep.config_applied += 1;
    }
    Ok(())
}

/// Apply one bundle from `sender` (already checked: opened, signed, active member). `msg_id` is the message id.
pub(crate) fn apply_bundle(
    store: &mut Store,
    user_uuid: &[u8; 16],
    sender: &MemberRow,
    msg_id: &[u8; 16],
    body: &Value,
    now_ms: i64,
    today: i64,
    local_family_on: bool,
) -> Result<ApplyReport> {
    let my_member = self_keys(store.conn(), user_uuid)?.member_id;
    let dir = accept_dir(sender.kind);
    // Family lock (spec 4.5, 7.1): a PC in family mode takes config and delete records only from a self member that is in family
    // mode too. Rows still come in. Without this a second PC of the child could change a locked rule and it would arrive as plain sync.
    let family_refused = local_family_on && sender.kind == Kind::SelfLink && !sender.family_on;
    let reach: Vec<String> = arr(body, "reach").iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect();
    let rep = store.transaction(|t| {
        let mut rep = ApplyReport { sender: sender.member_id, ..ApplyReport::default() };
        let seen: Option<i64> = q(t.raw().query_row("SELECT 1 FROM link_seen WHERE msg_id = ?1", [msg_id.as_slice()], |r| r.get(0)).optional(), "look for a seen message")?;
        if seen.is_some() {
            rep.repeat = true;
            return Ok(rep);
        }
        q(t.raw().execute("INSERT INTO link_seen(msg_id, seen_ms) VALUES (?1, ?2)", params![msg_id.as_slice(), now_ms]), "mark a message seen")?;
        let user = q(t.raw().query_row("SELECT id FROM user WHERE uuid = ?1", [sender.local_user_uuid.as_slice()], |r| r.get::<_, i64>(0)), "find the person")?;
        let devmap = map_devices(t.raw(), sender, &my_member, body, now_ms, &mut rep)?;
        if !family_refused && flows(dir, &Class::Tombstone) {
            apply_tombstones(t, user, body, &devmap, &mut rep)?;
        }
        if flows(dir, &Class::Rows) {
            apply_rows(t, user, body, &devmap, &mut rep)?;
        }
        if !family_refused {
            apply_config(t, user, dir, body, &devmap, &mut rep)?;
        }
        q(
            t.raw().execute(
                "UPDATE link_member SET last_seen_ms = ?2, reach = ?3, first_sync = first_sync OR ?4 WHERE member_id = ?1",
                params![
                    sender.member_id.as_slice(),
                    now_ms,
                    serde_json::to_string(&reach).unwrap_or_else(|_| "[]".into()),
                    body.get("resync").is_some_and(|r| r.is_object()) as i64
                ],
            ),
            "note that the member was heard",
        )?;
        Ok(rep)
    })?;
    if rep.rows_deleted > 0 && !rep.repeat {
        store.after_remote_delete(&When { now_ms, today })?;
    }
    Ok(rep)
}
