//! The import of a Pulse 2.x data folder (data-format 6 and 7).
//!
//! - The old folder is never changed: the old file is read through SQLite's backup call into memory (or from a private
//!   copy when a `-wal` or `-journal` file is there), and nothing is written to the old folder, ever.
//! - Two old folders (`Digital Wellbeing` and `Pulse`, and the Store package) are joined, oldest first (6.6).
//! - Each folder is one import in `import_log` and one transaction: a failed import leaves nothing of it in the file.
//!   `Store::abandon_new_file` removes a file that this start made (6.8).
//! - A later import of the same folder (a time back on 2.x) reads only the rows with a higher `Id` than the last import
//!   read (6.1); categories, limits and settings are read again and the later change wins.

pub(crate) mod cfg2x;
mod hash;
mod join;
mod light;
mod old;
mod parse;
mod proof;
pub(crate) mod time;
mod write;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Result, StoreError, sql};
use crate::store::Store;
use crate::types::flags;

pub use hash::{Sha256, hash_folder, sha256_file, sha256_hex};
pub use light::{LABEL_PULSE3_LIGHT, LightParams, LightReport};
pub use old::OLD_DB_NAME;
pub use parse::normalize_key;
pub use proof::DayProof;

use parse::{Ctx, Fate, Parsed, PriorMax, reason};

const T_PERIOD_NAME: &str = parse::T_PERIOD;

/// The names of the old folders, as `import_log.src_label` (data-format 6.1).
pub const LABEL_DIGITAL_WELLBEING: &str = "Digital Wellbeing";
pub const LABEL_STORE_PACKAGE: &str = "Store package";
pub const LABEL_PULSE: &str = "Pulse";
/// A Pulse 2.x backup zip that a restore unpacked (data-format 6.1, `src_label` `backup zip`).
pub const LABEL_BACKUP_ZIP: &str = "backup zip";
/// The folder of the Microsoft Store package of 2.x under `%LocalAppData%`.
pub const STORE_PACKAGE_SUBPATH: &str = "Packages/SwarajDhondge.DigitalWellbeingPC_h295br46hdej4/LocalCache/Local/Pulse";
/// The scratch folder in the data folder: private copies of an old file that has a `-wal` or `-journal`.
pub const IMPORT_TMP: &str = "import-tmp";

/// One old folder to import.
#[derive(Debug, Clone)]
pub struct ImportSource {
    /// `LABEL_PULSE`, `LABEL_DIGITAL_WELLBEING` or `LABEL_STORE_PACKAGE`.
    pub label: &'static str,
    pub dir: PathBuf,
}

/// The old folders that hold a 2.x database, oldest first: `Digital Wellbeing`, the Store package, `Pulse` (6.6 step 2).
/// `local_app_data` is the `%LocalAppData%` of the person.
pub fn find_sources(local_app_data: &Path) -> Vec<ImportSource> {
    let candidates = [
        (LABEL_DIGITAL_WELLBEING, local_app_data.join("Digital Wellbeing")),
        (LABEL_STORE_PACKAGE, local_app_data.join(STORE_PACKAGE_SUBPATH)),
        (LABEL_PULSE, local_app_data.join("Pulse")),
    ];
    candidates.into_iter().filter(|(_, d)| d.join(OLD_DB_NAME).is_file()).map(|(label, dir)| ImportSource { label, dir }).collect()
}

/// What the import needs from the caller. The store has no clock and no zone of its own.
pub struct ImportParams<'a> {
    /// The person (`user.id`) whose data it is.
    pub user: i64,
    /// The time now, UTC ms (`import_log.started_ms`).
    pub now_ms: i64,
    /// The offset of the PC's zone at a UTC moment, in minutes (data-format 7.3). A test passes a table.
    pub offset_at: &'a dyn Fn(i64) -> i32,
}

/// The result of one folder.
#[derive(Debug, Clone)]
pub struct SourceReport {
    pub label: String,
    pub path: String,
    pub import_id: i64,
    /// 1 ok, 3 ok with notes (rows kept aside, rows moved or dropped as invalid).
    pub result: i64,
    /// What `import_log.counts` holds: for each old table `read`, `carried`, `quarantined`, `merged`,
    /// `dropped_by_design` (and `max_id`).
    pub counts: serde_json::Value,
    /// The one plain sentence of `import_log.message`.
    pub message: String,
}

