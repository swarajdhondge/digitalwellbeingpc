//! Writing rows and totals (data-format 3.6, 4.1 to 4.3). Everything goes through `Store::transaction`, so a
//! batch of calls is one transaction: the row and the totals that it changes are written together or not at all.

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::civil::{DAY_MS, local_day};
use crate::error::{Result, StoreError, sql};
use crate::keyfile;
use crate::settings::{self, SettingValue};
use crate::store::SeqState;
use crate::types::*;

/// How many counter values are reserved at a time (data-format 3.2).
const SEQ_BLOCK: i64 = 64;

pub struct Tx<'a> {
    /// The connection with the open transaction. In a batch that stays open between calls (the import) there is no
    /// `Transaction` object; `trans` is then `None`.
    tx: &'a Connection,
    trans: Option<&'a Transaction<'a>>,
    seq: &'a mut SeqState,
    dev: i64,
}

/// What a row adds to the totals when it is closed.
#[derive(Default)]
struct Delta {
    screen_ms: i64,
    imp_ms: i64,
    segs: i64,
    app_ms: i64,
    web_ms: i64,
    listen_ms: i64,
    harm_ms: i64,
    focus_n: i64,
    focus_ms: i64,
}

/// A usage row as the write code needs it.
struct Loaded {
    user: i64,
    day: i64,
    start_ms: i64,
    end_ms: i64,
    flags: i64,
    app_id: i64,
    site_id: i64,
    sound: SoundStats,
    focus: FocusStats,
}

impl<'a> Tx<'a> {
    pub(crate) fn new(tx: &'a Transaction<'a>, seq: &'a mut SeqState, dev: i64) -> Tx<'a> {
        Tx { tx, trans: Some(tx), seq, dev }
    }

    /// A step of a batch that was opened with `Store::begin_batch` and stays open between calls.
    pub(crate) fn in_open_batch(conn: &'a Connection, seq: &'a mut SeqState, dev: i64) -> Tx<'a> {
        Tx { tx: conn, trans: None, seq, dev }
    }

    /// The device number of this PC.
    pub fn dev(&self) -> i64 {
        self.dev
    }

    /// Hand out the next counter value. The new high mark is written to `meta.seq_next` in this transaction,
    /// 64 values at a time, before the values are used (data-format 3.2). A crash may skip numbers, never repeat one.
    fn next_seq(&mut self) -> Result<i64> {
        if self.seq.next > self.seq.reserved_to {
            let new_to = self.seq.next + SEQ_BLOCK - 1;
            self.exec("UPDATE meta SET value = ?1 WHERE key = 'seq_next'", [new_to + 1])
                .map_err(sql("reserve counter values"))?;
            self.seq.reserved_to = new_to;
        }
        let v = self.seq.next;
        self.seq.next += 1;
        Ok(v)
    }

    /// Move the counter of this PC up to at least `at_least`, and write the new high mark to `meta.seq_next` in this
    /// transaction. The import of a light file that gave its device number to this file (data-format 6.7 step 4) uses it: the
    /// rows that came keep their `seq`, and no new row may use one of them.
    pub(crate) fn raise_seq(&mut self, at_least: i64) -> Result<()> {
        if self.seq.next < at_least {
            self.seq.next = at_least;
        }
        self.next_seq().map(|_| ())
    }

    fn exec<P: rusqlite::Params>(&self, q: &str, p: P) -> rusqlite::Result<usize> {
        self.tx.prepare(q)?.execute(p)
    }

    fn qrow<T, P: rusqlite::Params>(
        &self,
        q: &str,
        p: P,
        f: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        self.tx.prepare(q)?.query_row(p, f)
    }

