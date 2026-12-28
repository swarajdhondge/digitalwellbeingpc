//! The way back (data-format 8): the days that Pulse 3 tracked go into the old Pulse 2.x data file, when the
//! person asks. It is the one place where Pulse 3 writes into a Pulse 2.x folder. The steps of 8.2:
//!
//! 1. Stop with a plain message while the old file is locked (the service also checks that 2.x runs).
//! 2. Copy the old file first with SQLite's backup call to `digital_wellbeing.db.before-pulse3` (a copy that exists is never
//!    overwritten: the next one is `.before-pulse3-2`).
//! 3. Write all rows in one transaction. The 2.x schema and its `user_version` are not changed.
//! 4. Write only the rows that Pulse 3 tracked on this PC: this person, `IMPORTED` clear, `OPEN` clear, this PC's `dev`.
//! 5. Skip a row that overlaps a row of the same 2.x table, so a second run writes nothing.
//! 6. Report: written, skipped because of overlap, not written (8.4).
//!
//! Nothing else in the old folder is touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};

use crate::civil::{DAY_MS, day_text};
use crate::error::{Result, StoreError, sql};
use crate::import::OLD_DB_NAME;
use crate::store::Store;
use crate::types::{AppRow, DayTotalRow, UsageRow, UsageTable, flags};

/// The undo copy of step 2.
pub const UNDO_COPY_NAME: &str = "digital_wellbeing.db.before-pulse3";
/// Ticks of 0001-01-01 to 1970-01-01 in ms (data-format 8.3).
const MS_1970_FROM_YEAR_1: i64 = 62_135_596_800_000;
const TICKS_PER_MS: i64 = 10_000;
/// 2.x saves a screen segment of 30 s or more only.
const MIN_SEGMENT_MS: i64 = 30_000;

pub struct Export2xParams {
    /// The person (`user.id`).
    pub user: i64,
    /// The 2.x data folder.
    pub target: PathBuf,
    /// Only days on or after this local day.
    pub from_day: Option<i64>,
    pub dry_run: bool,
    /// A test hook: stop with an error after this many rows were written, inside the transaction (the old file must then
    /// equal the undo copy). A release build of the service never sets it.
    #[doc(hidden)]
    pub fail_after_rows: Option<u64>,
}

impl Export2xParams {
    pub fn new(user: i64, target: PathBuf) -> Export2xParams {
        Export2xParams { user, target, from_day: None, dry_run: false, fail_after_rows: None }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Export2xReport {
    pub written: u64,
    pub skipped_overlap: u64,
    pub not_written: u64,
    /// The name of the undo copy (in the target folder), or None for a dry run or when nothing was written.
    pub undo_copy: Option<String>,
}

fn wall_ticks(utc_ms: i64, off_min: i32) -> i64 {
    (utc_ms + i64::from(off_min) * 60_000 + MS_1970_FROM_YEAR_1) * TICKS_PER_MS
}

fn utc_ticks(utc_ms: i64) -> i64 {
    (utc_ms + MS_1970_FROM_YEAR_1) * TICKS_PER_MS
}

fn wall_day(r: &UsageRow) -> i64 {
    (r.start_ms + i64::from(r.off_min) * 60_000).div_euclid(DAY_MS)
}

/// `yyyy-MM-ddTHH:mm:ss.fffffff+hh:mm` (the.NET round-trip form) of a wall time with its offset.
fn iso_with_offset(utc_ms: i64, off_min: i32) -> String {
    let wall = utc_ms + i64::from(off_min) * 60_000;
    let day = wall.div_euclid(DAY_MS);
    let t = wall - day * DAY_MS;
    let sign = if off_min < 0 { '-' } else { '+' };
    let o = off_min.unsigned_abs();
    format!(
        "{}T{:02}:{:02}:{:02}.{:07}{sign}{:02}:{:02}",
        day_text(day),
        t / 3_600_000,
        t / 60_000 % 60,
        t / 1000 % 60,
        (t % 1000) * 10_000,
        o / 60,
        o % 60
    )
}

fn device_type_text(t: Option<i64>) -> &'static str {
    match t {
        Some(1) => "Headphones",
        Some(2) => "Earphones",
        Some(3) => "Headsets",
        Some(4) => "Speakers",
        _ => "Unknown",
    }
}

fn is_busy(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if matches!(f.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked))
}

