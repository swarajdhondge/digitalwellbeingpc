//! The two clocks of rule 2 (`spec/system-part.md` section 1): the wall clock, and a monotonic clock that never
//! jumps and counts the time asleep. On macOS the monotonic clock is `mach_continuous_time` (stage 0 review
//! finding 3), in the units of `mach_timebase_info`.

use super::ffi;
use pulse_sys::EventTimes;
use pulse_types::model::Stamp;
use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds on the continuous clock. It counts the time asleep and never jumps.
pub fn mono_ms() -> u64 {
    let mut tb = ffi::MachTimebase { numer: 0, denom: 0 };
    // SAFETY: `tb` is a valid out pointer for the call.
    unsafe { ffi::mach_timebase_info(&mut tb) };
    let (numer, denom) = if tb.denom == 0 { (1, 1) } else { (u128::from(tb.numer), u128::from(tb.denom)) };
    // SAFETY: a call with no arguments.
    let ticks = u128::from(unsafe { ffi::mach_continuous_time() });
    (ticks * numer / denom / 1_000_000) as u64
}

/// UTC milliseconds since 1970.
pub fn wall_utc_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Read the time zone of the PC again. `localtime_r` keeps the zone that it read first; after a zone change this makes
/// the offset of the new zone count.
pub fn refresh_zone() {
    // SAFETY: a call with no arguments; it only re-reads the zone of the process.
    unsafe { ffi::tzset() };
}

/// The local offset from UTC in minutes for a UTC moment, by the zone rules of this Mac (spec 2.5).
pub fn offset_min_at(utc_ms: i64) -> Option<i32> {
    let t = utc_ms.div_euclid(1000);
    let mut tm = ffi::Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    // SAFETY: `t` and `tm` are valid for the call; `localtime_r` is thread safe.
    let r = unsafe { ffi::localtime_r(&t, &mut tm) };
    if r.is_null() { None } else { Some((tm.tm_gmtoff / 60) as i32) }
}

/// Both clocks, read one after the other.
pub fn times_now() -> EventTimes {
    let mono = mono_ms();
    let utc_ms = wall_utc_ms();
    EventTimes { wall: Stamp { utc_ms, offset_min: offset_min_at(utc_ms).unwrap_or(0) }, mono_ms: mono }
}

/// The two times of an earlier moment on the monotonic clock: the wall clock is moved back by the same distance.
/// Used for a notice that is made later than the moment it is about (an idle threshold that passed a while ago).
pub fn times_at_mono(mono: u64) -> EventTimes {
    let now = times_now();
    let back = now.mono_ms.saturating_sub(mono) as i64;
    let utc_ms = now.wall.utc_ms - back;
    EventTimes { wall: Stamp { utc_ms, offset_min: offset_min_at(utc_ms).unwrap_or(now.wall.offset_min) }, mono_ms: mono }
}

/// Milliseconds since the last input of any kind in this session. `None` when the system gives a value that is not a number.
pub fn idle_ms() -> Option<u64> {
    // SAFETY: a call with plain numbers and no pointers.
    let s = unsafe { ffi::CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    (s.is_finite() && s >= 0.0).then(|| (s * 1000.0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_monotonic_clock_does_not_go_back_and_the_two_clocks_agree_on_the_order_of_a_second() {
        let a = times_now();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let b = times_now();
        assert!(b.mono_ms >= a.mono_ms + 25, "{} then {}", a.mono_ms, b.mono_ms);
        let wall_gap = b.wall.utc_ms - a.wall.utc_ms;
        let mono_gap = (b.mono_ms - a.mono_ms) as i64;
        assert!((wall_gap - mono_gap).abs() < 100, "wall {wall_gap} mono {mono_gap}");
    }

    #[test]
    fn the_offset_is_a_whole_number_of_minutes_inside_the_real_range() {
        let off = offset_min_at(1_800_000_000_000).expect("an offset");
        assert!((-14 * 60..=14 * 60).contains(&off), "{off}");
    }

    #[test]
    fn a_time_at_an_earlier_mono_moment_is_moved_back_by_the_same_distance() {
        let now = times_now();
        let earlier = times_at_mono(now.mono_ms - 5_000);
        assert_eq!(earlier.mono_ms, now.mono_ms - 5_000);
        let back = now.wall.utc_ms - earlier.wall.utc_ms;
        assert!((4_900..=5_200).contains(&back), "{back}");
    }
}
