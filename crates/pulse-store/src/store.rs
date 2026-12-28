//! Open, create and close the data file (data-format 1.3, 2.5, 2.6, 4.3). `Store` is the one writer;
//! `Reader` is a read-only connection (the door may hold up to four).

use std::fs;
use std::io::Read;
use std::ops::Deref;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior};

use crate::error::{Result, StoreError, sql};
use crate::keyfile::{self, KEY_BAK_NAME, KEY_NAME, Key, KeyFileProblem};
use crate::location;
use crate::lock::WriterLock;
use crate::safety;
use crate::types::RecoveredRow;
use crate::write::Tx;

pub const DB_NAME: &str = "pulse3.db";
/// The format number of this file layout: `PRAGMA user_version`.
pub const FORMAT_VERSION: i64 = 2;
const SCHEMA: &str = include_str!("schema.sql");
const PLAIN_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// What the caller tells the store at open. The store has no clock of its own.
#[derive(Debug, Clone)]
pub struct OpenParams {
    /// The time now, UTC ms (written as `created_ms` in a new file).
    pub now_ms: i64,
    /// 1 Windows, 2 macOS, 3 Linux (the `device.os` of a new file).
    pub os: i64,
    /// The Pulse version, written to `meta.app_version`.
    pub app_version: String,
    /// A fixed key for tests. With it no key file is read, made or repaired. A release build never sets it.
    pub fixed_key: Option<Key>,
}

impl OpenParams {
    pub fn new(now_ms: i64, os: i64, app_version: &str) -> OpenParams {
        OpenParams { now_ms, os, app_version: app_version.to_string(), fixed_key: None }
    }
    #[doc(hidden)]
    pub fn with_fixed_key(mut self, key: Key) -> OpenParams {
        self.fixed_key = Some(key);
        self
    }
}

/// What the open did. The service tells the person about the unusual parts.
#[derive(Debug, Clone, Default)]
pub struct OpenReport {
    /// The data file was made now.
    pub created: bool,
    /// The last run did not stop cleanly (`meta.running` was 1).
    pub unclean_stop: bool,
    /// Open rows that the crash repair closed at their last-seen time.
    pub recovered_rows: Vec<RecoveredRow>,
    /// Key files that were missing or wrong and were written again from the good copy.
    pub restored_key_files: Vec<String>,
    /// The data file was damaged; the name of the safety copy that was put in its place.
    pub restored_from_safety_copy: Option<String>,
    /// What the network-path check could not do (the folder was allowed).
    pub location_note: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SeqState {
    /// The next counter value to hand out.
    pub next: i64,
    /// The last value that `meta.seq_next` already covers (values up to here are safe to use).
    pub reserved_to: i64,
}

/// A read-only view of the file. All the read functions live here; `Store` derefs to it.
pub struct Reader {
    pub(crate) conn: Connection,
    pub(crate) dev: i64,
}

/// The one writer of a data folder.
pub struct Store {
    pub(crate) reader: Reader,
    pub(crate) dir: PathBuf,
    pub(crate) key: Key,
    pub(crate) seq: SeqState,
    pub(crate) report: OpenReport,
    _lock: Option<WriterLock>,
    /// A batch that stays open between calls (the import of one old folder): the counter as it was at the start.
    batch: Option<SeqState>,
}

impl Deref for Store {
    type Target = Reader;
    fn deref(&self) -> &Reader {
        &self.reader
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Connections

pub(crate) fn is_not_a_database(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::NotADatabase)
}

/// Steps 1 and 2 of data-format 2.5: cipher, key, and a read that proves the key fits. A wrong key or a plain
/// file fails here with "file is not a database". The 64-digit key text is overwritten after the call.
pub(crate) fn apply_key(conn: &Connection, key: &Key) -> rusqlite::Result<()> {
    conn.pragma_update(None, "cipher", "sqlcipher")?;
    let mut text: Vec<u8> = Vec::with_capacity(67);
    text.extend_from_slice(b"x'");
    for b in key {
        text.push(b"0123456789abcdef"[(b >> 4) as usize]);
        text.push(b"0123456789abcdef"[(b & 15) as usize]);
    }
    text.push(b'\'');
    let r = conn.pragma_update(None, "key", std::str::from_utf8(&text).unwrap_or(""));
    text.fill(0);
    r?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))?;
    Ok(())
}