/// Merged intervals `(start, end)` in ticks, sorted. A row overlaps when it shares time with one of them (not when it
/// only touches).
struct Union(Vec<(i64, i64)>);

impl Union {
    fn new(mut v: Vec<(i64, i64)>) -> Union {
        v.sort_unstable();
        let mut out: Vec<(i64, i64)> = Vec::with_capacity(v.len());
        for (s, e) in v {
            match out.last_mut() {
                Some(last) if s <= last.1 => last.1 = last.1.max(e),
                _ => out.push((s, e)),
            }
        }
        Union(out)
    }
    fn hits(&self, s: i64, e: i64) -> bool {
        // The last interval that starts before `e` (or at `s` for a zero-length row).
        let upto = self.0.partition_point(|x| x.0 < e.max(s + 1));
        upto > 0 && self.0[upto - 1].1 > s
    }
}

fn has_table(c: &Connection, name: &str) -> Result<bool> {
    c.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1", [name], |r| r.get::<_, i64>(0))
        .map(|n| n > 0)
        .map_err(sql("read the old tables"))
}

fn intervals(c: &Connection, q: &str) -> Result<Union> {
    let mut st = c.prepare(q).map_err(sql("read the old rows"))?;
    let rows = st.query_map([], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?))).map_err(sql("read the old rows"))?;
    let mut v = Vec::new();
    for r in rows {
        if let (Some(s), Some(e)) = r.map_err(sql("read the old rows"))? {
            v.push((s, e.max(s)));
        }
    }
    Ok(Union::new(v))
}

/// One row to write into the old file.
enum Out {
    App { name: String, path: String, s: i64, e: i64 },
    Seg { date: String, s: i64, secs: i64 },
    Web { browser: String, host: String, s: i64, e: i64 },
    Sound { s: i64, e: i64, row: UsageRow },
    Focus { s: i64, e: i64, date: String, seen: i64, row: UsageRow },
    /// `ScreenTimePeriod`: the day, the seconds, the first and last wall time.
    Period { date: String, secs: i64, first: String, last: String },
}

struct Plan {
    out: Vec<Out>,
    report: Export2xReport,
}

impl Store {
    /// The old data folder of the latest import of a person: `Pulse`, or `Store package` when that is the only one
    /// (data-format 8.1). None: no import row.
    pub fn pulse2_default_target(&self, user: i64) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT src_path FROM import_log WHERE user_id = ?1 AND src_kind = 1 AND result IN (1, 3) \
                 AND src_label IN ('Pulse', 'Store package') ORDER BY (src_label = 'Pulse') DESC, id DESC LIMIT 1",
                [user],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(sql("find the old data folder"))
    }

    /// The way back, data-format 8.2.
    pub fn export_for_pulse_2(&self, p: &Export2xParams) -> Result<Export2xReport> {
        // A folder with no old file answers before any row is read.
        if !p.target.join(OLD_DB_NAME).is_file() {
            return Err(StoreError::Pulse2FileMissing { dir: p.target.clone() });
        }
        let input = self.export2x_input(p.user, p.from_day)?;
        apply_export_2x(&input, &p.target, p.dry_run, p.fail_after_rows)
    }

    /// The part of the way back that reads the data file of Pulse 3: the rows of the person, as plain data. The service in system
    /// mode makes it with its own rights, and hands it to the code that writes into the old folder as the caller (door E.3, `data.export`
    /// steps 1 and 2): the code that writes never touches the data file of the PC.
    pub fn export2x_input(&self, user: i64, from_day: Option<i64>) -> Result<Export2xInput> {
        let all = |t: UsageTable| self.rows_for_range(t, user, i64::MIN / 4, i64::MAX / 4);
        Ok(Export2xInput {
            dev: self.dev(),
            from_day,
            apps: self.apps()?,
            app: all(UsageTable::AppUse)?,
            seg: all(UsageTable::ScreenSeg)?,
            web: all(UsageTable::WebUse)?,
            sound: all(UsageTable::SoundUse)?,
            focus: all(UsageTable::FocusSession)?,
            totals: self.day_totals(user, i64::MIN / 4, i64::MAX / 4)?,
        })
    }
}

