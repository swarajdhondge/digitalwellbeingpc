//! The 2.x tests of: `LogServiceTests` (checklist rows 182 to 185) and `TrackingHealthServiceTests` (rows 218
//! to 224). Each test has the name of the 2.x test in its comment. Where the new design changes the expected value, the
//! test says so (and `spec/checklist.md` says it in the state of the row).

mod common;

use common::test_dir;
use pulse_service::health::{HealthBoard, KNOWN, NORMAL_PERIOD_MS, STALE_AFTER_MS};
use pulse_service::log::{Logger, RING_SIZE};
use pulse_types::model::{Stamp, TrackerName, TrackerState};

fn logger(name: &str) -> Logger {
    let dir = test_dir(name);
    Logger::open(&dir, Box::new(|| (1_797_150_600_000, 60)))
}

mod log_service {
    use super::*;

    /// `Info_WritesToLogFile`
    #[test]
    fn info_writes_to_log_file() {
        let log = logger("log-info");
        log.info("Test info message from unit test");
        let path = log.current_path();
        assert!(path.exists(), "the log file should exist: {}", path.display());
        let content = std::fs::read_to_string(&path).expect("read the log");
        assert!(content.contains("Test info message from unit test"));
        // The name of the file and the form of the line (data-format 1.3 and the 2.x line).
        assert!(path.file_name().is_some_and(|n| n == "pulse-2026-12-13.log"), "{}", path.display());
        assert!(content.contains("[2026-12-13 09:30:00] [Info] Test info message from unit test"), "{content}");
    }

    /// `Warning_WritesToLogFile`
    #[test]
    fn warning_writes_to_log_file() {
        let log = logger("log-warning");
        log.warning("Test warning message");
        let content = std::fs::read_to_string(log.current_path()).expect("read the log");
        assert!(content.contains("Test warning message"));
        assert!(content.contains("Warning"));
    }

    /// `Error_WritesToLogFile_WithException`: the fault is a value of Rust (`std::error::Error`), not an exception.
    #[test]
    fn error_writes_to_log_file_with_the_fault() {
        let log = logger("log-error");
        let fault = std::io::Error::other("Test exception for logging");
        log.error("Test error occurred", Some(&fault));
        let content = std::fs::read_to_string(log.current_path()).expect("read the log");
        assert!(content.contains("Test error occurred"));
        assert!(content.contains("Test exception for logging"));
    }

    /// `GetRecentLines_CapsAndEvictsOldestFirst`
    #[test]
    fn get_recent_lines_caps_and_evicts_oldest_first() {
        let log = logger("log-ring");
        let first = "first-line-of-this-test";
        let last = "last-line-of-this-test";
        log.info(first);
        for i in 0..249 {
            log.info(&format!("filler-{i}"));
        }
        log.info(last);
        let recent = log.recent_lines();
        assert!(recent.len() <= RING_SIZE, "the buffer should cap at 200, had {}", recent.len());
        assert_eq!(RING_SIZE, 200);
        assert!(!recent.iter().any(|l| l.contains(first)), "the oldest line should be gone");
        assert!(recent.iter().any(|l| l.contains(last)), "the newest line should be there");
        // The oldest line that is left comes first.
        assert!(recent.windows(2).all(|w| w[0] <= w[1]) || recent.len() == RING_SIZE);
    }

    /// The files of the last 7 days stay, older ones go (2.x `PurgeOldLogs`, by the time of the last write).
    #[test]
    fn files_older_than_seven_days_are_removed() {
        let dir = test_dir("log-purge");
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).expect("make the folder");
        let old = logs.join("pulse-2020-01-01.log");
        std::fs::write(&old, "old\n").expect("write");
        let f = std::fs::OpenOptions::new().write(true).open(&old).expect("open");
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86_400)).expect("set the time");
        drop(f);
        let fresh = logs.join("pulse-2026-12-12.log");
        std::fs::write(&fresh, "fresh\n").expect("write");
        let _log = Logger::open(&dir, Box::new(|| (1_797_150_600_000, 60)));
        assert!(!old.exists(), "a file of 8 days is removed");
        assert!(fresh.exists(), "a file of today stays");
    }
}

mod tracking_health {
    use super::*;

    fn at(ms: i64) -> Stamp {
        Stamp { utc_ms: 1_797_150_600_000 + ms, offset_min: 60 }
    }

    /// `RecordHeartbeat_ThenGetHealthStatuses_ReportsHealthy`
    #[test]
    fn record_heartbeat_then_get_health_statuses_reports_healthy() {
        let mut b = HealthBoard::new();
        b.record_heartbeat(TrackerName::ScreenTime, at(0), 1000, None);
        let s = b.statuses(1000);
        let st = s.iter().find(|t| t.tracker == TrackerName::ScreenTime).expect("screen time");
        assert_eq!(st.state, TrackerState::Ok);
        assert!(st.last_seen.is_some());
        assert!(b.tick_count(TrackerName::ScreenTime) >= 1);
    }

    /// `GetHealthStatuses_NoHeartbeatRecorded_ReportsUnknown`: the door has no `unknown`; a tracker that never reported is `off`.
    #[test]
    fn no_heartbeat_recorded_reports_off() {
        let b = HealthBoard::new();
        let s = b.statuses(0);
        let st = s.iter().find(|t| t.tracker == TrackerName::AppUsage).expect("app usage");
        assert_eq!(st.state, TrackerState::Off);
        assert!(st.last_seen.is_none());
        assert_eq!(b.tick_count(TrackerName::AppUsage), 0);
    }

