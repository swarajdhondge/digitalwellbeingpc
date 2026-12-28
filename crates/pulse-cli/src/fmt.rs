//! How the numbers, the dates and the app names are written: the 2.x rules, with the date patterns and names of the
//! language (format keys of `texts/`), without a system library.

use crate::texts;
use pulse_texts::Parts;
use pulse_types::model::Stamp;

/// "4h 20m", and "20m" under one hour. Seconds are cut (`TimeFormatHelper.FormatCompact`).
pub fn compact(seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    if hours >= 1 {
        texts::format("Time_HoursMinutesCompact", &[&hours.to_string(), &minutes.to_string()])
    } else {
        texts::format("Time_MinutesCompact", &[&minutes.to_string()])
    }
}

/// A whole number that rounds half away from zero (`ToString("F0")` of.NET).
pub fn f0(x: f64) -> String {
    format!("{}", x.abs().round())
}

/// A day of the calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
}

impl Civil {
    /// From "yyyy-mm-dd" (the door checked it already).
    pub fn parse(text: &str) -> Option<Civil> {
        let mut parts = text.split('-');
        let year = parts.next()?.parse().ok()?;
        let month: u32 = parts.next()?.parse().ok()?;
        let day: u32 = parts.next()?.parse().ok()?;
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        Some(Civil { year, month, day })
    }

    /// Days since 1970-01-01.
    fn days(self) -> i64 {
        let y = if self.month <= 2 { self.year - 1 } else { self.year };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = i64::from((self.month + 9) % 12);
        let doy = (153 * mp + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    fn from_days(days: i64) -> Civil {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = yoe + era * 400 + i64::from(month <= 2);
        Civil { year, month, day }
    }

    fn weekday(self) -> usize {
        // 1970-01-01 was a Thursday.
        (self.days() + 4).rem_euclid(7) as usize
    }

    fn parts(self, minute: u32) -> Parts {
        Parts { year: self.year, month: self.month, day: self.day, weekday: self.weekday(), hour: minute / 60, minute: minute % 60 }
    }

    /// "Monday, December 14, 2026" (the long date, `D`), in the language of the thread.
    pub fn long(self) -> String {
        texts::current().long_date(&self.parts(0))
    }

    /// "December 7" (the month and day pattern).
    pub fn month_day(self) -> String {
        texts::current().month_day(&self.parts(0))
    }

    /// "Mon".
    pub fn short_weekday(self) -> String {
        texts::current().short_weekday(&self.parts(0))
    }
}

/// The local date and the minute of the day of a moment.
fn local_parts(stamp: &Stamp) -> (Civil, u32) {
    let local_ms = stamp.utc_ms + i64::from(stamp.offset_min) * 60_000;
    let days = local_ms.div_euclid(86_400_000);
    let minute = (local_ms.rem_euclid(86_400_000) / 60_000) as u32;
    (Civil::from_days(days), minute)
}

/// The time of a stamp: the time only when it is on `today` (`t`), else the date and the time (`g`): `FormatWhen` of 2.x.
pub fn when(stamp: &Stamp, now_utc_ms: i64) -> String {
    let (date, minute) = local_parts(stamp);
    let (today, _) = local_parts(&Stamp { utc_ms: now_utc_ms, offset_min: stamp.offset_min });
    let parts = date.parts(minute);
    if date == today { texts::current().short_time(&parts) } else { texts::current().short_date_time(&parts) }
}

// Console column width: East Asian wide characters take two cells.
fn is_wide(c: char) -> bool {
    let c = c as u32;
    c >= 0x1100
        && (c <= 0x115F
            || (0x2E80..=0xA4CF).contains(&c)
            || (0xAC00..=0xD7A3).contains(&c)
            || (0xF900..=0xFAFF).contains(&c)
            || (0xFE30..=0xFE4F).contains(&c)
            || (0xFF00..=0xFF60).contains(&c)
            || (0xFFE0..=0xFFE6).contains(&c))
}

/// 2 for a wide character; else the number of UTF-16 units, as the 2.x tool counts them.
fn cells(c: char) -> usize {
    if is_wide(c) { 2 } else { c.len_utf16() }
}

pub fn display_width(text: &str) -> usize {
    text.chars().map(cells).sum()
}

pub fn pad_right(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width.saturating_sub(display_width(text))))
}

pub fn truncate(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    for c in text.chars() {
        if display_width(&out) + cells(c) > width.saturating_sub(1) {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// App names come from other programs, so they could carry terminal control sequences: print them as plain text.
pub fn printable(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_written_as_en_us() {
        let d = Civil::parse("2026-12-14").expect("date");
        assert_eq!(d.long(), "Monday, December 14, 2026");
        assert_eq!(d.month_day(), "December 14");
        assert_eq!(d.short_weekday(), "Mon");
        assert_eq!(Civil::parse("2024-02-29").expect("date").long(), "Thursday, February 29, 2024");
        assert_eq!(Civil::from_days(Civil::parse("1999-12-31").expect("date").days()), Civil { year: 1999, month: 12, day: 31 });
    }

    #[test]
    fn a_stamp_is_written_in_its_own_offset() {
        // 2026-12-13 15:45 at +60 minutes.
        let s = Stamp { utc_ms: 1_797_173_100_000, offset_min: 60 };
        assert_eq!(when(&s, s.utc_ms + 1000), "3:45 PM");
        assert_eq!(when(&s, s.utc_ms + 2 * 86_400_000), "12/13/2026 3:45 PM");
    }

    #[test]
    fn time_is_cut_to_minutes() {
        assert_eq!(compact(2 * 3600 + 5 * 60 + 59), "2h 5m");
        assert_eq!(compact(600), "10m");
        assert_eq!(compact(3600), "1h 0m");
        assert_eq!(compact(59), "0m");
    }
}
