//! The rig of the service tests: a service with a clock that the test moves, a door client over the real Unix socket,
//! a connection with no socket (the same brain code), and a helper bridge that drives the fake system part through the
//! door as the helper program will (`sys.*` calls in, `do.*` commands out).
#![allow(dead_code, unused_imports)]

pub mod bridge;
pub mod client;
pub mod compare;
pub mod insights_rows;
pub mod old2x;
pub mod seed;
pub mod spec;
pub mod updater;

use pulse_service::clock::TestClock;
use pulse_service::config::{Config, Importer, ZoneSource};
use pulse_service::os::Identity;
use pulse_service::Running;
use pulse_store::Key;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub use bridge::Bridge;
pub use client::{Loc, Sock, Wire};

/// The key of the tests: the key file is not used (`OpenParams::with_fixed_key`).
pub const TEST_KEY: Key = [
    0x21, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x01, 0x02, 0x03, 0x04,
    0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x20,
];

/// 2026-12-13 08:00 local (UTC+1): the start of the examples of the door.
pub const T0_UTC: i64 = 1_797_145_200_000;
/// The offset of the tests: UTC+1, as the examples of the door.
pub const OFF: i32 = 60;
/// The monotonic time of the clock at `T0_UTC`. The examples of the door have `mono_ms` 9150230 at 09:30, which is
/// 90 minutes after `T0_UTC`.
pub const M0: u64 = 3_750_230;

/// The folder of the repo. The tests find `spec/door.md` and make their folders here. On the machine that built the tests it
/// is the folder of the build; where the test programs run alone (Windows Sandbox), the variable `PULSE_REPO` names the
/// copy of the repo (it needs `spec\door.md`).
pub fn repo_dir() -> PathBuf {
    match std::env::var_os("PULSE_REPO") {
        Some(p) => PathBuf::from(p),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    }
}

