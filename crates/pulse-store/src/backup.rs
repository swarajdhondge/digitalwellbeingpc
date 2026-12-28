//! Backup and restore of the data (data-format 5.7).
//!
//! - A backup is made with SQLite's online backup call, never by copying an open file. It holds the data file, the key
//!   file and a manifest (format number, Pulse version, time, PC name), as a plain folder or as one zip file.
//! - The copy is read from a read-only connection (`BackupJob`), so the writer goes on while a thread writes the files.
//! - A restore checks the file first (`unpack_backup`, `stage_backup`: it opens, its format is known, the manifest fits,
//!   its own check passes), keeps the current data as one more safety copy (`Store::keep_before_restore`), and only then
//!   puts the checked data in place (`Store::restore_staged`). A damaged file stops at the check: nothing changes.
//! - A Pulse 2.x backup zip (`manifest.json`, `digital_wellbeing.db`, `settings.json`) goes through the importer of card
//!   an earlier step into a new file, which is then put in place the same way.
//! - The scratch folders `backup-tmp` and `restore-tmp` are inside the data folder (no files in temp folders).

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, backup as sqlite_backup, params};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::civil::days_from_civil;
use crate::error::{BackupFault, Result, StoreError, sql};
use crate::import::{ImportParams, ImportSource, LABEL_BACKUP_ZIP, OLD_DB_NAME};
use crate::keyfile::{self, KEY_BAK_NAME, KEY_MAGIC, KEY_NAME, Key};
use crate::safety::SAFETY_DIR;
use crate::store::{
    DB_NAME, FIRST_START_DONE, FORMAT_VERSION, OpenParams, ProbeError, Reader, SeqState, Store, apply_key, meta_int,
    open_keyed, probe, quick_check,
};
use crate::types::{RowRef, UsageTable};

/// The manifest inside a backup (a zip entry, or a file of the backup folder).
pub const MANIFEST_NAME: &str = "manifest.json";
/// Where a zip is built before it is written: inside the data folder, removed at the end.
pub const BACKUP_TMP: &str = "backup-tmp";
/// Where a restore checks and builds the new file: inside the data folder, removed at the end.
pub const RESTORE_TMP: &str = "restore-tmp";
/// The name start of the safety copy that a restore keeps (`safety/before-restore-<ms>.db`).
pub const BEFORE_RESTORE_PREFIX: &str = "before-restore-";
/// How many of those copies stay.
pub const BEFORE_RESTORE_KEPT: usize = 3;
/// The settings file that a 2.x backup zip holds (the importer reads it).
const SETTINGS_2X: &str = "settings.json";
/// No file of a backup is bigger than this (a bomb guard for a zip that lies about its size).
const MAX_ENTRY_BYTES: u64 = 16 * 1024 * 1024 * 1024;

fn fault(f: BackupFault, detail: impl Into<String>) -> StoreError {
    StoreError::Backup { fault: f, detail: detail.into() }
}

fn io_err(what: &'static str) -> impl Fn(io::Error) -> StoreError {
    move |e| StoreError::io(what, e)
}

fn zip_err(what: &'static str) -> impl Fn(zip::result::ZipError) -> StoreError {
    move |e| StoreError::io(what, io::Error::other(e.to_string()))
}

/// A folder (and the folders above it) that only the user may open.
fn make_private_dir(dir: &Path) -> Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir).map_err(|e| StoreError::io(format!("cannot make the folder {}", dir.display()), e))
}

fn create_new_private(path: &Path) -> io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

// ---------------------------------------------------------------------------------------------------------------
// The manifest

/// What a backup says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// The format number of the data file inside (`PRAGMA user_version`; 2 for Pulse 3, 1 for a Pulse 2.x backup).
    pub format: i64,
    pub app_version: String,
    /// When the backup was made, UTC ms.
    pub created_ms: i64,
    /// The name of the PC that made it (empty for a 2.x backup, which does not say).
    pub pc_name: String,
}

impl Manifest {
    pub fn to_json(&self) -> String {
        serde_json::json!({
            "format": self.format,
            "app_version": self.app_version,
            "created_ms": self.created_ms,
            "pc_name": self.pc_name,
        })
        .to_string()
    }

