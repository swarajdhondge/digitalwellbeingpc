//! Reading: the queries that reports and the door need (part D). All are plain functions of `Reader`
//! (and so of `Store`, which derefs to it). The faces read the daily totals, never the usage rows, for today, the
//! week, the top apps and the category split (data-format 3.6); the row reads are for lists of stretches.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, Row, params};

use crate::error::{Result, sql};
use crate::settings::{self, SettingValue};
use crate::store::Reader;
use crate::types::*;

fn base(table: UsageTable, r: &Row<'_>) -> rusqlite::Result<UsageRow> {
    Ok(UsageRow {
        table,
        id: RowId { dev: r.get(0)?, seq: r.get(1)? },
        user: r.get(2)?,
        day: r.get(3)?,
        start_ms: r.get(4)?,
        end_ms: r.get(5)?,
        off_min: r.get(6)?,
        flags: r.get(7)?,
        app_id: None,
        app_key: None,
        app_name: None,
        site_id: None,
        site_host: None,
        audio_id: None,
        audio_name: None,
        audio_type: None,
        sound: None,
        focus: None,
    })
}

fn value_of(v: rusqlite::types::ValueRef<'_>) -> Option<SettingValue> {
    use rusqlite::types::ValueRef::*;
    match v {
        Null => None,
        Integer(i) => Some(SettingValue::Int(i)),
        Real(r) => Some(SettingValue::Real(r)),
        Text(t) => Some(SettingValue::Text(String::from_utf8_lossy(t).into_owned())),
        Blob(_) => None,
    }
}

impl Reader {
    // ------------------------------------------------------------------------------------------------------
    // Usage rows

    /// The rows of a person for one local day, in order of start. Open rows are included (flag OPEN).
    pub fn rows_for_day(&self, table: UsageTable, user: i64, day: i64) -> Result<Vec<UsageRow>> {
        self.rows_for_range(table, user, day, day)
    }

    /// The rows of a person for the local days `from..=to`, in order of start. Open rows are included.
    pub fn rows_for_range(&self, table: UsageTable, user: i64, from: i64, to: i64) -> Result<Vec<UsageRow>> {
        self.read_rows(table, "u.user_id = ?1 AND u.day BETWEEN ?2 AND ?3", params![user, from, to])
    }

    /// The open row of a person in one table, if there is one (the partial index finds it without a scan).
    pub fn open_row(&self, table: UsageTable, user: i64) -> Result<Option<UsageRow>> {
        Ok(self.read_rows(table, "u.user_id = ?1 AND u.flags & 1 = 1", params![user])?.into_iter().next())
    }

    /// Every open row of a person, in all five tables.
    pub fn open_rows(&self, user: i64) -> Result<Vec<UsageRow>> {
        let mut v = Vec::new();
        for t in UsageTable::ALL {
            v.extend(self.open_row(t, user)?);
        }
        Ok(v)
    }