/// An old folder that could not be read.
#[derive(Debug, Clone)]
pub struct SkippedFolder {
    pub label: String,
    pub path: String,
    /// The plain sentence of `import_log.message`.
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub sources: Vec<SourceReport>,
    /// Old folders that could not be read and were skipped (data-format 6.8). Each has its own `import_log` row, result 2.
    pub skipped: Vec<SkippedFolder>,
    /// Notes for the log: a scratch file that stayed, and similar. Never an error.
    pub notes: Vec<String>,
}

impl ImportReport {
    /// There was no old database in any folder: nothing to import (data-format 6.2 step 1).
    pub fn nothing_to_import(&self) -> bool {
        self.sources.is_empty()
    }
}

/// Where an `ImportJob` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobPhase {
    /// The old folders are read, one in each step.
    Reading,
    /// The folders are written, one in each step.
    Writing,
    Finished,
}

/// An import in steps: the caller (the service) runs one step at a time and answers its door between
/// the steps. A step does a bounded part of the work (about 150 ms): it opens an old file (in its own thread), reads a few
/// thousand rows, or writes a few thousand rows. `Store::import_2x` runs all steps in a row.
///
/// One old folder is one transaction (data-format 6.8): it is opened before the first write step, stays open over the
/// steps of that folder, and is committed in the last step of the folder. A failed step rolls it back. Reading and writing
/// do not hold the rows of the old file in memory: a carried row keeps only its numbers and string numbers.
pub struct ImportJob {
    sources: Vec<ImportSource>,
    next_read: usize,
    /// The old file that is being copied (in a thread, so that a big file does not hold the door).
    opening: Option<Opening>,
    /// The old folder that is being read.
    cur: Option<ReadCur>,
    parsed: Vec<Parsed>,
    report: ImportReport,
    first_error: Option<StoreError>,
    /// Every old folder was unreadable (data-format 6.8): the job ended with an error and wrote nothing but the failure rows.
    all_unreadable: bool,
    next_write: usize,
    /// The folder that is being written (its transaction is open).
    wcur: Option<write::WriteJob>,
    /// The folder is written and checked; the commit is the next step (it can take a second on a big folder).
    commit_pending: Option<write::WriteOut>,
    scratch: Option<PathBuf>,
    total_rows: u64,
    done_rows: u64,
    /// `done_rows` when the write of the folder in work began.
    folder_base: u64,
    phase: JobPhase,
    /// A job of the first start: the last write also writes the mark `first_start_done`, in the same transaction, so a file
    /// that is imported and not marked cannot exist.
    mark_first_start: bool,
}

struct Opening {
    label: &'static str,
    path: String,
    dir: PathBuf,
    prior: PriorMax,
    handle: std::thread::JoinHandle<Result<Option<old::OldDb>>>,
}

struct ReadCur {
    label: &'static str,
    path: String,
    dir: PathBuf,
    prior: PriorMax,
    db: old::OldDb,
    parse: parse::ParseJob,
}

fn rows_of(p: &Parsed) -> u64 {
    (p.app.items.len() + p.period.items.len() + p.seg.items.len() + p.sound.items.len() + p.web.items.len() + p.focus.items.len()) as u64
}

impl ImportJob {
    /// Make this job a job of the first start (see `mark_first_start`).
    pub fn for_first_start(mut self) -> ImportJob {
        self.mark_first_start = true;
        self
    }

    pub fn phase(&self) -> JobPhase {
        self.phase
    }
    /// Rows written so far and rows to write in all (known after the reading).
    pub fn rows(&self) -> (u64, u64) {
        (self.done_rows, self.total_rows)
    }
    pub fn into_report(mut self) -> ImportReport {
        std::mem::take(&mut self.report)
    }
    /// The job ended with an error because every old folder was unreadable (the service then starts with an empty file).
    pub fn all_unreadable(&self) -> bool {
        self.all_unreadable
    }
    pub fn report(&self) -> &ImportReport {
        &self.report
    }

    /// Do one step. An `Err` ends the job: the folder in work left nothing in the file, and a row with result 2 is written.
    pub fn step(&mut self, store: &mut Store, ip: &ImportParams<'_>) -> Result<JobPhase> {
        match self.phase {
            JobPhase::Reading => self.read_one(store, ip)?,
            JobPhase::Writing => self.write_one(store, ip)?,
            JobPhase::Finished => {}
        }
        Ok(self.phase)
    }