    /// The manifest of a Pulse 3 backup. None when a field is missing or has the wrong type.
    pub fn parse(text: &str) -> Option<Manifest> {
        let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        Some(Manifest {
            format: v.get("format")?.as_i64()?,
            app_version: v.get("app_version")?.as_str()?.to_string(),
            created_ms: v.get("created_ms")?.as_i64()?,
            pc_name: v.get("pc_name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        })
    }
}

/// The manifest of a Pulse 2.x backup: `{"AppVersion":"2.6.0.0","CreatedUtc":"2026-07-10T09:30:15.1234567Z"}`.
fn parse_manifest_2x(text: &str) -> Option<Manifest> {
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let when = v.get("CreatedUtc")?.as_str()?;
    let n = |a: usize, l: usize| -> Option<i64> { when.get(a..a + l)?.parse::<i64>().ok() };
    let (y, mo, d, h, mi, s) = (n(0, 4)?, n(5, 2)?, n(8, 2)?, n(11, 2)?, n(14, 2)?, n(17, 2)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let created_ms = (days_from_civil(y, mo as u32, d as u32) * 86_400 + h * 3600 + mi * 60 + s) * 1000;
    Some(Manifest {
        format: 1,
        app_version: v.get("AppVersion").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        created_ms,
        pc_name: String::new(),
    })
}

/// The manifest of a backup, for a person to read before a restore: a zip (Pulse 3 or Pulse 2.x) or a backup folder.
/// None when the file has no manifest that can be read (also a zip with nothing in it).
pub fn read_manifest(path: &Path) -> Option<Manifest> {
    let text = if path.is_dir() {
        fs::read_to_string(path.join(MANIFEST_NAME)).ok()?
    } else {
        let mut archive = ZipArchive::new(fs::File::open(path).ok()?).ok()?;
        let entry = archive.by_name(MANIFEST_NAME).ok()?;
        let mut text = String::new();
        entry.take(1 << 20).read_to_string(&mut text).ok()?;
        text
    };
    Manifest::parse(&text).or_else(|| parse_manifest_2x(&text))
}

// ---------------------------------------------------------------------------------------------------------------
// The keyed copy

/// The tables that make this PC a member of a linked group (spec/linking.md 3.3). The other link tables hold data, not an identity.
const LINK_TABLES: [&str; 10] = [
    "link_self",
    "link_member",
    "link_device",
    "link_way",
    "link_seen",
    "link_part",
    "link_control",
    "link_control_note",
    "link_rule_stamp",
    "link_server_map",
];

/// Whether the main database has the table.
fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row("SELECT 1 FROM main.sqlite_master WHERE type = 'table' AND name = ?1", [name], |r| r.get::<_, i64>(0)).is_ok()
}

/// SQLite's online backup of `src` into a new keyed file (journal mode DELETE, so no side files), checked and flushed.
fn copy_keyed(src: &Connection, key: &Key, part: &Path) -> Result<()> {
    if part.exists() {
        fs::remove_file(part).map_err(|e| StoreError::io(format!("cannot replace {}", part.display()), e))?;
    }
    {
        let mut dst = Connection::open(part).map_err(|e| StoreError::sql("cannot make the backup file", e))?;
        apply_key(&dst, key).map_err(sql("key the backup file"))?;
        {
            let bk = sqlite_backup::Backup::new(src, &mut dst).map_err(sql("start the backup"))?;
            bk.run_to_completion(256, Duration::from_millis(0), None).map_err(sql("run the backup"))?;
        }
        // The token of the sync account stays out of every copy (spec/sync-server.md 3.5, threat A4): a restored PC signs in again.
        dst.execute_batch("DROP TABLE IF EXISTS server_account").map_err(sql("leave the sign-in token out of the copy"))?;
        // The identity of this PC in a linked group stays out too (spec/linking.md 3.3): a backup opens on any PC, and its zip holds
        // the key. The rows go, and `VACUUM` rewrites the file so that no secret half stays in a free page.
        for t in LINK_TABLES {
            if table_exists(&dst, t) {
                dst.execute_batch(&format!("DELETE FROM {t}")).map_err(sql("leave the link identity out of the copy"))?;
            }
        }
        dst.execute_batch("VACUUM").map_err(sql("rewrite the copy without the deleted rows"))?;
        let mode: String =
            dst.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).map_err(sql("end WAL mode of the backup"))?;
        if !mode.eq_ignore_ascii_case("delete") {
            return Err(StoreError::Damaged { path: part.to_path_buf(), detail: format!("journal_mode of the copy is '{mode}'") });
        }
        quick_check(&dst).map_err(|detail| StoreError::Damaged { path: part.to_path_buf(), detail })?;
        dst.close().map_err(|(_, e)| StoreError::sql("close the backup file", e))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(part, fs::Permissions::from_mode(0o600))
            .map_err(|e| StoreError::io("cannot set the mode of the backup file", e))?;
    }
    // Opened for writing: on Windows FlushFileBuffers needs write access.
    fs::OpenOptions::new()
        .write(true)
        .open(part)
        .and_then(|f| f.sync_all())
        .map_err(|e| StoreError::io("cannot flush the backup file", e))
}

fn key_file_bytes(key: &Key) -> Vec<u8> {
    let mut v = KEY_MAGIC.to_vec();
    v.extend_from_slice(key);
    v
}

// ---------------------------------------------------------------------------------------------------------------
// Making a backup

/// What the caller tells the store about the backup. The store has no clock and does not know the name of the PC.
#[derive(Debug, Clone)]
pub struct BackupMeta {
    pub created_ms: i64,
    pub app_version: String,
    pub pc_name: String,
}

impl BackupMeta {
    fn manifest(&self) -> Manifest {
        Manifest { format: FORMAT_VERSION, app_version: self.app_version.clone(), created_ms: self.created_ms, pc_name: self.pc_name.clone() }
    }
}

/// What a backup wrote.
#[derive(Debug)]
pub struct BackupWritten {
    /// The new folder, or the new zip file.
    pub path: PathBuf,
    /// The names of the files inside (the entries of the zip, or the files of the folder).
    pub files: Vec<String>,
    /// The size of the zip, or of the files of the folder together.
    pub bytes: u64,
    /// What could not be cleaned up and is left in the data folder. Never an error of the backup.
    pub notes: Vec<String>,
}

/// A backup that can run on a thread of its own: it holds a read-only connection, the key and the data folder.
pub struct BackupJob {
    reader: Reader,
    key: Key,
    dir: PathBuf,
}

impl Store {
    /// The part of the store that a thread may use to write a backup while the store goes on.
    pub fn backup_job(&self) -> Result<BackupJob> {
        Ok(BackupJob { reader: self.new_reader()?, key: self.key, dir: self.dir.clone() })
    }
}

impl BackupJob {
    /// Write the backup as a new folder. `folder` is the path of the new folder: it must not exist yet.
    pub fn write_folder(&self, folder: &Path, meta: &BackupMeta) -> Result<BackupWritten> {
        let mut b = fs::DirBuilder::new();
        b.recursive(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(folder).map_err(|e| StoreError::io(format!("cannot make the backup folder {}", folder.display()), e))?;
        let made = (|| -> Result<u64> {
            copy_keyed(&self.reader.conn, &self.key, &folder.join(DB_NAME))?;
            keyfile::write_key_file(folder, KEY_NAME, &self.key).map_err(io_err("cannot write the key file of the backup"))?;
            fs::write(folder.join(MANIFEST_NAME), meta.manifest().to_json()).map_err(io_err("cannot write the manifest"))?;
            let mut bytes = 0;
            for n in [DB_NAME, KEY_NAME, MANIFEST_NAME] {
                bytes += fs::metadata(folder.join(n)).map_err(io_err("cannot read the size of a backup file"))?.len();
            }
            Ok(bytes)
        })();
        match made {
            Ok(bytes) => Ok(BackupWritten {
                path: folder.to_path_buf(),
                files: vec![DB_NAME.to_string(), KEY_NAME.to_string(), MANIFEST_NAME.to_string()],
                bytes,
                notes: Vec::new(),
            }),
            Err(e) => match fs::remove_dir_all(folder) {
                Ok(()) => Err(e),
                Err(re) => Err(StoreError::io(format!("the backup failed ({e}) and the half-made folder {} could not be removed", folder.display()), re)),
            },
        }
    }

    /// Write the backup as one new zip file. The file must not exist yet (it is never overwritten).
    pub fn write_zip(&self, zip_path: &Path, meta: &BackupMeta) -> Result<BackupWritten> {
        let tmp = self.dir.join(BACKUP_TMP);
        make_private_dir(&tmp)?;
        let staged = tmp.join(DB_NAME);
        let mut created = false;
        let made = (|| -> Result<u64> {
            copy_keyed(&self.reader.conn, &self.key, &staged)?;
            let out = create_new_private(zip_path)
                .map_err(|e| StoreError::io(format!("cannot make the backup file {}", zip_path.display()), e))?;
            created = true;
            let mut zw = ZipWriter::new(out);
            // The data file is encrypted: it does not compress. The small files do.
            let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zw.start_file(DB_NAME, stored).map_err(zip_err("cannot start the data file in the zip"))?;
            let mut db = fs::File::open(&staged).map_err(io_err("cannot read the copy of the data file"))?;
            io::copy(&mut db, &mut zw).map_err(io_err("cannot write the data file into the zip"))?;
            zw.start_file(KEY_NAME, deflated).map_err(zip_err("cannot start the key file in the zip"))?;
            zw.write_all(&key_file_bytes(&self.key)).map_err(io_err("cannot write the key file into the zip"))?;
            zw.start_file(MANIFEST_NAME, deflated).map_err(zip_err("cannot start the manifest in the zip"))?;
            zw.write_all(meta.manifest().to_json().as_bytes()).map_err(io_err("cannot write the manifest into the zip"))?;
            let out = zw.finish().map_err(zip_err("cannot finish the zip"))?;
            out.sync_all().map_err(io_err("cannot flush the zip"))?;
            Ok(fs::metadata(zip_path).map_err(io_err("cannot read the size of the zip"))?.len())
        })();
        let mut notes = Vec::new();
        if let Err(e) = fs::remove_file(&staged) {
            if e.kind() != io::ErrorKind::NotFound {
                notes.push(format!("could not remove {}: {e}", staged.display()));
            }
        }
        if let Err(e) = fs::remove_dir(&tmp) {
            notes.push(format!("could not remove {}: {e}", tmp.display()));
        }
        match made {
            Ok(bytes) => Ok(BackupWritten {
                path: zip_path.to_path_buf(),
                files: vec![DB_NAME.to_string(), KEY_NAME.to_string(), MANIFEST_NAME.to_string()],
                bytes,
                notes,
            }),
            Err(e) => {
                if created {
                    if let Err(re) = fs::remove_file(zip_path) {
                        return Err(StoreError::io(format!("the backup failed ({e}) and the half-made zip {} could not be removed", zip_path.display()), re));
                    }
                }
                Err(e)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Checking a backup, and building the file to put in place

/// What a backup holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    /// A Pulse 3 backup: `pulse3.db`, `pulse.key`, `manifest.json`.
    Pulse3,
    /// A Pulse 2.x backup zip: `digital_wellbeing.db`, `settings.json` (when it was there), `manifest.json`.
    Pulse2,
}

/// The files of a backup, laid out in a folder that can be read.
#[derive(Debug, Clone)]
pub struct Unpacked {
    pub kind: BackupKind,
    /// The folder that holds the files: the backup folder itself, or `restore-tmp/in`.
    pub dir: PathBuf,
    pub manifest: Option<Manifest>,
}

/// Make `restore-tmp` new (an old one is a leftover of a stop in the middle of a restore).
fn fresh_scratch(data_dir: &Path) -> Result<PathBuf> {
    let scratch = data_dir.join(RESTORE_TMP);
    if scratch.exists() {
        fs::remove_dir_all(&scratch).map_err(|e| StoreError::io(format!("cannot remove the old {}", scratch.display()), e))?;
    }
    make_private_dir(&scratch)?;
    Ok(scratch)
}

fn extract_entry(archive: &mut ZipArchive<fs::File>, name: &str, to: &Path) -> Result<()> {
    let mut entry = archive.by_name(name).map_err(|e| fault(BackupFault::Damaged, format!("{name} in the zip cannot be read: {e}")))?;
    if entry.size() > MAX_ENTRY_BYTES {
        return Err(fault(BackupFault::Damaged, format!("{name} in the zip says it is bigger than {MAX_ENTRY_BYTES} bytes")));
    }
    let mut out = create_new_private(to).map_err(io_err("cannot write a file of the backup into the scratch folder"))?;
    let n = io::copy(&mut (&mut entry).take(MAX_ENTRY_BYTES + 1), &mut out)
        .map_err(|e| fault(BackupFault::Damaged, format!("{name} in the zip does not read to its end: {e}")))?;
    if n > MAX_ENTRY_BYTES {
        return Err(fault(BackupFault::Damaged, format!("{name} in the zip is bigger than {MAX_ENTRY_BYTES} bytes")));
    }
    out.sync_all().map_err(io_err("cannot flush a file of the backup"))
}

/// Open a backup (a zip file or a backup folder) and lay its files out in a folder. The backup itself is only read. A zip
/// is unpacked into `restore-tmp/in` of the data folder: only the known names are taken, no path of the zip is used.
pub fn unpack_backup(src: &Path, data_dir: &Path) -> Result<Unpacked> {
    let meta = match fs::symlink_metadata(src) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(fault(BackupFault::Missing, src.display().to_string())),
        Err(e) => return Err(fault(BackupFault::Missing, format!("{}: {e}", src.display()))),
    };
    let scratch = fresh_scratch(data_dir)?;
    if meta.is_dir() {
        if !src.join(DB_NAME).is_file() {
            return Err(fault(BackupFault::NotABackup, format!("the folder has no {DB_NAME}")));
        }
        let manifest = fs::read_to_string(src.join(MANIFEST_NAME)).ok().and_then(|t| Manifest::parse(&t));
        return Ok(Unpacked { kind: BackupKind::Pulse3, dir: src.to_path_buf(), manifest });
    }
    if !meta.is_file() {
        return Err(fault(BackupFault::NotABackup, "it is not a file or a folder"));
    }
    let file = fs::File::open(src).map_err(|e| fault(BackupFault::Missing, format!("cannot open the file: {e}")))?;
    let mut archive = ZipArchive::new(file).map_err(|e| fault(BackupFault::Damaged, format!("it is not a zip file, or the zip does not read: {e}")))?;
    let mut names: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        if let Some(Ok(n)) = archive.name_for_index(i) {
            names.push(n.into_owned());
        }
    }
    let has = |n: &str| names.iter().any(|x| x == n);
    let (kind, wanted): (BackupKind, [&str; 3]) = if has(DB_NAME) {
        (BackupKind::Pulse3, [DB_NAME, KEY_NAME, MANIFEST_NAME])
    } else if has(OLD_DB_NAME) {
        (BackupKind::Pulse2, [OLD_DB_NAME, SETTINGS_2X, MANIFEST_NAME])
    } else {
        return Err(fault(BackupFault::NotABackup, "the zip holds no Pulse data file"));
    };
    let into = scratch.join("in");
    make_private_dir(&into)?;
    for name in wanted {
        if has(name) {
            extract_entry(&mut archive, name, &into.join(name))?;
        }
    }
    let manifest = fs::read_to_string(into.join(MANIFEST_NAME)).ok().and_then(|t| match kind {
        BackupKind::Pulse3 => Manifest::parse(&t),
        BackupKind::Pulse2 => parse_manifest_2x(&t),
    });
    Ok(Unpacked { kind, dir: into, manifest })
}

/// What `stage_backup` needs from the caller.
pub struct StageParams<'a> {
    pub data_dir: &'a Path,
    /// The key of the file that is live now: the new file is made with it, so the key files do not change.
    pub live_key: Key,
    /// The person of this service (`user.sys_kind`, `user.sys_id`): the restored data is theirs (see `Store::restore_staged`).
    pub sys_kind: i64,
    pub sys_id: &'a str,
    pub now_ms: i64,
    /// `device.os` of a new file (1 Windows, 2 macOS, 3 Linux).
    pub os: i64,
    pub app_version: &'a str,
    /// The offset of the PC's zone at a UTC moment, in minutes (the import of a 2.x backup needs it, data-format 7.3).
    pub offset_at: &'a dyn Fn(i64) -> i32,
}

/// The new file that a restore puts in place: keyed with the live key, checked.
#[derive(Debug, Clone)]
pub struct Staged {
    pub path: PathBuf,
    pub kind: BackupKind,
    /// How many days hold a total in the new file.
    pub days: u32,
    /// When the backup was made, UTC ms (from its manifest), when it says.
    pub made_ms: Option<i64>,
}

/// Check a Pulse 3 backup: manifest, key, format number, `quick_check`. Returns its key. Changes nothing.
fn check_pulse3(un: &Unpacked) -> Result<Key> {
    let manifest = un.manifest.as_ref().ok_or_else(|| fault(BackupFault::NotABackup, "the backup has no manifest that can be read"))?;
    if manifest.format > FORMAT_VERSION {
        return Err(fault(BackupFault::NewerFormat, format!("the manifest says format {}, this Pulse knows up to {FORMAT_VERSION}", manifest.format)));
    }
    if manifest.format != FORMAT_VERSION {
        return Err(fault(BackupFault::NotABackup, format!("the manifest says format {}", manifest.format)));
    }
    let key = match keyfile::read_key_file(&un.dir.join(KEY_NAME)) {
        Ok(k) => k,
        Err(keyfile::KeyFileProblem::Missing) => return Err(fault(BackupFault::NotABackup, "the backup has no key file")),
        Err(keyfile::KeyFileProblem::Bad(why)) => return Err(fault(BackupFault::Damaged, format!("the key file is damaged ({why})"))),
        Err(keyfile::KeyFileProblem::Io(e)) => return Err(fault(BackupFault::Damaged, format!("the key file does not read: {e}"))),
    };
    let db = un.dir.join(DB_NAME);
    match probe(&db, &key) {
        Ok(p) if p.user_version > FORMAT_VERSION => {
            return Err(fault(BackupFault::NewerFormat, format!("the data file has format {}, this Pulse knows up to {FORMAT_VERSION}", p.user_version)));
        }
        Ok(p) if p.user_version != FORMAT_VERSION => {
            return Err(fault(BackupFault::NotABackup, format!("the data file has format {}", p.user_version)));
        }
        Ok(_) => {}
        Err(ProbeError::KeyDoesNotFit) => {
            return Err(fault(BackupFault::Damaged, "the key does not fit the data file, or the data file is damaged"));
        }
        Err(ProbeError::Other(e)) => return Err(fault(BackupFault::Damaged, e.to_string())),
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = open_keyed(&db, &key, flags).map_err(|e| fault(BackupFault::Damaged, format!("the data file does not open: {e}")))?;
    quick_check(&conn).map_err(|d| fault(BackupFault::Damaged, format!("the check of the data file failed: {d}")))?;
    Ok(key)
}

/// The last steps on the new file: the data belongs to the person of this PC, and the days are counted.
/// A backup of another PC has another system user. If the file has one person and none is this one, that person becomes
/// this one (data-format 5.7); else nothing is changed and the service makes the person of this PC.
fn finish_staged(path: &Path, key: &Key, sys_kind: i64, sys_id: &str) -> Result<u32> {
    let conn = Connection::open(path).map_err(|e| StoreError::sql("cannot open the new file", e))?;
    apply_key(&conn, key).map_err(sql("key the new file"))?;
    // One plain file, with no side files: the file made by the import of a 2.x backup is in WAL mode.
    let mode: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).map_err(sql("end WAL mode of the new file"))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(StoreError::Damaged { path: path.to_path_buf(), detail: format!("journal_mode of the new file is '{mode}'") });
    }
    let mine: i64 = conn.query_row("SELECT count(*) FROM user WHERE sys_id = ?1", [sys_id], |r| r.get(0)).map_err(sql("look for the person"))?;
    if mine == 0 {
        let all: i64 = conn.query_row("SELECT count(*) FROM user", [], |r| r.get(0)).map_err(sql("count the persons"))?;
        if all == 1 {
            conn.execute("UPDATE user SET sys_kind = ?1, sys_id = ?2", params![sys_kind, sys_id]).map_err(sql("move the data to the person of this PC"))?;
        }
    }
    let days: i64 = conn.query_row("SELECT count(DISTINCT day) FROM day_total", [], |r| r.get(0)).map_err(sql("count the days"))?;
    conn.close().map_err(|(_, e)| StoreError::sql("close the new file", e))?;
    Ok(days.max(0) as u32)
}

/// Check the backup and build the file that a restore puts in place, in `restore-tmp`. Nothing of the live data is read
/// or changed here, so this runs on a thread of its own. A damaged backup stops here with a `StoreError::Backup`.
pub fn stage_backup(un: &Unpacked, p: &StageParams<'_>) -> Result<Staged> {
    let scratch = p.data_dir.join(RESTORE_TMP);
    let staged = scratch.join("staged.db");
    match un.kind {
        BackupKind::Pulse3 => {
            let key = check_pulse3(un)?;
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            let src = open_keyed(&un.dir.join(DB_NAME), &key, flags).map_err(|e| fault(BackupFault::Damaged, format!("the data file does not open: {e}")))?;
            copy_keyed(&src, &p.live_key, &staged)?;
            let days = finish_staged(&staged, &p.live_key, p.sys_kind, p.sys_id)?;
            Ok(Staged { path: staged, kind: BackupKind::Pulse3, days, made_ms: un.manifest.as_ref().map(|m| m.created_ms) })
        }
        BackupKind::Pulse2 => {
            // A new file, with the live key, made by the importer of an earlier step from the unpacked 2.x files.
            let new_dir = scratch.join("new");
            make_private_dir(&new_dir)?;
            for name in [KEY_NAME, KEY_BAK_NAME] {
                keyfile::write_key_file(&new_dir, name, &p.live_key).map_err(io_err("cannot write the key file of the new file"))?;
            }
            let mut st = Store::open(&new_dir, &OpenParams::new(p.now_ms, p.os, p.app_version))?;
            let person = st.user_for_system(p.sys_kind, p.sys_id, p.now_ms)?;
            let ip = ImportParams { user: person.id, now_ms: p.now_ms, offset_at: p.offset_at };
            let source = ImportSource { label: LABEL_BACKUP_ZIP, dir: un.dir.clone() };
            let report = match st.import_2x(&[source], &ip) {
                Ok(r) => r,
                Err(StoreError::Import { why, .. }) => return Err(fault(BackupFault::Damaged, format!("the data of the 2.x backup cannot be read: {why}"))),
                Err(e) => return Err(e),
            };
            if report.sources.is_empty() {
                return Err(fault(BackupFault::NotABackup, "the backup holds no Pulse 2.x data"));
            }
            st.mark_first_start_done()?;
            st.close()?;
            let new_file = new_dir.join(DB_NAME);
            fs::rename(&new_file, &staged).map_err(io_err("cannot move the new file into place"))?;
            let days = finish_staged(&staged, &p.live_key, p.sys_kind, p.sys_id)?;
            Ok(Staged { path: staged, kind: BackupKind::Pulse2, days, made_ms: un.manifest.as_ref().map(|m| m.created_ms) })
        }
    }
}

/// What the service tells a stage job about itself.
pub struct StageInput<'a> {
    pub sys_kind: i64,
    pub sys_id: &'a str,
    pub now_ms: i64,
    pub os: i64,
    pub app_version: &'a str,
    pub offset_at: &'a dyn Fn(i64) -> i32,
}

/// The part of the store that a thread may use to check a backup and build the new file. It holds the data folder and the
/// key of the live file, and no connection: the live file is not read or changed while it runs.
pub struct StageJob {
    dir: PathBuf,
    key: Key,
}

impl Store {
    pub fn stage_job(&self) -> StageJob {
        StageJob { dir: self.dir.clone(), key: self.key }
    }
}

impl StageJob {
    /// `unpack_backup` and `stage_backup` in one step.
    pub fn run(&self, src: &Path, p: &StageInput<'_>) -> Result<Staged> {
        let un = unpack_backup(src, &self.dir)?;
        let params = StageParams {
            data_dir: &self.dir,
            live_key: self.key,
            sys_kind: p.sys_kind,
            sys_id: p.sys_id,
            now_ms: p.now_ms,
            os: p.os,
            app_version: p.app_version,
            offset_at: p.offset_at,
        };
        stage_backup(&un, &params)
    }
}

/// Remove `backup-tmp` and `restore-tmp` of the data folder (they are inside it, and only a stop in the middle leaves
/// one). Returns a plain sentence for each one that could not be removed, for the log.
pub fn remove_scratch_folders(data_dir: &Path) -> Vec<String> {
    let mut notes = Vec::new();
    for name in [BACKUP_TMP, RESTORE_TMP] {
        let p = data_dir.join(name);
        if p.exists() {
            if let Err(e) = fs::remove_dir_all(&p) {
                notes.push(format!("could not remove the scratch folder {}: {e}", p.display()));
            }
        }
    }
    notes
}

// ---------------------------------------------------------------------------------------------------------------
// Putting the file in place

/// What a restore did to the live file.
#[derive(Debug)]
pub struct RestoreDone {
    /// How many days hold a total now.
    pub days: u32,
    /// The rows that were open in the file before the restore. They are gone: the core must forget them.
    pub open_rows_dropped: Vec<RowRef>,
    /// Rows that were open in the restored data (the backup was made while Pulse ran) and were closed at their last seen time.
    pub rows_closed: usize,
}

impl Store {
    /// The rows that are open now, in all five tables (any person).
    pub fn open_rows_of_all(&self) -> Result<Vec<RowRef>> {
        let mut out = Vec::new();
        for table in UsageTable::ALL {
            let name = table.sql_name();
            let mut st = self
                .reader
                .conn
                .prepare(&format!("SELECT dev, seq FROM {name} WHERE flags & 1 = 1"))
                .map_err(sql("look for open rows"))?;
            let rows = st
                .query_map([], |r| Ok(crate::types::RowId { dev: r.get(0)?, seq: r.get(1)? }))
                .map_err(sql("look for open rows"))?;
            for r in rows {
                out.push(RowRef { table, id: r.map_err(sql("look for open rows"))? });
            }
        }
        Ok(out)
    }

