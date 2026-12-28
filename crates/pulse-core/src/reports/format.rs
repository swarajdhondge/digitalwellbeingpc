//! The compact time text of 2.x: port of `TimeFormatHelper.FormatCompact` and `FormatFocusMetric`.
//!
//! 2.x builds the text from three strings of `Strings.resx` (English): `Time_HoursMinutesCompact` = `{0}h {1}m`,
//! `Time_MinutesCompact` = `{0}m` and `Time_SecondsCompact` = `{0}s`. Other languages have their own strings; a face
//! that is not English formats the numbers itself. These functions give the English text.
//!
//! The input is a number of milliseconds (one `TimeSpan` of 2.x is 10 000 ticks per millisecond). The arithmetic is
//! that of `TimeSpan`: `TotalHours` and `TotalMinutes` are `double`, `Minutes` is `(ticks / TicksPerMinute) % 60`
//! with the sign of the number (a negative time gives a negative number of minutes).

const TICKS_PER_MS: i64 = 10_000;
const TICKS_PER_MINUTE: i64 = 600_000_000;
const TICKS_PER_HOUR: f64 = 36_000_000_000.0;
const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// `TimeSpan.Minutes`: the minutes part, -59 to 59.
fn minutes_part(ticks: i64) -> i64 {
    (ticks / TICKS_PER_MINUTE) % 60
}

/// `FormatCompact`: `4h 20m` from one hour on, else `20m`. No seconds. A time of less than one hour shows only the
/// minutes cut down (59 s is `0m`). A negative time shows its negative minutes (`-1m`) or `0m`; it never shows hours.
pub fn format_compact(ms: i64) -> String {
    let ticks = ms * TICKS_PER_MS;
    let total_hours = ticks as f64 / TICKS_PER_HOUR;
    if total_hours >= 1.0 {
        format!("{}h {}m", total_hours as i64, minutes_part(ticks))
    } else {
        format!("{}m", minutes_part(ticks))
    }
}

/// `FormatFocusMetric`: from one minute on the compact text; under one minute the whole seconds, rounded
/// (`Math.Round`, a tie goes to the even number: 0.5 s is `0s`, 1.5 s is `2s`, 59.5 s is `60s`), never below 0.
pub fn format_focus_metric(ms: i64) -> String {
    let ticks = ms * TICKS_PER_MS;
    let total_minutes = ticks as f64 / TICKS_PER_MINUTE as f64;
    if total_minutes >= 1.0 {
        return format_compact(ms);
    }
    let total_seconds = ticks as f64 / TICKS_PER_SECOND;
    let seconds = (total_seconds.round_ties_even() as i64).max(0);
    format!("{seconds}s")
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 1000;
    const M: i64 = 60 * S;
    const H: i64 = 60 * M;

    /// 24 pairs, each worked out by hand from the code paths above.
    #[test]
    fn format_compact_table() {
        let table: &[(i64, &str)] = &[
            (0, "0m"),
            (1, "0m"),
            (999, "0m"),
            (59 * S, "0m"),           // 59 s: under a minute, minutes part 0
            (60 * S, "1m"),           // exactly one minute
            (61 * S, "1m"),
            (119 * S, "1m"),          // 1.98 min cut down
            (120 * S, "2m"),
            (3_599 * S, "59m"),       // 59 min 59 s: under one hour
            (3_599_999, "59m"),       // 1 ms under the hour: total hours 0.99999972, still under 1
            (3_600 * S, "1h 0m"),     // exactly one hour
            (3_601 * S, "1h 0m"),
            (3_660 * S, "1h 1m"),
            (5_400 * S, "1h 30m"),
            (7_199_999, "1h 59m"),
            (2 * H, "2h 0m"),
            (4 * H + 20 * M, "4h 20m"), // the example of the 2.x comment
            (4 * H + 20 * M + 59 * S, "4h 20m"),
            (12_345_678, "3h 25m"),   // 205.76 min: 3 h and 205 % 60 = 25 min
            (23 * H + 59 * M + 59 * S, "23h 59m"),
            (24 * H, "24h 0m"),       // more than a day: hours keep counting
            (25 * H + 1 * M, "25h 1m"),
            (100 * H, "100h 0m"),
            (-S, "0m"),               // negative: -1 s has minutes part 0
            (-59_999, "0m"),
            (-60 * S, "-1m"),         // total hours is negative, so no hours; minutes part is -1
            (-90 * S, "-1m"),         // -1.5 min cut towards zero
            (-90 * M, "-30m"),        // -1.5 h: no hours shown, minutes part -90 % 60 = -30
            (-H, "0m"),               // -60 min: the remainder is 0
            (-(H + M), "-1m"),
        ];
        assert!(table.len() >= 20);
        for &(ms, expected) in table {
            assert_eq!(format_compact(ms), expected, "format_compact({ms} ms)");
        }
    }

    #[test]
    fn format_focus_metric_table() {
        let table: &[(i64, &str)] = &[
            (0, "0s"),
            (500, "0s"),             // 0.5 s: a tie goes to the even number 0
            (1_500, "2s"),           // 1.5 s: a tie goes to 2
            (2_500, "2s"),           // 2.5 s: a tie goes to 2
            (20 * S, "20s"),
            (59_499, "59s"),
            (59_500, "60s"),         // 59.5 s: a tie goes to 60 (even)
            (59_600, "60s"),         // the test row of 2.x: 59.6 s is 60s
            (60 * S, "1m"),          // from a minute on: the compact text
            (119 * S, "1m"),
            (3_600 * S, "1h 0m"),
            (-5 * S, "0s"),          // below 0 is 0
        ];
        for &(ms, expected) in table {
            assert_eq!(format_focus_metric(ms), expected, "format_focus_metric({ms} ms)");
        }
    }
}