    /// An old folder that cannot be read is skipped; the others go on (data-format 6.8).
    fn skip_folder(&mut self, store: &mut Store, ip: &ImportParams<'_>, label: &'static str, path: String, e: StoreError) {
        store.record_failure(ip, label, &path, &e);
        self.report.skipped.push(SkippedFolder { label: label.to_string(), path, message: e.to_string() });
        if self.first_error.is_none() {
            self.first_error = Some(e);
        }
    }

    /// Remove the private copies of the old files and the scratch folder (when empty). The old folders are not touched.
    fn cleanup_all(&mut self) {
        if let Some(c) = self.cur.take() {
            self.report.notes.extend(c.db.cleanup());
        }
        if let Some(o) = self.opening.take() {
            // The copy goes on in its thread; the scratch folder of this job is removed when it is done.
            if let Ok(Ok(Some(db))) = o.handle.join() {
                self.report.notes.extend(db.cleanup());
            }
        }
        for p in self.parsed.iter_mut() {
            if let Some(db) = p.db.take() {
                self.report.notes.extend(db.cleanup());
            }
        }
        if let Some(s) = &self.scratch {
            let _ = fs::remove_dir(s); // only when empty
        }
    }

    /// The disk is full while the old folders are read: end the job with that error. Nothing is written, no folder is marked
    /// skipped, and the old folders are not changed.
    fn stop_for_full_disk(&mut self, e: StoreError) -> StoreError {
        self.phase = JobPhase::Finished;
        self.cleanup_all();
        e
    }

    fn read_one(&mut self, store: &mut Store, ip: &ImportParams<'_>) -> Result<()> {
        if let Some(o) = self.opening.take() {
            if !o.handle.is_finished() {
                std::thread::sleep(std::time::Duration::from_millis(10));
                self.opening = Some(o);
                return Ok(());
            }
            let Opening { label, path, dir, prior, handle } = o;
            let opened = handle
                .join()
                .unwrap_or_else(|_| Err(old::import_error(label, "the copy of the old data file stopped without an answer")));
            match opened {
                Ok(Some(db)) => {
                    let parse = parse::ParseJob::new(label, &db, path.clone(), &prior);
                    self.cur = Some(ReadCur { label, path, dir, prior, db, parse });
                }
                Ok(None) => {}
                // A full disk is not an unreadable old file: stop the job, so that the first start does not go on empty.
                Err(e) if e.is_disk_full() => return Err(self.stop_for_full_disk(e)),
                Err(e) => self.skip_folder(store, ip, label, path, e),
            }
            return Ok(());
        }
        if let Some(c) = self.cur.as_mut() {
            let ctx = Ctx { offset_at: ip.offset_at };
            match c.parse.advance(c.label, &c.db, &c.dir, &c.prior, &ctx) {
                Ok(false) => {}
                Ok(true) => {
                    let c = self.cur.take().expect("the folder in work");
                    self.parsed.push(c.parse.finish(c.db));
                }
                Err(e) => {
                    let c = self.cur.take().expect("the folder in work");
                    self.report.notes.extend(c.db.cleanup());
                    if e.is_disk_full() {
                        return Err(self.stop_for_full_disk(e));
                    }
                    self.skip_folder(store, ip, c.label, c.path, e);
                }
            }
            return Ok(());
        }
        if self.next_read < self.sources.len() {
            let i = self.next_read;
            self.next_read += 1;
            let s = self.sources[i].clone();
            let path = s.dir.to_string_lossy().into_owned();
            let prior = store.prior_max(s.label, &path)?;
            let scratch = store.dir.join(IMPORT_TMP);
            self.scratch = Some(scratch.clone());
            let (label, dir, tag) = (s.label, s.dir.clone(), format!("{}-{i}", std::process::id()));
            let handle = std::thread::Builder::new()
                .name("pulse-import-open".into())
                .spawn(move || old::open_old(label, &dir, &scratch, &tag))
                .map_err(|e| StoreError::io("cannot start the copy of the old data file", e))?;
            self.opening = Some(Opening { label, path, dir: s.dir, prior, handle });
            return Ok(());
        }
        if self.parsed.is_empty() && let Some(e) = self.first_error.take() {
            // Every old folder is unreadable: there is nothing to start from (data-format 6.8).
            self.phase = JobPhase::Finished;
            self.all_unreadable = true;
            self.cleanup_all();
            return Err(e);
        }
        store.mark_overlaps_with_own_rows(&mut self.parsed, ip.user)?;
        store.mark_later_periods(&mut self.parsed, ip.user)?;
        join::plan(&mut self.parsed);
        self.total_rows = self.parsed.iter().map(rows_of).sum();
        self.phase = JobPhase::Writing;
        Ok(())
    }

