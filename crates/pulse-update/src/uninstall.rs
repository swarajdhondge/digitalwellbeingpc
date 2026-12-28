//! The uninstaller (and P14): what each of the three choices removes.
//!
//! - **Remove everything**: the whole Pulse 3 data folder (`%LocalAppData%\Pulse3`). After it the person is asked once "also
//!   delete my Pulse 2 data?" (P14, `Choice::AllAndPulse2`); the answer is "no" unless they say yes.
//! - **Keep my data**: nothing of the data folder.
//! - **Let me pick**: History and settings (the data file and the key), Daily safety copies, Log files.
//!
//! Whatever the choice, Pulse removes its own entries outside the folders (the Run value `Pulse`, the notification
//! identity and the click activator under `HKCU\Software\Classes`, the PATH entry) and Update.exe removes the program folder.
//! The Pulse 2.x folders are on no list of `remove_data`: it gets one folder, and refuses a folder that is not named `Pulse3`.
//! Only `remove_pulse2_folders`, after a deliberate yes, removes them.

use std::io;
use std::path::{Path, PathBuf};

/// The name of the data folder of Pulse 3 on Windows (`%LocalAppData%\Pulse3`).
pub const DATA_FOLDER_NAME: &str = "Pulse3";
/// The name of the data folder of Pulse 3 on macOS (`~/Library/Application Support/Pulse`). There is no Pulse 2.x on a Mac, so the
/// name `Pulse` holds no data of another version there.
pub const MAC_DATA_FOLDER_NAME: &str = "Pulse";

/// The Run value of the user (2.x name; the same value is the start-at-login entry of Pulse 3).
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "Pulse";
/// The notification identity and the click activator that the helper writes (`pulse-sys-windows/src/win/toast.rs`).
pub const NOTIFICATION_KEYS: [&str; 2] = [r"Software\Classes\AppUserModelId\Pulse.Pulse3", r"Software\Classes\CLSID\{7C5A0E3B-2D41-4F6A-9B1E-583D0A6CF294}"];
/// The environment key of the user and its value that holds the PATH.
pub const ENVIRONMENT_KEY: &str = "Environment";
pub const PATH_VALUE: &str = "Path";

/// The items of the list "Let me pick".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pick {
    /// The data file, the key and its copy: "History and settings".
    pub history: bool,
    /// The folder `safety\`: "Daily safety copies".
    pub safety: bool,
    /// The folder `logs\`: "Log files".
    pub logs: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Remove everything.
    All,
    /// Remove everything, and also the Pulse 2 data (the person said yes to the one question of P14).
    AllAndPulse2,
    /// Keep my data. Also the answer when nobody answers (a closed window, no screen, a silent uninstall).
    Keep,
    /// Let me pick.
    Pick(Pick),
}

impl Choice {
    /// A choice that a test gives in the text of `PULSE_TEST_UNINSTALL_CHOICE`: `all`, `all+pulse2`, `keep` or `pick:history,safety,logs` (any of
    /// the three words). A text that is not known gives `None`.
    pub fn parse_test(text: &str) -> Option<Choice> {
        let t = text.trim().to_ascii_lowercase();
        match t.as_str() {
            "all" => Some(Choice::All),
            "all+pulse2" => Some(Choice::AllAndPulse2),
            "keep" => Some(Choice::Keep),
            _ => {
                let list = t.strip_prefix("pick:")?;
                let mut p = Pick::default();
                for w in list.split(',').map(str::trim).filter(|w| !w.is_empty()) {
                    match w {
                        "history" => p.history = true,
                        "safety" => p.safety = true,
                        "logs" => p.logs = true,
                        _ => return None,
                    }
                }
                Some(Choice::Pick(p))
            }
        }
    }
}

/// Which top-level entries of the data folder a choice removes. `entries` are the names inside the folder.
pub fn entries_to_remove(choice: Choice, entries: &[String]) -> Vec<String> {
    let is_safety = |n: &str| n.eq_ignore_ascii_case("safety");
    let is_logs = |n: &str| n.eq_ignore_ascii_case("logs");
    entries
        .iter()
        .filter(|n| match choice {
            Choice::All | Choice::AllAndPulse2 => true,
            Choice::Keep => false,
            Choice::Pick(p) => {
                if is_safety(n) {
                    p.safety
                } else if is_logs(n) {
                    p.logs
                } else {
                    p.history
                }
            }
        })
        .cloned()
        .collect()
}

