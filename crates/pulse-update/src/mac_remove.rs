//! "Remove Pulse" on the Mac. A Mac app has no uninstaller, so the program offers the removal itself (P14): the
//! person chooses what happens to the data (the same three choices as on Windows), then Pulse removes what it put on the Mac.
//!
//! What Pulse 3 puts on a Mac in the light version (user mode): the app bundle, the data folder
//! `~/Library/Application Support/Pulse` (the packages of an update are inside it, in `updates/`), and the login item of the
//! user. Nothing else. This code removes exactly those, and only those, so a scan finds no Pulse file after a
//! "remove everything" (the intent check of the card).
//!
//! Plain `std`. The caller stops the programs first (the service, the helper, the shell) and removes the bundle last.

use crate::uninstall::{self, Choice, MAC_DATA_FOLDER_NAME};
use std::io;
use std::path::{Path, PathBuf};

/// The name of the folder inside the data folder where the packages of an update wait. It is not data: every choice removes it.
pub const UPDATES_FOLDER: &str = "updates";
/// The bundle id of Pulse.app (`spec/system-part.md`, "macOS names").
pub const BUNDLE_ID: &str = "com.digitalwellbeingpc.pulse";
/// The bundle id of `Pulse Helper.app` (installer/macos/make-helper-bundle.sh): macOS makes a cache folder under this id too.
pub const HELPER_BUNDLE_ID: &str = "com.digitalwellbeingpc.pulse.helper";
/// The label of the login item (a LaunchAgent of the user) and its file name without `.plist`. The same text as
/// `LABEL` in `pulse-service/src/os/launch_agent.rs`, which writes the file.
pub const LOGIN_ITEM_LABEL: &str = "com.digitalwellbeingpc.pulse.login";

/// `~/Library/Application Support/Pulse`.
pub fn data_dir_of(home: &Path) -> PathBuf {
    home.join("Library").join("Application Support").join(MAC_DATA_FOLDER_NAME)
}

/// `~/Library/LaunchAgents/com.digitalwellbeingpc.pulse.login.plist`: the login item of the user.
pub fn login_item_of(home: &Path) -> PathBuf {
    home.join("Library").join("LaunchAgents").join(format!("{LOGIN_ITEM_LABEL}.plist"))
}

/// What the system makes for the app when the main screen has been opened: the cache and the data of the system web view, found by
/// the scan of the test machine. Not data of the person; every choice removes them. Only paths named by our bundle id.
pub fn web_view_files_of(home: &Path, temp_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let lib = home.join("Library");
    // `temp_dirs`: the per-user temp and cache folders of the system (`getconf DARWIN_USER_TEMP_DIR`, `DARWIN_USER_CACHE_DIR`).
    let mut v: Vec<PathBuf> = temp_dirs.iter().flat_map(|d| [d.join(BUNDLE_ID), d.join(HELPER_BUNDLE_ID)]).collect();
    v.extend([
        lib.join("Caches").join(BUNDLE_ID),
        lib.join("Caches").join(HELPER_BUNDLE_ID),
        lib.join("WebKit").join(BUNDLE_ID),
        lib.join("HTTPStorages").join(BUNDLE_ID),
        lib.join("Saved Application State").join(format!("{BUNDLE_ID}.savedState")),
        lib.join("Preferences").join(format!("{BUNDLE_ID}.plist")),
    ]);
    v
}

/// Where the packages of an update are kept: inside the data folder, so nothing lies in a temp folder or in `~/Library/Caches`.
pub fn packages_dir_of(data_dir: &Path) -> PathBuf {
    data_dir.join(UPDATES_FOLDER)
}

/// What the removal did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MacReport {
    pub removed: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub data: uninstall::Report,
}

/// Remove a file or a folder, never following a link. A thing that is not there is fine.
fn remove_any(path: &Path, report: &mut MacReport) {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => report.failed.push((path.to_path_buf(), e.to_string())),
        Ok(m) => {
            let res = if m.is_dir() && !m.file_type().is_symlink() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
            match res {
                Ok(()) => report.removed.push(path.to_path_buf()),
                Err(e) => report.failed.push((path.to_path_buf(), e.to_string())),
            }
        }
    }
}

/// Remove what Pulse put outside its data folder (every choice), then the data that `choice` names, then the app bundle.
/// `bundle` is the `Pulse.app` folder; it must end in `.app` (anything else is refused and noted).
pub fn remove_pulse(home: &Path, temp_dirs: &[PathBuf], bundle: Option<&Path>, choice: Choice) -> MacReport {
    let mut report = MacReport::default();
    let data_dir = data_dir_of(home);
    remove_any(&login_item_of(home), &mut report);
    for p in web_view_files_of(home, temp_dirs) {
        remove_any(&p, &mut report);
    }
    remove_any(&packages_dir_of(&data_dir), &mut report);
    match uninstall::remove_data_named(&data_dir, MAC_DATA_FOLDER_NAME, choice) {
        Ok(r) => report.data = r,
        Err(e) => report.failed.push((data_dir.clone(), e.to_string())),
    }
    if let Some(b) = bundle {
        if b.extension().is_some_and(|e| e == "app") {
            remove_any(b, &mut report);
        } else {
            report.failed.push((b.to_path_buf(), "refused: not an app bundle".to_string()));
        }
    }
    report
}