    fn write_one(&mut self, store: &mut Store, ip: &ImportParams<'_>) -> Result<()> {
        if self.wcur.is_none() {
            if self.next_write >= self.parsed.len() {
                self.phase = JobPhase::Finished;
                self.cleanup_all();
                return Ok(());
            }
            if let Err(e) = store.begin_batch() {
                let p = &self.parsed[self.next_write];
                store.record_failure(ip, p.label, &p.path, &e);
                self.phase = JobPhase::Finished;
                self.cleanup_all();
                return Err(e);
            }
            self.folder_base = self.done_rows;
            self.wcur = Some(write::WriteJob::new());
            return Ok(());
        }
        let idx = self.next_write;
        let mark = idx + 1 >= self.parsed.len() && self.mark_first_start;
        let p = &mut self.parsed[idx];
        let wj = self.wcur.as_mut().expect("the write in work");
        let done = if let Some(done) = self.commit_pending.take() {
            // The mark of the first start goes in with the commit of the last folder, in the same transaction.
            let marked = if mark { store.batch_step(|t| t.set_meta_int(crate::store::FIRST_START_DONE, 1)) } else { Ok(()) };
            marked.and_then(|()| store.commit_batch()).map(|()| done)
        } else {
            match store.batch_step(|t| wj.step(t, p, ip)) {
                Ok(None) => {
                    self.done_rows += wj.rows_done;
                    return Ok(());
                }
                Ok(Some(done)) => {
                    self.commit_pending = Some(done);
                    return Ok(());
                }
                Err(e) => Err(e),
            }
        };
        match done {
            Ok((import_id, counts, result, message)) => {
                self.done_rows = self.folder_base + rows_of(p);
                self.report.sources.push(SourceReport { label: p.label.to_string(), path: p.path.clone(), import_id, result, counts, message });
                if let Some(db) = p.db.take() {
                    self.report.notes.extend(db.cleanup());
                }
                self.wcur = None;
                self.next_write += 1;
                if self.next_write >= self.parsed.len() {
                    self.phase = JobPhase::Finished;
                    self.cleanup_all();
                }
                Ok(())
            }
            Err(e) => {
                store.rollback_batch();
                store.record_failure(ip, p.label, &p.path, &e);
                self.phase = JobPhase::Finished;
                self.wcur = None;
                self.cleanup_all();
                Err(e)
            }
        }
    }
}

impl Drop for ImportJob {
    /// A job that ends in a failure or is dropped leaves no private copy of an old file behind.
    fn drop(&mut self) {
        self.cleanup_all();
    }
}

impl ImportJob {
    pub fn new(sources: &[ImportSource]) -> ImportJob {
        ImportJob {
            sources: sources.to_vec(),
            next_read: 0,
            opening: None,
            cur: None,
            parsed: Vec::new(),
            report: ImportReport::default(),
            first_error: None,
            all_unreadable: false,
            next_write: 0,
            wcur: None,
            commit_pending: None,
            scratch: None,
            total_rows: 0,
            done_rows: 0,
            folder_base: 0,
            phase: JobPhase::Reading,
            mark_first_start: false,
        }
    }
}

impl Store {
    /// Make an import in steps (see `ImportJob`).
    pub fn import_begin(&self, sources: &[ImportSource]) -> ImportJob {
        ImportJob::new(sources)
    }

