//! The idle rules of the notices (spec 2.3), with no system call. GNOME gives watches (Mutter's `AddIdleWatch` and
//! `AddUserActiveWatch`); this state decides which watch gives a notice, so that a threshold that is passed gives one
//! notice only, and the first input after it gives one `InputReturned`.

/// Which thresholds have given their notice, since the last input.
#[derive(Debug, Default)]
pub struct IdleTracker {
    thresholds: Vec<u32>,
    fired: Vec<u32>,
}

impl IdleTracker {
    pub fn new() -> Self {
        IdleTracker::default()
    }

    /// Replace the thresholds (seconds). A threshold that was passed and is still in the list stays passed.
    pub fn set(&mut self, seconds: &[u32]) {
        let mut t: Vec<u32> = seconds.iter().copied().filter(|s| *s > 0).collect();
        t.sort_unstable();
        t.dedup();
        self.fired.retain(|s| t.contains(s));
        self.thresholds = t;
    }

    pub fn thresholds(&self) -> &[u32] {
        &self.thresholds
    }

    /// The system says the watch of `seconds` fired. True when a notice is new and must go out.
    pub fn passed(&mut self, seconds: u32) -> bool {
        if !self.thresholds.contains(&seconds) || self.fired.contains(&seconds) {
            return false;
        }
        self.fired.push(seconds);
        true
    }

    /// The idle time now is `idle_seconds`: the thresholds that are passed already and have no notice yet, in order.
    /// A threshold passed before it was registered gives its notice at once (the contract of `register_idle_thresholds`).
    pub fn catch_up(&mut self, idle_seconds: u32) -> Vec<u32> {
        let due: Vec<u32> = self.thresholds.iter().copied().filter(|s| *s <= idle_seconds && !self.fired.contains(s)).collect();
        self.fired.extend(due.iter().copied());
        due
    }

    /// A watch for the return of input is needed while a notice is out.
    pub fn away(&self) -> bool {
        !self.fired.is_empty()
    }

    /// Input is back. True when a notice was out, so one `InputReturned` must go out.
    pub fn returned(&mut self) -> bool {
        let was_away = self.away();
        self.fired.clear();
        was_away
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_threshold_gives_one_notice_then_one_return() {
        let mut t = IdleTracker::new();
        t.set(&[300, 60, 300]);
        assert_eq!(t.thresholds(), &[60, 300]);
        assert!(!t.away());
        assert!(t.passed(60));
        assert!(!t.passed(60), "the same watch fired twice");
        assert!(t.away());
        assert!(t.passed(300));
        assert!(t.returned());
        assert!(!t.returned(), "one return only");
        assert!(t.passed(60), "a new idle period gives the notice again");
    }

    #[test]
    fn an_unknown_watch_is_ignored() {
        let mut t = IdleTracker::new();
        t.set(&[60]);
        assert!(!t.passed(120));
        assert!(!t.away());
    }

    #[test]
    fn a_passed_threshold_gives_its_notice_at_once_and_not_twice() {
        let mut t = IdleTracker::new();
        t.set(&[60, 300, 900]);
        assert_eq!(t.catch_up(400), vec![60, 300]);
        assert!(t.catch_up(400).is_empty());
        assert!(!t.passed(300), "Mutter's own watch fires later: no second notice");
        assert!(t.passed(900));
    }

    #[test]
    fn a_new_list_keeps_the_notices_that_are_out() {
        let mut t = IdleTracker::new();
        t.set(&[60, 300]);
        assert!(t.passed(60));
        t.set(&[60, 600]);
        assert!(!t.passed(60));
        assert!(t.returned());
        t.set(&[600]);
        t.set(&[]);
        assert!(!t.away());
    }
}
