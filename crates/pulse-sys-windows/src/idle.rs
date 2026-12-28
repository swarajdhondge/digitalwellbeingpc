//! Idle as notices.
//!
//! The service registers thresholds (300 s for screen time and app time, and others). This state machine turns one
//! reading of "milliseconds since the last input" (`GetLastInputInfo`) into the notices of the contract:
//! `Passed` when a threshold is passed, and `Returned` when input comes back. It holds no clock and calls no system:
//! the caller gives it the monotonic time and the idle time of the same moment, so a macOS test machine can test it.
//!
//! How the caller drives it: one timer set to the moment the next threshold will be passed
//! ([`IdleWatch::next_check_in_ms`]); while the user is idle, one check per second to see the return fast.

use std::collections::BTreeSet;

/// The first input after the idle time moves the time of the last input forward by at least this much, or it is
/// not input (the tick count has a resolution of about 16 ms and the two clocks are read a little apart).
const RETURN_MARGIN_MS: u64 = 500;
/// While the user is idle, the return is looked for this often.
pub const RETURN_CHECK_MS: u64 = 1_000;
/// A timer is never set shorter than this.
const MIN_WAIT_MS: u64 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdleNote {
    /// The user has been idle for `seconds`. `due_mono_ms` is the moment it was passed (the last input plus the
    /// seconds), also when the check came late or when the threshold was registered after it was passed.
    Passed { seconds: u32, due_mono_ms: u64 },
    /// Input came back. `at_mono_ms` is the time of that input.
    Returned { at_mono_ms: u64 },
}

#[derive(Debug, Default)]
pub struct IdleWatch {
    thresholds: BTreeSet<u32>,
    fired: BTreeSet<u32>,
    /// The time of the last input (monotonic ms) as it was when the last notice went out. The base of "input is back".
    base_last_input: Option<u64>,
    idle: bool,
}