pub(crate) fn open_keyed(path: &Path, key: &Key, flags: OpenFlags) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(path, flags)?;
    apply_key(&conn, key)?;
    Ok(conn)
}

/// Step 4 of data-format 2.5, for every connection.
fn apply_pragmas(conn: &Connection) -> Result<()> {
    let e = sql("set a connection setting");
    conn.pragma_update(None, "synchronous", "NORMAL").map_err(&e)?;
    conn.pragma_update(None, "temp_store", "MEMORY").map_err(&e)?;
    conn.pragma_update(None, "foreign_keys", "ON").map_err(&e)?;
    conn.pragma_update(None, "busy_timeout", 5000).map_err(&e)?;
    conn.pragma_update(None, "journal_size_limit", 4_194_304).map_err(&e)?;
    conn.pragma_update(None, "wal_autocheckpoint", 1000).map_err(&e)?;
    Ok(())
}

fn check_library(conn: &Connection) -> Result<()> {
    let v: String = conn
        .query_row("SELECT sqlite3mc_version()", [], |r| r.get(0))
        .map_err(|e| StoreError::WrongLibrary(format!("sqlite3mc_version() failed: {e}")))?;
    if v.starts_with("SQLite3 Multiple Ciphers") { Ok(()) } else { Err(StoreError::WrongLibrary(v)) }
}

fn set_wal(conn: &Connection) -> Result<()> {
    let mode: String =
        conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0)).map_err(sql("switch to WAL mode"))?;
    if mode.eq_ignore_ascii_case("wal") {
        Ok(())
    } else {
        Err(StoreError::BadArgument(format!("journal_mode answered '{mode}', not 'wal'")))
    }
}

/// `PRAGMA quick_check`: Ok or the first complaint.
pub(crate) fn quick_check(conn: &Connection) -> std::result::Result<(), String> {
    let mut st = conn.prepare("PRAGMA quick_check").map_err(|e| e.to_string())?;
    let first: Option<String> = st.query_row([], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
    match first.as_deref() {
        Some("ok") => Ok(()),
        Some(other) => Err(other.to_string()),
        None => Err("quick_check gave no answer".to_string()),
    }
}

pub(crate) struct Probe {
    pub user_version: i64,
    pub schema_empty: bool,
}

pub(crate) enum ProbeError {
    /// The key does not decrypt the file (also a plain or damaged file).
    KeyDoesNotFit,
    Other(StoreError),
}

/// Read the format number of a file with a key. It uses a read-only connection, so a refused file is never
/// changed (not even by the checkpoint that a read-write connection does when it closes).
pub(crate) fn probe(path: &Path, key: &Key) -> std::result::Result<Probe, ProbeError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = match open_keyed(path, key, flags) {
        Ok(c) => c,
        Err(e) if is_not_a_database(&e) => return Err(ProbeError::KeyDoesNotFit),
        Err(e) => return Err(ProbeError::Other(StoreError::sql(format!("cannot open {}", path.display()), e))),
    };
    let user_version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|e| ProbeError::Other(StoreError::sql("read the format number", e)))?;
    let n: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
        .map_err(|e| ProbeError::Other(StoreError::sql("read the schema", e)))?;
    Ok(Probe { user_version, schema_empty: n == 0 })
}

/// Why no key opened this file: a plain SQLite file, not a database, or a key that does not fit.
pub(crate) fn explain_bad_file(path: &Path) -> StoreError {
    let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut head = [0u8; 16];
    let plain = fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == PLAIN_HEADER;
    if plain {
        return StoreError::NotADatabase {
            path: path.to_path_buf(),
            why: "it is a plain SQLite file with no encryption".to_string(),
        };
    }
    if len < 4096 || len % 4096 != 0 {
        return StoreError::NotADatabase {
            path: path.to_path_buf(),
            why: format!("its size ({len} bytes) is not a whole number of 4096 byte pages"),
        };
    }
    StoreError::WrongKey { path: path.to_path_buf() }
}

// ---------------------------------------------------------------------------------------------------------------
// Keys