    /// The transaction itself, for the sync core (`pulse-link`), which keeps its own tables in the same file.
    /// Not available in a batch that stays open between calls: use `conn` there.
    pub fn raw(&self) -> &Transaction<'a> {
        self.trans.expect("raw() is not available in a batch that stays open between calls; use conn()")
    }

    /// The connection of the open transaction (also in a batch that stays open between calls).
    pub fn conn(&self) -> &Connection {
        self.tx
    }

    pub(crate) fn alloc_id(&mut self) -> Result<RowId> {
        let seq = self.next_seq()?;
        Ok(RowId { dev: self.dev, seq })
    }

    // ------------------------------------------------------------------------------------------------------
    // The small tables

    /// The person for a system user, made on first use (a random version 4 UUID from the system's random source).
    /// `sys_kind`: 1 Windows SID text, 2 macOS GeneratedUID, 3 Linux uid and name (data-format 3.4 `user`).
    pub fn user_for_system(&mut self, sys_kind: i64, sys_id: &str, now_ms: i64) -> Result<UserRef> {
        let found = self
            .tx
            .query_row("SELECT id, uuid FROM user WHERE sys_id = ?1", [sys_id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .optional()
            .map_err(sql("look up the user"))?;
        let (id, uuid) = match found {
            Some(f) => f,
            None => {
                let uuid =
                    keyfile::new_uuid().map_err(|e| StoreError::io("cannot read the system's random source", e))?;
                self.exec(
                    "INSERT INTO user(uuid, sys_kind, sys_id, created_ms) VALUES (?1, ?2, ?3, ?4)",
                    params![uuid.as_slice(), sys_kind, sys_id, now_ms],
                )
                .map_err(sql("add the user"))?;
                (self.tx.last_insert_rowid(), uuid.to_vec())
            }
        };
        let mut u = [0u8; 16];
        if uuid.len() == 16 {
            u.copy_from_slice(&uuid);
        }
        Ok(UserRef { id, uuid: u })
    }

    /// The small id of an app: made on first use. The first name stays; a non-blank path replaces the old one.
    /// An app made by a rule (a limit or a category set before the app was seen) has no path and carries a placeholder name.
    /// The first time it is seen in use with a path, the name of that sighting replaces it (found by the parity run an earlier step:
    /// `pulse apps` said "Winver" where 2.x said "Version Reporter Applet"). A name of a seen app never changes.
    pub fn app_id(&mut self, key: &str, name: &str, path: &str) -> Result<i64> {
        self.qrow(
                "INSERT INTO app(key, name, path) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(key) DO UPDATE SET \
                   name = CASE WHEN excluded.path != '' AND app.path = '' THEN excluded.name ELSE app.name END, \
                   path = CASE WHEN excluded.path != '' THEN excluded.path ELSE app.path END \
                 RETURNING id",
                params![key, name, path],
                |r| r.get(0),
            )
            .map_err(sql("find or add the app"))
    }

    pub fn site_id(&mut self, host: &str) -> Result<i64> {
        self.qrow(
            "INSERT INTO site(host) VALUES (?1) ON CONFLICT(host) DO UPDATE SET host = host RETURNING id",
            [host],
            |r| r.get(0),
        )
        .map_err(sql("find or add the site"))
    }

    /// `kind`: 0 unknown, 1 Headphones, 2 Earphones, 3 Headsets, 4 Speakers.
    pub fn audio_id(&mut self, name: &str, kind: i64) -> Result<i64> {
        self.qrow(
                "INSERT INTO audio_device(name, type) VALUES (?1, ?2) ON CONFLICT(name, type) DO UPDATE SET name = name RETURNING id",
                params![name, kind],
                |r| r.get(0),
            )
            .map_err(sql("find or add the audio device"))
    }

    // ------------------------------------------------------------------------------------------------------
    // Usage rows

    /// Open a row (data-format 4.2 step 1): it is written at once with `end_ms = start_ms` and the OPEN flag.
    /// Only the row is written; no total changes. A person has at most one open row per table.
    pub fn open_row(&mut self, n: &NewRow) -> Result<RowRef> {
        let table = n.detail.table();
        let name = table.sql_name();
        let exists: Option<i64> = self
            .tx
            .query_row(&format!("SELECT 1 FROM {name} WHERE user_id = ?1 AND flags & 1 = 1"), [n.user], |r| r.get(0))
            .optional()
            .map_err(sql("look for an open row"))?;
        if exists.is_some() {
            return Err(StoreError::OpenRowExists { table: name, user: n.user });
        }
        self.insert(n, n.start_ms, flags::OPEN, None, None)
    }

    /// Write a finished row in one step (an import, or a row that is known whole). It is checked as a close is:
    /// `end_ms >= start_ms`, and not longer than 24 hours, except a focus session. The totals change as for a close.
    pub fn save_closed_row(
        &mut self,
        n: &NewRow,
        end_ms: i64,
        row_flags: i64,
        sound: Option<SoundStats>,
        focus: Option<FocusStats>,
    ) -> Result<RowRef> {
        validate_interval(n.detail.table(), n.start_ms, end_ms)?;
        let r = self.insert(n, end_ms, row_flags & !flags::OPEN, sound, focus)?;
        let l = self.load(&r)?;
        self.apply_totals(&r, &l)?;
        Ok(r)
    }

    fn insert(
        &mut self,
        n: &NewRow,
        end_ms: i64,
        row_flags: i64,
        sound: Option<SoundStats>,
        focus: Option<FocusStats>,
    ) -> Result<RowRef> {
        let id = self.alloc_id()?;
        self.insert_at(id, n, end_ms, row_flags, sound, focus)
    }

    /// Write a closed row that another PC made, under the id that the caller chose: the local `dev` of the other PC's
    /// device and its own `seq` (data-format 3.2, spec/linking.md 8.1). Returns false, and writes nothing, when that id
    /// is already in the file: a closed row never changes. The totals change as for a local close.
    pub fn save_foreign_row(
        &mut self,
        id: RowId,
        n: &NewRow,
        end_ms: i64,
        row_flags: i64,
        sound: Option<SoundStats>,
        focus: Option<FocusStats>,
    ) -> Result<bool> {
        let table = n.detail.table();
        validate_interval(table, n.start_ms, end_ms)?;
        let exists: Option<i64> = self
            .tx
            .query_row(
                &format!("SELECT 1 FROM {} WHERE dev = ?1 AND seq = ?2", table.sql_name()),
                [id.dev, id.seq],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql("look for a foreign row"))?;
        if exists.is_some() {
            return Ok(false);
        }
        let r = self.insert_at(id, n, end_ms, row_flags & !flags::OPEN, sound, focus)?;
        let l = self.load(&r)?;
        self.apply_totals(&r, &l)?;
        Ok(true)
    }

    fn insert_at(
        &mut self,
        id: RowId,
        n: &NewRow,
        end_ms: i64,
        row_flags: i64,
        sound: Option<SoundStats>,
        focus: Option<FocusStats>,
    ) -> Result<RowRef> {
        let table = n.detail.table();
        let day = local_day(n.start_ms, n.off_min);
        let e = sql("write a usage row");
        match &n.detail {
            NewDetail::App { app_id } => self.exec(
                "INSERT INTO app_use(dev, seq, user_id, app_id, day, start_ms, end_ms, off_min, flags) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![id.dev, id.seq, n.user, app_id, day, n.start_ms, end_ms, n.off_min, row_flags],
            ),
            NewDetail::Screen => self.exec(
                "INSERT INTO screen_seg(dev, seq, user_id, day, start_ms, end_ms, off_min, flags) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![id.dev, id.seq, n.user, day, n.start_ms, end_ms, n.off_min, row_flags],
            ),
            NewDetail::Web { app_id, site_id } => self.exec(
                "INSERT INTO web_use(dev, seq, user_id, app_id, site_id, day, start_ms, end_ms, off_min, flags) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![id.dev, id.seq, n.user, app_id, site_id, day, n.start_ms, end_ms, n.off_min, row_flags],
            ),
            NewDetail::Sound { audio_id } => {
                let s = sound.unwrap_or_default();
                self.exec(
                    "INSERT INTO sound_use(dev, seq, user_id, audio_id, day, start_ms, end_ms, off_min, flags, avg_vol, max_spl, listen_ms, harm_ms, was_harmful) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                    params![id.dev, id.seq, n.user, audio_id, day, n.start_ms, end_ms, n.off_min, row_flags, s.avg_vol, s.max_spl, s.listen_ms, s.harm_ms, s.was_harmful as i64],
                )
            }
            NewDetail::Focus { planned_min, level } => {
                let f = focus.unwrap_or_default();
                self.exec(
                    "INSERT INTO focus_session(dev, seq, user_id, day, start_ms, end_ms, off_min, flags, planned_min, level, completed, warnings, overrides) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                    params![id.dev, id.seq, n.user, day, n.start_ms, end_ms, n.off_min, row_flags, planned_min, level, f.completed as i64, f.warnings, f.overrides],
                )
            }
        }
        .map_err(&e)?;
        Ok(RowRef { table, id })
    }

    /// Note "last seen" of an open row (data-format 4.2 step 2): `end_ms` becomes the given time. One commit
    /// covers all rows of the batch. The time is `start_ms` plus the monotonic time that has passed.
    pub fn set_last_seen(&mut self, r: &RowRef, last_seen_ms: i64) -> Result<()> {
        let name = r.table.sql_name();
        let l = self.load_open(r)?;
        validate_interval(r.table, l.start_ms, last_seen_ms)?;
        self.exec(
            &format!("UPDATE {name} SET end_ms = ?1 WHERE dev = ?2 AND seq = ?3 AND flags & 1 = 1"),
            params![last_seen_ms, r.id.dev, r.id.seq],
        )
        .map_err(sql("note last seen"))?;
        Ok(())
    }

    /// Note the numbers of an open sound row (so that a crash keeps them).
    pub fn note_sound(&mut self, r: &RowRef, s: &SoundStats) -> Result<()> {
        self.load_open(r)?;
        self.exec(
                "UPDATE sound_use SET avg_vol = ?1, max_spl = ?2, listen_ms = ?3, harm_ms = ?4, was_harmful = ?5 WHERE dev = ?6 AND seq = ?7 AND flags & 1 = 1",
                params![s.avg_vol, s.max_spl, s.listen_ms, s.harm_ms, s.was_harmful as i64, r.id.dev, r.id.seq],
            )
            .map_err(sql("note a sound row"))?;
        Ok(())
    }

    /// Note the counters of an open focus row (so that a crash keeps them).
    pub fn note_focus(&mut self, r: &RowRef, f: &FocusStats) -> Result<()> {
        self.load_open(r)?;
        self.exec(
            "UPDATE focus_session SET warnings = ?1, overrides = ?2 WHERE dev = ?3 AND seq = ?4 AND flags & 1 = 1",
            params![f.warnings, f.overrides, r.id.dev, r.id.seq],
        )
        .map_err(sql("note a focus row"))?;
        Ok(())
    }

    /// Close an open row (data-format 4.1): set `end_ms`, clear OPEN, set CRASH or CLOCK where they apply, and
    /// update the totals, all in this transaction. A row that ends before it starts, or is longer than 24 hours
    /// (a focus session may be longer), is refused and stays open.
    pub fn close_row(&mut self, r: &RowRef, c: &Close) -> Result<Closed> {
        let before = self.load_open(r)?;
        validate_interval(r.table, before.start_ms, c.end_ms)?;
        let extra = match c.reason {
            CloseReason::Normal => 0,
            CloseReason::Crash => flags::CRASH,
            CloseReason::Clock => flags::CLOCK,
        };
        if let Some(s) = &c.sound {
            self.exec(
                    "UPDATE sound_use SET avg_vol = ?1, max_spl = ?2, listen_ms = ?3, harm_ms = ?4, was_harmful = ?5 WHERE dev = ?6 AND seq = ?7",
                    params![s.avg_vol, s.max_spl, s.listen_ms, s.harm_ms, s.was_harmful as i64, r.id.dev, r.id.seq],
                )
                .map_err(sql("write the final sound numbers"))?;
        }
        if let Some(f) = &c.focus {
            self.exec(
                "UPDATE focus_session SET completed = ?1, warnings = ?2, overrides = ?3 WHERE dev = ?4 AND seq = ?5",
                params![f.completed as i64, f.warnings, f.overrides, r.id.dev, r.id.seq],
            )
            .map_err(sql("write the final focus numbers"))?;
        }
        // The final numbers are written while the row is still open; the guard of a test build refuses an update of a closed row.
        let name = r.table.sql_name();
        self.exec(
            &format!(
                "UPDATE {name} SET end_ms = ?1, flags = (flags & ~1) | ?2 WHERE dev = ?3 AND seq = ?4 AND flags & 1 = 1"
            ),
            params![c.end_ms, extra, r.id.dev, r.id.seq],
        )
        .map_err(sql("close a row"))?;
        let l = self.load(r)?;
        self.apply_totals(r, &l)?;
        Ok(Closed { row: *r, ms: l.end_ms - l.start_ms })
    }

    /// The crash repair of the start (data-format 4.3): every open row of every table, whatever its day, is
    /// closed at its stored last-seen time with the flag CRASH. A focus row gets `completed = 0`.
    pub(crate) fn recover_open_rows(&mut self) -> Result<Vec<RecoveredRow>> {
        let mut out = Vec::new();
        for table in UsageTable::ALL {
            let name = table.sql_name();
            let mut st = self
                .tx
                .prepare(&format!(
                    "SELECT dev, seq, user_id FROM {name} WHERE flags & 1 = 1 ORDER BY start_ms, dev, seq"
                ))
                .map_err(sql("look for open rows"))?;
            let open: Vec<(i64, i64, i64)> = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(sql("look for open rows"))?
                .collect::<std::result::Result<_, _>>()
                .map_err(sql("look for open rows"))?;
            drop(st);
            for (dev, seq, user) in open {
                let r = RowRef { table, id: RowId { dev, seq } };
                let l = self.load_open(&r)?;
                // Step 1: an end before the start becomes the start. A crash repair never refuses: an old row that
                // is longer than 24 hours is cut to 24 hours.
                let mut end = l.end_ms.max(l.start_ms);
                if table.is_cut_at_midnight() {
                    end = end.min(l.start_ms + DAY_MS);
                }
                // Step 3: a focus session closed this way is not completed.
                let focus = (table == UsageTable::FocusSession).then_some(FocusStats { completed: false, ..l.focus });
                let c = Close { end_ms: end, reason: CloseReason::Crash, sound: None, focus };
                let closed = self.close_row(&r, &c)?;
                out.push(RecoveredRow { row: r, user, ms: closed.ms });
            }
        }
        Ok(out)
    }

    fn load_open(&self, r: &RowRef) -> Result<Loaded> {
        let l = self.load(r).map_err(|e| match e {
            StoreError::Sql { source: rusqlite::Error::QueryReturnedNoRows, .. } => {
                StoreError::RowNotOpen { table: r.table.sql_name(), id: r.id.to_string() }
            }
            other => other,
        })?;
        if l.flags & flags::OPEN == 0 {
            return Err(StoreError::RowNotOpen { table: r.table.sql_name(), id: r.id.to_string() });
        }
        Ok(l)
    }

    fn load(&self, r: &RowRef) -> Result<Loaded> {
        let extra = match r.table {
            UsageTable::AppUse => "app_id, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0",
            UsageTable::ScreenSeg => "0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0",
            UsageTable::WebUse => "app_id, site_id, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0",
            UsageTable::SoundUse => "0, 0, avg_vol, max_spl, listen_ms, harm_ms, was_harmful, 0, 0, 0, 0, 0",
            UsageTable::FocusSession => "0, 0, 0, 0, 0, 0, 0, planned_min, level, completed, warnings, overrides",
        };
        let q = format!(
            "SELECT user_id, day, start_ms, end_ms, flags, {extra} FROM {} WHERE dev = ?1 AND seq = ?2",
            r.table.sql_name()
        );
        self.qrow(&q, [r.id.dev, r.id.seq], |row| {
            Ok(Loaded {
                user: row.get(0)?,
                day: row.get(1)?,
                start_ms: row.get(2)?,
                end_ms: row.get(3)?,
                flags: row.get(4)?,
                app_id: row.get(5)?,
                site_id: row.get(6)?,
                sound: SoundStats {
                    avg_vol: row.get::<_, f64>(7)?,
                    max_spl: row.get::<_, f64>(8)?,
                    listen_ms: row.get(9)?,
                    harm_ms: row.get(10)?,
                    was_harmful: row.get::<_, i64>(11)? != 0,
                },
                focus: FocusStats {
                    planned_min: row.get(12)?,
                    level: row.get(13)?,
                    completed: row.get::<_, i64>(14)? != 0,
                    warnings: row.get(15)?,
                    overrides: row.get(16)?,
                },
            })
        })
        .map_err(sql("read a usage row"))
    }

    // ------------------------------------------------------------------------------------------------------
    // Daily totals (data-format 3.6): they change only here, in the transaction of the row that causes them.

    fn apply_totals(&mut self, r: &RowRef, l: &Loaded) -> Result<()> {
        let d = l.end_ms - l.start_ms;
        let dev = r.id.dev;
        let mut delta = Delta::default();
        match r.table {
            UsageTable::AppUse => {
                delta.app_ms = d;
                self.exec(
                    "INSERT INTO day_app(user_id, day, dev, app_id, ms, n) VALUES (?1,?2,?3,?4,?5,1) \
                         ON CONFLICT(user_id, day, dev, app_id) DO UPDATE SET ms = ms + excluded.ms, n = n + 1",
                    params![l.user, l.day, dev, l.app_id, d],
                )
                .map_err(sql("update the app totals"))?;
            }
            UsageTable::ScreenSeg => {
                delta.segs = 1;
                // An imported segment adds only to the count: the 2.x day row already holds its time (3.4 `day_total`).
                if l.flags & flags::IMPORTED == 0 {
                    delta.screen_ms = d;
                }
            }
            UsageTable::WebUse => {
                delta.web_ms = d;
                self.exec(
                    "INSERT INTO day_site(user_id, day, dev, site_id, ms, n) VALUES (?1,?2,?3,?4,?5,1) \
                         ON CONFLICT(user_id, day, dev, site_id) DO UPDATE SET ms = ms + excluded.ms, n = n + 1",
                    params![l.user, l.day, dev, l.site_id, d],
                )
                .map_err(sql("update the site totals"))?;
            }
            UsageTable::SoundUse => {
                delta.listen_ms = l.sound.listen_ms;
                delta.harm_ms = l.sound.harm_ms;
            }
            UsageTable::FocusSession => {
                if l.focus.completed {
                    delta.focus_n = 1;
                    delta.focus_ms = d;
                }
            }
        }
        self.add_to_day_total(l.user, l.day, dev, &delta)
    }

    fn add_to_day_total(&mut self, user: i64, day: i64, dev: i64, d: &Delta) -> Result<()> {
        self.exec(
                "INSERT INTO day_total(user_id, day, dev, screen_ms, imp_ms, segs, app_ms, web_ms, listen_ms, harm_ms, focus_n, focus_ms) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) \
                 ON CONFLICT(user_id, day, dev) DO UPDATE SET \
                   screen_ms = screen_ms + excluded.screen_ms, imp_ms = imp_ms + excluded.imp_ms, segs = segs + excluded.segs, \
                   app_ms = app_ms + excluded.app_ms, web_ms = web_ms + excluded.web_ms, listen_ms = listen_ms + excluded.listen_ms, \
                   harm_ms = harm_ms + excluded.harm_ms, focus_n = focus_n + excluded.focus_n, focus_ms = focus_ms + excluded.focus_ms",
                params![user, day, dev, d.screen_ms, d.imp_ms, d.segs, d.app_ms, d.web_ms, d.listen_ms, d.harm_ms, d.focus_n, d.focus_ms],
            )
            .map_err(sql("update the day totals"))?;
        Ok(())
    }

    /// Add the seconds of a 2.x `ScreenTimePeriod` row to a day (the import): `imp_ms` and `screen_ms`
    /// both grow by `ms` (data-format 3.6, row "Import").
    pub fn add_imported_screen_ms(&mut self, user: i64, day: i64, ms: i64) -> Result<()> {
        let dev = self.dev;
        self.add_to_day_total(user, day, dev, &Delta { screen_ms: ms, imp_ms: ms, ..Delta::default() })
    }

    // ------------------------------------------------------------------------------------------------------
    // Meta, settings, categories, limits

    pub(crate) fn set_meta_int(&mut self, key: &str, v: i64) -> Result<()> {
        self.exec(
            "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, v],
        )
        .map_err(sql("write the meta table"))?;
        Ok(())
    }

    pub(crate) fn set_meta_text(&mut self, key: &str, v: &str) -> Result<()> {
        self.exec(
            "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, v],
        )
        .map_err(sql("write the meta table"))?;
        Ok(())
    }

    /// Set a setting of the catalogue (data-format 3.5). `None` means "back to the default": the row stays,
    /// with the time and device of the change. A setting of this PC (scope M) is stored with user 0.
    pub fn set_setting(&mut self, user: i64, key: &str, value: Option<SettingValue>, now_ms: i64) -> Result<()> {
        let def = settings::lookup(key)?;
        let v = def.check(value)?;
        let row_user = def.row_user(user);
        let dev = self.dev;
        let (i, r, t): (Option<i64>, Option<f64>, Option<String>) = match v {
            None => (None, None, None),
            Some(SettingValue::Int(i)) => (Some(i), None, None),
            Some(SettingValue::Real(r)) => (None, Some(r), None),
            Some(SettingValue::Text(t)) => (None, None, Some(t)),
        };
        self.exec(
                "INSERT INTO setting(user_id, key, value, changed_ms, changed_dev) VALUES (?1, ?2, COALESCE(?3, ?4, ?5), ?6, ?7) \
                 ON CONFLICT(user_id, key) DO UPDATE SET value = excluded.value, changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                params![row_user, key, i, r, t, now_ms, dev],
            )
            .map_err(sql("write a setting"))?;
        Ok(())
    }

    pub fn set_category(&mut self, user: i64, app_id: i64, category: i64, source: i64, now_ms: i64) -> Result<()> {
        let dev = self.dev;
        self.exec(
                "INSERT INTO app_category(user_id, app_id, category, source, changed_ms, changed_dev) VALUES (?1,?2,?3,?4,?5,?6) \
                 ON CONFLICT(user_id, app_id) DO UPDATE SET category = excluded.category, source = excluded.source, \
                   changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                params![user, app_id, category, source, now_ms, dev],
            )
            .map_err(sql("write a category"))?;
        Ok(())
    }

    /// Save a limit. `changed_ms` and `changed_dev` are set here, not taken from the argument.
    pub fn set_limit(&mut self, l: &LimitRow, now_ms: i64) -> Result<()> {
        let dev = self.dev;
        self.exec(
                "INSERT INTO app_limit(user_id, app_id, enabled, daily_min, sched_on, sched_sh, sched_sm, sched_eh, sched_em, level, remind_min, changed_ms, changed_dev) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13) \
                 ON CONFLICT(user_id, app_id) DO UPDATE SET enabled = excluded.enabled, daily_min = excluded.daily_min, sched_on = excluded.sched_on, \
                   sched_sh = excluded.sched_sh, sched_sm = excluded.sched_sm, sched_eh = excluded.sched_eh, sched_em = excluded.sched_em, \
                   level = excluded.level, remind_min = excluded.remind_min, changed_ms = excluded.changed_ms, changed_dev = excluded.changed_dev",
                params![
                    l.user, l.app_id, l.enabled as i64, l.daily_min, l.sched_on as i64, l.sched_sh, l.sched_sm, l.sched_eh, l.sched_em, l.level,
                    l.remind_min, now_ms, dev
                ],
            )
            .map_err(sql("write a limit"))?;
        Ok(())
    }

    pub fn remove_limit(&mut self, user: i64, app_id: i64) -> Result<bool> {
        let n = self
            .tx
            .execute("DELETE FROM app_limit WHERE user_id = ?1 AND app_id = ?2", [user, app_id])
            .map_err(sql("remove a limit"))?;
        Ok(n > 0)
    }
}

impl<'a> Tx<'a> {
    /// Make the totals of one `(person, day, device)` again from its closed rows (spec/linking.md 8.3: a delete record
    /// that covers only part of a day cannot use the "delete whole days" rule). The 2.x `imp_ms` of the day is kept.
    pub fn recount_day(&mut self, user: i64, day: i64, dev: i64) -> Result<()> {
        let e = sql("make the day totals again");
        let imp: i64 = self
            .tx
            .query_row("SELECT imp_ms FROM day_total WHERE user_id = ?1 AND day = ?2 AND dev = ?3", [user, day, dev], |r| r.get(0))
            .optional()
            .map_err(&e)?
            .unwrap_or(0);
        let k = params![user, day, dev];
        self.tx.execute("DELETE FROM day_total WHERE user_id = ?1 AND day = ?2 AND dev = ?3", k).map_err(&e)?;
        self.tx.execute("DELETE FROM day_app WHERE user_id = ?1 AND day = ?2 AND dev = ?3", k).map_err(&e)?;
        self.tx.execute("DELETE FROM day_site WHERE user_id = ?1 AND day = ?2 AND dev = ?3", k).map_err(&e)?;
        self.tx
            .execute(
                "INSERT INTO day_app(user_id, day, dev, app_id, ms, n) SELECT user_id, day, dev, app_id, sum(end_ms - start_ms), count(*) \
                 FROM app_use WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0 GROUP BY app_id",
                k,
            )
            .map_err(&e)?;
        self.tx
            .execute(
                "INSERT INTO day_site(user_id, day, dev, site_id, ms, n) SELECT user_id, day, dev, site_id, sum(end_ms - start_ms), count(*) \
                 FROM web_use WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0 GROUP BY site_id",
                k,
            )
            .map_err(&e)?;
        let any: i64 = self
            .tx
            .query_row(
                "SELECT (SELECT count(*) FROM app_use WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0) \
                      + (SELECT count(*) FROM screen_seg WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0) \
                      + (SELECT count(*) FROM web_use WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0) \
                      + (SELECT count(*) FROM sound_use WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0) \
                      + (SELECT count(*) FROM focus_session WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0)",
                k,
                |r| r.get(0),
            )
            .map_err(&e)?;
        if any == 0 && imp == 0 {
            return Ok(());
        }
        self.tx
            .execute(
                "INSERT INTO day_total(user_id, day, dev, screen_ms, imp_ms, segs, app_ms, web_ms, listen_ms, harm_ms, focus_n, focus_ms) VALUES (?1, ?2, ?3, \
                   ?4 + COALESCE((SELECT sum(end_ms - start_ms) FROM screen_seg WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0 AND flags & 8 = 0), 0), \
                   ?4, \
                   (SELECT count(*) FROM screen_seg WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0), \
                   COALESCE((SELECT sum(end_ms - start_ms) FROM app_use WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0), 0), \
                   COALESCE((SELECT sum(end_ms - start_ms) FROM web_use WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0), 0), \
                   COALESCE((SELECT sum(listen_ms) FROM sound_use WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0), 0), \
                   COALESCE((SELECT sum(harm_ms) FROM sound_use WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0), 0), \
                   (SELECT count(*) FROM focus_session WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0 AND completed != 0), \
                   COALESCE((SELECT sum(end_ms - start_ms) FROM focus_session WHERE user_id = ?1 AND day = ?2 AND dev = ?3 AND flags & 1 = 0 AND completed != 0), 0))",
                params![user, day, dev, imp],
            )
            .map_err(&e)?;
        Ok(())
    }

    /// Set the 2.x screen time of one day of one device (spec/linking.md 8.2, `imported_days`). Safe to repeat: the
    /// difference to the stored `imp_ms` is added to both `imp_ms` and `screen_ms`.
    pub fn set_imported_ms(&mut self, user: i64, day: i64, dev: i64, imp_ms: i64) -> Result<()> {
        let old: i64 = self
            .tx
            .query_row("SELECT imp_ms FROM day_total WHERE user_id = ?1 AND day = ?2 AND dev = ?3", [user, day, dev], |r| r.get(0))
            .optional()
            .map_err(sql("read an imported day"))?
            .unwrap_or(0);
        if imp_ms != old {
            self.add_to_day_total(user, day, dev, &Delta { screen_ms: imp_ms - old, imp_ms: imp_ms - old, ..Delta::default() })?;
        }
        Ok(())
    }
}

/// The rules of a usage row: it does not end before it starts, and a row of the four cut tables is not longer
/// than 24 hours (the CHECK of data-format 3.4). A focus session may be longer.
pub(crate) fn validate_interval(table: UsageTable, start_ms: i64, end_ms: i64) -> Result<()> {
    if end_ms < start_ms {
        return Err(StoreError::ReversedInterval { start_ms, end_ms });
    }
    if table.is_cut_at_midnight() && end_ms - start_ms > DAY_MS {
        return Err(StoreError::TooLong { start_ms, end_ms });
    }
    Ok(())
}

// Convenience wrappers: one small write in its own transaction.
impl crate::store::Store {
    pub fn user_for_system(&mut self, sys_kind: i64, sys_id: &str, now_ms: i64) -> Result<UserRef> {
        self.transaction(|t| t.user_for_system(sys_kind, sys_id, now_ms))
    }
    pub fn app_id(&mut self, key: &str, name: &str, path: &str) -> Result<i64> {
        self.transaction(|t| t.app_id(key, name, path))
    }
    pub fn site_id(&mut self, host: &str) -> Result<i64> {
        self.transaction(|t| t.site_id(host))
    }
    pub fn audio_id(&mut self, name: &str, kind: i64) -> Result<i64> {
        self.transaction(|t| t.audio_id(name, kind))
    }
    pub fn set_setting(&mut self, user: i64, key: &str, value: Option<SettingValue>, now_ms: i64) -> Result<()> {
        self.transaction(|t| t.set_setting(user, key, value, now_ms))
    }
    pub fn set_category(&mut self, user: i64, app_id: i64, category: i64, source: i64, now_ms: i64) -> Result<()> {
        self.transaction(|t| t.set_category(user, app_id, category, source, now_ms))
    }
    pub fn set_limit(&mut self, l: &LimitRow, now_ms: i64) -> Result<()> {
        self.transaction(|t| t.set_limit(l, now_ms))
    }
    pub fn remove_limit(&mut self, user: i64, app_id: i64) -> Result<bool> {
        self.transaction(|t| t.remove_limit(user, app_id))
    }
}
