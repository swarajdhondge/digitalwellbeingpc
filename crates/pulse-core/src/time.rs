//! Day and clock arithmetic with no date library. The core gets every UTC time and every local offset from its
//! inputs; this module only turns them into local days and back (`spec/data-format.md` section 3.1: a local day is
//! the number of days since 1970-01-01 of the local calendar date; an offset is minutes that local time is ahead of
//! UTC).

pub const MS_PER_MINUTE: i64 = 60_000;
pub const MS_PER_DAY: i64 = 86_400_000;

/// Division that rounds down, also for negative numbers.
pub fn floor_div(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

/// The local day number of a UTC moment, with the offset in force.
pub fn local_day(utc_ms: i64, off_min: i32) -> i64 {
    floor_div(utc_ms + i64::from(off_min) * MS_PER_MINUTE, MS_PER_DAY)
}

/// The UTC moment at which local day `day` starts, with the offset `off_min`.
pub fn local_midnight_utc(day: i64, off_min: i32) -> i64 {
    day * MS_PER_DAY - i64::from(off_min) * MS_PER_MINUTE
}

/// Days since 1970-01-01 of a calendar date (proleptic Gregorian). Month 1 to 12, day 1 to 31.
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The calendar date of a day number (the inverse of [`days_from_civil`]).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// "yyyy-mm-dd" of a local day number.
pub fn format_day(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The local day number of "yyyy-mm-dd".
pub fn parse_day(text: &str) -> Result<i64, String> {
    let b = text.as_bytes();
    let shape_ok = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !shape_ok {
        return Err(format!("`{text}` is not a date like 2026-12-13"));
    }
    let year: i64 = text[0..4].parse().map_err(|_| format!("`{text}`: bad year"))?;
    let month: u32 = text[5..7].parse().map_err(|_| format!("`{text}`: bad month"))?;
    let day: u32 = text[8..10].parse().map_err(|_| format!("`{text}`: bad day"))?;
    if !(1..=12).contains(&month) || day == 0 || day > 31 {
        return Err(format!("`{text}` is not a date that exists"));
    }
    let n = days_from_civil(year, month, day);
    if civil_from_days(n) != (year, month, day) {
        return Err(format!("`{text}` is not a date that exists"));
    }
    Ok(n)
}

/// "yyyy-mm-ddTHH:MM:SS[.mmm]+HH:MM": the local time of a UTC moment with its offset. The milliseconds are written
/// only when they are not zero.
pub fn format_local(utc_ms: i64, off_min: i32) -> String {
    let local = utc_ms + i64::from(off_min) * MS_PER_MINUTE;
    let day = floor_div(local, MS_PER_DAY);
    let in_day = local - day * MS_PER_DAY;
    let (h, m, s, ms) = (in_day / 3_600_000, in_day / 60_000 % 60, in_day / 1_000 % 60, in_day % 1_000);
    let sign = if off_min < 0 { '-' } else { '+' };
    let o = off_min.abs();
    let frac = if ms == 0 { String::new() } else { format!(".{ms:03}") };
    format!("{}T{h:02}:{m:02}:{s:02}{frac}{sign}{:02}:{:02}", format_day(day), o / 60, o % 60)
}

/// The inverse of [`format_local`]: gives the UTC moment and the offset in minutes.
pub fn parse_local(text: &str) -> Result<(i64, i32), String> {
    let err = || format!("`{text}` is not a time like 2026-12-12T09:58:00+01:00");
    if text.len() < 25 || !text.is_char_boundary(10) {
        return Err(err());
    }
    let day = parse_day(&text[0..10])?;
    let rest = &text[10..];
    let rest = rest.strip_prefix('T').ok_or_else(err)?;
    let (clock, zone) = rest.split_at(rest.len().checked_sub(6).ok_or_else(err)?);
    let zb = zone.as_bytes();
    if zb.len() != 6 || (zb[0] != b'+' && zb[0] != b'-') || zb[3] != b':' {
        return Err(err());
    }
    let zh: i32 = zone[1..3].parse().map_err(|_| err())?;
    let zm: i32 = zone[4..6].parse().map_err(|_| err())?;
    let off_min = (zh * 60 + zm) * if zb[0] == b'-' { -1 } else { 1 };
    let (hms, frac) = match clock.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (clock, None),
    };
    let hb = hms.as_bytes();
    if hb.len() != 8 || hb[2] != b':' || hb[5] != b':' {
        return Err(err());
    }
    let h: i64 = hms[0..2].parse().map_err(|_| err())?;
    let m: i64 = hms[3..5].parse().map_err(|_| err())?;
    let s: i64 = hms[6..8].parse().map_err(|_| err())?;
    let ms: i64 = match frac {
        None => 0,
        Some(f) if f.len() == 3 => f.parse().map_err(|_| err())?,
        Some(_) => return Err(err()),
    };
    if h > 23 || m > 59 || s > 59 {
        return Err(err());
    }
    let local = day * MS_PER_DAY + ((h * 60 + m) * 60 + s) * 1_000 + ms;
    Ok((local - i64::from(off_min) * MS_PER_MINUTE, off_min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_numbers_match_the_spec() {
        // data-format 3.1: 2026-12-12 is 20799, 2026-12-13 is 20800.
        assert_eq!(parse_day("2026-12-12").unwrap(), 20799);
        assert_eq!(format_day(20800), "2026-12-13");
        assert_eq!(parse_day("1970-01-01").unwrap(), 0);
        assert!(parse_day("2026-02-29").is_err());
        assert!(parse_day("2028-02-29").is_ok());
    }

    #[test]
    fn local_time_round_trips() {
        // data-format 3.4 example: row start 1797062400000 is 09:00 local in Berlin (+60).
        let text = format_local(1_797_062_400_000, 60);
        assert_eq!(text, "2026-12-12T09:00:00+01:00");
        assert_eq!(parse_local(&text).unwrap(), (1_797_062_400_000, 60));
        assert_eq!(parse_local("2026-03-29T03:00:00.250+02:00").unwrap().0 % 1000, 250);
        let neg = format_local(1_797_062_400_000, -300);
        assert_eq!(parse_local(&neg).unwrap(), (1_797_062_400_000, -300));
        assert_eq!(local_day(1_797_062_400_000, 60), 20799);
        assert_eq!(local_midnight_utc(20799, 60), 1_797_030_000_000);
        // Before 1970 rounds down.
        assert_eq!(local_day(-1, 0), -1);
    }
}
