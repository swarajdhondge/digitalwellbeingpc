//! Small builders for the report tests.
#![allow(dead_code)]

use pulse_core::reports::calendar::ymd;
use pulse_core::reports::{AppDay, CategoryRow, DayTotals};
use pulse_types::model::Category;

/// A day number from year, month, day.
pub fn d(year: i64, month: u32, day: u32) -> i64 {
    ymd(year, month, day)
}

/// A `day_total` row with the screen time in whole seconds.
pub fn totals(day: i64, screen_s: i64) -> DayTotals {
    DayTotals { day, screen_ms: screen_s * 1000, ..DayTotals::default() }
}

/// A `day_total` row with the screen time in ms.
pub fn totals_ms(day: i64, screen_ms: i64) -> DayTotals {
    DayTotals { day, screen_ms, ..DayTotals::default() }
}

/// An app row as the import of a 2.x row makes it, with the time in whole seconds.
pub fn app(day: i64, path: &str, name: &str, secs: i64) -> AppDay {
    AppDay::new(day, path, name, secs * 1000)
}

/// An app row with the time in ms.
pub fn app_ms(day: i64, path: &str, name: &str, ms: i64) -> AppDay {
    AppDay::new(day, path, name, ms)
}

pub fn cat(identifier: &str, category: Category) -> CategoryRow {
    CategoryRow { identifier: identifier.to_string(), category }
}

/// Two numbers are equal within a tiny error (for the values that are worked out by hand as decimals).
pub fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}