/// What the way back needs from the data file of Pulse 3.
#[derive(Debug, Clone, PartialEq)]
pub struct Export2xInput {
    pub dev: i64,
    pub from_day: Option<i64>,
    pub apps: Vec<AppRow>,
    pub app: Vec<UsageRow>,
    pub seg: Vec<UsageRow>,
    pub web: Vec<UsageRow>,
    pub sound: Vec<UsageRow>,
    pub focus: Vec<UsageRow>,
    pub totals: Vec<DayTotalRow>,
}

/// Steps 1 to 6 of data-format 8.2 on the old folder `target`. It reads and writes only files of that folder.
pub fn apply_export_2x(input: &Export2xInput, target: &Path, dry_run: bool, fail_after_rows: Option<u64>) -> Result<Export2xReport> {
    let file = target.join(OLD_DB_NAME);
    if !file.is_file() {
        return Err(StoreError::Pulse2FileMissing { dir: target.to_path_buf() });
    }
    if dry_run {
        let c = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| open_failed(&file, e))?;
        let plan = plan(input, &c)?;
        // A dry run counts: `written` is the number of rows that a real run would write now.
        let mut r = plan.report;
        r.undo_copy = None;
        r.written = plan.out.len() as u64;
        return Ok(r);
    }
    let mut c = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|e| open_failed(&file, e))?;
    c.busy_timeout(Duration::ZERO).map_err(sql("set the wait of the old file"))?;
    // Step 1: a file that 2.x has open is locked. The check takes the lock and gives it back at once.
    match c.execute_batch("BEGIN EXCLUSIVE; ROLLBACK;") {
        Ok(()) => {}
        Err(e) if is_busy(&e) => return Err(StoreError::Pulse2Running { path: file }),
        Err(e) => return Err(StoreError::sql("check that the old file is free", e)),
    }
    // Nothing to write: no copy, no change.
    let first = plan(input, &c)?;
    if first.out.is_empty() {
        return Ok(Export2xReport { written: 0, undo_copy: None, ..first.report });
    }
    // Step 2: the copy first.
    let name = undo_name(target);
    copy_file(&c, &target.join(&name))?;
    // Step 3: one transaction. The plan is made again inside it, so that it is the plan of the state that is written.
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| {
        if is_busy(&e) { StoreError::Pulse2Running { path: file.clone() } } else { StoreError::sql("start the write into the old file", e) }
    })?;
    let plan = plan(input, &tx)?;
    let mut written = 0u64;
    for o in &plan.out {
        if fail_after_rows.is_some_and(|n| written >= n) {
            return Err(StoreError::Import { label: "Pulse 2".to_string(), why: "the write was stopped in the middle (a test)".to_string() });
        }
        write_row(&tx, o)?;
        written += 1;
    }
    tx.commit().map_err(sql("write into the old file"))?;
    Ok(Export2xReport { written, undo_copy: Some(name), ..plan.report })
}