    /// Keep the current data as one more safety copy, `safety/before-restore-<ms>.db` (online backup, same key). The newest
    /// `BEFORE_RESTORE_KEPT` stay. Returns the file name.
    pub fn keep_before_restore(&mut self, now_ms: i64) -> Result<String> {
        let sdir = self.dir.join(SAFETY_DIR);
        make_private_dir(&sdir)?;
        let name = format!("{BEFORE_RESTORE_PREFIX}{now_ms}.db");
        let part = sdir.join(format!("{name}.part"));
        let fin = sdir.join(&name);
        copy_keyed(&self.reader.conn, &self.key, &part)?;
        if fin.exists() {
            fs::remove_file(&fin).map_err(|e| StoreError::io("cannot replace the safety copy of this moment", e))?;
        }
        fs::rename(&part, &fin).map_err(|e| StoreError::io("cannot finish the safety copy before the restore", e))?;
        let mut kept: Vec<(i64, PathBuf)> = Vec::new();
        if let Ok(rd) = fs::read_dir(&sdir) {
            for e in rd.filter_map(|e| e.ok()) {
                let n = e.file_name().to_string_lossy().into_owned();
                if let Some(ms) = n.strip_prefix(BEFORE_RESTORE_PREFIX).and_then(|r| r.strip_suffix(".db")).and_then(|r| r.parse::<i64>().ok()) {
                    kept.push((ms, e.path()));
                }
            }
        }
        kept.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, old) in kept.into_iter().skip(BEFORE_RESTORE_KEPT) {
            fs::remove_file(&old).map_err(|e| StoreError::io(format!("cannot remove the old safety copy {}", old.display()), e))?;
        }
        Ok(name)
    }

