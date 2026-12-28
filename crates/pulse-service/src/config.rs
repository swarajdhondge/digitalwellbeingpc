//! How the service is set up, and where its door and its data are (door section A, data-format 1.1).
//!
//! Development switches: `PULSE_DATA_DIR` is read only in a development build (`debug_assertions`). A
//! release build ignores it, because on a service it would be a security hole.

use crate::clock::{Clock, SystemClock};
use crate::errors::DoorError;
use crate::os::Identity;
use pulse_core::rules::zone::{FixedZone, ZoneRules};
use pulse_store::import::ImportSource;
use pulse_store::{Key, Store};
use pulse_types::change::DataExportForPulse2Params;
use pulse_types::change::{DataExportForPulse2Result, DeletePulse2Report, ImportStartResult};
use pulse_types::events::{ImportState, ImportStateResult};
use pulse_types::model::RunMode;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The name of the development switch for the data folder.
pub const DEV_DATA_DIR: &str = "PULSE_DATA_DIR";

/// Which zone rules the service uses for the offset of a moment.
#[derive(Debug, Clone, Copy)]
pub enum ZoneSource {
    /// The zone database of the PC.
    System,
    /// One offset for every moment (tests).
    Fixed(i32),
}

struct SystemZone;

impl ZoneRules for SystemZone {
    fn offset_min(&self, utc_ms: i64) -> i32 {
        crate::os::local_offset_min(utc_ms)
    }
}

impl ZoneSource {
    pub fn make(self) -> Box<dyn ZoneRules> {
        match self {
            ZoneSource::System => Box::new(SystemZone),
            ZoneSource::Fixed(m) => Box::new(FixedZone(m)),
        }
    }
}

/// What the importer needs from the brain for one call: the data file, the person, the clock and the zone.
pub struct ImportEnv<'a> {
    pub store: &'a mut Store,
    /// `user.id` of the person in the data file.
    pub user: i64,
    pub now_ms: i64,
    pub zone: &'a dyn ZoneRules,
    /// The data folder of Pulse 3 (a folder that holds it is never removed as a Pulse 2 folder).
    pub data_dir: &'a Path,
    /// The SID (or user id) of the person: Pulse 2.x's single-instance mutex carries it.
    pub sys_id: &'a str,
}

/// What one step of a running import did (the brain runs a step between two messages of the door).
#[derive(Debug, Clone, PartialEq)]
pub enum StepOutcome {
    /// No import runs.
    Idle,
    /// A step is done and more steps follow: answer the door, then call again.
    More,
    /// The importer waits (a test holds it): call again in a moment.
    Waiting,
    /// The import is complete. `first_start`: it was the import of the first start.
    Done { first_start: bool },
    /// The import failed and left nothing of the folder in work (data-format 6.8).
    /// `unreadable`: every old folder could not be read. The first start then goes on with an empty file.
    /// `disk_full`: the disk has no space left; the first start then stops, never goes on empty.
    Failed { first_start: bool, unreadable: bool, disk_full: bool, error: String },
}