pub(crate) struct KeyCandidates {
    /// The key files that hold a good key, `pulse.key` first.
    pub(crate) good: Vec<(&'static str, Key)>,
    /// One sentence per key file that is missing or damaged.
    pub(crate) problems: Vec<String>,
    any_damaged: bool,
}

pub(crate) fn read_candidates(dir: &Path) -> Result<KeyCandidates> {
    let mut c = KeyCandidates { good: Vec::new(), problems: Vec::new(), any_damaged: false };
    for name in [KEY_NAME, KEY_BAK_NAME] {
        match keyfile::read_key_file(&dir.join(name)) {
            Ok(k) => c.good.push((name, k)),
            Err(KeyFileProblem::Missing) => c.problems.push(format!("{name} is missing")),
            Err(KeyFileProblem::Bad(why)) => {
                c.any_damaged = true;
                c.problems.push(format!("{name} is damaged ({why})"));
            }
            Err(KeyFileProblem::Io(e)) => return Err(StoreError::io(format!("cannot read the key file {name}"), e)),
        }
    }
    Ok(c)
}

/// Write again the key files that are missing, damaged or different from the key that opened the file.
fn repair_key_files(dir: &Path, key: &Key, c: &KeyCandidates) -> Result<Vec<String>> {
    let mut restored = Vec::new();
    for name in [KEY_NAME, KEY_BAK_NAME] {
        let ok = c.good.iter().any(|(n, k)| *n == name && k == key);
        if !ok {
            keyfile::write_key_file(dir, name, key)
                .map_err(|e| StoreError::io(format!("cannot write the key file {name}"), e))?;
            restored.push(name.to_string());
        }
    }
    Ok(restored)
}

// ---------------------------------------------------------------------------------------------------------------
// Open

impl Store {
    /// Open the data folder for writing, or make it. Refuses, without changing anything: a file with a higher
    /// `user_version`, a file that is not a database, a wrong key, a missing key file when the data file exists,
    /// a network path, and a folder that another writer holds.
    pub fn open(dir: &Path, p: &OpenParams) -> Result<Store> {
        Self::open_impl(dir, p, false)
    }

    /// Like `open`, and when the data file is damaged: put the newest good safety copy in its place (the damaged
    /// file is kept under another name) and open that. `open_report.restored_from_safety_copy` says so.
    pub fn open_or_recover(dir: &Path, p: &OpenParams) -> Result<Store> {
        Self::open_impl(dir, p, true)
    }

    fn open_impl(dir: &Path, p: &OpenParams, recover: bool) -> Result<Store> {
        let location_note = location::require_local(dir)?;
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(dir).map_err(|e| StoreError::io(format!("cannot make the data folder {}", dir.display()), e))?;
        let lock = WriterLock::acquire(dir)?;

        let mut restored_from = None;
        let mut store =
            match Self::open_locked(dir, p) {
                Err(
                    e @ (StoreError::Damaged { .. } | StoreError::WrongKey { .. } | StoreError::NotADatabase { .. }),
                ) if recover => match safety::restore_main_from_copy(dir, p)? {
                    Some(name) => {
                        restored_from = Some(name);
                        Self::open_locked(dir, p)?
                    }
                    None => return Err(e),
                },
                other => other?,
            };
        store.report.location_note = location_note;
        store.report.restored_from_safety_copy = restored_from;
        store._lock = Some(lock);
        Ok(store)
    }

