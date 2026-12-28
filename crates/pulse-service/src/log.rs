//! The log of the service (port of `Services/LogService.cs` of 2.x checklist rows 182 to 185).
//!
//! One file for each day, `logs/pulse-YYYY-MM-DD.log` in the data folder (data-format 1.3), the files of the last
//! 7 days, and the last 200 lines in memory. The line format is that of 2.x: `[yyyy-MM-dd HH:mm:ss] [Level] text`.
//!
//! Rule D7 (door section G): a log line never holds usage data (an app name, a site, a window title, a time of use,
//! or a number that comes from them). The callers of this module give only fault texts, call names, kinds and
//! sizes. A test sends every example of the door with a marker app name and searches the files for it.

use pulse_core::time::{floor_div, format_local, MS_PER_DAY};
use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The folder inside the data folder.
pub const LOG_DIR: &str = "logs";
/// The days that the files are kept.
pub const KEEP_DAYS: i64 = 7;
/// The lines kept in memory (2.x `RingBufferSize`).
pub const RING_SIZE: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

impl Level {
    fn word(self) -> &'static str {
        match self {
            Level::Info => "Info",
            Level::Warning => "Warning",
            Level::Error => "Error",
        }
    }
}

/// Where the log gets the time of a line: UTC milliseconds and the offset of the zone, in minutes.
pub type Stamper = Box<dyn Fn() -> (i64, i32) + Send + Sync>;

pub struct Logger {
    dir: PathBuf,
    stamp: Stamper,
    ring: Mutex<VecDeque<String>>,
    file_lock: Mutex<()>,
}

impl Logger {
    /// Make the log folder and remove the files older than 7 days (2.x `PurgeOldLogs`, by the time of the last
    /// write). A folder that cannot be made does not stop the service: the lines still go to the memory buffer
    /// and the failure is the first line of it.
    pub fn open(data_dir: &Path, stamp: Stamper) -> Logger {
        let dir = data_dir.join(LOG_DIR);
        let log = Logger { dir, stamp, ring: Mutex::new(VecDeque::new()), file_lock: Mutex::new(()) };
        // The log folder is private to the account of the service (system mode: other users may enter the data folder).
        let mut folder = fs::DirBuilder::new();
        folder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        match folder.create(&log.dir) {
            Ok(()) => log.purge_old(),
            Err(e) => log.push_ring(format!("[log] cannot make the log folder: {e}")),
        }
        log.info("log started");
        log
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn day_and_time(&self) -> (i64, String) {
        let (utc, off) = (self.stamp)();
        let local_day = floor_div(utc + i64::from(off) * 60_000, MS_PER_DAY);
        let text = format_local(utc, off);
        // "2026-12-12T09:00:00+01:00" -> "2026-12-12 09:00:00"
        (local_day, text[..19].replace('T', " "))
    }

    /// The file of the current day.
    pub fn current_path(&self) -> PathBuf {
        let (day, _) = self.day_and_time();
        self.dir.join(format!("pulse-{}.log", pulse_core::time::format_day(day)))
    }

    pub fn info(&self, text: &str) {
        self.write(Level::Info, text);
    }

    pub fn warning(&self, text: &str) {
        self.write(Level::Warning, text);
    }

    /// An error line, with the fault that caused it when there is one.
    pub fn error(&self, text: &str, fault: Option<&dyn std::error::Error>) {
        match fault {
            Some(f) => self.write(Level::Error, &format!("{text}: {f}")),
            None => self.write(Level::Error, text),
        }
    }

    fn write(&self, level: Level, text: &str) {
        let (_, clock) = self.day_and_time();
        let line = format!("[{clock}] [{}] {text}", level.word());
        let path = self.current_path();
        {
            let _g = self.file_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut options = fs::OpenOptions::new();
            options.create(true).append(true);
            // The log names the calls and the errors of one user: no other user reads it (door A).
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let result = options.open(&path).and_then(|mut f| {
                f.write_all(line.as_bytes())?;
                f.write_all(b"\n")
            });
            if let Err(e) = result {
                // A log that cannot be written must not stop the service. The line stays in the memory buffer.
                self.push_ring(format!("[log] cannot write {}: {e}", path.display()));
            }
        }
        self.push_ring(line);
    }

    fn push_ring(&self, line: String) {
        let mut ring = self.ring.lock().unwrap_or_else(|e| e.into_inner());
        ring.push_back(line);
        while ring.len() > RING_SIZE {
            ring.pop_front();
        }
    }

    /// The most recent lines, oldest first, at most 200 (2.x `GetRecentLines`).
    pub fn recent_lines(&self) -> Vec<String> {
        self.ring.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }

    fn purge_old(&self) {
        let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(KEEP_DAYS as u64 * 86_400);
        let Ok(rd) = fs::read_dir(&self.dir) else { return };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("pulse-") && name.ends_with(".log")) {
                continue;
            }
            let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < cutoff);
            if old {
                if let Err(e) = fs::remove_file(entry.path()) {
                    self.push_ring(format!("[log] cannot remove an old log file: {e}"));
                }
            }
        }
    }

    /// The names of the log files of the last 7 days, oldest first (for `logs.export`).
    pub fn files(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(&self.dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("pulse-") && n.ends_with(".log"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }
}
