//! Reading the old 2.x folder (data-format 6.2). The old folder is never changed: the main file is opened read-only,
//! and when a `-wal` file, a non-empty `-journal` file or a WAL-mode header is there, the files are first copied into
//! a scratch folder and the copy is read. The tables are copied through SQLite's backup call into memory.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags};

use crate::error::{Result, StoreError};

pub const OLD_DB_NAME: &str = "digital_wellbeing.db";
/// Above this size the in-memory copy is a plain file in the scratch folder (data-format 6.2 step 6). The import reads
/// the copy in chunks over many steps, so a big copy must not sit in the memory of the service (bar: 256 MB for the
/// whole process at 1,000,000 rows).
const MEMORY_LIMIT: u64 = 16 * 1024 * 1024;

pub(crate) fn import_error(label: &str, why: impl Into<String>) -> StoreError {
    StoreError::Import { label: label.to_string(), why: why.into() }
}

/// An import error from a file call. A full disk keeps its own kind (`StoreError::is_disk_full`), so the import does not take
/// "no space for the private copy" for "the old file cannot be read" and start with an empty history.
fn io_fault(label: &str, what: String, e: std::io::Error) -> StoreError {
    if crate::error::io_disk_full(&e) {
        StoreError::Io { what: format!("{what} (old data of {label})"), source: e }
    } else {
        import_error(label, format!("{what}: {e}"))
    }
}

/// The same for a SQLite call.
/// `scratch` is the folder that the copy lives in (None: the copy is in memory, so a full disk cannot be the cause of a failed
/// read): a failed write or sync there with the volume nearly out of space is a full disk too.
fn sql_fault(label: &str, scratch: Option<&Path>, what: String, e: rusqlite::Error) -> StoreError {
    let low_io = crate::error::sql_io_failure(&e) && scratch.is_some_and(crate::space::is_low_on_space);
    if crate::error::sql_disk_full(&e) {
        StoreError::Sql { what: format!("{what} (old data of {label})"), source: e }
    } else if low_io {
        // SQLite did not say why, the volume has almost no space left: say it as a full disk.
        let source = std::io::Error::new(std::io::ErrorKind::StorageFull, format!("{e}; the disk is nearly full"));
        StoreError::Io { what: format!("{what} (old data of {label})"), source }
    } else {
        import_error(label, format!("{what}: {e}"))
    }
}

/// An old data file, copied into a private database that nothing else touches.
pub(crate) struct OldDb {
    pub conn: Connection,
    /// `PRAGMA user_version` of the old file (0 or 1).
    pub user_version: i64,
    /// The modification time of the old main file, UTC ms (the `changed_ms` of the goal keys).
    pub db_mtime_ms: i64,
    /// The scratch files of this open, to remove at the end.
    scratch: Vec<PathBuf>,
}

impl OldDb {
    /// Remove the private copies (the old folder is not touched). A failure is returned to the caller to log; it never
    /// stops an import.
    pub fn cleanup(self) -> Vec<String> {
        let mut notes = Vec::new();
        let OldDb { conn, scratch, .. } = self;
        drop(conn);
        for p in scratch {
            if let Err(e) = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) } {
                notes.push(format!("could not remove the scratch file {}: {e}", p.display()));
            }
        }
        notes
    }
}

pub(crate) fn mtime_ms(path: &Path) -> Option<i64> {
    let m = fs::metadata(path).ok()?.modified().ok()?;
    let d = m.duration_since(UNIX_EPOCH).ok()?;
    Some(d.as_millis() as i64)
}

fn nonempty(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false)
}

/// The header says the file is in WAL mode: bytes 18 and 19 are 2 (SQLite file format, fileformat2.html).
fn header_says_wal(path: &Path) -> bool {
    let mut head = [0u8; 100];
    match fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)) {
        Ok(()) => head[18] == 2 || head[19] == 2,
        Err(_) => false,
    }
}

fn page_size_of(path: &Path) -> Option<u32> {
    let mut head = [0u8; 18];
    fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).ok()?;
    let v = u16::from_be_bytes([head[16], head[17]]) as u32;
    Some(if v == 1 { 65_536 } else { v })
}

