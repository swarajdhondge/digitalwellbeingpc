//! The errors of the store. Every message says what happened and what the person or the caller can do.

use std::fmt;
use std::io;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug)]
pub enum StoreError {
    /// A file system call failed. `what` says which step.
    Io { what: String, source: io::Error },
    /// A SQL call failed. `what` says which step.
    Sql { what: String, source: rusqlite::Error },
    /// The data folder is on a network or shared drive. WAL mode does not work there (data-format 1.1).
    NetworkPath { path: PathBuf, reason: String },
    /// Another writer holds the lock of this data folder.
    AlreadyOpen { path: PathBuf },
    /// The data file exists but no usable key file is left. `files` names the files that are missing.
    MissingKey { folder: PathBuf, files: Vec<String> },
    /// A key file exists but is damaged (not 40 bytes of `PULSEK01` and a key).
    BadKeyFile { file: String, reason: String },
    /// The file is encrypted, but none of the keys fits.
    WrongKey { path: PathBuf },
    /// The file is not a Pulse data file at all (a plain SQLite file, a text file, a part of a file).
    NotADatabase { path: PathBuf, why: String },
    /// The file is from a newer Pulse. Nothing was changed.
    NewerFormat { found: i64, supported: i64 },
    /// The file opens but is not a format 2 file (user_version 1 is a Pulse 2.x file).
    NotPulse3 { user_version: i64 },
    /// The file failed the check after an unclean stop, or a safety copy failed its check.
    Damaged { path: PathBuf, detail: String },
    /// The data file is damaged and no safety copy is good.
    NoGoodSafetyCopy { tried: Vec<String> },
    /// The linked SQLite is not SQLite3 Multiple Ciphers (a wrong link).
    WrongLibrary(String),
    /// A usage row ends before it starts.
    ReversedInterval { start_ms: i64, end_ms: i64 },
    /// A usage row is longer than 24 hours (data-format 3.4 CHECK).
    TooLong { start_ms: i64, end_ms: i64 },
    /// The person already has an open row in this table.
    OpenRowExists { table: &'static str, user: i64 },
    /// The row does not exist (a delete removed it) or is not open.
    RowNotOpen { table: &'static str, id: String },
    /// A setting key that the catalogue of data-format 3.5 does not hold.
    UnknownSetting(String),
    /// A value of the wrong type for a setting.
    BadSettingValue { key: String, why: String },
    /// A call with a wrong argument.
    BadArgument(String),
    /// The import of an old 2.x folder failed. The old folder was not changed.
    Import { label: String, why: String },
    /// The move from the light version (data-format 6.7 step 7): a total of a day is not the same after the move. Nothing was moved.
    MoveTotalsDiffer { days: usize, first: String },
    /// The way back (data-format 8.2 step 1): Pulse 2.x has the old file open, so nothing was written.
    Pulse2Running { path: PathBuf },
    /// The way back: there is no Pulse 2.x data file at the target.
    Pulse2FileMissing { dir: PathBuf },
    /// A backup cannot be made or used. Nothing of the data was changed.
    Backup { fault: BackupFault, detail: String },
}

/// What is wrong with a backup that a person wants to restore (data-format 5.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupFault {
    /// The file or folder is not there.
    Missing,
    /// It is not a Pulse backup (no database, no manifest, not a zip).
    NotABackup,
    /// It is a backup, but it is damaged: a zip that does not read, a key that does not fit, a failed check.
    Damaged,
    /// The backup has a higher format number than this Pulse knows.
    NewerFormat,
}

impl BackupFault {
    pub fn text(self) -> &'static str {
        match self {
            BackupFault::Missing => "the backup is not there",
            BackupFault::NotABackup => "this is not a Pulse backup",
            BackupFault::Damaged => "the backup is damaged",
            BackupFault::NewerFormat => "the backup is from a newer Pulse",
        }
    }
}

impl StoreError {
    pub(crate) fn io(what: impl Into<String>, source: io::Error) -> Self {
        StoreError::Io { what: what.into(), source }
    }
    pub(crate) fn sql(what: impl Into<String>, source: rusqlite::Error) -> Self {
        StoreError::Sql { what: what.into(), source }
    }

    /// The disk or the volume has no space left: a file call that says so (ENOSPC, `ERROR_DISK_FULL`,
    /// `ERROR_HANDLE_DISK_FULL`), or SQLite's "database or disk is full". The caller tells the person to free space.
    pub fn is_disk_full(&self) -> bool {
        match self {
            StoreError::Io { source, .. } => io_disk_full(source),
            StoreError::Sql { source, .. } => sql_disk_full(source),
            _ => false,
        }
    }