/// What `remove_data` did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub removed: Vec<String>,
    pub failed: Vec<(String, String)>,
    /// The data folder itself is gone (every entry was removed and the folder was empty).
    pub folder_removed: bool,
}

/// Remove what `choice` says from the data folder. The folder must be named `Pulse3` (Windows). An entry that cannot be removed is
/// reported and the rest goes on (a log file that is still open must not stop the uninstall). A symbolic link or a junction
/// is removed as a link, never followed.
pub fn remove_data(data_dir: &Path, choice: Choice) -> io::Result<Report> {
    remove_data_named(data_dir, DATA_FOLDER_NAME, choice)
}

/// The same for a data folder with another name: the Mac folder is `Pulse` (`MAC_DATA_FOLDER_NAME`). A folder with any other name
/// is refused, so a list can never reach a folder that is not the data folder of Pulse 3.
pub fn remove_data_named(data_dir: &Path, folder_name: &str, choice: Choice) -> io::Result<Report> {
    let name = data_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !name.eq_ignore_ascii_case(folder_name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("refused: {} is not a folder named {folder_name}", data_dir.display())));
    }
    let mut report = Report::default();
    if !data_dir.is_dir() {
        return Ok(report);
    }
    let names: Vec<String> = std::fs::read_dir(data_dir)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    for n in entries_to_remove(choice, &names) {
        let path: PathBuf = data_dir.join(&n);
        let meta = std::fs::symlink_metadata(&path);
        let res = match meta {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => std::fs::remove_dir_all(&path),
            Ok(m) if m.is_dir() => std::fs::remove_dir(&path),
            Ok(_) => std::fs::remove_file(&path),
            Err(e) => Err(e),
        };
        match res {
            Ok(()) => report.removed.push(n),
            Err(e) => report.failed.push((n, e.to_string())),
        }
    }
    // An empty folder is not data: it goes when nothing else is left in it.
    if choice != Choice::Keep && std::fs::remove_dir(data_dir).is_ok() {
        report.folder_removed = true;
    }
    Ok(report)
}

/// The names of the Pulse 2 data folders under `%LocalAppData%` (2.x: `Pulse`, and `Digital Wellbeing` of 2.0.0 and older).
pub const PULSE2_FOLDER_NAMES: [&str; 2] = ["Pulse", "Digital Wellbeing"];
/// The data file of Pulse 3. A folder that holds it is not a Pulse 2 folder and is never removed.
const PULSE3_DB_NAME: &str = "pulse3.db";

/// The Pulse 2 folders that exist under `local_app_data`.
pub fn pulse2_folders(local_app_data: &Path) -> Vec<PathBuf> {
    PULSE2_FOLDER_NAMES.iter().map(|n| local_app_data.join(n)).filter(|p| p.is_dir()).collect()
}