    fn read_rows(&self, table: UsageTable, filter: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<UsageRow>> {
        let cols = "u.dev, u.seq, u.user_id, u.day, u.start_ms, u.end_ms, u.off_min, u.flags";
        let order = "ORDER BY u.start_ms, u.dev, u.seq";
        let e = sql("read usage rows");
        let q = match table {
            UsageTable::AppUse => format!(
                "SELECT {cols}, u.app_id, a.key, a.name FROM app_use u JOIN app a ON a.id = u.app_id WHERE {filter} {order}"
            ),
            UsageTable::ScreenSeg => format!("SELECT {cols} FROM screen_seg u WHERE {filter} {order}"),
            UsageTable::WebUse => format!(
                "SELECT {cols}, u.app_id, a.key, a.name, u.site_id, s.host FROM web_use u JOIN app a ON a.id = u.app_id JOIN site s ON s.id = u.site_id WHERE {filter} {order}"
            ),
            UsageTable::SoundUse => format!(
                "SELECT {cols}, u.audio_id, d.name, d.type, u.avg_vol, u.max_spl, u.listen_ms, u.harm_ms, u.was_harmful \
                 FROM sound_use u JOIN audio_device d ON d.id = u.audio_id WHERE {filter} {order}"
            ),
            UsageTable::FocusSession => format!(
                "SELECT {cols}, u.planned_min, u.level, u.completed, u.warnings, u.overrides FROM focus_session u WHERE {filter} {order}"
            ),
        };
        let mut st = self.conn.prepare(&q).map_err(&e)?;
        let rows = st
            .query_map(p, |r| {
                let mut u = base(table, r)?;
                match table {
                    UsageTable::AppUse => {
                        u.app_id = Some(r.get(8)?);
                        u.app_key = Some(r.get(9)?);
                        u.app_name = Some(r.get(10)?);
                    }
                    UsageTable::ScreenSeg => {}
                    UsageTable::WebUse => {
                        u.app_id = Some(r.get(8)?);
                        u.app_key = Some(r.get(9)?);
                        u.app_name = Some(r.get(10)?);
                        u.site_id = Some(r.get(11)?);
                        u.site_host = Some(r.get(12)?);
                    }
                    UsageTable::SoundUse => {
                        u.audio_id = Some(r.get(8)?);
                        u.audio_name = Some(r.get(9)?);
                        u.audio_type = Some(r.get(10)?);
                        u.sound = Some(SoundStats {
                            avg_vol: r.get(11)?,
                            max_spl: r.get(12)?,
                            listen_ms: r.get(13)?,
                            harm_ms: r.get(14)?,
                            was_harmful: r.get::<_, i64>(15)? != 0,
                        });
                    }
                    UsageTable::FocusSession => {
                        u.focus = Some(FocusStats {
                            planned_min: r.get(8)?,
                            level: r.get(9)?,
                            completed: r.get::<_, i64>(10)? != 0,
                            warnings: r.get(11)?,
                            overrides: r.get(12)?,
                        });
                    }
                }
                Ok(u)
            })
            .map_err(&e)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(&e)
    }

    // ------------------------------------------------------------------------------------------------------
    // Daily totals

    /// The `day_total` rows of a person for the local days `from..=to` (one row per day and device; in stage 1
    /// there is one device). The face shows `screen_ms`.
    pub fn day_totals(&self, user: i64, from: i64, to: i64) -> Result<Vec<DayTotalRow>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT user_id, day, dev, screen_ms, imp_ms, segs, app_ms, web_ms, listen_ms, harm_ms, focus_n, focus_ms \
                 FROM day_total WHERE user_id = ?1 AND day BETWEEN ?2 AND ?3 ORDER BY day, dev",
            )
            .map_err(sql("read the day totals"))?;
        let rows = st
            .query_map(params![user, from, to], |r| {
                Ok(DayTotalRow {
                    user: r.get(0)?,
                    day: r.get(1)?,
                    dev: r.get(2)?,
                    screen_ms: r.get(3)?,
                    imp_ms: r.get(4)?,
                    segs: r.get(5)?,
                    app_ms: r.get(6)?,
                    web_ms: r.get(7)?,
                    listen_ms: r.get(8)?,
                    harm_ms: r.get(9)?,
                    focus_n: r.get(10)?,
                    focus_ms: r.get(11)?,
                })
            })
            .map_err(sql("read the day totals"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("read the day totals"))
    }

