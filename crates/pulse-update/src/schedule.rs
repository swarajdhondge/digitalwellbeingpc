//! When Pulse looks for an update (rules-and-shell.md section 10, 2.x `UpdateBackground`). The first check comes once 60 s
//! have passed since the start, also after a start at login. The next ones come every 24 h. The mode "only when I check"
//! never checks in the background. The schedule lives in memory only, so each start of the service starts it again.
//! The times are milliseconds of the monotonic clock of the service.

use pulse_types::model::UpdateMode;

/// The wait before the first check.
pub const FIRST_CHECK_MS: u64 = 60_000;
/// The time between two checks.
pub const CHECK_EVERY_MS: u64 = 24 * 60 * 60 * 1000;

/// A stored mode name; a name that is not known gives the default, "download and ask" (2.x: a bad settings file gives the
/// default, row 229). A word that this build does not know reads as `Unknown` on the wire and counts as the default too.
pub fn mode_or_default(text: &str) -> UpdateMode {
    UpdateMode::ALL.iter().copied().find(|m| m.wire_name() == text.trim()).unwrap_or(UpdateMode::DownloadAndAsk)
}

/// The wait before the first check of a start. A start at login waits as long as a start by hand (2.x row 225).
pub fn first_check_delay_ms(_startup_launch: bool) -> u64 {
    FIRST_CHECK_MS
}

/// Whether a package that waits in the packages folder is installed at the start of Pulse: only in the mode "Automatic"
/// (2.x row 228). In the other two modes the person decides.
pub fn installs_at_start(mode: UpdateMode) -> bool {
    mode == UpdateMode::Automatic
}

/// Whether the service looks for an update by itself in this mode (never in the mode "only when I check", 2.x row 227).
pub fn checks_in_background(mode: UpdateMode) -> bool {
    mode != UpdateMode::Manual
}

/// The moments of the background checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    next_ms: u64,
}

impl Schedule {
    /// A schedule that starts at `started_ms`.
    pub fn new(started_ms: u64, startup_launch: bool) -> Schedule {
        Schedule { next_ms: started_ms + first_check_delay_ms(startup_launch) }
    }

    /// A check is due now.
    pub fn due(&self, mode: UpdateMode, now_ms: u64) -> bool {
        checks_in_background(mode) && now_ms >= self.next_ms
    }

    /// The moment the service has to wake for the next check; `None` in the mode that never checks.
    pub fn wake(&self, mode: UpdateMode) -> Option<u64> {
        checks_in_background(mode).then_some(self.next_ms)
    }

    /// A check ran at `now_ms` (good or bad): the next one is 24 h later.
    pub fn checked(&mut self, now_ms: u64) {
        self.next_ms = now_ms + CHECK_EVERY_MS;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row 225: `FirstCheck_WaitsSixtySeconds_AlsoForSignInStarts` (2 rows: the two modes that check).
    #[test]
    fn first_check_waits_sixty_seconds_also_for_sign_in_starts() {
        for mode in [UpdateMode::DownloadAndAsk, UpdateMode::Automatic] {
            for startup in [false, true] {
                let s = Schedule::new(1_000, startup);
                assert!(!s.due(mode, 1_000), "{mode:?} {startup}: not at the start");
                assert!(!s.due(mode, 1_000 + 59_999), "{mode:?} {startup}: not before 60 s");
                assert!(s.due(mode, 1_000 + 60_000), "{mode:?} {startup}: at 60 s");
                assert_eq!(s.wake(mode), Some(61_000));
            }
        }
    }

    /// Row 226: `NextChecks_RunEvery24Hours` (2 rows).
    #[test]
    fn next_checks_run_every_24_hours() {
        for mode in [UpdateMode::DownloadAndAsk, UpdateMode::Automatic] {
            let mut s = Schedule::new(0, false);
            s.checked(70_000);
            assert!(!s.due(mode, 70_000 + CHECK_EVERY_MS - 1), "{mode:?}");
            assert!(s.due(mode, 70_000 + CHECK_EVERY_MS), "{mode:?}");
            s.checked(70_000 + CHECK_EVERY_MS + 5);
            assert_eq!(s.wake(mode), Some(70_000 + 2 * CHECK_EVERY_MS + 5));
        }
    }

    /// Row 227: `OnlyWhenICheck_NeverChecksInTheBackground`.
    #[test]
    fn only_when_i_check_never_checks_in_the_background() {
        let s = Schedule::new(0, false);
        assert!(!checks_in_background(UpdateMode::Manual));
        assert!(!s.due(UpdateMode::Manual, u64::MAX / 2));
        assert_eq!(s.wake(UpdateMode::Manual), None);
        assert!(checks_in_background(UpdateMode::Automatic) && checks_in_background(UpdateMode::DownloadAndAsk));
    }

    /// Row 228: `OnlyInstallAutomatically_InstallsAtStart` (3 rows).
    #[test]
    fn only_install_automatically_installs_at_start() {
        assert!(installs_at_start(UpdateMode::Automatic));
        assert!(!installs_at_start(UpdateMode::DownloadAndAsk));
        assert!(!installs_at_start(UpdateMode::Manual));
    }

    /// Row 230: `UpdateMode_DefaultsToDownloadAndAsk_AndRoundTrips`.
    #[test]
    fn update_mode_defaults_to_download_and_ask_and_round_trips() {
        assert_eq!(mode_or_default(""), UpdateMode::DownloadAndAsk);
        for m in UpdateMode::ALL {
            assert_eq!(mode_or_default(m.wire_name()), *m);
        }
    }

    /// Row 229 (the part that belongs here): a name that is not known, or an empty one, gives the default. The part about
    /// "no folder is made" is the test `reading_the_mode_creates_nothing` of `pulse-service/src/updater.rs`.
    #[test]
    fn a_bad_mode_name_gives_the_default() {
        for bad in ["", "   ", "Automatic", "sometimes", "{\"UpdateMode\":1}"] {
            assert_eq!(mode_or_default(bad), UpdateMode::DownloadAndAsk, "{bad:?}");
        }
        assert_eq!(mode_or_default(" manual "), UpdateMode::Manual, "spaces around a good name are fine");
    }
}
