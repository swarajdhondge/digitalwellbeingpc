//! The log line of an opened click target. The system test of the alerts clicks a toast and reads this file to see
//! which target the shell opened. A line holds a moment and the target name, and nothing else: a target is a name of the
//! door (`show_only`, `today`, `break_overlay`,...), never usage data.
//!
//! The file is `shell.log` in the folder `logs` of the data folder, one line for each event, appended:
//! `<unix ms> opened <target>` when the shell opens a target (from `--open`, from a second start, from a click), and
//! `<unix ms> due <target>` when a second start only says that an overlay is due (a shell that runs shows it itself).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The folder inside the data folder (the same as the log of the service).
pub const LOG_DIR: &str = "logs";
pub const FILE: &str = "shell.log";
/// The log of how the shell lives and ends (`start`, the reason of each early return, a panic, the exit of the event loop).
/// A file of its own, so a room that waits for the next line of `shell.log` is not given a line of this one.
pub const LIFE_FILE: &str = "shell-life.log";

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(LOG_DIR).join(FILE)
}

/// The text of one line, with no line feed.
pub fn line(unix_ms: u128, what: &str, target: &str) -> String {
    format!("{unix_ms} {what} {target}")
}

/// Append one line. `what` is `opened` or `due`.
pub fn write(data_dir: &Path, what: &str, target: &str) -> io::Result<()> {
    let file = path(data_dir);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let mut f = OpenOptions::new().create(true).append(true).open(file)?;
    writeln!(f, "{}", line(now, what, target))
}

/// One line of the life log: `<unix ms> pid<N> <what> <detail>`. A fault goes to the error output and never stops the shell.
pub fn life(what: &str, detail: &str) {
    let Ok(dir) = crate::config::data_dir() else { return };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let file = dir.join(LOG_DIR).join(LIFE_FILE);
    let result = file.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| {
        let mut f = OpenOptions::new().create(true).append(true).open(&file)?;
        writeln!(f, "{now} pid{} {what} {}", std::process::id(), detail.replace('\n', " "))
    });
    if let Err(e) = result {
        eprintln!("pulse-shell: the life log line could not be written: {e}");
    }
}

/// Append one line to the log of this user; a fault goes to the error output and never stops the shell.
pub fn note(what: &str, target: &str) {
    match crate::config::data_dir() {
        Ok(dir) => {
            if let Err(e) = write(&dir, what, target) {
                eprintln!("pulse-shell: the log line of the opened target could not be written: {e}");
            }
        }
        Err(e) => eprintln!("pulse-shell: the data folder was not found for the log line: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_a_moment_and_a_target_name_only() {
        assert_eq!(line(1797150000000, "opened", "break_overlay"), "1797150000000 opened break_overlay");
    }

    #[test]
    fn lines_are_appended_in_the_log_folder() {
        let dir = std::env::temp_dir().join(format!("pulse-shell-opened-{}", std::process::id()));
        write(&dir, "opened", "today").expect("first line");
        write(&dir, "due", "focus_overlay").expect("second line");
        let text = fs::read_to_string(path(&dir)).expect("read the log");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with(" opened today"), "{lines:?}");
        assert!(lines[1].ends_with(" due focus_overlay"), "{lines:?}");
        assert!(path(&dir).starts_with(dir.join("logs")));
    }
}
