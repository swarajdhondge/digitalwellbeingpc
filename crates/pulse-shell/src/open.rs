//! What the main screen may ask the shell to open: the data folder, the log folder, the web addresses, and the
//! size of the data file. The page passes a word, never a path or an address: the shell holds the list, so a page (or an
//! injected script) cannot make the shell open anything else. The page does no file work of its own.
//!
//! The addresses are the ones that 2.6.0 opens (`SettingsView.xaml.cs`, `HelpView.xaml.cs`), `download` (the Store build sends the person
//! there for the full version) and `releases` (Linux: where a new version is). They are one list here so that the maintainer can change them in one place. Maintainer 2026-12-15: the
//! 2.6.0 ones stay.

use std::io;
use std::path::{Path, PathBuf};

use crate::config;

/// The web addresses a page may ask for, by word.
pub const LINKS: &[(&str, &str)] = &[
    ("website", "https://www.digitalwellbeingpc.com"),
    // The Microsoft Store build is the light version; the full version is a download from the website (Store policy: the app may not run an installer).
    ("download", "https://www.digitalwellbeingpc.com/download"),
    ("github", "https://github.com/swarajdhondge/digitalwellbeingpc"),
    // Linux: a new version is a package on the release page (no installer inside Pulse, no apt source).
    ("releases", "https://github.com/swarajdhondge/digitalwellbeingpc/releases/latest"),
    ("bugs", "https://github.com/swarajdhondge/digitalwellbeingpc/issues"),
    ("translation", "https://github.com/swarajdhondge/digitalwellbeingpc/issues/new?template=translation.yml"),
];

/// The folder a word names. `data` is the data folder of this user; `logs` is its `logs` folder (the service writes it).
pub fn folder_path(which: &str) -> Option<PathBuf> {
    match which {
        "data" => config::data_dir().ok(),
        "logs" => config::data_dir().ok().map(|d| d.join("logs")),
        _ => None,
    }
}

pub fn link_url(which: &str) -> Option<&'static str> {
    LINKS.iter().find(|(w, _)| *w == which).map(|(_, u)| *u)
}

/// The size in bytes of the data file in a data folder (the file `pulse3.db`; the safety copies and the log are not counted).
pub fn data_file_size_in(dir: &Path) -> io::Result<u64> {
    std::fs::metadata(dir.join("pulse3.db")).map(|m| m.len())
}

pub fn data_file_size() -> io::Result<u64> {
    data_file_size_in(&config::data_dir()?)
}

/// What the first screen says about the install: the program folder of the Velopack package (`null` when this
/// program does not run from one) and whether a Pulse 2 data folder is there. The page uses it for the installer's page 1.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InstallInfo {
    pub program_folder: Option<String>,
    pub pulse2_data: bool,
}

/// The install folder of the Velopack package for a program at `exe`: the folder that holds `current\` and `Update.exe`
/// (`%LocalAppData%\DigitalWellbeingPC`), or `None` when the program does not run from `...\DigitalWellbeingPC\current`.
pub fn program_folder_of(exe: &Path) -> Option<PathBuf> {
    let current = exe.parent()?;
    let root = current.parent()?;
    let is = |p: &Path, name: &str| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name));
    (is(current, "current") && is(root, "DigitalWellbeingPC")).then(|| root.to_path_buf())
}

/// Whether a Pulse 2 data folder (`Pulse` or `Digital Wellbeing` under the local app data folder) holds a data file.
pub fn pulse2_data_in(local_app_data: &Path) -> bool {
    ["Pulse", "Digital Wellbeing"].iter().any(|d| local_app_data.join(d).join("digital_wellbeing.db").is_file())
}

pub fn install_info() -> InstallInfo {
    let program_folder = std::env::current_exe().ok().and_then(|e| program_folder_of(&e)).map(|p| p.to_string_lossy().into_owned());
    let pulse2_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).is_some_and(|l| pulse2_data_in(&l));
    InstallInfo { program_folder, pulse2_data }
}

/// Start a program and do not wait for it. A thread reaps it so that no zombie is left (Unix).
fn spawn(mut command: std::process::Command) -> io::Result<()> {
    let mut child = command.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Show a folder in the file manager of the system. The folder must exist.
pub fn open_path(path: &Path) -> io::Result<()> {
    if !path.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "the folder is not there"));
    }
    #[cfg(windows)]
    let mut c = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut c = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut c = std::process::Command::new("xdg-open");
    c.arg(path);
    spawn(c)
}

/// Open an address in the browser of the system. Only the addresses of [`LINKS`] come here (the caller looks the word up).
pub fn open_url(url: &str) -> io::Result<()> {
    #[cfg(windows)]
    let mut c = {
        let mut c = std::process::Command::new("rundll32.exe");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(target_os = "macos")]
    let mut c = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut c = std::process::Command::new("xdg-open");
    c.arg(url);
    spawn(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_looked_up_and_nothing_else_opens() {
        assert_eq!(link_url("website"), Some("https://www.digitalwellbeingpc.com"));
        assert_eq!(link_url("download"), Some("https://www.digitalwellbeingpc.com/download"));
        assert!(link_url("https://example.com").is_none());
        assert!(link_url("").is_none());
        assert!(folder_path("C:\\").is_none());
        assert!(folder_path("data").is_some());
        assert!(folder_path("logs").is_some_and(|p| p.ends_with("logs")));
    }

    #[test]
    fn the_install_folder_is_found_only_for_a_program_of_the_package() {
        let root = PathBuf::from("Users").join("Ana").join("AppData").join("Local").join("DigitalWellbeingPC");
        assert_eq!(program_folder_of(&root.join("current").join("pulse-shell.exe")), Some(root));
        assert_eq!(program_folder_of(Path::new("/work/target/release/pulse-shell")), None);
        assert_eq!(program_folder_of(Path::new("/x/other/current/pulse-shell")), None);
    }

    #[test]
    fn a_pulse_2_data_file_in_either_old_folder_counts() {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tmp").join(format!("shell-p2-{}", std::process::id()));
        std::fs::create_dir_all(base.join("Digital Wellbeing")).expect("a folder");
        assert!(!pulse2_data_in(&base));
        std::fs::write(base.join("Digital Wellbeing").join("digital_wellbeing.db"), b"x").expect("a file");
        assert!(pulse2_data_in(&base));
    }

    #[test]
    fn every_address_is_https_and_has_no_blank() {
        for (word, url) in LINKS {
            assert!(url.starts_with("https://") && !url.contains(' '), "{word}: {url}");
        }
        assert_eq!(LINKS.len(), 6);
    }

    #[test]
    fn the_size_is_the_size_of_the_data_file_only() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tmp").join(format!("shell-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a test folder");
        assert!(data_file_size_in(&dir).is_err(), "no data file, no size");
        std::fs::write(dir.join("pulse3.db"), vec![0u8; 1500]).expect("a file");
        std::fs::write(dir.join("pulse3-2026-12-14.db"), vec![0u8; 9000]).expect("a safety copy");
        assert_eq!(data_file_size_in(&dir).expect("size"), 1500);
        assert!(open_path(&dir.join("missing")).is_err(), "a folder that is not there is an error and starts nothing");
    }
}
