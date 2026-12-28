//! Where a Velopack install is, and the words that `Update.exe apply` takes (checked against `velopack` 1.2.161,
//! `src/manager.rs` and `src/locator.rs`).
//!
//! ```text
//! %LocalAppData%\DigitalWellbeingPC\      the root
//!   Update.exe                            the updater
//!   packages\                             the packages that were downloaded
//!   current\                              the programs; replaced whole by an update
//!     sq.version                          the manifest of the installed package
//!     pulse-service.exe  pulse-helper.exe  pulse-shell.exe  pulse.exe
//! ```
//!
//! On a Mac the install is the app bundle itself, and `UpdateMac` of Velopack lies inside it:
//!
//! ```text
//! ~/Applications/Pulse.app/               the root: `apply` swaps the whole bundle
//!   Contents/MacOS/                       the programs (`current_dir`); UpdateMac and the manifest sq.version lie here too
//! ~/Library/Application Support/Pulse/updates/   the packages that were downloaded, and the log of UpdateMac (no file in
//!                                         `~/Library/Caches`, `/var/tmp` or `~/Library/Logs`: the one-folder test)
//! ```

use crate::version::Version;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The name of the updater beside `current\`.
pub const UPDATE_EXE: &str = "Update.exe";
/// The name of the updater inside the app bundle on a Mac.
pub const UPDATE_MAC: &str = "UpdateMac";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub root: PathBuf,
    pub update_exe: PathBuf,
    pub current_dir: PathBuf,
    pub packages_dir: PathBuf,
    /// The log file of the updater program (`--log`). Without it the updater writes `%LocalAppData%\velopack\*.log` (Windows)
    /// or into `~/Library/Logs` (Mac), outside our folders (P13). Velopack reads `--log` on every command of `Update.exe`
    /// (`src/bins/src/update.rs`: `arg!(-l --log <PATH>).global(true)`).
    pub log_file: Option<PathBuf>,
    /// `--silent`: the updater shows no dialog. A Mac sets it (the person asked for the update in Pulse); Windows keeps its dialogs.
    pub silent: bool,
}

impl Layout {
    pub fn from_root(root: &Path) -> Layout {
        Layout { root: root.to_path_buf(), update_exe: root.join(UPDATE_EXE), current_dir: root.join("current"), packages_dir: root.join("packages"), log_file: Some(root.join("packages").join("updater.log")), silent: false }
    }

    /// The install of a Mac: `app` is `Pulse.app`; the packages and the log of the updater are in `updates_dir`.
    pub fn from_app(app: &Path, updates_dir: &Path) -> Layout {
        let macos = app.join("Contents").join("MacOS");
        Layout {
            root: app.to_path_buf(),
            update_exe: macos.join(UPDATE_MAC),
            current_dir: macos,
            packages_dir: updates_dir.to_path_buf(),
            log_file: Some(updates_dir.join("updater.log")),
            silent: true,
        }
    }

    /// The install that holds the program `exe`: the folder of the program is called `current`, and `Update.exe` lies beside
    /// it. `None` for a development build or a portable copy (2.x row 231: such a build has no locator and still starts).
    pub fn detect(exe: &Path) -> Option<Layout> {
        let dir = exe.parent()?;
        if dir.file_name()?.to_string_lossy().eq_ignore_ascii_case("current") {
            let layout = Layout::from_root(dir.parent()?);
            return layout.update_exe.is_file().then_some(layout);
        }
        // A Mac: `Pulse.app/Contents/MacOS/<program>` with `UpdateMac` beside it. The packages go into the data folder.
        let app = crate::mac_remove::bundle_of(exe)?;
        if dir != app.join("Contents").join("MacOS") || !dir.join(UPDATE_MAC).is_file() {
            return None;
        }
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        Some(Layout::from_app(&app, &crate::mac_remove::packages_dir_of(&crate::mac_remove::data_dir_of(&home))))
    }

    /// The words for `Update.exe apply`: it waits until the process `wait_pid` has ended, replaces `current` with the package,
    /// and starts the main program again unless `restart` is false. `restart_args` go to the program after `--`.
    pub fn apply_args(&self, package: &Path, wait_pid: u32, restart: bool, restart_args: &[&str]) -> Vec<OsString> {
        let mut a: Vec<OsString> = vec!["apply".into(), "--package".into(), package.into(), "--waitPid".into(), wait_pid.to_string().into()];
        if !restart {
            a.push("--norestart".into());
        }
        a.push("--root".into());
        a.push(self.root.clone().into());
        a.push("--packageDir".into());
        a.push(self.packages_dir.clone().into());
        if self.silent {
            a.push("--silent".into());
        }
        if let Some(log) = &self.log_file {
            // The log in our own folder, not in the default place of the updater.
            a.push("--log".into());
            a.push(log.clone().into());
        }
        if !restart_args.is_empty() {
            a.push("--".into());
            a.extend(restart_args.iter().map(OsString::from));
        }
        a
    }

    /// Start `Update.exe apply` (`UpdateMac apply` on a Mac) and do not wait for it. On Windows it runs with no window, outside the job of
    /// this process.
    pub fn start_apply(&self, package: &Path, wait_pid: u32, restart: bool, restart_args: &[&str]) -> std::io::Result<()> {
        let mut cmd = std::process::Command::new(&self.update_exe);
        cmd.args(self.apply_args(package, wait_pid, restart, restart_args)).current_dir(&self.root);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
            // The caller's pipes must not reach the updater, which outlives this program.
            crate::detach::no_inherit_std_handles();
            // A plain inherit would duplicate the same pipes into the child again.
            cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Its own process group: the updater must live on when this program ends (it waits for it).
            cmd.process_group(0).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        }
        cmd.spawn().map(|_| ())
    }

    /// A package in `packages\` that is newer than `current` and whole. This is what "ready to install" means, also after the
    /// service was restarted. The version comes from the file name `<id>-<version>[-<channel>]-full.nupkg` that
    /// `vpk pack` and the feed use. A file with a name that does not fit is not a package of ours.
    pub fn pending_package(&self, package_id: &str, current: &Version) -> Option<(Version, PathBuf)> {
        self.pending_with_suffix(package_id, current, PACKAGE_SUFFIX)
    }

    /// The same for the package of the full install (system mode): a tar file `<id>-<version>-<channel>-full.tar` (`SYSTEM_PACKAGE_SUFFIX`).
    pub fn pending_system_package(&self, package_id: &str, current: &Version) -> Option<(Version, PathBuf)> {
        self.pending_with_suffix(package_id, current, SYSTEM_PACKAGE_SUFFIX)
    }

    fn pending_with_suffix(&self, package_id: &str, current: &Version, suffix: &str) -> Option<(Version, PathBuf)> {
        let rd = std::fs::read_dir(&self.packages_dir).ok()?;
        rd.flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let v = version_of_file_with_suffix(&name, package_id, suffix)?;
                (v > *current && e.file_type().ok()?.is_file()).then(|| (v, e.path()))
            })
            .max_by(|a, b| a.0.cmp(&b.0))
    }
}

/// `DigitalWellbeingPC-3.1.0-win-full.nupkg` gives `3.1.0`; `DigitalWellbeingPC-3.1.0-beta.2-win-full.nupkg` gives `3.1.0-beta.2`.
/// The channel word (`win`) before `-full` is dropped. A delta package or another id gives `None`.
pub fn version_of_package_file(name: &str, package_id: &str) -> Option<Version> {
    version_of_file_with_suffix(name, package_id, PACKAGE_SUFFIX)
}

/// The end of the file name of a Velopack package, and of the package of the full install (system mode, a tar file).
pub const PACKAGE_SUFFIX: &str = "-full.nupkg";
pub const SYSTEM_PACKAGE_SUFFIX: &str = "-full.tar";

fn version_of_file_with_suffix(name: &str, package_id: &str, suffix: &str) -> Option<Version> {
    let stem = name.strip_suffix(suffix)?;
    let rest = stem.strip_prefix(package_id)?.strip_prefix('-')?;
    // The channel is the last word after a `-`; try with it removed first, then as it is (a package with no channel).
    if let Some((before, _channel)) = rest.rsplit_once('-')
        && let Some(v) = Version::parse(before)
    {
        return Some(v);
    }
    Version::parse(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pulse-update-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn v(t: &str) -> Version {
        Version::parse(t).unwrap()
    }

    /// Row 231: `Constructor_InDevelopmentBuild_DoesNotRequireVelopackLocator`: a program that is not in `current\` has no layout
    /// and nothing fails.
    #[test]
    fn a_development_build_has_no_layout_and_does_not_fail() {
        assert_eq!(Layout::detect(Path::new("/repo/target/debug/pulse-service")), None);
        assert_eq!(Layout::detect(Path::new("pulse-service.exe")), None);
        let root = temp("noupdater");
        std::fs::create_dir_all(root.join("current")).unwrap();
        assert_eq!(Layout::detect(&root.join("current").join("pulse-service.exe")), None, "no Update.exe beside current");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_installed_program_finds_its_install_folder() {
        let root = temp("installed");
        std::fs::create_dir_all(root.join("current")).unwrap();
        std::fs::write(root.join("Update.exe"), b"x").unwrap();
        let l = Layout::detect(&root.join("current").join("pulse-service.exe")).unwrap();
        assert_eq!(l, Layout::from_root(&root));
        assert_eq!(l.packages_dir, root.join("packages"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn apply_words_are_the_ones_velopack_sends() {
        let l = Layout::from_root(Path::new("R"));
        // `--packageDir` is the path of the layout in the system's own form (`R\packages` on Windows, where Velopack runs).
        let pkgs = Path::new("R").join("packages").to_string_lossy().into_owned();
        let log = Path::new("R").join("packages").join("updater.log").to_string_lossy().into_owned();
        let a: Vec<String> = l.apply_args(Path::new("R/packages/p.nupkg"), 42, true, &["--startup"]).iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(a, ["apply", "--package", "R/packages/p.nupkg", "--waitPid", "42", "--root", "R", "--packageDir", pkgs.as_str(), "--log", log.as_str(), "--", "--startup"]);
        let b: Vec<String> = l.apply_args(Path::new("p"), 1, false, &[]).iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(b, ["apply", "--package", "p", "--waitPid", "1", "--norestart", "--root", "R", "--packageDir", pkgs.as_str(), "--log", log.as_str()]);
    }

    // The paths of this test are in the Mac form; on Windows `Path` would print them with other separators.
    #[cfg(unix)]
    #[test]
    fn a_mac_install_swaps_the_bundle_and_keeps_every_file_in_our_folder() {
        let l = Layout::from_app(Path::new("/U/Applications/Pulse.app"), Path::new("/U/Library/Application Support/Pulse/updates"));
        assert_eq!(l.update_exe, Path::new("/U/Applications/Pulse.app/Contents/MacOS/UpdateMac"));
        assert_eq!(l.current_dir, Path::new("/U/Applications/Pulse.app/Contents/MacOS"));
        // The log file is the path of the updates folder in the system's own form (`\` on Windows).
        let log = Path::new("/U/Library/Application Support/Pulse/updates").join("updater.log").to_string_lossy().into_owned();
        let a: Vec<String> = l.apply_args(Path::new("p"), 7, true, &[]).iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(
            a,
            [
                "apply", "--package", "p", "--waitPid", "7", "--root", "/U/Applications/Pulse.app", "--packageDir", "/U/Library/Application Support/Pulse/updates",
                "--silent", "--log", log.as_str()
            ]
        );
    }

    #[test]
    fn a_program_in_a_mac_bundle_finds_its_install() {
        let home = temp("macdetect");
        let app = home.join("Applications/Pulse.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        // The test must not depend on the HOME of the test machine: the layout is built from the same function the code uses.
        assert_eq!(Layout::detect(&app.join("Contents/MacOS/pulse-service")), None, "no UpdateMac inside: not an installed package");
        std::fs::write(app.join("Contents/MacOS/UpdateMac"), b"x").unwrap();
        let l = Layout::detect(&app.join("Contents/MacOS/pulse-service")).expect("a bundle with UpdateMac is an install");
        assert_eq!(l.root, app);
        assert!(l.packages_dir.ends_with("Library/Application Support/Pulse/updates"), "{:?}", l.packages_dir);
        assert_eq!(Layout::detect(&app.join("Contents/Resources/x")), None, "only the folder of the programs counts");
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn the_version_comes_from_the_file_name() {
        assert_eq!(version_of_package_file("DigitalWellbeingPC-3.1.0-win-full.nupkg", "DigitalWellbeingPC"), Some(v("3.1.0")));
        assert_eq!(version_of_package_file("DigitalWellbeingPC-3.1.0-full.nupkg", "DigitalWellbeingPC"), Some(v("3.1.0")));
        assert_eq!(version_of_package_file("DigitalWellbeingPC-3.1.0-beta.2-win-full.nupkg", "DigitalWellbeingPC"), Some(v("3.1.0-beta.2")));
        assert_eq!(version_of_package_file("DigitalWellbeingPC-3.1.0-win-delta.nupkg", "DigitalWellbeingPC"), None);
        assert_eq!(version_of_package_file("Other-3.1.0-win-full.nupkg", "DigitalWellbeingPC"), None);
        assert_eq!(version_of_package_file("DigitalWellbeingPC-x-win-full.nupkg", "DigitalWellbeingPC"), None);
    }

    #[test]
    fn the_pending_package_is_the_newest_one_above_the_current_version() {
        let root = temp("pending");
        let l = Layout::from_root(&root);
        std::fs::create_dir_all(&l.packages_dir).unwrap();
        assert_eq!(l.pending_package("DigitalWellbeingPC", &v("3.0.0")), None, "no file");
        for n in ["DigitalWellbeingPC-3.0.0-win-full.nupkg", "DigitalWellbeingPC-3.1.0-win-full.nupkg", "DigitalWellbeingPC-3.2.0-win-full.nupkg.part", "notes.txt"] {
            std::fs::write(l.packages_dir.join(n), b"x").unwrap();
        }
        let (ver, path) = l.pending_package("DigitalWellbeingPC", &v("3.0.0")).unwrap();
        assert_eq!(ver, v("3.1.0"));
        assert!(path.ends_with("DigitalWellbeingPC-3.1.0-win-full.nupkg"));
        assert_eq!(l.pending_package("DigitalWellbeingPC", &v("3.1.0")), None, "the installed version is not pending");
        std::fs::remove_dir_all(&root).ok();
    }
}
