//! The daily safety copy (data-format 1.3 and 5.5): made with SQLite's online backup into a keyed file
//! in `safety/`, named `pulse3-YYYY-MM-DD.db`, the last 7 kept. And the way back: when the data file is damaged,
//! the newest safety copy that opens and passes its check takes its place.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, backup};

use crate::civil::{day_text, parse_day_text};
use crate::error::{Result, StoreError, sql};
use crate::keyfile::Key;
use crate::store::{
    DB_NAME, FORMAT_VERSION, OpenParams, Probe, ProbeError, Store, apply_key, open_keyed, probe, quick_check,
};
use crate::types::When;

pub const SAFETY_DIR: &str = "safety";
/// How many daily copies are kept.
pub const COPIES_KEPT: usize = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyCopy {
    /// The local day of the copy.
    pub day: i64,
    pub path: PathBuf,
}

fn copy_name(day: i64) -> String {
    format!("pulse3-{}.db", day_text(day))
}

fn parse_copy_name(name: &str) -> Option<i64> {
    let inner = name.strip_prefix("pulse3-")?.strip_suffix(".db")?;
    parse_day_text(inner)
}

/// The safety copies in the folder, newest first.
pub fn list_copies(dir: &Path) -> Vec<SafetyCopy> {
    let mut v: Vec<SafetyCopy> = match fs::read_dir(dir.join(SAFETY_DIR)) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                parse_copy_name(&name).map(|day| SafetyCopy { day, path: e.path() })
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    v.sort_by(|a, b| b.day.cmp(&a.day));
    v
}

impl Store {
    /// The safety copies of this folder, newest first.
    pub fn safety_copies(&self) -> Vec<SafetyCopy> {
        list_copies(&self.dir)
    }

    /// Make the daily copy if today's is not made yet (`meta.last_copy_day` is not today).
    pub fn daily_safety_copy_if_due(&mut self, when: &When) -> Result<Option<PathBuf>> {
        let last = crate::store::meta_int(&self.reader.conn, "last_copy_day")?.unwrap_or(0);
        if last == when.today && self.safety_copies().iter().any(|c| c.day == when.today) {
            return Ok(None);
        }
        self.make_safety_copy(when).map(Some)
    }

    /// Make the copy of today now (replacing a copy of the same day), keep the newest 7, and note the day.
    /// Online backup: the writer may go on after the call. The copy is a keyed file with no WAL file.
    pub fn make_safety_copy(&mut self, when: &When) -> Result<PathBuf> {
        let sdir = self.dir.join(SAFETY_DIR);
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(&sdir).map_err(|e| StoreError::io(format!("cannot make {}", sdir.display()), e))?;
        let name = copy_name(when.today);
        let part = sdir.join(format!("{name}.part"));
        let fin = sdir.join(&name);
        let _ = fs::remove_file(&part);
        {
            let mut dst = Connection::open(&part).map_err(|e| StoreError::sql("cannot make the safety copy", e))?;
            apply_key(&dst, &self.key).map_err(sql("key the safety copy"))?;
            {
                let bk = backup::Backup::new(&self.reader.conn, &mut dst).map_err(sql("start the backup"))?;
                bk.run_to_completion(256, Duration::from_millis(0), None).map_err(sql("run the backup"))?;
            }
            // A WAL-mode copy would leave `-wal` and `-shm` files beside it: make it a single file.
            let mode: String = dst
                .query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))
                .map_err(sql("end WAL mode of the copy"))?;
            if !mode.eq_ignore_ascii_case("delete") {
                return Err(StoreError::Damaged {
                    path: part.clone(),
                    detail: format!("journal_mode of the copy is '{mode}'"),
                });
            }
            quick_check(&dst).map_err(|detail| StoreError::Damaged { path: part.clone(), detail })?;
            dst.close().map_err(|(_, e)| StoreError::sql("close the safety copy", e))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&part, fs::Permissions::from_mode(0o600))
                .map_err(|e| StoreError::io("cannot set the mode of the safety copy", e))?;
        }
        // Opened for writing: on Windows FlushFileBuffers needs write access ("Access is denied" on a read-only handle).
        fs::OpenOptions::new()
            .write(true)
            .open(&part)
            .and_then(|f| f.sync_all())
            .map_err(|e| StoreError::io("cannot flush the safety copy", e))?;
        if fin.exists() {
            fs::remove_file(&fin).map_err(|e| StoreError::io("cannot replace the old copy of today", e))?;
        }
        fs::rename(&part, &fin).map_err(|e| StoreError::io("cannot finish the safety copy", e))?;
        for old in list_copies(&self.dir).into_iter().skip(COPIES_KEPT) {
            fs::remove_file(&old.path)
                .map_err(|e| StoreError::io(format!("cannot remove the old copy {}", old.path.display()), e))?;
        }
        let (today, at_ms) = (when.today, when.now_ms);
        self.transaction(|t| {
            t.set_meta_int("last_copy_day", today)?;
            // The moment of the copy, for `settings.get`.
            t.set_meta_int("last_copy_ms", at_ms)
        })?;
        Ok(fin)
    }

    /// Remove safety copy files: all of them, or only the one of one day. Also removes a half-made `.part` file.
    pub(crate) fn remove_safety_copies(&self, only_day: Option<i64>) -> Result<usize> {
        let mut n = 0;
        for c in list_copies(&self.dir) {
            if only_day.is_none_or(|d| d == c.day) {
                fs::remove_file(&c.path)
                    .map_err(|e| StoreError::io(format!("cannot remove the safety copy {}", c.path.display()), e))?;
                n += 1;
            }
        }
        if let Ok(rd) = fs::read_dir(self.dir.join(SAFETY_DIR)) {
            for e in rd.filter_map(|e| e.ok()) {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.ends_with(".part") {
                    let _ = fs::remove_file(e.path());
                } else if name.starts_with(crate::backup::BEFORE_RESTORE_PREFIX) {
                    // The copy that a restore kept holds the data of before it: a delete removes it too.
                    fs::remove_file(e.path())
                        .map_err(|e| StoreError::io(format!("cannot remove the safety copy {name}"), e))?;
                    n += 1;
                }
            }
        }
        Ok(n)
    }
}