/// Open the old database of a folder. `None`: there is no `digital_wellbeing.db`; that is not an error.
/// `scratch` is a folder of Pulse 3's own data folder (`import-tmp`); `tag` makes the names of this open unique.
pub(crate) fn open_old(label: &str, dir: &Path, scratch: &Path, tag: &str) -> Result<Option<OldDb>> {
    let main = dir.join(OLD_DB_NAME);
    if !main.is_file() {
        return Ok(None);
    }
    let wal = dir.join(format!("{OLD_DB_NAME}-wal"));
    let shm = dir.join(format!("{OLD_DB_NAME}-shm"));
    let journal = dir.join(format!("{OLD_DB_NAME}-journal"));
    let db_mtime_ms = mtime_ms(&main).unwrap_or(0);
    let size = fs::metadata(&main).map(|m| m.len()).unwrap_or(0);
    let mut scratch_files: Vec<PathBuf> = Vec::new();

    let need_copy = wal.exists() || nonempty(&journal) || header_says_wal(&main);
    let source_path = if need_copy {
        let sub = scratch.join(format!("src-{tag}"));
        fs::create_dir_all(&sub)
            .map_err(|e| io_fault(label, format!("cannot make the scratch folder {}", sub.display()), e))?;
        scratch_files.push(sub.clone());
        for (from, name) in [
            (&main, OLD_DB_NAME.to_string()),
            (&wal, format!("{OLD_DB_NAME}-wal")),
            (&shm, format!("{OLD_DB_NAME}-shm")),
            (&journal, format!("{OLD_DB_NAME}-journal")),
        ] {
            if from.is_file() {
                fs::copy(from, sub.join(&name))
                    .map_err(|e| io_fault(label, format!("cannot copy {} for reading", from.display()), e))?;
            }
        }
        sub.join(OLD_DB_NAME)
    } else {
        main.clone()
    };

    let flags = if need_copy {
        // The copy is opened for writing so that SQLite can repair a hot journal or read a WAL (6.2 step 3).
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX
    } else {
        // Read only: no write, no create, no key (6.2 step 2).
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
    };
    // The scratch folder is in play when the old file is copied (the copy is opened for writing, and its `-shm` file grows there),
    // and when the new copy lives on disk.
    let copy_scratch = (need_copy || size > MEMORY_LIMIT).then_some(scratch);
    let src = Connection::open_with_flags(&source_path, flags)
        .map_err(|e| sql_fault(label, need_copy.then_some(scratch), format!("cannot open the old data file {}", main.display()), e))?;
    // A file that is not a database fails on the first read.
    src.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).map_err(|e| {
        let low_io = need_copy && crate::error::sql_io_failure(&e) && crate::space::is_low_on_space(scratch);
        if crate::error::sql_disk_full(&e) || low_io {
            return sql_fault(label, need_copy.then_some(scratch), format!("the old data file {} cannot be read", main.display()), e);
        }
        import_error(label, format!("the old data file {} cannot be read ({e}); it was not changed", main.display()))
    })?;
    let page_size = src
        .pragma_query_value(None, "page_size", |r| r.get::<_, i64>(0))
        .ok()
        .or_else(|| page_size_of(&source_path).map(i64::from))
        .unwrap_or(4096);

    let mut dst = if size > MEMORY_LIMIT {
        let p = scratch.join(format!("copy-{tag}.db"));
        fs::create_dir_all(scratch).map_err(|e| io_fault(label, format!("cannot make {}", scratch.display()), e))?;
        scratch_files.push(p.clone());
        Connection::open(&p).map_err(|e| sql_fault(label, Some(scratch), "cannot make the scratch copy".to_string(), e))?
    } else {
        Connection::open_in_memory().map_err(|e| import_error(label, format!("cannot make the memory copy: {e}")))?
    };
    dst.pragma_update(None, "page_size", page_size)
        .map_err(|e| import_error(label, format!("cannot set the page size of the copy: {e}")))?;
    {
        let backup = rusqlite::backup::Backup::new(&src, &mut dst)
            .map_err(|e| import_error(label, format!("cannot start the copy of the old data file: {e}")))?;
        backup
            .run_to_completion(1024, Duration::from_millis(0), None)
            .map_err(|e| sql_fault(label, copy_scratch, "the copy of the old data file failed".to_string(), e))?;
    }
    drop(src);
    let user_version: i64 = dst
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|e| import_error(label, format!("cannot read the format number of the old file: {e}")))?;
    if user_version > 1 {
        let _ = OldDb { conn: dst, user_version, db_mtime_ms, scratch: scratch_files }.cleanup();
        return Err(import_error(
            label,
            format!("the old data file has format number {user_version}, which is from a newer Pulse; nothing was changed"),
        ));
    }
    Ok(Some(OldDb { conn: dst, user_version, db_mtime_ms, scratch: scratch_files }))
}

/// The wanted columns of an old table, found once, so that the rows can be read in chunks. A column that the file lacks
/// reads as NULL.
pub(crate) struct TableReader {
    label: String,
    table: String,
    select: String,
    n: usize,
}