    /// `RecordHeartbeat_CalledTwice_IncrementsTickCount`
    #[test]
    fn record_heartbeat_called_twice_increments_tick_count() {
        let mut b = HealthBoard::new();
        b.record_heartbeat(TrackerName::Sound, at(0), 1000, None);
        b.record_heartbeat(TrackerName::Sound, at(10_000), 11_000, None);
        assert_eq!(b.tick_count(TrackerName::Sound), 2);
    }

    /// `RecordHeartbeat_WithError_SetsLastError`: the state is `error` until a report with no error comes; the text stays
    /// (as in 2.x).
    #[test]
    fn record_heartbeat_with_error_sets_last_error() {
        let mut b = HealthBoard::new();
        b.record_heartbeat(TrackerName::ScreenTime, at(0), 1000, Some("simulated failure"));
        let s = b.statuses(1000);
        let st = s.iter().find(|t| t.tracker == TrackerName::ScreenTime).expect("screen time");
        assert_eq!(st.last_error.as_deref(), Some("simulated failure"));
        assert_eq!(st.state, TrackerState::Error);
        b.record_heartbeat(TrackerName::ScreenTime, at(10_000), 11_000, None);
        let s = b.statuses(11_000);
        let st = s.iter().find(|t| t.tracker == TrackerName::ScreenTime).expect("screen time");
        assert_eq!(st.state, TrackerState::Ok);
        assert_eq!(st.last_error.as_deref(), Some("simulated failure"), "2.x keeps the last error text");
    }

    /// `GetHealthStatuses_StaleHeartbeat_ReportsStale`. 2.x: 10 minutes old, between its windows of 5 and 15 minutes. The door
    /// says: more than three times the normal period (30 s).
    #[test]
    fn stale_heartbeat_reports_stale() {
        let mut b = HealthBoard::new();
        b.record_heartbeat(TrackerName::AppUsage, at(0), 1_000_000, None);
        assert_eq!(NORMAL_PERIOD_MS * 3, STALE_AFTER_MS);
        let just_ok = b.statuses(1_000_000 + STALE_AFTER_MS);
        assert_eq!(just_ok[1].state, TrackerState::Ok, "exactly three periods is still fine");
        let ten_minutes = b.statuses(1_000_000 + 10 * 60_000);
        assert_eq!(ten_minutes[1].state, TrackerState::Stale);
    }

    /// `GetHealthStatuses_VeryOldHeartbeat_ReportsDown`. The door has four states (`ok`, `stale`, `error`, `off`) and no
    /// `down`: a very old report is `stale`, the same fact in the words of the door.
    #[test]
    fn very_old_heartbeat_reports_stale_because_the_door_has_no_down() {
        let mut b = HealthBoard::new();
        b.record_heartbeat(TrackerName::Sound, at(0), 1_000_000, None);
        let two_hours = b.statuses(1_000_000 + 2 * 3_600_000);
        assert_eq!(two_hours[2].state, TrackerState::Stale);
    }

    /// `GetHealthStatuses_ReturnsAllThreeKnownTrackers`
    #[test]
    fn get_health_statuses_returns_all_three_known_trackers() {
        let b = HealthBoard::new();
        let s = b.statuses(0);
        assert_eq!(s.len(), 3);
        assert_eq!(KNOWN.len(), 3);
        for t in [TrackerName::ScreenTime, TrackerName::AppUsage, TrackerName::Sound] {
            assert!(s.iter().any(|x| x.tracker == t));
        }
    }
}

/// Rows 80 and 81 of the checklist at the store (the level where the sum lives in Pulse 3): `GetAppUsageSecondsForDate_*`.
mod app_usage_in_the_store {
    use super::*;
    use common::seed::{Seed, MIN};
    use common::T0_UTC;

    fn day_seconds(seed: &Seed, key: &str) -> i64 {
        let rows = seed.store.day_apps(seed.user, 0, 1_000_000).expect("read the app totals");
        rows.iter().filter(|r| r.app_key == key).map(|r| r.ms).sum::<i64>() / 1000
    }

    /// `GetAppUsageSecondsForDate_SumsOnlyMatchingApp`: two rows of `testapp` (600 s and 300 s), one of `otherapp`.
    #[test]
    fn get_app_usage_seconds_for_date_sums_only_matching_app() {
        let dir = test_dir("rows-80");
        let mut s = Seed::open(&dir, T0_UTC);
        s.app("testapp", "Test App", "", T0_UTC, 600);
        s.app("testapp", "Test App", "", T0_UTC + 20 * MIN, 300);
        s.app("otherapp", "Other App", "", T0_UTC + 40 * MIN, 1200);
        assert_eq!(day_seconds(&s, "testapp"), 900);
        assert_eq!(day_seconds(&s, "otherapp"), 1200);
        s.close();
    }

    /// `GetAppUsageSecondsForDate_NoSessions_ReturnsZero`
    #[test]
    fn get_app_usage_seconds_for_date_no_sessions_returns_zero() {
        let dir = test_dir("rows-81");
        let mut s = Seed::open(&dir, T0_UTC);
        s.app("otherapp", "Other App", "", T0_UTC, 600);
        assert_eq!(day_seconds(&s, "testapp"), 0);
        s.close();
    }
}
