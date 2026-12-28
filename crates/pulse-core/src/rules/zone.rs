//! Time of day for the rules that read the clock of the wall (wind-down, the schedule of a limit), with no date
//! library. The core knows the offset of the PC's zone only for the moments that the service asked about, so a rule
//! that looks into the future (the next window start) asks a [`ZoneRules`] for the offset at that future moment.
//! This keeps a window start right across a daylight saving change.

use crate::time::{floor_div, local_day, MS_PER_DAY, MS_PER_MINUTE};

/// The offset of the PC's zone for any UTC moment, in minutes that local time is ahead of UTC.
pub trait ZoneRules {
    fn offset_min(&self, utc_ms: i64) -> i32;
}

/// A zone that never changes its offset.
#[derive(Debug, Clone, Copy)]
pub struct FixedZone(pub i32);

impl ZoneRules for FixedZone {
    fn offset_min(&self, _utc_ms: i64) -> i32 {
        self.0
    }
}

/// A zone with a list of changes: `initial` until the first step, then the offset of the last step that is not
/// after the moment. For tests of daylight saving days; the service may hold a table of the zone rules.
#[derive(Debug, Clone)]
pub struct StepZone {
    pub initial: i32,
    /// `(from_utc_ms, offset_min)`, sorted by the first value.
    pub steps: Vec<(i64, i32)>,
}

impl ZoneRules for StepZone {
    fn offset_min(&self, utc_ms: i64) -> i32 {
        self.steps.iter().rev().find(|(from, _)| *from <= utc_ms).map_or(self.initial, |(_, off)| *off)
    }
}

/// Minutes after local midnight (0 to 1439) of a UTC moment with an offset. 2.x: `time.Hour * 60 + time.Minute`.
pub fn minute_of_day(utc_ms: i64, off_min: i32) -> u32 {
    let local = utc_ms + i64::from(off_min) * MS_PER_MINUTE;
    (local.rem_euclid(MS_PER_DAY) / MS_PER_MINUTE) as u32
}

/// Whether a minute of the day is inside a daily window. The window is `start <= t < end`, and it wraps past
/// midnight when `start > end`. A window with `start == end` is empty (2.x: `WindDownService.IsTimeInWindDownPeriod`
/// and `AppLimitService.IsTimeInSchedule`, the same maths).
pub fn in_window(minute: u32, start: u32, end: u32) -> bool {
    if start <= end { minute >= start && minute < end } else { minute >= start || minute < end }
}

/// The UTC moment at which local day `day` shows `minute` after midnight, with the offset rules of `zone`.
pub fn local_instant(day: i64, minute: u32, zone: &dyn ZoneRules) -> i64 {
    let as_utc = day * MS_PER_DAY + i64::from(minute) * MS_PER_MINUTE;
    let first = as_utc - i64::from(zone.offset_min(as_utc)) * MS_PER_MINUTE;
    as_utc - i64::from(zone.offset_min(first)) * MS_PER_MINUTE
}

/// The first UTC moment after `now_utc_ms` at which the local clock shows `minute` after midnight.
pub fn next_local_minute(now_utc_ms: i64, zone: &dyn ZoneRules, minute: u32) -> i64 {
    let today = local_day(now_utc_ms, zone.offset_min(now_utc_ms));
    for d in today - 1..=today + 2 {
        let t = local_instant(d, minute, zone);
        if t > now_utc_ms {
            return t;
        }
    }
    now_utc_ms + MS_PER_DAY
}

/// The first UTC moment after `now_utc_ms` at which a daily window starts or ends. None for an empty window.
pub fn next_window_change(now_utc_ms: i64, zone: &dyn ZoneRules, start: u32, end: u32) -> Option<i64> {
    if start == end {
        return None;
    }
    Some(next_local_minute(now_utc_ms, zone, start).min(next_local_minute(now_utc_ms, zone, end)))
}

/// The first local midnight after `now_utc_ms`.
pub fn next_midnight(now_utc_ms: i64, zone: &dyn ZoneRules) -> i64 {
    next_local_minute(now_utc_ms, zone, 0)
}

/// The local day number of a UTC moment in `zone`.
pub fn day_of(utc_ms: i64, zone: &dyn ZoneRules) -> i64 {
    floor_div(utc_ms + i64::from(zone.offset_min(utc_ms)) * MS_PER_MINUTE, MS_PER_DAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_maths_is_the_2x_maths() {
        // 9:00 to 17:00 and 22:00 to 6:00 (AppLimitServiceTests.IsLimitExceeded_*).
        assert!(in_window(12 * 60, 9 * 60, 17 * 60));
        assert!(!in_window(20 * 60, 9 * 60, 17 * 60));
        assert!(!in_window(17 * 60, 9 * 60, 17 * 60));
        assert!(in_window(23 * 60, 22 * 60, 6 * 60));
        assert!(in_window(3 * 60, 22 * 60, 6 * 60));
        assert!(!in_window(14 * 60, 22 * 60, 6 * 60));
        assert!(!in_window(5, 100, 100));
    }

    #[test]
    fn the_next_start_follows_a_clock_change() {
        // Berlin, 2026-03-29: +60 until 01:00 UTC, then +120. Start 07:00 local on the 29th is 05:00 UTC.
        let change = 1_774_746_000_000; // 2026-03-29T01:00:00Z
        let zone = StepZone { initial: 60, steps: vec![(change, 120)] };
        let now = change - 3 * 3_600_000; // 2026-03-28T22:00:00Z, 23:00 local
        assert_eq!(next_local_minute(now, &zone, 7 * 60), change + 4 * 3_600_000);
        // With the offset of now (+60) the answer would be one hour late.
        assert_eq!(next_local_minute(now, &FixedZone(60), 7 * 60), change + 5 * 3_600_000);
    }
}
