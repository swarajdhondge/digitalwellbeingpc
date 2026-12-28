//! The two clocks of rule 2 (`spec/system-part.md` section 1): the wall clock, and `CLOCK_BOOTTIME`, which never
//! jumps and counts the time asleep. The C calls are declared by hand, as in the service (decision).
#![allow(non_camel_case_types)]

use pulse_sys::EventTimes;
use pulse_types::model::Stamp;
use std::ffi::{c_char, c_int, c_long};
use std::io;

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

/// `struct tm` has the same layout on glibc and musl.
#[repr(C)]
struct Tm {
    tm_sec: c_int,
    tm_min: c_int,
    tm_hour: c_int,
    tm_mday: c_int,
    tm_mon: c_int,
    tm_year: c_int,
    tm_wday: c_int,
    tm_yday: c_int,
    tm_isdst: c_int,
    tm_gmtoff: c_long,
    tm_zone: *const c_char,
}

unsafe extern "C" {
    fn clock_gettime(clock: c_int, ts: *mut Timespec) -> c_int;
    fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    fn tzset();
}

const CLOCK_REALTIME: c_int = 0;
const CLOCK_BOOTTIME: c_int = 7;

fn read_clock(clock: c_int) -> io::Result<(i64, i64)> {
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a valid out pointer for the call.
    if unsafe { clock_gettime(clock, &mut ts) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((ts.tv_sec, ts.tv_nsec))
}

/// Milliseconds on `CLOCK_BOOTTIME`. It counts the time asleep and never jumps.
pub fn mono_ms() -> u64 {
    // CLOCK_BOOTTIME exists on every Linux that Pulse supports; a failure is a broken system.
    let (s, ns) = read_clock(CLOCK_BOOTTIME).unwrap_or_else(|e| panic!("clock_gettime(CLOCK_BOOTTIME) failed: {e}"));
    (s as u64) * 1000 + (ns as u64) / 1_000_000
}

/// UTC milliseconds since 1970.
pub fn wall_utc_ms() -> i64 {
    let (s, ns) = read_clock(CLOCK_REALTIME).unwrap_or_else(|e| panic!("clock_gettime(CLOCK_REALTIME) failed: {e}"));
    s * 1000 + ns / 1_000_000
}

/// The offset of the PC's time zone for a UTC moment, in minutes ahead of UTC (spec 2.5). It reads the zone again
/// first, so a zone change shows at once. `None` when the system cannot convert the moment.
pub fn offset_min_at(utc_ms: i64) -> Option<i32> {
    let t = utc_ms.div_euclid(1000);
    let mut tm = Tm {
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
    // SAFETY: a call with no arguments; it re-reads the zone of the process.
    unsafe { tzset() };
    // SAFETY: `t` and `tm` are valid for the call; `localtime_r` is thread safe.
    let r = unsafe { localtime_r(&t, &mut tm) };
    if r.is_null() { None } else { Some((tm.tm_gmtoff / 60) as i32) }
}

/// Both clocks at this moment (rule 2): the wall clock with its offset, and the monotonic time. The two reads are
/// close together; the order is the monotonic clock first.
pub fn times_now() -> EventTimes {
    let mono = mono_ms();
    let utc_ms = wall_utc_ms();
    EventTimes { wall: Stamp { utc_ms, offset_min: offset_min_at(utc_ms).unwrap_or(0) }, mono_ms: mono }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_clock_does_not_go_back() {
        let a = mono_ms();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let b = mono_ms();
        assert!(b >= a + 15, "{a} then {b}");
    }

    #[test]
    fn wall_clock_is_after_2025() {
        assert!(wall_utc_ms() > 1_735_689_600_000);
    }

    #[test]
    fn offset_of_a_fixed_zone() {
        // POSIX rule: 5 hours 30 minutes ahead of UTC, no summer time. The zone of the process is read again by
        // `offset_min_at`, so the change shows. One test sets TZ; no other test of this crate reads the zone.
        unsafe extern "C" {
            fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
        }
        // SAFETY: valid NUL ended strings; this is the only test that touches the environment.
        let rc = unsafe { setenv(c"TZ".as_ptr(), c"IST-5:30".as_ptr(), 1) };
        assert_eq!(rc, 0);
        assert_eq!(offset_min_at(1_700_000_000_000), Some(330));
        let rc = unsafe { setenv(c"TZ".as_ptr(), c"EST5".as_ptr(), 1) };
        assert_eq!(rc, 0);
        assert_eq!(offset_min_at(1_700_000_000_000), Some(-300));
    }

    #[test]
    fn times_now_has_both_clocks() {
        let t = times_now();
        assert!(t.mono_ms > 0);
        assert!(t.wall.utc_ms > 0);
    }
}
