//! Deletes and retention (data-format section 5). All of them work on whole local days of one person. Each writes
//! a delete record (`tombstone`), removes the rows with their daily totals in one transaction, sweeps the small
//! tables, then checkpoints and vacuums so that the deleted rows do not stay in free pages, and handles the safety
//! copies as 5.5 says (the lead decided: a delete also clears the safety copies).
//!
//! The totals are not recomputed: a delete removes whole days, and the total rows of those days go with them
//! (data-format 3.6, last rows). The tests check this against a sum over the rows after every kind of delete.
//!
//! A delete can remove an open row. The report lists those rows so that the core can forget them. A later
//! `close_row` of such a row fails with `RowNotOpen`. The sweep can also remove an app, site or audio device that
//! no row uses any more, so the core must look up the small ids again after a delete.

use std::path::PathBuf;

use rusqlite::params;

use crate::civil::retention_cutoff_day;
use crate::error::{Result, StoreError, sql};
use crate::settings::SettingValue;
use crate::store::Store;
use crate::types::*;
use crate::write::Tx;

/// The last day of "delete all" (data-format 3.4 `tombstone.day_to`).
pub const DAY_END_OF_TIME: i64 = 2_147_483_647;

pub const REASON_RANGE: i64 = 1;
pub const REASON_ALL: i64 = 2;
pub const REASON_TODAY: i64 = 3;
pub const REASON_RETENTION: i64 = 4;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteReport {
    /// Usage rows removed (all five tables).
    pub rows_deleted: u64,
    /// The rows among them that were still open.
    pub open_rows_deleted: Vec<RowRef>,
    /// Safety copy files removed.
    pub safety_copies_removed: usize,
    /// The new safety copy made after the delete (delete range and delete all).
    pub safety_copy_made: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetentionReport {
    /// The first day that is kept; None when retention is off (`retention.months` is 0).
    pub cutoff_day: Option<i64>,
    pub months: i64,
    pub rows_deleted: u64,
    /// (user, rows deleted) for each person.
    pub per_user: Vec<(i64, u64)>,
    pub open_rows_deleted: Vec<RowRef>,
    pub vacuumed: bool,
}

fn pair(r: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, i64)> {
    Ok((r.get(0)?, r.get(1)?))
}

impl<'a> Tx<'a> {
    /// Delete the rows of one person for the local days `from..=to`, with their totals and quarantine rows.
    /// `only_dev` limits it to the rows of one PC (retention). Returns the rows removed and the open ones among them.
    fn delete_days(&mut self, user: i64, from: i64, to: i64, only_dev: Option<i64>) -> Result<(u64, Vec<RowRef>)> {
        let dev_filter = if only_dev.is_some() { " AND dev = ?4" } else { "" };
        let mut open = Vec::new();
        let mut rows: u64 = 0;
        for table in UsageTable::ALL {
            let name = table.sql_name();
            let q = format!(
                "SELECT dev, seq FROM {name} WHERE user_id = ?1 AND day BETWEEN ?2 AND ?3{dev_filter} AND flags & 1 = 1"
            );
            let mut st = self.raw().prepare(&q).map_err(sql("find open rows to delete"))?;
            let found: Vec<(i64, i64)> = match only_dev {
                Some(d) => st.query_map(params![user, from, to, d], pair),
                None => st.query_map(params![user, from, to], pair),
            }
            .map_err(sql("find open rows to delete"))?
            .collect::<std::result::Result<_, _>>()
            .map_err(sql("find open rows to delete"))?;
            open.extend(found.into_iter().map(|(dev, seq)| RowRef { table, id: RowId { dev, seq } }));
        }
        let all_tables =
            ["app_use", "screen_seg", "web_use", "sound_use", "focus_session", "day_total", "day_app", "day_site"];
        for (i, name) in all_tables.iter().enumerate() {
            let q = format!("DELETE FROM {name} WHERE user_id = ?1 AND day BETWEEN ?2 AND ?3{dev_filter}");
            let n = match only_dev {
                Some(d) => self.raw().execute(&q, params![user, from, to, d]),
                None => self.raw().execute(&q, params![user, from, to]),
            }
            .map_err(sql("delete rows"))?;
            if i < 5 {
                rows += n as u64;
            }
        }
        self.raw()
            .execute("DELETE FROM quarantine WHERE user_id = ?1 AND day BETWEEN ?2 AND ?3", params![user, from, to])
            .map_err(sql("delete quarantine rows"))?;
        Ok((rows, open))
    }

    /// A delete record from another PC (spec/linking.md 8.3): remove the rows of `user` that it covers (`tbl` 0 = all
    /// usage tables; `scope_dev` None = every device; days `from..=to`; only rows that started before `made_ms`),
    /// then make the totals of every touched `(device, day)` again. `forget_open` also drops the person's open rows
    /// (reason 3). Returns the rows removed and the open ones among them. The caller runs `Store::compact_after_delete`.
    pub fn delete_covered(
        &mut self,
        user: i64,
        tbl: i64,
        scope_dev: Option<i64>,
        from: i64,
        to: i64,
        made_ms: i64,
        forget_open: bool,
    ) -> Result<(u64, Vec<RowRef>)> {
        let mut rows = 0u64;
        let mut open = Vec::new();
        let mut touched: std::collections::BTreeSet<(i64, i64)> = Default::default();
        if forget_open {
            let gone = self.delete_open_rows(user)?;
            rows += gone.len() as u64;
            open.extend(gone);
        }
        for table in UsageTable::ALL {
            if tbl != 0 && tbl != table.code() {
                continue;
            }
            let name = table.sql_name();
            let dev_filter = if scope_dev.is_some() { " AND dev = ?5" } else { "" };
            let sel = format!(
                "SELECT dev, seq, day, flags & 1 FROM {name} WHERE user_id = ?1 AND day BETWEEN ?2 AND ?3 AND start_ms < ?4{dev_filter}"
            );
            let mut st = self.raw().prepare(&sel).map_err(sql("find covered rows"))?;
            let map = |r: &rusqlite::Row<'_>| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?));
            let found: Vec<(i64, i64, i64, i64)> = match scope_dev {
                Some(d) => st.query_map(params![user, from, to, made_ms, d], map),
                None => st.query_map(params![user, from, to, made_ms], map),
            }
            .map_err(sql("find covered rows"))?
            .collect::<std::result::Result<_, _>>()
            .map_err(sql("find covered rows"))?;
            drop(st);
            for (dev, seq, day, is_open) in found {
                self.raw()
                    .execute(&format!("DELETE FROM {name} WHERE dev = ?1 AND seq = ?2"), [dev, seq])
                    .map_err(sql("delete a covered row"))?;
                rows += 1;
                touched.insert((dev, day));
                if is_open == 1 {
                    open.push(RowRef { table, id: RowId { dev, seq } });
                }
            }
        }
        for (dev, day) in touched {
            self.recount_day(user, day, dev)?;
        }
        if rows > 0 {
            self.sweep_small_tables()?;
        }
        Ok((rows, open))
    }

    /// Delete the open rows of a person without totals (forget today, data-format 5.4 step 1).
    pub(crate) fn delete_open_rows(&mut self, user: i64) -> Result<Vec<RowRef>> {
        let mut gone = Vec::new();
        for table in UsageTable::ALL {
            let name = table.sql_name();
            let mut st = self
                .raw()
                .prepare(&format!("SELECT dev, seq FROM {name} WHERE user_id = ?1 AND flags & 1 = 1"))
                .map_err(sql("find open rows to delete"))?;
            let found: Vec<(i64, i64)> = st
                .query_map([user], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(sql("find open rows to delete"))?
                .collect::<std::result::Result<_, _>>()
                .map_err(sql("find open rows to delete"))?;
            drop(st);
            self.raw()
                .execute(&format!("DELETE FROM {name} WHERE user_id = ?1 AND flags & 1 = 1"), [user])
                .map_err(sql("delete open rows"))?;
            gone.extend(found.into_iter().map(|(dev, seq)| RowRef { table, id: RowId { dev, seq } }));
        }
        Ok(gone)
    }

    /// The delete record of a range (data-format 3.4 `tombstone`, kind 2, all usage tables).
    fn write_tombstone(
        &mut self,
        user: i64,
        scope_dev: i64,
        from: i64,
        to: i64,
        reason: i64,
        now_ms: i64,
    ) -> Result<()> {
        let id = self.alloc_id()?;
        self.raw()
            .execute(
                "INSERT INTO tombstone(dev, seq, user_id, scope_dev, kind, tbl, day_from, day_to, made_ms, reason) VALUES (?1,?2,?3,?4,2,0,?5,?6,?7,?8)",
                params![id.dev, id.seq, user, scope_dev, from, to, now_ms, reason],
            )
            .map_err(sql("write a delete record"))?;
        Ok(())
    }

    /// The retention record: one row per person, merged with the earlier one; `day_to` only grows (data-format 5.1).
    fn merge_retention_tombstone(&mut self, user: i64, dev: i64, day_to: i64, now_ms: i64) -> Result<()> {
        let n = self
            .raw()
            .execute(
                "UPDATE tombstone SET day_to = max(day_to, ?1), made_ms = ?2 WHERE user_id = ?3 AND scope_dev = ?4 AND reason = ?5 AND kind = 2 AND tbl = 0",
                params![day_to, now_ms, user, dev, REASON_RETENTION],
            )
            .map_err(sql("merge the retention record"))?;
        if n == 0 {
            self.write_tombstone(user, dev, 0, day_to, REASON_RETENTION, now_ms)?;
        }
        Ok(())
    }

    /// Remove small-table rows that nothing points to any more (data-format 5.6). `user` and `device` stay.
    pub fn sweep_small_tables(&mut self) -> Result<()> {
        let e = sql("sweep the small tables");
        // spec/linking.md section 2: an app that an alias row points to is kept (the table exists once linking was switched on).
        let alias = self
            .raw()
            .query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'app_alias'", [], |r| r.get::<_, i64>(0))
            .is_ok();
        let keep_alias = if alias { " AND NOT EXISTS (SELECT 1 FROM app_alias a WHERE a.app_id = app.id)" } else { "" };
        self.raw()
            .execute_batch(&format!(
                "DELETE FROM app WHERE NOT EXISTS (SELECT 1 FROM day_app d WHERE d.app_id = app.id) \
                   AND NOT EXISTS (SELECT 1 FROM app_use u WHERE u.app_id = app.id) \
                   AND NOT EXISTS (SELECT 1 FROM web_use w WHERE w.app_id = app.id) \
                   AND NOT EXISTS (SELECT 1 FROM app_category c WHERE c.app_id = app.id) \
                   AND NOT EXISTS (SELECT 1 FROM app_limit l WHERE l.app_id = app.id){keep_alias}; \
                 DELETE FROM site WHERE NOT EXISTS (SELECT 1 FROM day_site d WHERE d.site_id = site.id) \
                   AND NOT EXISTS (SELECT 1 FROM web_use w WHERE w.site_id = site.id); \
                 DELETE FROM audio_device WHERE NOT EXISTS (SELECT 1 FROM sound_use s WHERE s.audio_id = audio_device.id);"
            ))
            .map_err(e)
    }
}

impl Store {
    /// Delete a range of local days, inclusive (reason 1). Clears all safety copies, then makes one new copy.
    pub fn delete_range(&mut self, user: i64, from_day: i64, to_day: i64, when: &When) -> Result<DeleteReport> {
        if from_day > to_day {
            return Err(StoreError::BadArgument(format!("the range {from_day}..{to_day} ends before it starts")));
        }
        self.delete_and_clean(user, from_day, to_day, from_day, to_day, REASON_RANGE, false, when)
    }

    /// Delete all days of a person (reason 2). Keeps settings, categories and limits. Clears all safety copies,
    /// then makes one new copy.
    pub fn delete_all(&mut self, user: i64, when: &When) -> Result<DeleteReport> {
        self.delete_and_clean(user, i64::MIN, DAY_END_OF_TIME, 0, DAY_END_OF_TIME, REASON_ALL, false, when)
    }

    /// Forget today (reason 3, data-format 5.4): delete the open rows of the person without totals, then today as a
    /// range. Removes the safety copies made today. The core must also forget its running state.
    pub fn forget_today(&mut self, user: i64, when: &When) -> Result<DeleteReport> {
        self.delete_and_clean(user, when.today, when.today, when.today, when.today, REASON_TODAY, true, when)
    }

    #[allow(clippy::too_many_arguments)]
    fn delete_and_clean(
        &mut self,
        user: i64,
        from: i64,
        to: i64,
        rec_from: i64,
        rec_to: i64,
        reason: i64,
        open_first: bool,
        when: &When,
    ) -> Result<DeleteReport> {
        let mut report = self.transaction(|t| {
            let mut r = DeleteReport::default();
            if open_first {
                r.open_rows_deleted = t.delete_open_rows(user)?;
            }
            let (rows, open) = t.delete_days(user, from, to, None)?;
            r.rows_deleted = rows + r.open_rows_deleted.len() as u64;
            r.open_rows_deleted.extend(open);
            t.write_tombstone(user, 0, rec_from, rec_to, reason, when.now_ms)?;
            t.sweep_small_tables()?;
            Ok(r)
        })?;
        self.compact()?;
        if reason == REASON_TODAY {
            // Copies of earlier days cannot hold today's rows. The next daily check makes a new copy.
            report.safety_copies_removed = self.remove_safety_copies(Some(when.today))?;
            self.transaction(|t| {
                t.set_meta_int("last_copy_day", 0)?;
                t.set_meta_int("last_copy_ms", 0)
            })?;
        } else {
            report.safety_copies_removed = self.remove_safety_copies(None)?;
            report.safety_copy_made = Some(self.make_safety_copy(when)?);
        }
        Ok(report)
    }

    /// Retention (data-format 5.1): for each person, remove the rows of this PC that are older than
    /// `retention.months` months (the setting of the PC, default 12; 0 keeps everything), merge the retention
    /// record, and set `device.retention.done_day`. `VACUUM` only runs if rows went. Safety copies stay (they can
    /// hold removed data for up to 7 more days). The caller decides when it runs (at start, once per local day).
    pub fn run_retention(&mut self, when: &When) -> Result<RetentionReport> {
        let months = self.setting_int(0, "retention.months")?.unwrap_or(12);
        let dev = self.dev;
        let users = self.user_ids()?;
        let cutoff = (months > 0).then(|| retention_cutoff_day(when.today, months));
        let report = self.transaction(|t| {
            let mut r = RetentionReport { cutoff_day: cutoff, months, ..Default::default() };
            for u in &users {
                let mut n = 0;
                if let Some(c) = cutoff {
                    let (rows, open) = t.delete_days(*u, i64::MIN, c - 1, Some(dev))?;
                    n = rows;
                    r.open_rows_deleted.extend(open);
                    t.merge_retention_tombstone(*u, dev, c - 1, when.now_ms)?;
                }
                r.rows_deleted += n;
                r.per_user.push((*u, n));
                t.set_setting(*u, "device.retention.done_day", Some(SettingValue::Int(when.today)), when.now_ms)?;
            }
            if r.rows_deleted > 0 {
                t.sweep_small_tables()?;
            }
            Ok(r)
        })?;
        let mut report = report;
        if report.rows_deleted > 0 {
            self.compact()?;
            report.vacuumed = true;
        }
        Ok(report)
    }

    /// After rows were deleted because of a delete record of another PC (spec/linking.md 8.3): the steps of
    /// data-format 5 as for a local delete: checkpoint, `VACUUM`, clear the safety copies, make one new copy.
    pub fn after_remote_delete(&mut self, when: &When) -> Result<()> {
        self.compact()?;
        self.remove_safety_copies(None)?;
        self.make_safety_copy(when)?;
        Ok(())
    }

    /// `PRAGMA wal_checkpoint(TRUNCATE)` and `VACUUM`: the deleted rows must not stay in free pages.
    fn compact(&mut self) -> Result<()> {
        self.reader
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(sql("checkpoint the WAL"))?;
        self.reader.conn.execute_batch("VACUUM").map_err(sql("vacuum the data file"))?;
        self.reader
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(sql("checkpoint the WAL"))?;
        Ok(())
    }
}

impl crate::store::Reader {
    /// Retention runs when `device.retention.done_day` of the person is not today (data-format 5.1).
    pub fn retention_due(&self, user: i64, today: i64) -> Result<bool> {
        Ok(self.setting_int(user, "device.retention.done_day")?.unwrap_or(0) != today)
    }
}
