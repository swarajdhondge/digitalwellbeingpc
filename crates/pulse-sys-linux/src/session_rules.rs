//! The rules that turn the signals of logind and the screen saver into the session events of section 2.4, with no
//! system call.
//!
//! The lock comes from two places: logind sends `Lock` and `Unlock` to the session, and the screen saver sends
//! `ActiveChanged` (logind alone is not reliable for locks, spec 2.4). Both can say the same thing, so a tracker
//! keeps one state and gives an event only when the state changes.

use pulse_sys::SessionKind;
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct LockTracker {
    locked: bool,
}

impl LockTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// `true`: something says the screen is locked now.
    pub fn set_locked(&mut self, locked: bool) -> Option<SessionKind> {
        if self.locked == locked {
            return None;
        }
        self.locked = locked;
        Some(if locked { SessionKind::Locked } else { SessionKind::Unlocked })
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }
}

/// `PrepareForSleep(b)` of logind: `true` before sleep, `false` after the wake.
pub fn sleep_event(about_to_sleep: bool) -> SessionKind {
    if about_to_sleep { SessionKind::GoingToSleep } else { SessionKind::WokeUp }
}

/// `PrepareForShutdown(b)` of logind. Only the start of a shutdown or a reboot is a sign out.
pub fn shutdown_event(about_to_shut_down: bool) -> Option<SessionKind> {
    about_to_shut_down.then_some(SessionKind::SigningOut)
}

/// `SessionRemoved(id, path)` of logind: the session of this helper ended.
pub fn session_removed_event(removed_id: &str, own_id: &str) -> Option<SessionKind> {
    (!own_id.is_empty() && removed_id == own_id).then_some(SessionKind::SigningOut)
}

/// `PropertiesChanged` of `org.freedesktop.timedate1`: a zone change only when the property `Timezone` is in the
/// changed list. The other properties (`NTPSynchronized`, `TimeUSec`) are not a zone change.
pub fn zone_event<V>(interface: &str, changed: &HashMap<String, V>) -> Option<SessionKind> {
    (interface == "org.freedesktop.timedate1" && changed.contains_key("Timezone")).then_some(SessionKind::TimeZoneChanged)
}

/// The jump of the wall clock when the system set it. `offset` is `wall - mono` in milliseconds; a clock set moves it,
/// a normal tick does not.
pub fn clock_delta_ms(old_offset: i64, new_offset: i64) -> i64 {
    new_offset - old_offset
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_sources_of_one_lock_give_one_event() {
        let mut t = LockTracker::new();
        assert_eq!(t.set_locked(true), Some(SessionKind::Locked)); // logind Lock
        assert_eq!(t.set_locked(true), None); // screen saver ActiveChanged(true)
        assert_eq!(t.set_locked(false), Some(SessionKind::Unlocked));
        assert_eq!(t.set_locked(false), None);
        assert!(!t.is_locked());
    }

    #[test]
    fn sleep_and_shutdown() {
        assert_eq!(sleep_event(true), SessionKind::GoingToSleep);
        assert_eq!(sleep_event(false), SessionKind::WokeUp);
        assert_eq!(shutdown_event(true), Some(SessionKind::SigningOut));
        assert_eq!(shutdown_event(false), None);
    }

    #[test]
    fn only_our_own_session_is_a_sign_out() {
        assert_eq!(session_removed_event("3", "3"), Some(SessionKind::SigningOut));
        assert_eq!(session_removed_event("4", "3"), None);
        assert_eq!(session_removed_event("3", ""), None);
    }

    #[test]
    fn zone_change_needs_the_timezone_property() {
        let mut changed: HashMap<String, u8> = HashMap::new();
        changed.insert("NTPSynchronized".into(), 1);
        assert_eq!(zone_event("org.freedesktop.timedate1", &changed), None);
        changed.insert("Timezone".into(), 1);
        assert_eq!(zone_event("org.freedesktop.timedate1", &changed), Some(SessionKind::TimeZoneChanged));
        assert_eq!(zone_event("org.example.other", &changed), None);
    }

    #[test]
    fn clock_delta_is_the_move_of_the_offset() {
        assert_eq!(clock_delta_ms(1_700_000_000_000, 1_700_000_003_600), 3_600);
        assert_eq!(clock_delta_ms(5, 5), 0);
    }
}
