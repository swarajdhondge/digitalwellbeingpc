//! Every number of the counting rules, in one place. Each has the 2.x place it comes from
//! (the project notes section 7) and, where Pulse 3 does not use it, the reason.

/// Idle threshold of screen time and the away threshold of app time: 300 s (STT:42, AUT:24). The core asks the
/// system part for this one idle notice.
pub const IDLE_THRESHOLD_S: u32 = 300;
/// The thresholds that the core registers with the system part (`SystemPart::register_idle_thresholds`).
pub const IDLE_THRESHOLDS_S: [u32; 1] = [IDLE_THRESHOLD_S];

/// "Last seen" is noted for every open row at most this often (data-format 4.2). 10 s.
pub const LAST_SEEN_INTERVAL_MS: u64 = 10_000;
/// The safety check of the front app, while an app row could be open but none is (the design; 2.x checks at 1 s,
///). 5 s.
pub const SAFETY_CHECK_INTERVAL_MS: u64 = 5_000;
/// A wall clock that is further than this from the monotonic clock is a clock jump (data-format 4.5).
pub const CLOCK_JUMP_TOLERANCE_MS: i64 = 2_000;
/// More than this between two inputs to the core, while a row is open, means that the PC slept or froze with no
/// event (the service wakes the core at least every `LAST_SEEN_INTERVAL_MS`). 2.x MaxTickGap, 60 s (STT:44, AUT:25).
/// Screen time then counts 1 s at most (STT:236); the app row ends at the last input and a new one starts now
/// (AUT:302-315).
pub const MAX_SILENCE_MS: u64 = 60_000;
/// What screen time counts for a silence (STT:236: the gap counts as one tick).
pub const SILENCE_CREDIT_MS: u64 = 1_000;
/// A stored row is never longer than this (DatabaseService.cs:218; data-format 3.4 check). 24 h. The midnight cut
/// and the close at an offset change keep every row under it.
pub const MAX_ROW_MS: i64 = 86_400_000;

// Constants of 2.x that Pulse 3 does not copy, so that nobody looks for them:
// - Screen and app save interval, 5 min (STT:43, AUT:23), and the 60 s save timer (AUT:65), and the 30 s minimum of
//   a saved segment (STT:307, AUT:188): replaced by one row per stretch with "last seen".
// - The 1 s tick (STT:110, AUT:71): replaced by events. MaxTickGap is kept: `MAX_SILENCE_MS`. A clock
//   jump is found by the wall clock against the monotonic clock.
// - Heartbeats of 30 s and 60 s, the health windows of 5 and 15 min, the live snapshot (30 s, 2 min):.
// - Website, sound and focus constants: other cards.