/// Which rows would be written, with the counts of skipped and not written rows. Reads the old file only.
fn plan(input: &Export2xInput, old: &Connection) -> Result<Plan> {
    let mut report = Export2xReport::default();
    let mut out: Vec<Out> = Vec::new();
    let dev = input.dev;
    let from = input.from_day.unwrap_or(i64::MIN);
    let own = |rows: &[UsageRow], report: &mut Export2xReport| -> Vec<UsageRow> {
        rows.iter()
            .filter(|r| r.id.dev == dev && r.flags & flags::IMPORTED == 0)
            .filter(|r| {
                if r.flags & flags::OPEN != 0 {
                    report.not_written += 1;
                    false
                } else {
                    true
                }
            })
            .filter(|r| wall_day(r) >= from)
            .cloned()
            .collect()
    };

    // AppUsageSession
    let rows = own(&input.app, &mut report);
    if has_table(old, "AppUsageSession")? {
        let u = intervals(old, "SELECT StartTime, EndTime FROM AppUsageSession")?;
        let apps = &input.apps;
        for r in rows {
            let (s, e) = (wall_ticks(r.start_ms, r.off_min), wall_ticks(r.end_ms, r.off_min));
            if u.hits(s, e) {
                report.skipped_overlap += 1;
                continue;
            }
            let path = apps.iter().find(|a| Some(a.id) == r.app_id).map(|a| a.path.clone()).unwrap_or_default();
            out.push(Out::App { name: r.app_key.clone().unwrap_or_default(), path, s, e });
        }
    } else {
        report.not_written += rows.len() as u64;
    }

    // ScreenTimeSession: only segments of 30 s or more.
    let rows = own(&input.seg, &mut report);
    let (long, short): (Vec<UsageRow>, Vec<UsageRow>) = rows.into_iter().partition(|r| r.end_ms - r.start_ms >= MIN_SEGMENT_MS);
    report.not_written += short.len() as u64;
    if has_table(old, "ScreenTimeSession")? {
        let u = intervals(old, "SELECT StartTime, StartTime + COALESCE(DurationSeconds, 0) * 10000000 FROM ScreenTimeSession")?;
        for r in long {
            let s = wall_ticks(r.start_ms, r.off_min);
            let secs = (r.end_ms - r.start_ms).div_euclid(1000);
            if u.hits(s, s + secs * 10_000_000) {
                report.skipped_overlap += 1;
                continue;
            }
            out.push(Out::Seg { date: day_text(wall_day(&r)), s, secs });
        }
    } else {
        report.not_written += long.len() as u64;
    }

    // WebsiteUsageSession
    let rows = own(&input.web, &mut report);
    if has_table(old, "WebsiteUsageSession")? {
        let u = intervals(old, "SELECT StartTime, EndTime FROM WebsiteUsageSession")?;
        for r in rows {
            let (s, e) = (wall_ticks(r.start_ms, r.off_min), wall_ticks(r.end_ms, r.off_min));
            if u.hits(s, e) {
                report.skipped_overlap += 1;
                continue;
            }
            out.push(Out::Web { browser: r.app_key.clone().unwrap_or_default(), host: r.site_host.clone().unwrap_or_default(), s, e });
        }
    } else {
        report.not_written += rows.len() as u64;
    }

    // SoundUsageSession
    let rows = own(&input.sound, &mut report);
    if has_table(old, "SoundUsageSession")? {
        let u = intervals(old, "SELECT StartTime, EndTime FROM SoundUsageSession")?;
        for r in rows {
            let (s, e) = (wall_ticks(r.start_ms, r.off_min), wall_ticks(r.end_ms, r.off_min));
            if u.hits(s, e) {
                report.skipped_overlap += 1;
                continue;
            }
            out.push(Out::Sound { s, e, row: r });
        }
    } else {
        report.not_written += rows.len() as u64;
    }

    // FocusSession
    let rows = own(&input.focus, &mut report);
    if has_table(old, "FocusSession")? {
        let u = intervals(old, "SELECT StartTime, EndTime FROM FocusSession WHERE EndTime IS NOT NULL AND EndTime > 0")?;
        for r in rows {
            let (s, e) = (wall_ticks(r.start_ms, r.off_min), wall_ticks(r.end_ms, r.off_min));
            if u.hits(s, e) {
                report.skipped_overlap += 1;
                continue;
            }
            let (date, seen) = (day_text(wall_day(&r)), utc_ticks(r.end_ms));
            out.push(Out::Focus { s, e, date, seen, row: r });
        }
    } else {
        report.not_written += rows.len() as u64;
    }

    // ScreenTimePeriod: a day that Pulse 3 tracked. The number is written when the old file has none, or a smaller one.
    let totals = &input.totals;
    let has_period = has_table(old, "ScreenTimePeriod")?;
    let all_segs = &input.seg;
    for t in totals.iter().filter(|t| t.dev == dev && t.screen_ms > t.imp_ms && t.day >= from) {
        let secs = t.screen_ms.div_euclid(1000);
        if !has_period {
            report.not_written += 1;
            continue;
        }
        let date = day_text(t.day);
        let have: Option<i64> = old
            .query_row("SELECT AccumulatedActiveSeconds FROM ScreenTimePeriod WHERE SessionDate = ?1 ORDER BY Id LIMIT 1", [&date], |r| r.get::<_, Option<i64>>(0))
            .optional()
            .map_err(sql("read the old day rows"))?
            .map(|v| v.unwrap_or(0));
        if have.is_some_and(|h| h >= secs) {
            report.skipped_overlap += 1;
            continue;
        }
        let day_segs: Vec<&UsageRow> = all_segs.iter().filter(|s| s.id.dev == dev && s.day == t.day && s.flags & flags::OPEN == 0).collect();
        let first = day_segs.first().map_or_else(|| format!("{date}T00:00:00.0000000+00:00"), |s| iso_with_offset(s.start_ms, s.off_min));
        let last = day_segs.last().map_or_else(|| first.clone(), |s| iso_with_offset(s.end_ms, s.off_min));
        out.push(Out::Period { date, secs, first, last });
    }
    Ok(Plan { out, report })
}

