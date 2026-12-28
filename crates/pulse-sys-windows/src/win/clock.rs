//! The two clocks of rule 2 (`spec/system-part.md` section 1): the wall clock, and a monotonic clock that never
//! jumps and counts the time asleep. On Windows the monotonic clock is `QueryInterruptTime` (the biased interrupt
//! time, stage 0 review finding 3).

use pulse_sys::EventTimes;
use pulse_types::model::Stamp;
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows_sys::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, GetDynamicTimeZoneInformation, SystemTimeToFileTime,
    SystemTimeToTzSpecificLocalTimeEx,
};
use windows_sys::Win32::System::WindowsProgramming::QueryInterruptTime;

/// 100 ns units between 1601-01-01 and 1970-01-01.
const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;

/// Milliseconds on the interrupt clock. It counts the time asleep and never jumps.
pub fn mono_ms() -> u64 {
    let mut t: u64 = 0;
    // SAFETY: `t` is a valid out pointer. The call has no other effect.
    unsafe { QueryInterruptTime(&mut t) };
    t / 10_000
}

/// UTC milliseconds since 1970.
pub fn wall_utc_ms() -> i64 {
    let mut ft = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: `ft` is a valid out pointer.
    unsafe { GetSystemTimePreciseAsFileTime(&mut ft) };
    (filetime_to_i64(&ft) - EPOCH_DIFF_100NS) / 10_000
}

fn filetime_to_i64(ft: &FILETIME) -> i64 {
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
}

fn i64_to_filetime(v: i64) -> FILETIME {
    FILETIME { dwLowDateTime: (v as u64 & 0xFFFF_FFFF) as u32, dwHighDateTime: ((v as u64) >> 32) as u32 }
}

/// The local offset from UTC in minutes for a UTC moment, by the zone rules of this PC (spec 2.5).
pub fn offset_min_at(utc_ms: i64) -> Option<i32> {
    let ft_utc = utc_ms.checked_mul(10_000)?.checked_add(EPOCH_DIFF_100NS)?;
    let ft = i64_to_filetime(ft_utc);
    // SAFETY: all-zero is a valid value of these plain structs.
    let (mut utc, mut local): (SYSTEMTIME, SYSTEMTIME) = unsafe { std::mem::zeroed() };
    let mut zone: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `zone` is a valid out pointer.
    unsafe { GetDynamicTimeZoneInformation(&mut zone) };
    // SAFETY: valid in and out pointers.
    if unsafe { FileTimeToSystemTime(&ft, &mut utc) } == 0 {
        return None;
    }
    // SAFETY: valid in and out pointers.
    if unsafe { SystemTimeToTzSpecificLocalTimeEx(&zone, &utc, &mut local) } == 0 {
        return None;
    }
    let mut ft_local = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: valid in and out pointers.
    if unsafe { SystemTimeToFileTime(&local, &mut ft_local) } == 0 {
        return None;
    }
    let diff_100ns = filetime_to_i64(&ft_local) - ft_utc;
    Some((diff_100ns / 600_000_000) as i32)
}

/// The identity of the PC's time zone, to tell a zone change from a clock change: the registry key name and the
/// bias. `None` when Windows does not answer.
pub fn zone_identity() -> Option<(String, i32)> {
    // SAFETY: all-zero is a valid value of this plain struct.
    let mut zone: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `zone` is a valid out pointer.
    let rc = unsafe { GetDynamicTimeZoneInformation(&mut zone) };
    if rc == 0xFFFF_FFFF {
        return None;
    }
    let n = zone.TimeZoneKeyName.iter().position(|c| *c == 0).unwrap_or(zone.TimeZoneKeyName.len());
    Some((String::from_utf16_lossy(&zone.TimeZoneKeyName[..n]), zone.Bias))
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
