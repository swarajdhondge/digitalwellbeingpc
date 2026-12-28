//! The hybrid clock of spec/linking.md section 9 rule 3, and the local config changes that use it.
//!
//! `changed_ms` of a new change = the larger of "now" and 1 more than the highest `changed_ms` that this PC holds for
//! the person. So a change made after seeing another PC's change always wins, also when this PC's clock is behind.

use pulse_store::{LimitRow, SettingValue, Store};
use rusqlite::{Connection, params};

use crate::error::{Result, q, qe};
use crate::schema;

/// The `changed_ms` for a config change that the person makes now on this PC.
pub fn next_changed_ms(conn: &Connection, user: i64, now_ms: i64) -> Result<i64> {
    let mut top = 0i64;
    let linked = schema::exists(conn);
    let mut tables = vec!["setting", "app_limit", "app_category"];
    if linked {
        tables.extend(["config_tombstone", "app_alias"]);
    }
    for t in tables {
        let m: i64 = qe(
            conn.query_row(&format!("SELECT COALESCE(max(changed_ms), 0) FROM {t} WHERE user_id = ?1"), [user], |r| r.get(0)),
            "read the highest change time",
        )?;
        top = top.max(m);
    }
    Ok(now_ms.max(top + 1))
}

pub fn set_setting(store: &mut Store, user: i64, key: &str, value: Option<SettingValue>, now_ms: i64) -> Result<i64> {
    let at = next_changed_ms(store.conn(), user, now_ms)?;
    store.set_setting(user, key, value, at)?;
    Ok(at)
}

pub fn set_category(store: &mut Store, user: i64, app_id: i64, category: i64, source: i64, now_ms: i64) -> Result<i64> {
    let at = next_changed_ms(store.conn(), user, now_ms)?;
    store.set_category(user, app_id, category, source, at)?;
    Ok(at)
}

pub fn set_limit(store: &mut Store, l: &LimitRow, now_ms: i64) -> Result<i64> {
    let at = next_changed_ms(store.conn(), l.user, now_ms)?;
    store.set_limit(l, at)?;
    Ok(at)
}

/// Remove a limit. When linking is on, the removal is a change too (9 rule 4): a `config_tombstone` with the same clock
/// rule, so an older "put" from a PC that was off cannot bring the limit back.
pub fn remove_limit(store: &mut Store, user: i64, app_id: i64, now_ms: i64) -> Result<bool> {
    let at = next_changed_ms(store.conn(), user, now_ms)?;
    let linked = schema::exists(store.conn());
    let dev = store.dev();
    let had = store.transaction(|t| {
        let key: String = q(t.raw().query_row("SELECT key FROM app WHERE id = ?1", [app_id], |r| r.get(0)), "read the app key")?;
        let had = t.remove_limit(user, app_id)?;
        if linked {
            q(
                t.raw().execute(
                    "INSERT INTO config_tombstone(user_id, tbl, key, changed_ms, changed_dev) VALUES (?1, 8, ?2, ?3, ?4) \
                     ON CONFLICT(user_id, tbl, key) DO UPDATE SET changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                    params![user, key, at, dev],
                ),
                "write the limit's removal",
            )?;
        }
        Ok(had)
    })?;
    Ok(had)
}
