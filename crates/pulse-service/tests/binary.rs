//! The program of the service, as a person runs it: its own process, its own key file, the real clocks. A second start of
//! the same user says why and exits with code 3. `service.stop` ends the first one with code 0.

mod common;

use common::*;
use pulse_service::config::door_address_for_user;
use serde_json::json;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The program of the service. Where the test programs run alone (Windows Sandbox), `PULSE_SERVICE_EXE` names it.
fn exe() -> String {
    std::env::var("PULSE_SERVICE_EXE").unwrap_or_else(|_| env!("CARGO_BIN_EXE_pulse-service").to_string())
}

fn wait_for_door(address: &str) -> Sock {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        #[cfg(unix)]
        let ready = std::os::unix::net::UnixStream::connect(address).is_ok();
        #[cfg(windows)]
        let ready = std::fs::OpenOptions::new().read(true).write(true).open(address).is_ok();
        if ready {
            // The test connection above ended; the service ignores a connection that says nothing.
            return Sock::connect(address);
        }
        assert!(Instant::now() < end, "the door did not open: {address}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_program_serves_one_user_and_says_why_a_second_start_does_not_run() {
    let dir = test_dir("bin");
    let own = pulse_service::os::own_identity().expect("identity");
    let address = door_address_for_user(&dir, &own);
    let mut first = Command::new(exe())
        .env("PULSE_DATA_DIR", &dir)
        // No old Pulse 2.x folder: a PC that has one (the a test machine) would import it, and the door then answers `importing`
        // where this test looks at the state `running`.
        .env("LOCALAPPDATA", &dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the program");
    let mut c = wait_for_door(&address);
    let hello = c.req("hello", json!({ "door_version": 1, "client": "cli", "client_version": "3.0.0" }));
    assert!(hello.get("result").is_some(), "{hello}");
    let status = c.req("status.get", json!({}));
    let r = result_of(&status);
    assert_eq!(r["state"], "running");
    assert_eq!(r["run_mode"], "user");
    assert_eq!(r["data_folder"], dir.to_string_lossy().as_ref());
    // The real clocks: the offset of the zone comes from the PC, and the start time is now.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("time").as_millis() as i64;
    let started = r["started_at"]["utc_ms"].as_i64().expect("started_at");
    assert!((now - started).abs() < 60_000, "started_at {started} against now {now}");
    let today = c.req("usage.today", json!({}));
    assert!(today.get("result").is_some(), "{today}");

    // The data file is encrypted, and the key is a file in the data folder (data-format 1.3).
    assert!(dir.join("pulse.key").exists() && dir.join("pulse.key.bak").exists());
    let head = std::fs::read(dir.join("pulse3.db")).expect("data file");
    assert!(!head.starts_with(b"SQLite format 3\0"), "the data file must not be a plain SQLite file");

    // A second start of the same user: it says why, and it exits with code 3.
    // A copy of the program in an empty folder: a second start looks for `pulse-shell` next to itself, and a test must not open a window.
    let alone = dir.join("alone");
    std::fs::create_dir_all(&alone).expect("folder");
    let lone_exe = alone.join(std::path::Path::new(&exe()).file_name().expect("name"));
    std::fs::copy(exe(), &lone_exe).expect("copy the program");
    let second = Command::new(&lone_exe).env("PULSE_DATA_DIR", &dir).stdin(Stdio::null()).output().expect("start the second program");
    let said = String::from_utf8_lossy(&second.stderr).to_string();
    assert_eq!(second.status.code(), Some(3), "{said}");
    assert!(said.contains("already running") && said.contains("did not start and changed nothing"), "{said}");
    // The first one still answers.
    assert!(c.req("status.get", json!({})).get("result").is_some());

    // `pulse stop`: the program exits by itself, with code 0, and the socket file is gone.
    let stop = c.req("service.stop", json!({}));
    assert!(stop.get("result").is_some(), "{stop}");
    let end = Instant::now() + Duration::from_secs(20);
    let code = loop {
        if let Some(s) = first.try_wait().expect("wait") {
            break s.code();
        }
        assert!(Instant::now() < end, "the program did not stop");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(code, Some(0));
    // A clean stop: the next start finds nothing to repair.
    let log_of = || -> String {
        std::fs::read_dir(dir.join("logs")).expect("logs").flatten().map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect()
    };
    assert!(!log_of().contains("did not stop cleanly"));
    #[cfg(unix)]
    assert!(!std::path::Path::new(&address).exists(), "the socket file stays after a clean stop");

    // A start after a clean stop works (the key file and the data file are read again).
    let mut again = Command::new(exe()).env("PULSE_DATA_DIR", &dir).stdin(Stdio::null()).stderr(Stdio::piped()).spawn().expect("start again");
    let mut c = wait_for_door(&address);
    assert!(c.req("hello", json!({ "door_version": 1, "client": "cli", "client_version": "3.0.0" })).get("result").is_some());
    assert!(c.req("service.stop", json!({})).get("result").is_some());
    let end = Instant::now() + Duration::from_secs(20);
    assert!(!log_of().contains("did not stop cleanly"), "the first stop was clean: {}", log_of());
    while again.try_wait().expect("wait").is_none() {
        assert!(Instant::now() < end, "the program did not stop");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// With the real clock the service has no periodic timer: it sleeps. This is the quiet service.
#[test]
fn the_service_with_the_real_clock_sleeps_when_nothing_is_due() {
    let dir = test_dir("real");
    let mut cfg = pulse_service::config::Config::user_mode(dir.clone());
    cfg.fixed_key = Some(TEST_KEY);
    cfg.zone = pulse_service::config::ZoneSource::System;
    let svc = pulse_service::start(cfg).expect("start");
    std::thread::sleep(Duration::from_millis(1500));
    let info = svc.info().expect("info");
    assert_eq!(info.timer_wakes, 0, "no timer woke the brain in 1.5 s of quiet");
    // The only moment that the service asks for is the end of the day (the day of `usage.changed`, the daily jobs).
    let timer = info.wake.timer.expect("the end of the day");
    let now = pulse_service::os::mono_ms();
    assert!(timer > now + 1_000 && timer <= now + 86_400_000 + 3_600_000, "timer {timer} now {now}");
    assert_eq!(info.wake.counting, None);
    assert_eq!(info.wake.engines, None, "with the default rules and no helper the engines ask for nothing");
    svc.stop();
}