    /// The caller may not write there: a file call that was refused (access denied, a read-only volume), or SQLite could not open
    /// the file for writing (`CantOpen`, `ReadOnly`, `PermissionDenied`). The way back as the caller (door E.3) answers `folder_not_writable`.
    pub fn is_not_writable(&self) -> bool {
        match self {
            StoreError::Io { source, .. } => source.kind() == io::ErrorKind::PermissionDenied || source.kind() == io::ErrorKind::ReadOnlyFilesystem,
            StoreError::Sql { source, .. } => matches!(
                source,
                rusqlite::Error::SqliteFailure(f, _) if matches!(f.code, rusqlite::ErrorCode::CannotOpen | rusqlite::ErrorCode::ReadOnly | rusqlite::ErrorCode::PermissionDenied)
            ),
            _ => false,
        }
    }

    /// SQLite says "disk I/O error": a write, a sync or the growth of a file failed, and it does not say why.
    pub fn is_io_failure(&self) -> bool {
        matches!(self, StoreError::Sql { source, .. } if sql_io_failure(source))
    }

    /// A full disk, as far as it can be told: the error says so, or SQLite reports a failed write and the volume of `dir` is
    /// nearly out of space (`space::LOW_SPACE_BYTES`).
    pub fn is_disk_full_at(&self, dir: &std::path::Path) -> bool {
        self.is_disk_full() || (self.is_io_failure() && crate::space::is_low_on_space(dir))
    }
}

/// A file call that failed because the volume is full (Linux and macOS 28, Windows 112 and 39).
pub(crate) fn io_disk_full(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::StorageFull || matches!(e.raw_os_error(), Some(28 | 112 | 39))
}

/// A SQLite error of the kind "disk I/O error" (the cause is not told).
pub(crate) fn sql_io_failure(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::SystemIoFailure)
}

/// A SQLite error that says the disk is full.
pub(crate) fn sql_disk_full(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::DiskFull)
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use StoreError::*;
        match self {
            Io { what, source } => write!(f, "{what}: {source}"),
            Sql { what, source } => write!(f, "{what}: {source}"),
            NetworkPath { path, reason } => write!(
                f,
                "the data folder {} is on a network or shared drive ({reason}); Pulse needs a local disk",
                path.display()
            ),
            AlreadyOpen { path } => {
                write!(f, "another Pulse service already has the data folder {} open for writing", path.display())
            }
            MissingKey { folder, files } => write!(
                f,
                "the data file is there but the key file is missing in {}: {}; without the key the data cannot be read",
                folder.display(),
                files.join(", ")
            ),
            BadKeyFile { file, reason } => write!(f, "the key file {file} is damaged: {reason}"),
            WrongKey { path } => {
                write!(f, "the key does not fit {} (or the file is damaged); nothing was changed", path.display())
            }
            NotADatabase { path, why } => {
                write!(f, "{} is not a Pulse data file: {why}; nothing was changed", path.display())
            }
            NewerFormat { found, supported } => write!(
                f,
                "the data file has format number {found}, but this Pulse understands up to {supported}; nothing was changed. Update Pulse"
            ),
            NotPulse3 { user_version } => write!(
                f,
                "the file has format number {user_version}, which is not a Pulse 3 data file (format 2); nothing was changed"
            ),
            Damaged { path, detail } => write!(f, "{} is damaged: {detail}", path.display()),
            NoGoodSafetyCopy { tried } => {
                write!(f, "the data file is damaged and no safety copy could be opened (tried {} copies)", tried.len())
            }
            WrongLibrary(s) => write!(f, "the linked SQLite is not SQLite3 Multiple Ciphers: {s}"),
            ReversedInterval { start_ms, end_ms } => {
                write!(f, "a usage row cannot end ({end_ms}) before it starts ({start_ms})")
            }
            TooLong { start_ms, end_ms } => {
                write!(f, "a usage row cannot be longer than 24 hours (start {start_ms}, end {end_ms})")
            }
            OpenRowExists { table, user } => write!(f, "user {user} already has an open row in {table}"),
            RowNotOpen { table, id } => write!(f, "row {id} of {table} does not exist or is not open"),
            UnknownSetting(k) => write!(f, "`{k}` is not a setting key of data format 2"),
            BadSettingValue { key, why } => write!(f, "bad value for setting `{key}`: {why}"),
            BadArgument(s) => write!(f, "bad argument: {s}"),
            Pulse2Running { path } => write!(
                f,
                "Pulse 2 seems to be running: its data file {} is open. Close Pulse 2 and try again. Nothing was written",
                path.display()
            ),
            Pulse2FileMissing { dir } => write!(f, "there is no Pulse 2 data file in {}. Nothing was written", dir.display()),
            Import { label, why } => write!(
                f,
                "Pulse could not copy the old data from \"{label}\": {why}. The old folder was not changed."
            ),
            MoveTotalsDiffer { days, first } => write!(
                f,
                "{days} day totals are not the same after the move from the light version, so nothing was moved; the first: {first}"
            ),
            Backup { fault, detail } => write!(f, "{}: {detail}; nothing was changed", fault.text()),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::Io { source, .. } => Some(source),
            StoreError::Sql { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// `?` on a rusqlite result inside the crate: use `.map_err(sql("step"))`.
pub(crate) fn sql(what: &'static str) -> impl Fn(rusqlite::Error) -> StoreError {
    move |e| StoreError::sql(what, e)
}