    /// The labels of the old folders that were skipped or failed and were not imported since (`import_log` result 2
    /// without a later good import of the same path). The first screen says it (data-format 6.8).
    pub fn skipped_folders(&self, user: i64) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT DISTINCT a.src_label FROM import_log a WHERE a.user_id = ?1 AND a.result = 2 AND a.src_kind = 1 \
                 AND NOT EXISTS (SELECT 1 FROM import_log b WHERE b.user_id = a.user_id AND b.src_path = a.src_path AND b.id > a.id AND b.result IN (1, 3)) \
                 ORDER BY a.id",
            )
            .map_err(sql("read the skipped folders"))?;
        let rows = st.query_map([user], |r| r.get::<_, String>(0)).map_err(sql("read the skipped folders"))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("read the skipped folders"))
    }

    /// Import the old folders, oldest first, into this file (data-format 6). Each folder is one transaction. A folder
    /// that cannot be read is skipped (6.8) and has a row with result 2; the others are imported. When every folder
    /// is unreadable, or a folder fails a check, the call returns the error and the folder in work leaves nothing in
    /// the file; earlier folders stay. The old folders are not changed.
    pub fn import_2x(&mut self, sources: &[ImportSource], ip: &ImportParams<'_>) -> Result<ImportReport> {
        let mut job = self.import_begin(sources);
        while job.step(self, ip)? != JobPhase::Finished {}
        Ok(job.into_report())
    }

    /// The last row of `import_log` of a person: `(result, message)`.
    pub fn last_import(&self, user: i64) -> Result<Option<(i64, String)>> {
        use rusqlite::OptionalExtension;
        self.conn
            .query_row("SELECT result, COALESCE(message, '') FROM import_log WHERE user_id = ?1 ORDER BY id DESC LIMIT 1", [user], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .optional()
            .map_err(sql("read the last import"))
    }

    /// 6.1 c: a later import goes by date for `ScreenTimePeriod`. A date that has an imported total keeps the larger
    /// number (the write adds the difference). A day row that an earlier import read and that did not grow, or that is
    /// kept aside already, is not read again: it is taken out of the list, so it is not counted.
    fn mark_later_periods(&self, parsed: &mut [Parsed], user: i64) -> Result<()> {
        for p in parsed.iter_mut() {
            let Some(prior) = p.period_prior else { continue };
            let items = std::mem::take(&mut p.period.items);
            for mut it in items {
                if it.fate != Fate::Carry {
                    p.period.items.push(it);
                    continue;
                }
                let r = it.row.as_mut().expect("a carried row has values");
                let imp: i64 = self
                    .conn
                    .query_row("SELECT COALESCE(SUM(imp_ms), 0) FROM day_total WHERE user_id = ?1 AND day = ?2", [user, r.day], |x| x.get(0))
                    .map_err(sql("read the day totals"))?;
                let aside: i64 = self
                    .conn
                    .query_row(
                        "SELECT count(*) FROM quarantine WHERE user_id = ?1 AND src_table = ?2 AND day = ?3",
                        rusqlite::params![user, T_PERIOD_NAME, r.day],
                        |x| x.get(0),
                    )
                    .map_err(sql("read the rows kept aside"))?;
                let known = if imp > 0 { r.seconds * 1000 <= imp } else { aside > 0 };
                if known {
                    if it.id > prior {
                        it.fate = Fate::Merged;
                        p.period.items.push(it);
                    }
                    continue;
                }
                if imp > 0 {
                    r.base_ms = imp;
                }
                p.period.items.push(it);
            }
        }
        Ok(())
    }

    /// The highest `Id` of each table that the earlier imports of this folder read (6.1).
    fn prior_max(&self, label: &str, path: &str) -> Result<PriorMax> {
        let mut st = self
            .conn
            .prepare("SELECT counts FROM import_log WHERE src_label = ?1 AND src_path = ?2 AND result IN (1, 3)")
            .map_err(sql("read the earlier imports"))?;
        let rows = st.query_map([label, path], |r| r.get::<_, String>(0)).map_err(sql("read the earlier imports"))?;
        let mut out = PriorMax::new();
        for r in rows {
            let text = r.map_err(sql("read the earlier imports"))?;
            let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
            for (table, v) in m {
                if let Some(id) = v.get("max_id").and_then(|x| x.as_i64()) {
                    let e = out.entry(table).or_insert(0);
                    *e = (*e).max(id);
                }
            }
        }
        Ok(out)
    }

    /// 6.1 rules (a) and (b): a row that overlaps (by more than 1 second) a row that Pulse 3 tracked itself, and a
    /// `ScreenTimePeriod` row for a day that Pulse 3 tracked itself, go aside with reason 7.
    fn mark_overlaps_with_own_rows(&self, parsed: &mut [Parsed], user: i64) -> Result<()> {
        let own = |table: &str| -> Result<Vec<(i64, i64)>> {
            let mut st = self
                .conn
                .prepare(&format!("SELECT start_ms, end_ms FROM {table} WHERE user_id = ?1 AND flags & {} = 0 ORDER BY start_ms", flags::IMPORTED))
                .map_err(sql("read the rows of Pulse 3"))?;
            let rows = st.query_map([user], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(sql("read the rows of Pulse 3"))?;
            rows.collect::<std::result::Result<Vec<_>, _>>().map_err(sql("read the rows of Pulse 3"))
        };
        let (app, seg, web, sound, focus) = (own("app_use")?, own("screen_seg")?, own("web_use")?, own("sound_use")?, own("focus_session")?);
        let tracked: HashSet<i64> = {
            let mut st = self
                .conn
                .prepare("SELECT day FROM day_total WHERE user_id = ?1 AND screen_ms > imp_ms")
                .map_err(sql("read the day totals"))?;
            let rows = st.query_map([user], |r| r.get::<_, i64>(0)).map_err(sql("read the day totals"))?;
            rows.collect::<std::result::Result<HashSet<_>, _>>().map_err(sql("read the day totals"))?
        };
        let hits = |own: &[(i64, i64)], s: i64, e: i64| -> bool {
            let upto = own.partition_point(|x| x.0 < e - 1000);
            own[..upto].iter().rev().take_while(|x| x.0 > s - 2 * crate::civil::DAY_MS).any(|x| x.1.min(e) - x.0.max(s) > 1000)
        };
        for p in parsed.iter_mut() {
            macro_rules! mark {
                ($tbl:expr, $own:expr) => {
                    if !$own.is_empty() {
                        for it in $tbl.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
                            let r = it.row.as_ref().expect("a carried row has values");
                            if hits(&$own, r.t.start_ms, r.t.end_ms) {
                                it.fate = Fate::Quarantine(reason::OVERLAP);
                            }
                        }
                    }
                };
            }
            mark!(p.app, app);
            mark!(p.seg, seg);
            mark!(p.web, web);
            mark!(p.sound, sound);
            mark!(p.focus, focus);
            for it in p.period.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
                if tracked.contains(&it.row.as_ref().expect("a carried row has values").day) {
                    it.fate = Fate::Quarantine(reason::OVERLAP);
                }
            }
        }
        Ok(())
    }

    /// A failed import leaves a row with result 2 and a plain message (6.8). A failure of this write is only logged
    /// in the error that the caller gets; it never hides the first error.
    fn record_failure(&mut self, ip: &ImportParams<'_>, label: &str, path: &str, e: &StoreError) {
        let message = e.to_string();
        let user = ip.user;
        let now = ip.now_ms;
        let _ = self.transaction(|t| {
            t.conn()
                .execute(
                    "INSERT INTO import_log(user_id, src_kind, src_label, src_path, src_version, started_ms, finished_ms, result, counts, message) \
                     VALUES (?1, 1, ?2, ?3, 0, ?4, ?4, 2, '{}', ?5)",
                    rusqlite::params![user, label, path, now, message],
                )
                .map_err(sql("record the failed import"))?;
            Ok(())
        });
    }

    /// The first start made this file and the import failed: close the file and remove it, with its WAL files and the
    /// scratch folder (6.8). The key files stay, so that the next start can make a new file with the same key.
    /// The old folder is not touched.
    pub fn abandon_new_file(self) -> Result<()> {
        let Store { reader, dir, .. } = self;
        let path = dir.join(crate::store::DB_NAME);
        reader.conn.close().map_err(|(_, e)| StoreError::sql("close the half-made data file", e))?;
        for name in [crate::store::DB_NAME.to_string(), format!("{}-wal", crate::store::DB_NAME), format!("{}-shm", crate::store::DB_NAME)] {
            let p = dir.join(&name);
            if p.exists() {
                fs::remove_file(&p).map_err(|e| StoreError::io(format!("cannot remove the half-made file {}", p.display()), e))?;
            }
        }
        let _ = fs::remove_dir_all(dir.join(IMPORT_TMP));
        debug_assert!(!path.exists());
        Ok(())
    }
}
