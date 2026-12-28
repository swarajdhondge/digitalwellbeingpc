//! The two clocks of the service: the monotonic clock of the system (the one that the helper reads for `mono_ms`,
//! door E.6) and the wall clock. The service reads both through a `Clock`, so that a test sets them by hand.

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub trait Clock: Send + Sync {
    /// Milliseconds on the monotonic clock of the system. It counts the time asleep and never jumps.
    fn mono_ms(&self) -> u64;
    /// UTC milliseconds since 1970-01-01.
    fn utc_ms(&self) -> i64;
    /// Both clocks read at one moment: `(mono_ms, utc_ms)`. A test clock that the test thread sets must give a pair that
    /// belongs together; two separate reads can meet a `set` in between and see a jump of the wall clock that never happened.
    fn both_ms(&self) -> (u64, i64) {
        let utc = self.utc_ms();
        (self.mono_ms(), utc)
    }
    /// True for the real clocks: the timer of the service then sleeps for real time. A test clock moves only when
    /// the test says so, and the service waits for the next message instead.
    fn is_real(&self) -> bool;
}

/// The clocks of this PC.
pub struct SystemClock;

impl Clock for SystemClock {
    fn mono_ms(&self) -> u64 {
        crate::os::mono_ms()
    }
    fn utc_ms(&self) -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
    }
    fn is_real(&self) -> bool {
        true
    }
}

/// A clock that a test moves by hand. `mono` and `utc` move together with `advance`.
#[derive(Debug, Default)]
pub struct TestClock {
    /// `(mono, utc)` under one lock, so a reader never sees the mono time of one `set` and the wall time of another.
    now: Mutex<(u64, i64)>,
}

impl TestClock {
    pub fn new(mono_ms: u64, utc_ms: i64) -> TestClock {
        TestClock { now: Mutex::new((mono_ms, utc_ms)) }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, (u64, i64)> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn set(&self, mono_ms: u64, utc_ms: i64) {
        *self.lock() = (mono_ms, utc_ms);
    }
    pub fn advance(&self, ms: u64) {
        let mut g = self.lock();
        *g = (g.0 + ms, g.1 + ms as i64);
    }
}

impl Clock for TestClock {
    fn mono_ms(&self) -> u64 {
        self.lock().0
    }
    fn utc_ms(&self) -> i64 {
        self.lock().1
    }
    fn both_ms(&self) -> (u64, i64) {
        *self.lock()
    }
    fn is_real(&self) -> bool {
        false
    }
}