    /// The open steps, with the lock already held by the caller.
    fn open_locked(dir: &Path, p: &OpenParams) -> Result<Store> {
        let db_path = dir.join(DB_NAME);
        let existed = fs::metadata(&db_path).map(|m| m.len() > 0).unwrap_or(false);
        let mut report = OpenReport::default();

        // 1. The key.
        let cands = if p.fixed_key.is_some() {
            KeyCandidates { good: Vec::new(), problems: Vec::new(), any_damaged: false }
        } else {
            read_candidates(dir)?
        };
        let mut key: Option<Key> = p.fixed_key;
        let mut probed: Option<Probe> = None;
        if existed {
            let list: Vec<Key> = match p.fixed_key {
                Some(k) => vec![k],
                None => cands.good.iter().map(|(_, k)| *k).collect(),
            };
            if list.is_empty() {
                return Err(StoreError::MissingKey { folder: dir.to_path_buf(), files: cands.problems.clone() });
            }
            for k in list {
                match probe(&db_path, &k) {
                    Ok(pr) => {
                        key = Some(k);
                        probed = Some(pr);
                        break;
                    }
                    Err(ProbeError::KeyDoesNotFit) => continue,
                    Err(ProbeError::Other(e)) => return Err(e),
                }
            }
            if probed.is_none() {
                return Err(explain_bad_file(&db_path));
            }
        } else if key.is_none() {
            // No data file yet: use a key file that is there, or make the key (data-format 2.6).
            if let Some((_, k)) = cands.good.first() {
                key = Some(*k);
            } else if cands.any_damaged {
                let bad = cands.problems.iter().find(|s| s.contains("damaged")).cloned().unwrap_or_default();
                return Err(StoreError::BadKeyFile {
                    file: bad.clone(),
                    reason: "a key file is damaged and there is no data file to try it on".to_string(),
                });
            } else {
                key = Some(keyfile::create_key_files(dir).map_err(|e| StoreError::io("cannot make the key files", e))?);
            }
        }
        let key = key.expect("a key was chosen above");

        // 2. The format number.
        let is_new = match &probed {
            None => true,
            Some(pr) => match pr.user_version {
                v if v > FORMAT_VERSION => return Err(StoreError::NewerFormat { found: v, supported: FORMAT_VERSION }),
                v if v == FORMAT_VERSION => false,
                0 if pr.schema_empty => true,
                v => return Err(StoreError::NotPulse3 { user_version: v }),
            },
        };

        // 3. Connect (read-write) and set up.
        let conn = if is_new {
            report.created = true;
            Self::create_file(&db_path, &key, p)?
        } else {
            let c = open_keyed(&db_path, &key, OpenFlags::default())
                .map_err(|e| StoreError::sql(format!("cannot open {}", db_path.display()), e))?;
            check_library(&c)?;
            set_wal(&c)?;
            apply_pragmas(&c)?;
            c
        };
        if p.fixed_key.is_none() {
            report.restored_key_files = repair_key_files(dir, &key, &cands)?;
        }
        let dev: i64 = conn
            .query_row("SELECT dev FROM device WHERE flags & 1 = 1", [], |r| r.get(0))
            .map_err(sql("find this PC in the device table"))?;
        let mark = meta_int(&conn, "seq_next")?.unwrap_or(1);
        let running = meta_int(&conn, "running")?.unwrap_or(0) == 1;
        let mut store = Store {
            reader: Reader { conn, dev },
            dir: dir.to_path_buf(),
            key,
            seq: SeqState { next: mark, reserved_to: mark - 1 },
            report,
            _lock: None,
            batch: None,
        };
        if cfg!(debug_assertions) {
            store.install_closed_row_guard()?;
        }

        // 4. After an unclean stop: check the file once (2.5), then close the open rows (4.3).
        if running {
            store.report.unclean_stop = true;
            quick_check(&store.reader.conn).map_err(|detail| StoreError::Damaged { path: db_path.clone(), detail })?;
        }
        let version = p.app_version.clone();
        let recovered = store.transaction(|t| {
            let r = t.recover_open_rows()?;
            t.set_meta_int("running", 0)?; // after the repair...
            t.set_meta_int("running", 1)?; //... and 1 for the new run (data-format 4.3 step 4)
            t.set_meta_text("app_version", &version)?;
            Ok(r)
        })?;
        store.report.recovered_rows = recovered;
        Ok(store)
    }

    fn create_file(db_path: &Path, key: &Key, p: &OpenParams) -> Result<Connection> {
        if !db_path.exists() {
            let mut o = fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            o.open(db_path).map_err(|e| StoreError::io(format!("cannot make {}", db_path.display()), e))?;
        }
        let mut conn = open_keyed(db_path, key, OpenFlags::default())
            .map_err(|e| StoreError::sql(format!("cannot make {}", db_path.display()), e))?;
        check_library(&conn)?;
        conn.pragma_update(None, "page_size", 4096).map_err(sql("set the page size"))?;
        set_wal(&conn)?;
        apply_pragmas(&conn)?;
        let dev_uuid = keyfile::new_uuid().map_err(|e| StoreError::io("cannot read the system's random source", e))?;
        let tx = conn.transaction().map_err(sql("start making the file"))?;
        tx.execute_batch(SCHEMA).map_err(sql("make the tables"))?;
        let e = sql("write the first rows");
        tx.execute(
            "INSERT INTO meta(key, value) VALUES ('created_ms', ?1), ('seq_next', 1), ('running', 0), ('last_copy_day', 0), ('last_copy_ms', 0), ('app_version', ?2)",
            rusqlite::params![p.now_ms, p.app_version],
        )
        .map_err(&e)?;
        tx.execute(
            "INSERT INTO device(dev, uuid, label, os, created_ms, flags) VALUES (1, ?1, NULL, ?2, ?3, 1)",
            rusqlite::params![dev_uuid.as_slice(), p.os, p.now_ms],
        )
        .map_err(&e)?;
        tx.execute_batch(&format!("PRAGMA user_version = {FORMAT_VERSION}")).map_err(sql("set the format number"))?;
        tx.commit().map_err(sql("finish making the file"))?;
        Ok(conn)
    }