/// A folder under the repo's `tmp/` with a short path (a Unix socket path may be 103 bytes at most).
pub fn test_dir(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let base = repo_dir().join("tmp/svc");
    std::fs::create_dir_all(&base).expect("make the test folder");
    let base = std::fs::canonicalize(base).expect("find the test folder");
    let p = base.join(format!("{name}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&p).expect("make the test folder");
    p
}

/// The mono time that goes with a UTC time of the tests.
pub fn mono_of(utc: i64) -> u64 {
    (M0 as i64 + (utc - T0_UTC)) as u64
}

/// A restart in the folder of a service that has just stopped (Unix). The old service closed its start lock when its door thread
/// ended, but a test thread that starts a program at that moment (a start of the store runs `mount`) can hold a copy of the
/// file for a few milliseconds, until that program has loaded; then the new start would meet "already running". Wait for the lock
/// for a few seconds. A lock that stays held is a real fault and fails with its own message. Windows has no lock file: its door is a pipe.
#[cfg(unix)]
fn wait_until_the_door_lock_is_free(dir: &Path) {
    let lock = dir.join("pulse3.sock.lock");
    if !lock.exists() {
        return;
    }
    let file = std::fs::OpenOptions::new().write(true).open(&lock).expect("open the lock file of the door");
    for _ in 0..250 {
        if file.try_lock().is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the start lock of the door in {} is still held 5 s after the last service stopped", dir.display());
}

#[cfg(not(unix))]
fn wait_until_the_door_lock_is_free(_dir: &Path) {}

pub struct Rig {
    pub svc: Option<Running>,
    pub clock: Arc<TestClock>,
    pub dir: PathBuf,
}

pub fn config(dir: &Path, clock: &Arc<TestClock>) -> Config {
    let mut cfg = Config::user_mode(dir.to_path_buf());
    cfg.clock = clock.clone();
    cfg.zone = ZoneSource::Fixed(OFF);
    cfg.fixed_key = Some(TEST_KEY);
    cfg.pin_cost = pulse_service::family::Cost::TEST;
    cfg
}

impl Rig {
    /// A service with a test clock at `T0_UTC`, in a new folder.
    #[track_caller]
    pub fn start(name: &str) -> Rig {
        Rig::start_with(name, |_| {})
    }

    #[track_caller]
    pub fn start_with(name: &str, tweak: impl FnOnce(&mut Config)) -> Rig {
        let dir = test_dir(name);
        let clock = Arc::new(TestClock::new(M0, T0_UTC));
        let mut cfg = config(&dir, &clock);
        tweak(&mut cfg);
        let svc = match pulse_service::start(cfg) {
            Ok(s) => s,
            Err(e) => panic!("the service did not start: {e}"),
        };
        Rig { svc: Some(svc), clock, dir }
    }

    /// A service in an existing folder (a restart).
    #[track_caller]
    pub fn start_in(dir: &Path, utc: i64, tweak: impl FnOnce(&mut Config)) -> Rig {
        wait_until_the_door_lock_is_free(dir);
        let clock = Arc::new(TestClock::new(mono_of(utc), utc));
        let mut cfg = config(dir, &clock);
        tweak(&mut cfg);
        let svc = match pulse_service::start(cfg) {
            Ok(s) => s,
            Err(e) => panic!("the service did not start: {e}"),
        };
        Rig { svc: Some(svc), clock, dir: dir.to_path_buf() }
    }

    pub fn svc(&self) -> &Running {
        self.svc.as_ref().expect("the service runs")
    }

    pub fn me(&self) -> Identity {
        pulse_service::os::own_identity().expect("own identity")
    }

    /// Put the clock at a UTC time of the tests and let the service run what is due.
    pub fn set_utc(&self, utc: i64) {
        self.clock.set(mono_of(utc), utc);
        self.svc().sync();
    }

    pub fn utc(&self) -> i64 {
        use pulse_service::clock::Clock;
        self.clock.utc_ms()
    }

    pub fn mono(&self) -> u64 {
        use pulse_service::clock::Clock;
        self.clock.mono_ms()
    }

    /// A client of the real socket.
    pub fn sock(&self) -> Sock {
        Sock::connect(self.svc().door_address())
    }

    /// A connection with no socket.
    pub fn local(&self) -> Loc {
        Loc::new(self.svc().attach_local(self.me()))
    }

    pub fn stop(mut self) {
        if let Some(s) = self.svc.take() {
            s.stop();
        }
    }
}

/// A stub of the import, with a state that a test sets.
#[derive(Clone)]
pub struct StubImporter {
    pub state: Arc<std::sync::Mutex<pulse_types::events::ImportStateResult>>,
    /// How many old folders wait for an import.
    pub sources: Arc<std::sync::atomic::AtomicU32>,
}

impl StubImporter {
    pub fn new() -> StubImporter {
        StubImporter {
            state: Arc::new(std::sync::Mutex::new(pulse_types::events::ImportStateResult {
                state: pulse_types::events::ImportState::None,
                progress: None,
                message: None,
                skipped: None,
                pulse2_present: false,
            })),
            sources: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        }
    }
}

impl Importer for StubImporter {
    fn state(&self) -> pulse_types::events::ImportStateResult {
        self.state.lock().expect("lock").clone()
    }
    fn start(&mut self) -> pulse_types::change::ImportStartResult {
        let n = self.sources.load(Ordering::SeqCst);
        pulse_types::change::ImportStartResult { sources_found: n, started: n > 0 }
    }
    fn export_for_pulse_2(
        &mut self,
        _env: &mut pulse_service::config::ImportEnv<'_>,
        p: &pulse_types::change::DataExportForPulse2Params,
    ) -> Result<pulse_types::change::DataExportForPulse2Result, pulse_service::errors::DoorError> {
        Ok(pulse_types::change::DataExportForPulse2Result {
            target: p.to.clone().unwrap_or_else(|| "C:\\Users\\anna\\AppData\\Local\\Pulse".to_string()),
            dry_run: p.dry_run.unwrap_or(false),
            written: 0,
            skipped_overlap: 0,
            not_written: 3,
            undo_copy: None,
        })
    }
    fn delete_pulse_2(&mut self, _env: &mut pulse_service::config::ImportEnv<'_>) -> Result<pulse_types::change::DeletePulse2Report, pulse_service::errors::DoorError> {
        Ok(pulse_types::change::DeletePulse2Report { folders_deleted: 1, files_deleted: 6 })
    }
}

/// The result of a response, or a panic that shows the error.
pub fn result_of(resp: &Value) -> &Value {
    resp.get("result").unwrap_or_else(|| panic!("the call failed: {resp}"))
}

/// The name of the error of a response, or a panic.
pub fn error_name(resp: &Value) -> &str {
    resp["error"]["name"].as_str().unwrap_or_else(|| panic!("the call did not fail: {resp}"))
}
