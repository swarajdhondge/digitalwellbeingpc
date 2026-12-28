//! The calendar helpers that reports need, in one place: the day of the week, the start and the end of a week
//! (Monday to Sunday) and a run of days. A day is a local day number (days since 1970-01-01 of the local calendar
//! date, `spec/data-format.md` section 3.1). A date given as year, month and day goes through [`ymd`].
//!
//! Port of `ReportService.GetWeekStart`, `GetWeekEnd` and `WeekNavigationHelper.StartOfWeek` (the same rule twice).

use crate::time::days_from_civil;

/// The day number of a calendar date (year, month 1 to 12, day 1 to 31).
pub fn ymd(year: i64, month: u32, day: u32) -> i64 {
    days_from_civil(year, month, day)
}

/// The day of the week with the numbers of.NET `DayOfWeek`: Sunday 0, Monday 1... Saturday 6.
/// 1970-01-01 (day 0) was a Thursday.
pub fn day_of_week_dotnet(day: i64) -> i64 {
    (day + 4).rem_euclid(7)
}

/// The day of the week, Monday 0 to Sunday 6.
pub fn weekday_from_monday(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

/// The Monday of the week of `day`. 2.x: `diff = (7 + (dow - Monday)) % 7`, then `date.AddDays(-diff)`.
pub fn week_start(day: i64) -> i64 {
    let diff = (7 + (day_of_week_dotnet(day) - 1)) % 7;
    add_days(day, -diff)
}

/// The Sunday of the week of `day`: the Monday plus 6.
pub fn week_end(day: i64) -> i64 {
    add_days(week_start(day), 6)
}

/// A day number moved by `n` days (`DateTime.AddDays` on a whole day).
pub fn add_days(day: i64, n: i64) -> i64 {
    day + n
}

/// The days `from` to `to`, both included. Empty when `from` is after `to` (2.x loops `date <= endDate`).
pub fn days_between(from: i64, to: i64) -> Vec<i64> {
    (from..=to).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // (year, month, day, day of week Monday=0, Monday of that week as (y, m, d)). Hand checked on a calendar.
    #[rustfmt::skip]
    const TABLE: &[(i64, u32, u32, i64, (i64, u32, u32))] = &[
        (1970, 1, 1, 3, (1969, 12, 29)),   // Thursday, the week starts in 1969
        (2000, 2, 29, 1, (2000, 2, 28)),   // Tuesday, a leap day
        (2024, 12, 29, 6, (2024, 12, 23)), // Sunday
        (2024, 12, 30, 0, (2024, 12, 30)), // Monday: itself
        (2024, 12, 31, 1, (2024, 12, 30)), // Tuesday, a week that spans a year end
        (2025, 1, 1, 2, (2024, 12, 30)),   // Wednesday, same week
        (2026, 1, 26, 0, (2026, 1, 26)),   // Monday (card test)
        (2026, 1, 31, 5, (2026, 1, 26)),   // Saturday (card test)
        (2026, 2, 28, 5, (2026, 2, 23)),   // Saturday, not a leap year
        (2026, 3, 1, 6, (2026, 2, 23)),    // Sunday, a week that spans a month end
        (2026, 7, 27, 0, (2026, 7, 27)),
        (2026, 7, 31, 4, (2026, 7, 27)),
        (2026, 8, 2, 6, (2026, 7, 27)),
        (2026, 8, 3, 0, (2026, 8, 3)),
        (2026, 12, 12, 5, (2026, 12, 7)),
        (2026, 12, 13, 6, (2026, 12, 7)),
        (2026, 12, 14, 0, (2026, 12, 14)),
        (1969, 12, 31, 2, (1969, 12, 29)), // before 1970: a negative day number
    ];

    #[test]
    fn weekday_and_week_start_table() {
        for &(y, m, d, dow, (sy, sm, sd)) in TABLE {
            let day = ymd(y, m, d);
            assert_eq!(weekday_from_monday(day), dow, "weekday of {y}-{m}-{d}");
            assert_eq!(week_start(day), ymd(sy, sm, sd), "week start of {y}-{m}-{d}");
            assert_eq!(weekday_from_monday(week_start(day)), 0, "{y}-{m}-{d}: the start is a Monday");
            assert_eq!(week_end(day), week_start(day) + 6);
            assert_eq!(weekday_from_monday(week_end(day)), 6, "{y}-{m}-{d}: the end is a Sunday");
        }
    }

    #[test]
    fn dotnet_numbers_agree() {
        // Sunday is 0 in.NET. 2026-12-13 is a Sunday.
        assert_eq!(day_of_week_dotnet(ymd(2026, 12, 13)), 0);
        assert_eq!(day_of_week_dotnet(ymd(2026, 12, 14)), 1);
        assert_eq!(day_of_week_dotnet(ymd(1970, 1, 1)), 4);
    }

    #[test]
    fn days_between_includes_both_ends() {
        let a = ymd(2026, 12, 29);
        let b = ymd(2027, 1, 4);
        let days = days_between(a, b);
        assert_eq!(days.len(), 7);
        assert_eq!(days[0], a);
        assert_eq!(days[6], b);
        assert!(days_between(b, a).is_empty());
        assert_eq!(days_between(a, a), vec![a]);
        assert_eq!(add_days(a, 3), ymd(2027, 1, 1));
    }
}