fn open_failed(file: &Path, e: rusqlite::Error) -> StoreError {
    if is_busy(&e) {
        StoreError::Pulse2Running { path: file.to_path_buf() }
    } else {
        StoreError::sql("open the old data file", e)
    }
}

fn undo_name(dir: &Path) -> String {
    let mut name = UNDO_COPY_NAME.to_string();
    let mut n = 1;
    // `symlink_metadata` does not follow a link: a dangling link counts as a name that is taken.
    while dir.join(&name).symlink_metadata().is_ok() {
        n += 1;
        name = format!("{UNDO_COPY_NAME}-{n}");
    }
    name
}

/// Step 2: a copy through SQLite's backup call. The copy is a complete file that opens by itself.
fn copy_file(src: &Connection, to: &Path) -> Result<()> {
    // `create_new` never opens an existing entry and never follows a link at the end of the path, so the copy cannot land
    // on a target that a link names. SQLite opens an empty file as a new database.
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(|e| StoreError::io(format!("cannot make the undo copy {}", to.display()), e))?;
    let mut dst = Connection::open(to).map_err(sql("make the undo copy"))?;
    {
        let b = rusqlite::backup::Backup::new(src, &mut dst).map_err(sql("make the undo copy"))?;
        b.run_to_completion(256, Duration::from_millis(5), None).map_err(sql("make the undo copy"))?;
    }
    // The copy has the format number of the old file (`PRAGMA user_version` is part of the copied header).
    dst.close().map_err(|(_, e)| StoreError::sql("close the undo copy", e))?;
    let _ = fs::metadata(to).map_err(|e| StoreError::io(format!("cannot read the undo copy {}", to.display()), e))?;
    Ok(())
}