    pub fn open_report(&self) -> &OpenReport {
        &self.report
    }

    /// The first start of this file ran to its end (the import of the old folders was done, or there was nothing to
    /// import). A file without this mark was made by a first start that did not finish (data-format 6.8).
    pub fn first_start_done(&self) -> Result<bool> {
        Ok(meta_int(&self.reader.conn, FIRST_START_DONE)?.unwrap_or(0) == 1)
    }

    /// Write the mark of `first_start_done`, in its own small transaction.
    pub fn mark_first_start_done(&mut self) -> Result<()> {
        self.transaction(|t| t.set_meta_int(FIRST_START_DONE, 1))
    }

    /// Does the file hold a usage row that Pulse 3 tracked itself (the flag `IMPORTED` is clear)? Rows of an import can be
    /// made again from the old folders; a tracked row cannot, so a file with one is never removed.
    pub fn has_own_tracked_rows(&self) -> Result<bool> {
        let imported = crate::types::flags::IMPORTED;
        for table in ["app_use", "screen_seg", "web_use", "sound_use", "focus_session"] {
            let found: bool = self
                .reader
                .conn
                .query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE flags & {imported} = 0)"), [], |r| r.get(0))
                .map_err(sql("look for tracked rows"))?;
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn data_dir(&self) -> &Path {
        &self.dir
    }
    pub fn db_path(&self) -> PathBuf {
        self.dir.join(DB_NAME)
    }

    /// A new read-only connection to the same file, with the same key.
    pub fn new_reader(&self) -> Result<Reader> {
        Reader::open_with_key(&self.dir, &self.key)
    }

    /// Run a batch of writes in one transaction. If the closure returns an error nothing is written.
    pub fn transaction<R>(&mut self, f: impl FnOnce(&mut Tx<'_>) -> Result<R>) -> Result<R> {
        let saved = self.seq;
        let dev = self.reader.dev;
        let tx = self
            .reader
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql("start a write batch"))?;
        let out = {
            let mut t = Tx::new(&tx, &mut self.seq, dev);
            f(&mut t)
        };
        match out {
            Ok(v) => match tx.commit() {
                Ok(()) => Ok(v),
                Err(e) => {
                    self.seq = saved;
                    Err(StoreError::sql("commit a write batch", e))
                }
            },
            Err(e) => {
                self.seq = saved; // the transaction rolls back when `tx` drops
                Err(e)
            }
        }
    }

    /// Open a write batch that stays open between calls (the import of one old folder: one transaction, many steps, so that
    /// the service can answer its door between the steps). While it is open, no other write batch can start; the file
    /// changes only when `commit_batch` runs, and `rollback_batch` (or a stop, or a crash) leaves nothing.
    pub(crate) fn begin_batch(&mut self) -> Result<()> {
        if self.batch.is_some() {
            return Err(StoreError::BadArgument("a write batch is open already".into()));
        }
        self.reader.conn.execute_batch("BEGIN IMMEDIATE").map_err(sql("start a long write batch"))?;
        self.batch = Some(self.seq);
        Ok(())
    }

    /// One step in the open batch (see `begin_batch`). An `Err` of the closure leaves the batch open: the caller calls
    /// `rollback_batch`.
    pub(crate) fn batch_step<R>(&mut self, f: impl FnOnce(&mut Tx<'_>) -> Result<R>) -> Result<R> {
        if self.batch.is_none() {
            return Err(StoreError::BadArgument("no write batch is open".into()));
        }
        let dev = self.reader.dev;
        let mut t = Tx::in_open_batch(&self.reader.conn, &mut self.seq, dev);
        f(&mut t)
    }

    pub(crate) fn commit_batch(&mut self) -> Result<()> {
        let saved = self.batch.take().ok_or_else(|| StoreError::BadArgument("no write batch is open".into()))?;
        match self.reader.conn.execute_batch("COMMIT") {
            Ok(()) => Ok(()),
            Err(e) => {
                self.seq = saved;
                let _ = self.reader.conn.execute_batch("ROLLBACK");
                Err(StoreError::sql("commit a long write batch", e))
            }
        }
    }

    /// Leave nothing of the open batch. Safe to call when no batch is open.
    pub(crate) fn rollback_batch(&mut self) {
        if let Some(saved) = self.batch.take() {
            self.seq = saved;
            let _ = self.reader.conn.execute_batch("ROLLBACK");
        }
    }

    /// A clean stop: write the counter, `running = 0`, checkpoint the WAL, close.
    pub fn close(mut self) -> Result<()> {
        self.rollback_batch(); // a stop in the middle of an import leaves nothing of the folder in work
        let next = self.seq.next;
        self.transaction(|t| {
            t.set_meta_int("seq_next", next)?;
            t.set_meta_int("running", 0)
        })?;
        self.reader
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(sql("checkpoint the WAL"))?;
        self.reader.conn.close().map_err(|(_, e)| StoreError::sql("close the data file", e))
    }

    /// Test builds only (on by default when `debug_assertions` is on): a temporary trigger on each usage table
    /// that raises an error on any UPDATE of a closed row (data-format 4.1). Temporary triggers live in the
    /// connection, not in the file, so the file is not changed.
    pub fn install_closed_row_guard(&self) -> Result<()> {
        for t in crate::types::UsageTable::ALL {
            let n = t.sql_name();
            self.reader
                .conn
                .execute_batch(&format!(
                    "CREATE TEMP TRIGGER IF NOT EXISTS guard_closed_{n} BEFORE UPDATE ON main.{n} \
                     WHEN OLD.flags & 1 = 0 BEGIN SELECT RAISE(ABORT, 'a closed row is never changed'); END;"
                ))
                .map_err(sql("install the closed row guard"))?;
        }
        Ok(())
    }
}

/// The meta key that says the first start (and its import) ended.
pub(crate) const FIRST_START_DONE: &str = "first_start_done";

pub(crate) fn meta_int(conn: &Connection, key: &str) -> Result<Option<i64>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get::<_, i64>(0))
        .optional()
        .map_err(sql("read the meta table"))
}

impl Reader {
    /// Open the data folder for reading only: no lock, no change to the folder. Refuses a higher format number.
    pub fn open(dir: &Path) -> Result<Reader> {
        let cands = read_candidates(dir)?;
        let db_path = dir.join(DB_NAME);
        if cands.good.is_empty() {
            return Err(StoreError::MissingKey { folder: dir.to_path_buf(), files: cands.problems });
        }
        for (_, k) in &cands.good {
            match Self::open_with_key(dir, k) {
                Ok(r) => return Ok(r),
                Err(StoreError::WrongKey { .. }) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(explain_bad_file(&db_path))
    }

    pub(crate) fn open_with_key(dir: &Path, key: &Key) -> Result<Reader> {
        let db_path = dir.join(DB_NAME);
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = match open_keyed(&db_path, key, flags) {
            Ok(c) => c,
            Err(e) if is_not_a_database(&e) => return Err(explain_bad_file(&db_path)),
            Err(e) => return Err(StoreError::sql(format!("cannot open {} for reading", db_path.display()), e)),
        };
        apply_pragmas(&conn)?;
        let v: i64 =
            conn.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(sql("read the format number"))?;
        if v > FORMAT_VERSION {
            return Err(StoreError::NewerFormat { found: v, supported: FORMAT_VERSION });
        }
        if v != FORMAT_VERSION {
            return Err(StoreError::NotPulse3 { user_version: v });
        }
        let dev: i64 = conn
            .query_row("SELECT dev FROM device WHERE flags & 1 = 1", [], |r| r.get(0))
            .map_err(sql("find this PC in the device table"))?;
        Ok(Reader { conn, dev })
    }

    /// The connection, for the sync core (`pulse-link`) to read its own tables.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// The device number of this PC (1 in a new file).
    pub fn dev(&self) -> i64 {
        self.dev
    }

    /// `PRAGMA quick_check` (data-format 3.6, `pulse doctor`): Ok, or the first complaint of SQLite.
    pub fn quick_check(&self) -> std::result::Result<(), String> {
        quick_check(&self.conn)
    }
}