/// Is this copy good: it opens with the key, has format number 2, and passes `quick_check`?
fn copy_is_good(path: &Path, key: &Key) -> bool {
    match probe(path, key) {
        Ok(Probe { user_version, .. }) if user_version == FORMAT_VERSION => {}
        Ok(_) | Err(ProbeError::KeyDoesNotFit) | Err(ProbeError::Other(_)) => return false,
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    match open_keyed(path, key, flags) {
        Ok(c) => quick_check(&c).is_ok(),
        Err(_) => false,
    }
}

/// The way back: the data file is damaged. Find the newest safety copy that is good, keep the damaged
/// file under another name (`pulse3.db.damaged-<ms>`, with its `-wal` and `-shm`), and put a copy of the safety
/// file in its place. Nothing is changed unless a good copy is found. Returns the name of the copy, or None when
/// there is no safety copy at all.
pub(crate) fn restore_main_from_copy(dir: &Path, p: &OpenParams) -> Result<Option<String>> {
    let copies = list_copies(dir);
    if copies.is_empty() {
        return Ok(None);
    }
    let keys: Vec<Key> = match p.fixed_key {
        Some(k) => vec![k],
        None => [crate::keyfile::KEY_NAME, crate::keyfile::KEY_BAK_NAME]
            .iter()
            .filter_map(|n| crate::keyfile::read_key_file(&dir.join(n)).ok())
            .collect(),
    };
    let mut tried = Vec::new();
    for c in &copies {
        tried.push(c.path.display().to_string());
        if keys.iter().any(|k| copy_is_good(&c.path, k)) {
            let main = dir.join(DB_NAME);
            let stamp = p.now_ms;
            for suffix in ["", "-wal", "-shm"] {
                let from = dir.join(format!("{DB_NAME}{suffix}"));
                if from.exists() {
                    let to = dir.join(format!("{DB_NAME}{suffix}.damaged-{stamp}"));
                    fs::rename(&from, &to).map_err(|e| {
                        StoreError::io(format!("cannot move the damaged file {} aside", from.display()), e)
                    })?;
                }
            }
            let tmp = dir.join(format!("{DB_NAME}.new"));
            fs::copy(&c.path, &tmp).map_err(|e| StoreError::io("cannot copy the safety copy", e))?;
            fs::OpenOptions::new()
                .write(true)
                .open(&tmp)
                .and_then(|f| f.sync_all())
                .map_err(|e| StoreError::io("cannot flush the restored file", e))?;
            fs::rename(&tmp, &main).map_err(|e| StoreError::io("cannot put the safety copy in place", e))?;
            return Ok(Some(copy_name(c.day)));
        }
    }
    Err(StoreError::NoGoodSafetyCopy { tried })
}