    /// Put the checked file of `stage_backup` in place of the data: SQLite's backup call runs from the new file into the
    /// open data file. It is one write transaction of the data file, so it is all or nothing, and the readers of the door
    /// keep working on the same file (no file is renamed or deleted). Then the counter, the device number and the marks
    /// of this run are set, and rows that were open in the backup are closed (the crash repair of data-format 4.3).
    /// The caller has made the safety copy (`keep_before_restore`) before.
    /// After the swap: the link rows of the restored file go, the live ones come back (only for the people and devices that the
    /// restored file has), every member is marked for a resync, and `acked_upto` moves to the highest outbox id: the restored file
    /// has an older outbox, and new rows must not count as sent (spec/linking.md 3.3).
    fn put_back_link_rows(&mut self, kept: &[(&str, String)]) -> Result<()> {
        let c = &self.reader.conn;
        for t in LINK_TABLES {
            if table_exists(c, t) {
                c.execute_batch(&format!("DELETE FROM {t}")).map_err(sql("drop the link rows of the backup"))?;
            }
        }
        for (t, ddl) in kept {
            if !table_exists(c, t) {
                c.execute_batch(ddl).map_err(sql("make a link table again"))?;
            }
            let filter = match *t {
                "link_self" | "link_way" => " WHERE user_uuid IN (SELECT uuid FROM user)",
                "link_member" => " WHERE local_user_uuid IN (SELECT uuid FROM user)",
                "link_device" => " WHERE dev IN (SELECT dev FROM device)",
                _ => "",
            };
            c.execute_batch(&format!("INSERT INTO main.{t} SELECT * FROM temp.keep_{t}{filter}; DROP TABLE temp.keep_{t}")).map_err(sql("put the link rows back"))?;
        }
        if kept.iter().any(|(t, _)| *t == "link_member") {
            c.execute_batch("UPDATE link_member SET needs_resync = 1, acked_upto = (SELECT COALESCE(max(id), 0) FROM outbox)").map_err(sql("mark the members for a resync"))?;
        }
        Ok(())
    }