fn write_row(tx: &Connection, o: &Out) -> Result<()> {
    let e = sql("write a row into the old file");
    match o {
        Out::App { name, path, s, e: end } => {
            tx.execute(
                "INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES (?1, ?2, NULL, ?3, ?4)",
                params![name, path, s, end],
            )
            .map_err(e)?;
        }
        Out::Seg { date, s, secs } => {
            tx.execute("INSERT INTO ScreenTimeSession(SessionDate, StartTime, DurationSeconds) VALUES (?1, ?2, ?3)", params![date, s, secs]).map_err(e)?;
        }
        Out::Web { browser, host, s, e: end } => {
            tx.execute(
                "INSERT INTO WebsiteUsageSession(BrowserProcessName, Hostname, StartTime, EndTime) VALUES (?1, ?2, ?3, ?4)",
                params![browser, host, s, end],
            )
            .map_err(e)?;
        }
        Out::Sound { s, e: end, row } => {
            let st = row.sound.expect("a sound row has its numbers");
            tx.execute(
                "INSERT INTO SoundUsageSession(StartTime, EndTime, AvgVolume, EstimatedMaxSPL, DeviceName, DeviceType, WasHarmful, HarmfulDuration, ActualListeningDuration) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    s,
                    end,
                    st.avg_vol,
                    st.max_spl,
                    row.audio_name.clone().unwrap_or_default(),
                    device_type_text(row.audio_type),
                    st.was_harmful as i64,
                    st.harm_ms * TICKS_PER_MS,
                    st.listen_ms * TICKS_PER_MS
                ],
            )
            .map_err(e)?;
        }
        Out::Focus { s, e: end, date, seen, row } => {
            let f = row.focus.expect("a focus row has its numbers");
            tx.execute(
                "INSERT INTO FocusSession(StartTime, EndTime, PlannedDurationMinutes, EnforcementLevel, Completed, DistractionWarnings, DistractionOverrides, SessionDate, LastSeenUtc) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![s, end, f.planned_min, f.level, f.completed as i64, f.warnings, f.overrides, date, seen],
            )
            .map_err(e)?;
        }
        Out::Period { date, secs, first, last } => {
            let id: Option<i64> = tx
                .query_row("SELECT Id FROM ScreenTimePeriod WHERE SessionDate = ?1 ORDER BY Id LIMIT 1", [date], |r| r.get(0))
                .optional()
                .map_err(sql("read the old day rows"))?;
            match id {
                Some(id) => {
                    tx.execute("UPDATE ScreenTimePeriod SET AccumulatedActiveSeconds = ?1 WHERE Id = ?2", params![secs, id]).map_err(e)?;
                }
                None => {
                    tx.execute(
                        "INSERT INTO ScreenTimePeriod(SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES (?1, ?2, ?3, ?4)",
                        params![date, first, last, secs],
                    )
                    .map_err(e)?;
                }
            }
        }
    }
    Ok(())
}

/// True when something holds the old file (Pulse 2.x has it open). The check takes the lock and gives it back; it
/// changes no byte of the file. A folder with no old file is not locked.
pub fn old_file_is_locked(dir: &Path) -> bool {
    let file = dir.join(OLD_DB_NAME);
    if !file.is_file() {
        return false;
    }
    let Ok(c) = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_WRITE) else { return true };
    if c.busy_timeout(Duration::ZERO).is_err() {
        return true;
    }
    c.execute_batch("BEGIN EXCLUSIVE; ROLLBACK;").is_err()
}

/// What `delete_old_folders` did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OldFoldersDeleted {
    pub folders: u32,
    pub files: u64,
}

fn count_files(dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    rd.flatten().map(|e| if e.path().is_dir() { count_files(&e.path()) } else { 1 }).sum()
}

/// "Also delete my Pulse 2 data" (data-format 5.5, door `data.delete_pulse_2`): remove the old folders. Only a person
/// starts it. A folder that holds Pulse 3's own data file, or that is or holds the data folder of Pulse 3, is never removed
/// (`Err`: that is a wrong setup, and nothing is removed). The caller has checked that Pulse 2.x does not run.
pub fn delete_old_folders(folders: &[PathBuf], pulse3_data_dir: &Path) -> Result<OldFoldersDeleted> {
    let own = fs::canonicalize(pulse3_data_dir).unwrap_or_else(|_| pulse3_data_dir.to_path_buf());
    for f in folders {
        let c = fs::canonicalize(f).unwrap_or_else(|_| f.clone());
        if f.join(crate::store::DB_NAME).exists() || own.starts_with(&c) {
            return Err(StoreError::BadArgument(format!("{} holds the data of Pulse 3; it is not a Pulse 2 folder and is not removed", f.display())));
        }
    }
    let mut done = OldFoldersDeleted::default();
    for f in folders.iter().filter(|f| f.is_dir()) {
        let n = count_files(f);
        fs::remove_dir_all(f).map_err(|e| StoreError::io(format!("cannot remove the old folder {}", f.display()), e))?;
        done.folders += 1;
        done.files += n;
    }
    Ok(done)
}