impl IdleWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the thresholds. A new registration starts the watch again: every threshold that is already passed
    /// gives its notice at the next check (a restarted service must learn that the user is idle), and an open idle
    /// state stays open until the input returns.
    pub fn set_thresholds(&mut self, seconds: &[u32]) {
        self.thresholds = seconds.iter().copied().filter(|s| *s > 0).collect();
        self.fired.clear();
    }

    pub fn thresholds(&self) -> impl Iterator<Item = u32> + '_ {
        self.thresholds.iter().copied()
    }

    /// True while a threshold has been passed and the input has not returned.
    pub fn is_idle(&self) -> bool {
        self.idle
    }

    /// One reading. `now_mono_ms` and `idle_ms` are read at the same moment.
    pub fn check(&mut self, now_mono_ms: u64, idle_ms: u64) -> Vec<IdleNote> {
        let last_input = now_mono_ms.saturating_sub(idle_ms);
        let mut notes = Vec::new();
        if self.idle {
            if let Some(base) = self.base_last_input {
                if last_input > base + RETURN_MARGIN_MS {
                    notes.push(IdleNote::Returned { at_mono_ms: last_input });
                    self.idle = false;
                    self.fired.clear();
                    self.base_last_input = None;
                }
            }
        }
        for seconds in self.thresholds.iter().copied() {
            if self.fired.contains(&seconds) {
                continue;
            }
            let due = last_input + u64::from(seconds) * 1000;
            if due <= now_mono_ms {
                self.fired.insert(seconds);
                self.idle = true;
                self.base_last_input = Some(last_input);
                notes.push(IdleNote::Passed { seconds, due_mono_ms: due });
            }
        }
        notes
    }

    /// When the caller must look again, in milliseconds from now. `None` when nothing is to be watched.
    pub fn next_check_in_ms(&self, now_mono_ms: u64, idle_ms: u64) -> Option<u64> {
        if self.idle {
            return Some(RETURN_CHECK_MS);
        }
        let last_input = now_mono_ms.saturating_sub(idle_ms);
        self.thresholds
            .iter()
            .filter(|s| !self.fired.contains(s))
            .map(|s| (last_input + u64::from(*s) * 1000).saturating_sub(now_mono_ms))
            .min()
            .map(|wait| wait.max(MIN_WAIT_MS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_000_000;

    #[test]
    fn threshold_passes_at_last_input_plus_seconds_even_when_the_check_is_late() {
        let mut w = IdleWatch::new();
        w.set_thresholds(&[300]);
        // last input at T0; a check at T0 + 299 s: nothing yet, and the next check is due in 1 s.
        assert!(w.check(T0 + 299_000, 299_000).is_empty());
        assert_eq!(w.next_check_in_ms(T0 + 299_000, 299_000), Some(1_000));
        // the check comes 4 s late: the notice still carries the moment the threshold was passed.
        let notes = w.check(T0 + 304_000, 304_000);
        assert_eq!(notes, vec![IdleNote::Passed { seconds: 300, due_mono_ms: T0 + 300_000 }]);
        assert!(w.is_idle());
        // one notice only
        assert!(w.check(T0 + 305_000, 305_000).is_empty());
    }

    #[test]
    fn while_idle_the_check_runs_every_second_and_input_gives_one_return() {
        let mut w = IdleWatch::new();
        w.set_thresholds(&[300]);
        w.check(T0 + 300_000, 300_000);
        assert_eq!(w.next_check_in_ms(T0 + 300_500, 300_500), Some(RETURN_CHECK_MS));
        // input at T0 + 420 s: idle is 0.3 s at the check at T0 + 420.3 s.
        let notes = w.check(T0 + 420_300, 300);
        assert_eq!(notes, vec![IdleNote::Returned { at_mono_ms: T0 + 420_000 }]);
        assert!(!w.is_idle());
        // the user is active again: the next look is at the moment the threshold would be passed.
        assert_eq!(w.next_check_in_ms(T0 + 420_300, 300), Some(299_700));
        // and the threshold can pass again
        let notes = w.check(T0 + 720_000, 300_000);
        assert_eq!(notes, vec![IdleNote::Passed { seconds: 300, due_mono_ms: T0 + 720_000 }]);
    }

    #[test]
    fn a_threshold_that_is_already_passed_when_it_is_registered_gives_its_notice_at_once_with_the_old_time() {
        let mut w = IdleWatch::new();
        // the user has been idle for 500 s when the service registers 300 s and 900 s
        w.set_thresholds(&[300, 900]);
        let notes = w.check(T0 + 500_000, 500_000);
        assert_eq!(notes, vec![IdleNote::Passed { seconds: 300, due_mono_ms: T0 + 300_000 }]);
        // the 900 s notice comes later, while idle
        assert!(w.check(T0 + 899_000, 899_000).is_empty());
        let notes = w.check(T0 + 900_000, 900_000);
        assert_eq!(notes, vec![IdleNote::Passed { seconds: 900, due_mono_ms: T0 + 900_000 }]);
    }

    #[test]
    fn registering_again_while_idle_sends_the_notice_again_and_keeps_the_idle_state() {
        let mut w = IdleWatch::new();
        w.set_thresholds(&[300]);
        w.check(T0 + 310_000, 310_000);
        // the service restarts and registers again: it must learn that the user is idle
        w.set_thresholds(&[300]);
        let notes = w.check(T0 + 311_000, 311_000);
        assert_eq!(notes, vec![IdleNote::Passed { seconds: 300, due_mono_ms: T0 + 300_000 }]);
        // and the return is still seen once
        let notes = w.check(T0 + 400_100, 100);
        assert_eq!(notes, vec![IdleNote::Returned { at_mono_ms: T0 + 400_000 }]);
    }

    #[test]
    fn input_before_the_threshold_moves_the_next_check_and_gives_no_notice() {
        let mut w = IdleWatch::new();
        w.set_thresholds(&[300]);
        // timer set for T0 + 300 s; at T0 + 299 s the user touched the mouse
        assert!(w.check(T0 + 300_000, 1_000).is_empty());
        assert_eq!(w.next_check_in_ms(T0 + 300_000, 1_000), Some(299_000));
        assert!(!w.is_idle());
    }

    #[test]
    fn clock_jitter_is_not_a_return() {
        let mut w = IdleWatch::new();
        w.set_thresholds(&[300]);
        w.check(T0 + 300_000, 300_000);
        // the idle reading is a few ms smaller than the clock gave: the last input looks 40 ms later. Not a return.
        assert!(w.check(T0 + 301_000, 300_960).is_empty());
        assert!(w.is_idle());
    }

    #[test]
    fn no_thresholds_means_nothing_to_watch() {
        let mut w = IdleWatch::new();
        assert_eq!(w.next_check_in_ms(T0, 0), None);
        w.set_thresholds(&[0]);
        assert_eq!(w.next_check_in_ms(T0, 0), None);
        assert!(w.check(T0 + 10_000_000, 10_000_000).is_empty());
    }
}