/// The `.app` folder that holds the program `exe` (`Pulse.app/Contents/MacOS/pulse-app`), or `None` for a program that is not in a
/// bundle (a development build).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    exe.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uninstall::Pick;

    fn home(tag: &str) -> PathBuf {
        let h = std::env::temp_dir().join(format!("pulse-update-macremove-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&h).ok();
        let d = data_dir_of(&h);
        std::fs::create_dir_all(d.join("logs")).unwrap();
        std::fs::create_dir_all(d.join("updates")).unwrap();
        for f in ["pulse3.db", "pulse.key", "logs/a.log", "updates/Pulse-3.1.0-osx-full.nupkg"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        std::fs::create_dir_all(h.join("Library/LaunchAgents")).unwrap();
        std::fs::write(login_item_of(&h), b"plist").unwrap();
        std::fs::create_dir_all(h.join("Library/Caches").join(BUNDLE_ID).join("WebKit")).unwrap();
        std::fs::create_dir_all(h.join("Library/WebKit").join(BUNDLE_ID)).unwrap();
        // Things that are not Pulse's must stay.
        std::fs::write(h.join("Library/LaunchAgents/other.plist"), b"other").unwrap();
        std::fs::create_dir_all(h.join("Library/Application Support/Other")).unwrap();
        std::fs::create_dir_all(h.join("Applications/Pulse.app/Contents/MacOS")).unwrap();
        std::fs::write(h.join("Applications/Pulse.app/Contents/MacOS/pulse-app"), b"x").unwrap();
        h
    }

    #[test]
    fn remove_everything_leaves_no_pulse_file_and_no_other_file_is_touched() {
        let h = home("all");
        // The per-user cache folder of the system holds a folder for each bundle id that ran (window 2026-12-22: com.digitalwellbeingpc.pulse.helper stayed).
        let tmp = h.join("var-folders-C");
        std::fs::create_dir_all(tmp.join(HELPER_BUNDLE_ID)).unwrap();
        std::fs::create_dir_all(tmp.join("com.apple.other")).unwrap();
        let r = remove_pulse(&h, &[tmp.clone()], Some(&h.join("Applications/Pulse.app")), Choice::All);
        assert!(!tmp.join(HELPER_BUNDLE_ID).exists() && tmp.join("com.apple.other").is_dir(), "the helper's cache folder goes, others stay");
        assert!(r.failed.is_empty(), "{r:?}");
        assert!(login_item_of(&h).ends_with("Library/LaunchAgents/com.digitalwellbeingpc.pulse.login.plist"), "the file the service writes");
        assert!(!data_dir_of(&h).exists() && !login_item_of(&h).exists() && !h.join("Applications/Pulse.app").exists());
        assert!(h.join("Library/LaunchAgents/other.plist").is_file() && h.join("Library/Application Support/Other").is_dir());
        assert!(!h.join("Library/Caches").join(BUNDLE_ID).exists() && !h.join("Library/WebKit").join(BUNDLE_ID).exists(), "the web view files go too");
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn keep_my_data_leaves_only_the_data_folder_without_the_update_packages() {
        let h = home("keep");
        let r = remove_pulse(&h, &[], Some(&h.join("Applications/Pulse.app")), Choice::Keep);
        assert!(r.failed.is_empty(), "{r:?}");
        let d = data_dir_of(&h);
        assert!(d.join("pulse3.db").is_file() && d.join("pulse.key").is_file() && d.join("logs/a.log").is_file());
        assert!(!d.join("updates").exists() && !login_item_of(&h).exists() && !h.join("Applications/Pulse.app").exists());
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn let_me_pick_follows_the_pick() {
        let h = home("pick");
        remove_pulse(&h, &[], None, Choice::Pick(Pick { logs: true, ..Pick::default() }));
        let d = data_dir_of(&h);
        assert!(d.join("pulse3.db").is_file() && !d.join("logs").exists());
        assert!(h.join("Applications/Pulse.app").is_dir(), "no bundle was given, so none is removed");
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn a_folder_that_is_not_an_app_bundle_is_refused() {
        let h = home("refuse");
        let r = remove_pulse(&h, &[], Some(&h.join("Library")), Choice::Keep);
        assert_eq!(r.failed.len(), 1);
        assert!(h.join("Library/LaunchAgents/other.plist").is_file());
        std::fs::remove_dir_all(&h).ok();
    }

    #[test]
    fn the_bundle_is_found_from_the_program() {
        assert_eq!(bundle_of(Path::new("/Users/a/Applications/Pulse.app/Contents/MacOS/pulse-app")), Some(PathBuf::from("/Users/a/Applications/Pulse.app")));
        assert_eq!(bundle_of(Path::new("/repo/target/debug/pulse-app")), None);
    }
}