/// The import of old Pulse 2.x data and the way back (data-format 6 and 8). The service holds it behind
/// this trait, so that the door answers `import.start`, `import.state`, `data.export_for_pulse_2` and
/// `data.delete_pulse_2` from it. A test puts a stub in its place.
pub trait Importer: Send {
    /// The state for `import.state`.
    fn state(&self) -> ImportStateResult;
    /// An import runs: every call that needs the data returns `data_not_ready` (door D).
    fn running(&self) -> bool {
        self.state().state == ImportState::Running
    }
    /// `import.start`.
    fn start(&mut self) -> ImportStartResult;
    /// `data.export_for_pulse_2`.
    fn export_for_pulse_2(&mut self, env: &mut ImportEnv<'_>, p: &DataExportForPulse2Params) -> Result<DataExportForPulse2Result, DoorError>;
    /// `data.export_for_pulse_2` in system mode: the rows of the person are read here, with the rights of the service, and the job that
    /// writes into the old folder is handed back. It runs as the caller (`export_as`, door E.3, steps 1 and 2); it never runs here.
    fn export_for_pulse_2_job(&mut self, env: &mut ImportEnv<'_>, p: &DataExportForPulse2Params) -> Result<crate::export_as::Job, DoorError> {
        crate::importer::export_job(env, p, &crate::os::pulse2_running, None)
    }
    /// `data.delete_pulse_2`.
    fn delete_pulse_2(&mut self, env: &mut ImportEnv<'_>) -> Result<DeletePulse2Report, DoorError>;
    /// The first start of Pulse 3 for this person: import these folders. Returns false when this importer does not take
    /// the job (then the brain marks the first start done at once).
    fn begin_first_start(&mut self, _sources: Vec<ImportSource>) -> bool {
        false
    }
    /// The old folders that exist when the service starts (for `import.start`, when no `%LocalAppData%` is known).
    fn set_sources(&mut self, _sources: Vec<ImportSource>) {}
    /// The service started and no first-start import runs: tell the importer what `import_log` holds (the last row's
    /// `(result, message)` and the labels of the skipped folders), so that `import.state` answers after a restart.
    fn remember_last(&mut self, _last: Option<(i64, String)>, _skipped: Vec<String>) {}
    /// Run one step of the running import.
    fn step(&mut self, _env: &mut ImportEnv<'_>) -> StepOutcome {
        StepOutcome::Idle
    }
}

/// No old data to import: the answer of a PC that never had Pulse 2.x, and of a service built with no importer.
pub struct NoImporter;

impl Importer for NoImporter {
    fn state(&self) -> ImportStateResult {
        ImportStateResult { state: ImportState::None, progress: None, message: None, skipped: None, pulse2_present: false }
    }
    fn start(&mut self) -> ImportStartResult {
        ImportStartResult { sources_found: 0, started: false }
    }
    fn export_for_pulse_2(&mut self, _env: &mut ImportEnv<'_>, _p: &DataExportForPulse2Params) -> Result<DataExportForPulse2Result, DoorError> {
        // No earlier import and no `to`: door E.3 says `no_target`. With a `to`, the old file is not there.
        Err(DoorError::bad_params("no_target"))
    }
    fn delete_pulse_2(&mut self, _env: &mut ImportEnv<'_>) -> Result<DeletePulse2Report, DoorError> {
        Ok(DeletePulse2Report { folders_deleted: 0, files_deleted: 0 })
    }
}

pub struct Config {
    pub data_dir: PathBuf,
    pub run_mode: RunMode,
    pub service_version: String,
    pub clock: Arc<dyn Clock>,
    pub zone: ZoneSource,
    /// The helper program that the service starts as its child, with a start token (door C, E.6). None: the service
    /// starts none (a test, or a PC where a person starts the helper).
    pub helper_program: Option<PathBuf>,
    pub importer: Box<dyn Importer>,
    /// The old 2.x folders to import on the first start of Pulse 3 for this person, oldest first (data-format 6). Empty: no import. `main` fills it from `%LocalAppData%` on Windows.
    pub import_sources: Vec<ImportSource>,
    /// A fixed key for tests: the key file is then not used (`OpenParams::with_fixed_key`).
    pub fixed_key: Option<Key>,
    /// The address of the door. None: the default for the user (door A).
    pub door_address: Option<String>,
    /// The start-at-login entry of this system. None: the service writes none (a test, or a system that has
    /// no such entry yet). `main` fills it on Windows.
    pub login_entry: Option<Box<dyn crate::startup::LoginEntry>>,
    /// The check of the program on the other end of the socket for the `peer` proof of `helper.hello` (system mode on macOS
    /// and Linux, door C). None: every `peer` hello is refused.
    pub peer_check: Option<Box<dyn crate::peer::PeerCheck>>,
    /// The updater behind `update.status`, `update.check` and `update.install`. `main` fills it for an installed
    /// package; the default cannot update (a test, a development build).
    pub updater: Box<dyn crate::updater::Updater>,
    /// The cost of the hash of a new family PIN. A test puts a cheap one in its place; an old PIN is always checked
    /// at the cost that its own record names.
    pub pin_cost: crate::family::Cost,
    /// The sync server that this build calls after a person signs in: its base address and whether plain `http://`
    /// is allowed (a development build with `PULSE_SYNC_URL` only). None: this build has no server, so the sign-in is
    /// `not_available` and no call ever leaves the PC. `Config::user_mode` takes `pulse_http::sync_server` (placeholder until
    /// stage 8: none).
    pub sync_server: Option<(String, bool)>,
    /// The program that writes an export as the caller on macOS and Linux (`export_as`). None: the program of the service itself. A test
    /// that runs the service inside its own process names the built `pulse-service` here.
    pub export_child: Option<PathBuf>,
}

impl Config {
    /// The setup of a normal start in user mode.
    pub fn user_mode(data_dir: PathBuf) -> Config {
        Config {
            data_dir,
            run_mode: RunMode::User,
            service_version: pulse_update::version::app_version(),
            clock: Arc::new(SystemClock),
            zone: ZoneSource::System,
            helper_program: None,
            importer: Box::new(crate::importer::StoreImporter::new()),
            import_sources: Vec::new(),
            fixed_key: None,
            door_address: None,
            login_entry: None,
            peer_check: None,
            updater: Box::new(crate::updater::NoUpdater::dev_build()),
            pin_cost: crate::family::Cost::PRODUCTION,
            sync_server: pulse_http::sync_server(),
            export_child: None,
        }
    }

    /// The setup of a normal start in system mode: one service for the PC, running as SYSTEM or root. The `peer`
    /// proof looks at the program folder of the service (macOS and Linux).
    pub fn system_mode(data_dir: PathBuf) -> Config {
        let mut cfg = Config::user_mode(data_dir);
        cfg.run_mode = RunMode::System;
        // One data file for the PC: a Pulse 2.x folder of one user is imported by that user's own sign-in, never
        // by the service of the PC here.
        cfg.importer = Box::new(NoImporter);
        #[cfg(unix)]
        {
            cfg.peer_check = Some(match crate::peer::own_program_dir() {
                Some(dir) => Box::new(crate::peer::ProgramFolderCheck::new(dir)),
                None => Box::new(crate::peer::NoPeerProof),
            });
        }
        cfg
    }
}

/// The data folder of a user, with the development switch (`lookup` gives an environment variable).
///
/// Light version, no admin rights (data-format 1.1): Windows `%LocalAppData%\Pulse3`, macOS
/// `~/Library/Application Support/Pulse`, Linux `$XDG_DATA_HOME/pulse` or `~/.local/share/pulse`.
pub fn data_dir_for_user(lookup: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    if cfg!(debug_assertions) {
        if let Some(p) = lookup(DEV_DATA_DIR).filter(|p| !p.is_empty()) {
            return Ok(PathBuf::from(p));
        }
    }
    let need = |name: &str| lookup(name).filter(|v| !v.is_empty()).ok_or_else(|| format!("the environment variable {name} is not set"));
    if cfg!(windows) {
        Ok(PathBuf::from(need("LOCALAPPDATA")?).join("Pulse3"))
    } else if cfg!(target_os = "macos") {
        Ok(PathBuf::from(need("HOME")?).join("Library").join("Application Support").join("Pulse"))
    } else {
        match lookup("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            Some(x) => Ok(PathBuf::from(x).join("pulse")),
            None => Ok(PathBuf::from(need("HOME")?).join(".local").join("share").join("pulse")),
        }
    }
}

/// The data folder of the PC (system mode, data-format 1.1): Windows `%ProgramData%\Pulse`, macOS
/// `/Library/Application Support/Pulse`, Linux `/var/opt/pulse`. The development switch works in a development build only.
pub fn data_dir_for_system(lookup: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    if cfg!(debug_assertions) {
        if let Some(p) = lookup(DEV_DATA_DIR).filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
    }
    if cfg!(windows) {
        PathBuf::from(lookup("ProgramData").filter(|v| !v.is_empty()).unwrap_or_else(|| r"C:\ProgramData".to_string())).join("Pulse")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/Pulse")
    } else {
        PathBuf::from("/var/opt/pulse")
    }
}

/// A hash of the data folder, for the development pipe names.
fn folder_hash(data_dir: &Path) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data_dir.to_string_lossy().to_lowercase().bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    h
}

/// The address of the door of the PC (door A, system mode): the pipe `pulse3-system`, or the socket in the `run` folder of the
/// data folder.
pub fn door_address_for_system(data_dir: &Path) -> String {
    if cfg!(windows) {
        // As for the user door: a development build with its own data folder (tests) gets its own pipe, so tests do not
        // collide on the one name. A release build never does this.
        let default = std::env::var("ProgramData").ok().filter(|v| !v.is_empty()).map(|v| PathBuf::from(v).join("Pulse"));
        if cfg!(debug_assertions) && default.as_deref() != Some(data_dir) {
            return format!(r"\\.\pipe\pulse3-system-dev{:016x}", folder_hash(data_dir));
        }
        r"\\.\pipe\pulse3-system".to_string()
    } else {
        data_dir.join("run").join("pulse3.sock").to_string_lossy().into_owned()
    }
}

/// The address of the door of a user (door A, user mode): the socket in the data folder, or the pipe of the SID.
pub fn door_address_for_user(data_dir: &Path, own: &Identity) -> String {
    if cfg!(windows) {
        // A development build with its own data folder (`PULSE_DATA_DIR`, tests) gets its own pipe, as on Unix the socket
        // lives in that folder. Without it all tests of a user would share one name. A release build never does this.
        let default = std::env::var("LOCALAPPDATA").ok().filter(|v| !v.is_empty()).map(|v| PathBuf::from(v).join("Pulse3"));
        if cfg!(debug_assertions) && default.as_deref() != Some(data_dir) {
            return format!(r"\\.\pipe\pulse3-user-{}-dev{:016x}", own.sys_id, folder_hash(data_dir));
        }
        format!(r"\\.\pipe\pulse3-user-{}", own.sys_id)
    } else {
        data_dir.join("pulse3.sock").to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_string())
    }

