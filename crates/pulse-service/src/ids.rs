//! Random ids from the random source of the system (`/dev/urandom` or `BCryptGenRandom`), never a counter
//! (door E.5 and F: an alert id and a confirm id cannot be guessed and stay unique after a restart).

use pulse_core::rules::alerts::IdSource;

/// The id of an alert: 16 hex digits, as in the examples of the door.
pub struct RandomAlertIds;

impl IdSource for RandomAlertIds {
    fn next_alert_id(&mut self) -> String {
        // The random source of the system does not fail on a working PC. If it does, a counter is worse than a stop.
        crate::os::random_hex(8).expect("the random source of the system works")
    }
}

/// A confirm id: 20 hex digits.
pub fn confirm_id() -> String {
    crate::os::random_hex(10).expect("the random source of the system works")
}

/// A start token: 256 bits (door C).
pub fn start_token() -> String {
    crate::os::random_hex(32).expect("the random source of the system works")
}

/// Do two secrets match? The time does not depend on where they differ. A different length is a
/// mismatch at once: the length of a start token is not a secret.
pub fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::same_secret;

    #[test]
    fn a_secret_matches_only_the_same_text() {
        assert!(same_secret("0a1b", "0a1b"));
        assert!(!same_secret("0a1b", "0a1c"));
        assert!(!same_secret("0a1b", "1a1b"));
        assert!(!same_secret("0a1b", "0a1b0"));
        assert!(!same_secret("", "0"));
    }
}