    pub fn restore_staged(&mut self, staged: &Path, app_version: &str) -> Result<RestoreDone> {
        let open_rows_dropped = self.open_rows_of_all()?;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let src = open_keyed(staged, &self.key, flags).map_err(|e| fault(BackupFault::Damaged, format!("the new file does not open: {e}")))?;
        quick_check(&src).map_err(|d| fault(BackupFault::Damaged, format!("the check of the new file failed: {d}")))?;
        let staged_next = meta_int(&src, "seq_next")?.unwrap_or(1);
        // The live link rows wait in temp tables: the restore replaces the whole main database, and a restore keeps this PC's place in
        // its group (spec/linking.md 3.3). Their definitions are kept too, for a backup that has no such table.
        let mut kept: Vec<(&str, String)> = Vec::new();
        for t in LINK_TABLES {
            if table_exists(&self.reader.conn, t) {
                let ddl: String = self
                    .reader
                    .conn
                    .query_row("SELECT sql FROM main.sqlite_master WHERE type = 'table' AND name = ?1", [t], |r| r.get(0))
                    .map_err(sql("read a link table"))?;
                self.reader.conn.execute_batch(&format!("DROP TABLE IF EXISTS temp.keep_{t}; CREATE TEMP TABLE keep_{t} AS SELECT * FROM main.{t}")).map_err(sql("keep the link rows"))?;
                kept.push((t, ddl));
            }
        }
        {
            let bk = sqlite_backup::Backup::new(&src, &mut self.reader.conn).map_err(sql("start the restore"))?;
            bk.run_to_completion(256, Duration::from_millis(0), None).map_err(sql("run the restore"))?;
        }
        drop(src);
        self.put_back_link_rows(&kept)?;
        let dev: i64 = self
            .reader
            .conn
            .query_row("SELECT dev FROM device WHERE flags & 1 = 1", [], |r| r.get(0))
            .map_err(sql("find this PC in the device table"))?;
        self.reader.dev = dev;
        // New rows never get a number that the restored rows have.
        let next = self.seq.next.max(staged_next);
        self.seq = SeqState { next, reserved_to: next - 1 };
        let version = app_version.to_string();
        let closed = self.transaction(|t| {
            let r = t.recover_open_rows()?;
            t.set_meta_int("running", 1)?;
            t.set_meta_int(FIRST_START_DONE, 1)?;
            t.set_meta_int("seq_next", next)?;
            t.set_meta_text("app_version", &version)?;
            Ok(r)
        })?;
        let days: i64 = self
            .reader
            .conn
            .query_row("SELECT count(DISTINCT day) FROM day_total", [], |r| r.get(0))
            .map_err(sql("count the days"))?;
        Ok(RestoreDone { days: days.max(0) as u32, open_rows_dropped, rows_closed: closed.len() })
    }
}