/// `None`: the table does not exist (it counts as empty).
pub(crate) fn table_reader(label: &str, db: &Connection, table: &str, cols: &[&str]) -> Result<Option<TableReader>> {
    let e = |what: &str, err: rusqlite::Error| import_error(label, format!("{what} of the old table {table}: {err}"));
    let mut have: Vec<String> = Vec::new();
    {
        let mut st = db.prepare(&format!("PRAGMA table_info(\"{table}\")")).map_err(|x| e("cannot read the columns", x))?;
        let names = st.query_map([], |r| r.get::<_, String>(1)).map_err(|x| e("cannot read the columns", x))?;
        for n in names {
            have.push(n.map_err(|x| e("cannot read the columns", x))?);
        }
    }
    if have.is_empty() {
        return Ok(None);
    }
    let select: Vec<String> = cols
        .iter()
        .map(|c| match have.iter().find(|h| h.eq_ignore_ascii_case(c)) {
            Some(h) => format!("\"{h}\""),
            None => "NULL".to_string(),
        })
        .collect();
    Ok(Some(TableReader { label: label.to_string(), table: table.to_string(), select: select.join(", "), n: cols.len() }))
}

impl TableReader {
    fn err(&self, what: &str, err: rusqlite::Error) -> StoreError {
        import_error(&self.label, format!("{what} of the old table {}: {err}", self.table))
    }

    /// The rows after `after_rowid` in `rowid` order, at most `limit`, each as `(rowid, values)`.
    pub fn next(&self, db: &Connection, after_rowid: i64, limit: usize) -> Result<Vec<(i64, Vec<Value>)>> {
        let sql = format!("SELECT {}, rowid FROM \"{}\" WHERE rowid > ?1 ORDER BY rowid LIMIT ?2", self.select, self.table);
        let mut st = db.prepare(&sql).map_err(|x| self.err("cannot read the rows", x))?;
        let n = self.n;
        let rows = st
            .query_map(rusqlite::params![after_rowid, limit as i64], |r| {
                let rowid: i64 = r.get(n)?;
                Ok((rowid, (0..n).map(|i| r.get::<_, Value>(i)).collect::<rusqlite::Result<Vec<Value>>>()?))
            })
            .map_err(|x| self.err("cannot read the rows", x))?;
        let mut out = Vec::with_capacity(limit.min(4096));
        for r in rows {
            out.push(r.map_err(|x| self.err("cannot read a row", x))?);
        }
        Ok(out)
    }

    /// One row by its `rowid` (a row that was read before and is needed again, for the rows kept aside).
    pub fn row(&self, db: &Connection, rowid: i64) -> Result<Vec<Value>> {
        let sql = format!("SELECT {} FROM \"{}\" WHERE rowid = ?1", self.select, self.table);
        let n = self.n;
        db.prepare(&sql)
            .and_then(|mut st| st.query_row([rowid], |r| (0..n).map(|i| r.get::<_, Value>(i)).collect::<rusqlite::Result<Vec<Value>>>()))
            .map_err(|x| self.err("cannot read the row again", x))
    }

    /// How many rows the table holds.
    pub fn count(&self, db: &Connection) -> i64 {
        db.query_row(&format!("SELECT count(*) FROM \"{}\"", self.table), [], |r| r.get(0)).unwrap_or(0)
    }
}

/// All rows of an old table, with the wanted columns in order. `None`: the table does not exist (it counts as empty).
/// Rows come in `Id` order. For the small tables; the big usage tables are read in chunks with `TableReader`.
pub(crate) fn read_table(label: &str, db: &Connection, table: &str, cols: &[&str]) -> Result<Option<Vec<Vec<Value>>>> {
    let Some(r) = table_reader(label, db, table, cols)? else { return Ok(None) };
    let mut out = Vec::new();
    let mut after = i64::MIN;
    loop {
        let chunk = r.next(db, after, 5000)?;
        let n = chunk.len();
        if let Some((rowid, _)) = chunk.last() {
            after = *rowid;
        }
        out.extend(chunk.into_iter().map(|(_, v)| v));
        if n < 5000 {
            return Ok(Some(out));
        }
    }
}

/// The number of rows of an old table (0 when the table does not exist).
pub(crate) fn count_rows(label: &str, db: &Connection, table: &str) -> Result<i64> {
    let exists: i64 = db
        .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1", [table], |r| r.get(0))
        .map_err(|x| import_error(label, format!("cannot look for the old table {table}: {x}")))?;
    if exists == 0 {
        return Ok(0);
    }
    db.query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |r| r.get(0))
        .map_err(|x| import_error(label, format!("cannot count the rows of the old table {table}: {x}")))
}
