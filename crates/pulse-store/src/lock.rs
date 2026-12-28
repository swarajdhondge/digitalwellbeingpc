//! Only one writer. The service is the only writer of the data folder.
//!
//! How it works: the writer takes an exclusive lock on the file `pulse3.lock` in the data folder, without waiting.
//! The standard library does the system call: `flock(LOCK_EX | LOCK_NB)` on macOS and Linux, `LockFileEx` with
//! `LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY` on Windows. A second open of the same folder fails at once
//! with `StoreError::AlreadyOpen`, also inside one process (each open has its own file handle, and the locks of two
//! handles conflict). The system drops the lock when the handle closes, also when the program is killed, so no stale
//! lock stays. SQLite's own locks do not do this job: in WAL mode two writers just take turns.
//! The lock does not stop a reader: read connections do not take it.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

use crate::error::{Result, StoreError};

pub const LOCK_NAME: &str = "pulse3.lock";

pub struct WriterLock {
    _file: File,
}

impl WriterLock {
    pub fn acquire(dir: &Path) -> Result<WriterLock> {
        let path = dir.join(LOCK_NAME);
        let mut o = OpenOptions::new();
        o.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let f =
            o.open(&path).map_err(|e| StoreError::io(format!("cannot open the lock file {}", path.display()), e))?;
        match f.try_lock() {
            Ok(()) => Ok(WriterLock { _file: f }),
            Err(TryLockError::WouldBlock) => Err(StoreError::AlreadyOpen { path: dir.to_path_buf() }),
            Err(TryLockError::Error(e)) => Err(StoreError::io(format!("cannot lock {}", path.display()), e)),
        }
    }
}