/// "Also delete my Pulse 2 data", after a yes: remove the Pulse 2 folders. A folder that holds the data file of Pulse 3 is
/// refused (nothing is removed then). Returns the folders that were removed.
pub fn remove_pulse2_folders(folders: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    for f in folders {
        if f.join(PULSE3_DB_NAME).exists() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("refused: {} holds the data of Pulse 3", f.display())));
        }
    }
    let mut done = Vec::new();
    for f in folders.iter().filter(|f| f.is_dir()) {
        std::fs::remove_dir_all(f)?;
        done.push(f.clone());
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_folder(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("pulse-update-uninstall-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let d = base.join(DATA_FOLDER_NAME);
        std::fs::create_dir_all(d.join("safety")).unwrap();
        std::fs::create_dir_all(d.join("logs")).unwrap();
        for f in ["pulse3.db", "pulse3.db-wal", "pulse.key", "pulse.key.bak", "safety/pulse3-2026-12-14.db", "logs/pulse-2026-12-14.log"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        d
    }

    fn left(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn remove_everything_removes_the_data_folder() {
        let d = data_folder("all");
        let r = remove_data(&d, Choice::All).unwrap();
        assert!(r.failed.is_empty(), "{r:?}");
        assert!(r.folder_removed && !d.exists());
        std::fs::remove_dir_all(d.parent().unwrap()).ok();
    }

    #[test]
    fn keep_my_data_removes_nothing_from_the_data_folder() {
        let d = data_folder("keep");
        let r = remove_data(&d, Choice::Keep).unwrap();
        assert_eq!(r, Report::default());
        assert_eq!(left(&d), ["logs", "pulse.key", "pulse.key.bak", "pulse3.db", "pulse3.db-wal", "safety"]);
        std::fs::remove_dir_all(d.parent().unwrap()).ok();
    }

    #[test]
    fn let_me_pick_removes_only_the_items_that_were_picked() {
        let d = data_folder("pick");
        remove_data(&d, Choice::Pick(Pick { logs: true, ..Pick::default() })).unwrap();
        assert_eq!(left(&d), ["pulse.key", "pulse.key.bak", "pulse3.db", "pulse3.db-wal", "safety"], "only the logs went");
        remove_data(&d, Choice::Pick(Pick { history: true, ..Pick::default() })).unwrap();
        assert_eq!(left(&d), ["safety"], "the history and the key went, the safety copies stay");
        assert!(d.join("safety/pulse3-2026-12-14.db").is_file());
        let r = remove_data(&d, Choice::Pick(Pick { safety: true, ..Pick::default() })).unwrap();
        assert!(r.folder_removed, "an empty data folder goes too");
        std::fs::remove_dir_all(d.parent().unwrap()).ok();
    }

    #[test]
    fn a_folder_that_is_not_named_pulse3_is_refused_so_pulse_2_cannot_be_on_a_list() {
        let base = std::env::temp_dir().join(format!("pulse-update-uninstall-refuse-{}", std::process::id()));
        let pulse2 = base.join("Pulse");
        std::fs::create_dir_all(&pulse2).unwrap();
        std::fs::write(pulse2.join("digital_wellbeing.db"), b"old data").unwrap();
        assert!(remove_data(&pulse2, Choice::All).is_err());
        assert!(pulse2.join("digital_wellbeing.db").is_file());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_data_folder_that_is_not_there_is_not_an_error() {
        let d = std::env::temp_dir().join(format!("pulse-update-uninstall-none-{}", std::process::id())).join(DATA_FOLDER_NAME);
        assert_eq!(remove_data(&d, Choice::All).unwrap(), Report::default());
    }

    #[test]
    fn the_test_choice_is_read_from_its_text() {
        assert_eq!(Choice::parse_test("all"), Some(Choice::All));
        assert_eq!(Choice::parse_test(" KEEP "), Some(Choice::Keep));
        assert_eq!(Choice::parse_test("pick:history, logs"), Some(Choice::Pick(Pick { history: true, safety: false, logs: true })));
        assert_eq!(Choice::parse_test("pick:"), Some(Choice::Pick(Pick::default())));
        assert_eq!(Choice::parse_test("pick:everything"), None);
        assert_eq!(Choice::parse_test("delete it all"), None);
    }

    #[test]
    fn remove_everything_and_pulse_2_removes_the_pulse_3_data_the_same_way_and_the_pulse_2_folders_only_by_their_own_call() {
        let d = data_folder("all2");
        let base = d.parent().unwrap().to_path_buf();
        let p2 = base.join("Pulse");
        std::fs::create_dir_all(&p2).unwrap();
        std::fs::write(p2.join("digital_wellbeing.db"), b"old").unwrap();
        assert_eq!(Choice::parse_test("all+pulse2"), Some(Choice::AllAndPulse2));
        remove_data(&d, Choice::AllAndPulse2).unwrap();
        assert!(!d.exists() && p2.join("digital_wellbeing.db").is_file(), "remove_data never touches the Pulse 2 folder");
        assert_eq!(pulse2_folders(&base), [p2.clone()]);
        assert_eq!(remove_pulse2_folders(&pulse2_folders(&base)).unwrap(), [p2.clone()]);
        assert!(!p2.exists());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_folder_with_the_pulse_3_file_is_not_a_pulse_2_folder() {
        let base = std::env::temp_dir().join(format!("pulse-update-uninstall-p3in-{}", std::process::id()));
        let f = base.join("Pulse");
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("pulse3.db"), b"x").unwrap();
        assert!(remove_pulse2_folders(&[f.clone()]).is_err());
        assert!(f.join("pulse3.db").is_file());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn the_lists_follow_the_names_of_the_items() {
        let names: Vec<String> = ["pulse3.db", "pulse.key", "Safety", "LOGS", "other.bin"].map(String::from).to_vec();
        assert_eq!(entries_to_remove(Choice::Pick(Pick { history: true, ..Pick::default() }), &names), ["pulse3.db", "pulse.key", "other.bin"]);
        assert_eq!(entries_to_remove(Choice::Pick(Pick { safety: true, logs: true, history: false }), &names), ["Safety", "LOGS"]);
        assert_eq!(entries_to_remove(Choice::All, &names).len(), 5);
        assert!(entries_to_remove(Choice::Keep, &names).is_empty());
    }
}