    /// the development switch `PULSE_DATA_DIR` exists in a development build only. This test runs in both kinds
    /// of build (the test setup runs it with `cargo test` and once more with `cargo test --release`).
    #[test]
    fn the_data_folder_switch_is_read_in_a_development_build_only() {
        let env = lookup(&[("PULSE_DATA_DIR", "/elsewhere/pulse"), ("HOME", "/home/anna"), ("LOCALAPPDATA", "C:\\Users\\anna\\AppData\\Local")]);
        let dir = data_dir_for_user(&env).expect("a data folder");
        if cfg!(debug_assertions) {
            assert_eq!(dir, PathBuf::from("/elsewhere/pulse"), "a development build reads the switch");
        } else {
            assert_ne!(dir, PathBuf::from("/elsewhere/pulse"), "a release build ignores the switch");
            assert!(dir.to_string_lossy().contains("anna"), "{}", dir.display());
        }
    }

    /// and door A, system mode: the folder of the PC is fixed by the system (`%ProgramData%\\Pulse`,
    /// `/Library/Application Support/Pulse`, `/var/opt/pulse`), and the development switch is read in a development build only.
    /// The test setup runs this test in both kinds of build.
    #[test]
    fn the_data_folder_of_the_pc_is_fixed_and_the_switch_is_for_development_only() {
        let env = lookup(&[("PULSE_DATA_DIR", "/elsewhere/pulse"), ("ProgramData", "D:\\PD")]);
        let dir = data_dir_for_system(&env);
        if cfg!(debug_assertions) {
            assert_eq!(dir, PathBuf::from("/elsewhere/pulse"), "a development build reads the switch");
            return;
        }
        let text = dir.to_string_lossy().replace('\\', "/");
        if cfg!(windows) {
            assert_eq!(text, "D:/PD/Pulse");
        } else if cfg!(target_os = "macos") {
            assert_eq!(text, "/Library/Application Support/Pulse");
        } else {
            assert_eq!(text, "/var/opt/pulse");
        }
        let door = door_address_for_system(&dir).replace('\\', "/");
        if cfg!(windows) {
            // A development build adds a hash of the folder when it is not the real one.
            assert!(door.starts_with("//./pipe/pulse3-system"), "{door}");
        } else {
            assert_eq!(door, format!("{text}/run/pulse3.sock"));
        }
    }

    #[test]
    fn the_data_folder_of_a_user_follows_the_system() {
        let env = lookup(&[("HOME", "/home/anna"), ("LOCALAPPDATA", "C:\\Users\\anna\\AppData\\Local"), ("XDG_DATA_HOME", "")]);
        let dir = data_dir_for_user(&env).expect("a data folder");
        let text = dir.to_string_lossy().replace('\\', "/");
        if cfg!(windows) {
            assert!(text.ends_with("AppData/Local/Pulse3"), "{text}");
        } else if cfg!(target_os = "macos") {
            assert_eq!(text, "/home/anna/Library/Application Support/Pulse");
        } else {
            assert_eq!(text, "/home/anna/.local/share/pulse");
        }
        assert!(data_dir_for_user(&lookup(&[])).is_err(), "no HOME: the error says why");
    }
}