    /// The first local day with a `day_total` row of each device of a person: `(dev, day)`. A day with a row holds time of
    /// the screen, the apps, the sound or a focus session. No row at all gives an empty list.
    pub fn first_days(&self, user: i64) -> Result<Vec<(i64, i64)>> {
        let mut st = self
            .conn
            .prepare("SELECT dev, MIN(day) FROM day_total WHERE user_id = ?1 GROUP BY dev ORDER BY dev")
            .map_err(sql("read the first day"))?;
        let rows = st.query_map(params![user], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql("read the first day"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("read the first day"))
    }

    /// The `day_app` rows (the time per app and day) with the app names, for the local days `from..=to`.
    pub fn day_apps(&self, user: i64, from: i64, to: i64) -> Result<Vec<DayAppRow>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT d.user_id, d.day, d.dev, d.app_id, a.key, a.name, d.ms, d.n FROM day_app d JOIN app a ON a.id = d.app_id \
                 WHERE d.user_id = ?1 AND d.day BETWEEN ?2 AND ?3 ORDER BY d.day, d.dev, d.app_id",
            )
            .map_err(sql("read the app totals"))?;
        let rows = st
            .query_map(params![user, from, to], |r| {
                Ok(DayAppRow {
                    user: r.get(0)?,
                    day: r.get(1)?,
                    dev: r.get(2)?,
                    app_id: r.get(3)?,
                    app_key: r.get(4)?,
                    app_name: r.get(5)?,
                    ms: r.get(6)?,
                    n: r.get(7)?,
                })
            })
            .map_err(sql("read the app totals"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("read the app totals"))
    }

    pub fn day_sites(&self, user: i64, from: i64, to: i64) -> Result<Vec<DaySiteRow>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT d.user_id, d.day, d.dev, d.site_id, s.host, d.ms, d.n FROM day_site d JOIN site s ON s.id = d.site_id \
                 WHERE d.user_id = ?1 AND d.day BETWEEN ?2 AND ?3 ORDER BY d.day, d.dev, d.site_id",
            )
            .map_err(sql("read the site totals"))?;
        let rows = st
            .query_map(params![user, from, to], |r| {
                Ok(DaySiteRow {
                    user: r.get(0)?,
                    day: r.get(1)?,
                    dev: r.get(2)?,
                    site_id: r.get(3)?,
                    host: r.get(4)?,
                    ms: r.get(5)?,
                    n: r.get(6)?,
                })
            })
            .map_err(sql("read the site totals"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("read the site totals"))
    }

    // ------------------------------------------------------------------------------------------------------
    // Small tables

    pub fn user_by_system_id(&self, sys_id: &str) -> Result<Option<UserRef>> {
        self.conn
            .query_row("SELECT id, uuid FROM user WHERE sys_id = ?1", [sys_id], |r| {
                let b: Vec<u8> = r.get(1)?;
                let mut uuid = [0u8; 16];
                if b.len() == 16 {
                    uuid.copy_from_slice(&b);
                }
                Ok(UserRef { id: r.get(0)?, uuid })
            })
            .optional()
            .map_err(sql("look up a user"))
    }

    /// Every person of the file: the small id and the system id (`501:anna`, or the SID text).
    pub fn users(&self) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare("SELECT id, sys_id FROM user ORDER BY id").map_err(sql("list users"))?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql("list users"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("list users"))
    }

    pub fn user_ids(&self) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare("SELECT id FROM user ORDER BY id").map_err(sql("list users"))?;
        let rows = st.query_map([], |r| r.get(0)).map_err(sql("list users"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("list users"))
    }

    pub fn app_by_key(&self, key: &str) -> Result<Option<AppRow>> {
        self.conn
            .query_row("SELECT id, key, name, path FROM app WHERE key = ?1", [key], |r| {
                Ok(AppRow { id: r.get(0)?, key: r.get(1)?, name: r.get(2)?, path: r.get(3)? })
            })
            .optional()
            .map_err(sql("look up an app"))
    }

    pub fn apps(&self) -> Result<Vec<AppRow>> {
        let mut st = self.conn.prepare("SELECT id, key, name, path FROM app ORDER BY id").map_err(sql("list apps"))?;
        let rows = st
            .query_map([], |r| Ok(AppRow { id: r.get(0)?, key: r.get(1)?, name: r.get(2)?, path: r.get(3)? }))
            .map_err(sql("list apps"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("list apps"))
    }

    // ------------------------------------------------------------------------------------------------------
    // Settings, categories, limits

    /// The stored row of a setting, with the time and device of its last change. None when no row exists.
    pub fn setting_row(&self, user: i64, key: &str) -> Result<Option<SettingRow>> {
        let def = settings::lookup(key)?;
        let row_user = def.row_user(user);
        self.conn
            .query_row(
                "SELECT value, changed_ms, changed_dev FROM setting WHERE user_id = ?1 AND key = ?2",
                params![row_user, key],
                |r| {
                    Ok(SettingRow {
                        user: row_user,
                        key: key.to_string(),
                        value: value_of(r.get_ref(0)?),
                        changed_ms: r.get(1)?,
                        changed_dev: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(sql("read a setting"))
    }

    /// The value of a setting: the stored value, or the default of the catalogue when there is no row or the
    /// row says "back to the default". None only for a key that has no default (no goal, detect the device type).
    pub fn setting(&self, user: i64, key: &str) -> Result<Option<SettingValue>> {
        let def = settings::lookup(key)?;
        Ok(match self.setting_row(user, key)? {
            Some(SettingRow { value: Some(v), .. }) => Some(v),
            _ => def.default_value(),
        })
    }

    pub fn setting_int(&self, user: i64, key: &str) -> Result<Option<i64>> {
        Ok(match self.setting(user, key)? {
            Some(SettingValue::Int(i)) => Some(i),
            _ => None,
        })
    }

    pub fn setting_real(&self, user: i64, key: &str) -> Result<Option<f64>> {
        Ok(match self.setting(user, key)? {
            Some(SettingValue::Real(r)) => Some(r),
            Some(SettingValue::Int(i)) => Some(i as f64),
            _ => None,
        })
    }

    pub fn setting_text(&self, user: i64, key: &str) -> Result<Option<String>> {
        Ok(match self.setting(user, key)? {
            Some(SettingValue::Text(t)) => Some(t),
            _ => None,
        })
    }

    /// Every stored setting row of a person (and of the PC: user 0), in key order.
    pub fn setting_rows(&self, user: i64) -> Result<Vec<SettingRow>> {
        let mut st = self
            .conn
            .prepare("SELECT user_id, key, value, changed_ms, changed_dev FROM setting WHERE user_id IN (?1, 0) ORDER BY user_id, key")
            .map_err(sql("list settings"))?;
        let rows = st
            .query_map([user], |r| {
                Ok(SettingRow {
                    user: r.get(0)?,
                    key: r.get(1)?,
                    value: value_of(r.get_ref(2)?),
                    changed_ms: r.get(3)?,
                    changed_dev: r.get(4)?,
                })
            })
            .map_err(sql("list settings"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("list settings"))
    }

    pub fn category(&self, user: i64, app_id: i64) -> Result<Option<CategoryRow>> {
        self.conn
            .query_row(
                "SELECT user_id, app_id, category, source, changed_ms, changed_dev FROM app_category WHERE user_id = ?1 AND app_id = ?2",
                [user, app_id],
                category_row,
            )
            .optional()
            .map_err(sql("read a category"))
    }

    pub fn categories(&self, user: i64) -> Result<Vec<CategoryRow>> {
        let mut st = self
            .conn
            .prepare("SELECT user_id, app_id, category, source, changed_ms, changed_dev FROM app_category WHERE user_id = ?1 ORDER BY app_id")
            .map_err(sql("list categories"))?;
        let rows = st.query_map([user], category_row).map_err(sql("list categories"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("list categories"))
    }

    pub fn limit(&self, user: i64, app_id: i64) -> Result<Option<LimitRow>> {
        self.conn
            .query_row(&format!("{LIMIT_SELECT} WHERE user_id = ?1 AND app_id = ?2"), [user, app_id], limit_row)
            .optional()
            .map_err(sql("read a limit"))
    }

    pub fn limits(&self, user: i64) -> Result<Vec<LimitRow>> {
        let mut st = self
            .conn
            .prepare(&format!("{LIMIT_SELECT} WHERE user_id = ?1 ORDER BY app_id"))
            .map_err(sql("list limits"))?;
        let rows = st.query_map([user], limit_row).map_err(sql("list limits"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("list limits"))
    }

    // ------------------------------------------------------------------------------------------------------
    // The file

    /// The size of the data file in bytes (not the WAL file).
    pub fn data_file_size(&self) -> Result<u64> {
        let path = self.conn.path().map(std::path::PathBuf::from).unwrap_or_default();
        std::fs::metadata(&path)
            .map(|m| m.len())
            .map_err(|e| crate::error::StoreError::io(format!("cannot read the size of {}", path.display()), e))
    }

    /// When the last daily safety copy was made, in UTC ms; `None` when no copy was made yet or the copy of today was
    /// removed (forget today).
    pub fn last_safety_copy_ms(&self) -> Result<Option<i64>> {
        Ok(crate::store::meta_int(&self.conn, "last_copy_ms")?.filter(|ms| *ms > 0))
    }

    /// The format number of the open file (`PRAGMA user_version`).
    pub fn format_version(&self) -> Result<i64> {
        self.conn.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(sql("read the format number"))
    }

    /// A repair run, as data-format 3.6 describes it ("pulse doctor"): compare every daily total with a sum over
    /// the usage rows of the day. Returns one sentence per difference; an empty list means they agree.
    /// A day with `imp_ms` is compared after taking `imp_ms` out of `screen_ms`.
    pub fn totals_mismatches(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();

        // day_app and day_site against the rows
        for (label, fk, rows_tbl) in [("day_app", "app_id", "app_use"), ("day_site", "site_id", "web_use")] {
            let expected = self.group4(&format!(
                "SELECT user_id, day, dev, {fk}, sum(end_ms - start_ms), count(*) FROM {rows_tbl} WHERE flags & 1 = 0 GROUP BY user_id, day, dev, {fk}"
            ))?;
            let stored = self.group4(&format!("SELECT user_id, day, dev, {fk}, ms, n FROM {label}"))?;
            let keys: std::collections::BTreeSet<_> = expected.keys().chain(stored.keys()).collect();
            for k in keys {
                let want = expected.get(k).copied().unwrap_or((0, 0));
                let have = stored.get(k).copied().unwrap_or((0, 0));
                if want != have {
                    out.push(format!(
                        "{label} (user {}, day {}, dev {}, id {}): the rows give ms {} n {}, the total has ms {} n {}",
                        k.0, k.1, k.2, k.3, want.0, want.1, have.0, have.1
                    ));
                }
            }
        }

        // day_total against the rows
        let stored: BTreeMap<(i64, i64, i64), DayTotalRow> =
            self.day_totals_all()?.into_iter().map(|t| ((t.user, t.day, t.dev), t)).collect();
        let mut want: BTreeMap<(i64, i64, i64), DayTotalRow> = BTreeMap::new();
        let mut bump = |q: &str, f: &dyn Fn(&mut DayTotalRow, i64, i64)| -> Result<()> {
            for (u, d, v, a, b) in self.triples(q)? {
                let t = want.entry((u, d, v)).or_insert(DayTotalRow { user: u, day: d, dev: v, ..Default::default() });
                f(t, a, b);
            }
            Ok(())
        };
        bump(
            "SELECT user_id, day, dev, sum(end_ms - start_ms), count(*) FROM screen_seg WHERE flags & 9 = 0 GROUP BY user_id, day, dev",
            &|t, a, b| {
                t.screen_ms += a;
                t.segs += b;
            },
        )?;
        // an imported segment adds to the count only: the 2.x day row (imp_ms) already holds its time
        bump(
            "SELECT user_id, day, dev, 0, count(*) FROM screen_seg WHERE flags & 9 = 8 GROUP BY user_id, day, dev",
            &|t, _, b| t.segs += b,
        )?;
        bump(
            "SELECT user_id, day, dev, sum(end_ms - start_ms), 0 FROM app_use WHERE flags & 1 = 0 GROUP BY user_id, day, dev",
            &|t, a, _| t.app_ms += a,
        )?;
        bump(
            "SELECT user_id, day, dev, sum(end_ms - start_ms), 0 FROM web_use WHERE flags & 1 = 0 GROUP BY user_id, day, dev",
            &|t, a, _| t.web_ms += a,
        )?;
        bump(
            "SELECT user_id, day, dev, sum(listen_ms), sum(harm_ms) FROM sound_use WHERE flags & 1 = 0 GROUP BY user_id, day, dev",
            &|t, a, b| {
                t.listen_ms += a;
                t.harm_ms += b;
            },
        )?;
        bump(
            "SELECT user_id, day, dev, sum(end_ms - start_ms), count(*) FROM focus_session WHERE flags & 1 = 0 AND completed = 1 GROUP BY user_id, day, dev",
            &|t, a, b| {
                t.focus_ms += a;
                t.focus_n += b;
            },
        )?;
        let keys: std::collections::BTreeSet<_> = want.keys().chain(stored.keys()).copied().collect();
        for k in keys {
            let have =
                stored.get(&k).copied().unwrap_or(DayTotalRow { user: k.0, day: k.1, dev: k.2, ..Default::default() });
            let mut w =
                want.get(&k).copied().unwrap_or(DayTotalRow { user: k.0, day: k.1, dev: k.2, ..Default::default() });
            w.imp_ms = have.imp_ms;
            w.screen_ms += have.imp_ms;
            if w != have {
                out.push(format!(
                    "day_total (user {}, day {}, dev {}): the rows give {w:?}, the total has {have:?}",
                    k.0, k.1, k.2
                ));
            }
        }
        Ok(out)
    }

    fn day_totals_all(&self) -> Result<Vec<DayTotalRow>> {
        let mut v = Vec::new();
        for u in self.user_ids()? {
            v.extend(self.day_totals(u, i64::MIN, i64::MAX)?);
        }
        Ok(v)
    }

    fn triples(&self, q: &str) -> Result<Vec<(i64, i64, i64, i64, i64)>> {
        let e = sql("check the totals");
        let mut st = self.conn.prepare(q).map_err(&e)?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(&e)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(&e)
    }

    fn group4(&self, q: &str) -> Result<BTreeMap<(i64, i64, i64, i64), (i64, i64)>> {
        let e = sql("check the totals");
        let mut st = self.conn.prepare(q).map_err(&e)?;
        let rows = st
            .query_map([], |r| Ok(((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?), (r.get(4)?, r.get(5)?))))
            .map_err(&e)?;
        let mut m = BTreeMap::new();
        for row in rows {
            let (k, v) = row.map_err(&e)?;
            m.insert(k, v);
        }
        Ok(m)
    }
}

const LIMIT_SELECT: &str = "SELECT user_id, app_id, enabled, daily_min, sched_on, sched_sh, sched_sm, sched_eh, sched_em, level, remind_min, changed_ms, changed_dev FROM app_limit";

fn category_row(r: &Row<'_>) -> rusqlite::Result<CategoryRow> {
    Ok(CategoryRow {
        user: r.get(0)?,
        app_id: r.get(1)?,
        category: r.get(2)?,
        source: r.get(3)?,
        changed_ms: r.get(4)?,
        changed_dev: r.get(5)?,
    })
}

fn limit_row(r: &Row<'_>) -> rusqlite::Result<LimitRow> {
    Ok(LimitRow {
        user: r.get(0)?,
        app_id: r.get(1)?,
        enabled: r.get::<_, i64>(2)? != 0,
        daily_min: r.get(3)?,
        sched_on: r.get::<_, i64>(4)? != 0,
        sched_sh: r.get(5)?,
        sched_sm: r.get(6)?,
        sched_eh: r.get(7)?,
        sched_em: r.get(8)?,
        level: r.get(9)?,
        remind_min: r.get(10)?,
        changed_ms: r.get(11)?,
        changed_dev: r.get(12)?,
    })
}
