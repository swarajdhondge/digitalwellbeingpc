//! Old local times to UTC (data-format 7): the one rule of 7.4, the repeated hour of 7.5 and the skipped hour of 7.6.

use crate::civil::DAY_MS;
use crate::types::flags;

/// Tick of 1970-01-01 and the last tick of year 9999 (.NET `DateTime.MaxValue`).
const MIN_TICKS: i64 = 621_355_968_000_000_000;
const MAX_TICKS: i64 = 3_155_378_975_999_999_999;
const TICKS_1970_MS: i64 = 62_135_596_800_000;

/// The naive time of a tick count: the wall clock as if it were UTC, in ms since 1970 (7.2). A tick count outside the
/// usable range (0, before 1970, after year 9999) gives None.
pub(crate) fn naive_ms(ticks: i64) -> Option<i64> {
    if (MIN_TICKS..=MAX_TICKS).contains(&ticks) { Some(ticks.div_euclid(10_000) - TICKS_1970_MS) } else { None }
}

/// The offset of the PC's zone in minutes at a UTC moment. In a test it is a table.
pub(crate) type OffsetAt<'a> = &'a dyn Fn(i64) -> i32;

/// What the rows of one table that start in a repeated hour have shown so far (7.5).
#[derive(Default, Debug)]
pub(crate) struct Fold {
    prev_l: Option<i64>,
    pass2_l: Option<i64>,
}

/// The answer of 7.4 for one naive start time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Local {
    pub start_ms: i64,
    pub off_min: i32,
    /// `FOLD` or `GAP` (or 0). The caller adds `IMPORTED`, `OFFSET_ASSUMED` and `SPAN`.
    pub flags: i64,
}

/// 7.4 steps 1 to 6.
pub(crate) fn convert(l: i64, fold: &mut Fold, offset_at: OffsetAt<'_>) -> Local {
    let o_b = offset_at(l - DAY_MS);
    let o_a = offset_at(l + DAY_MS);
    let u_b = l - o_b as i64 * 60_000;
    if o_b == o_a {
        *fold = Fold::default();
        return Local { start_ms: u_b, off_min: o_b, flags: 0 };
    }
    let u_a = l - o_a as i64 * 60_000;
    let ok_b = offset_at(u_b) == o_b;
    let ok_a = offset_at(u_a) == o_a;
    match (ok_b, ok_a) {
        (true, false) => {
            *fold = Fold::default();
            Local { start_ms: u_b, off_min: o_b, flags: 0 }
        }
        (false, true) => {
            *fold = Fold::default();
            Local { start_ms: u_a, off_min: o_a, flags: 0 }
        }
        (true, true) => {
            // The local time happened twice: decide by the rows that came before it (7.5).
            let second = if fold.pass2_l.is_some_and(|p| l >= p) {
                true
            } else if fold.prev_l.is_some_and(|pv| pv > l) {
                fold.pass2_l = Some(l);
                true
            } else {
                fold.prev_l = Some(fold.prev_l.map_or(l, |pv| pv.max(l)));
                false
            };
            if second {
                Local { start_ms: u_a, off_min: o_a, flags: flags::FOLD }
            } else {
                Local { start_ms: u_b, off_min: o_b, flags: flags::FOLD }
            }
        }
        (false, false) => {
            *fold = Fold::default();
            // The local time never happened: read it with the offset from before the change (7.6).
            Local { start_ms: u_b, off_min: offset_at(u_b), flags: flags::GAP }
        }
    }
}

/// A whole row: the start from `convert`, the end from the length, and the flags `IMPORTED`, `OFFSET_ASSUMED` and
/// `SPAN` (7.4 steps 7 and 8; the length is exactly End minus Start of the wall clock).
pub(crate) struct Placed {
    pub start_ms: i64,
    pub end_ms: i64,
    pub off_min: i32,
    pub flags: i64,
    pub day: i64,
}

pub(crate) fn place(l: i64, len_ms: i64, fold: &mut Fold, offset_at: OffsetAt<'_>, extra_flags: i64) -> Placed {
    let c = convert(l, fold, offset_at);
    finish(c, c.start_ms + len_ms, offset_at, extra_flags)
}

/// The end and the flags of a row whose start was placed by `convert`.
pub(crate) fn finish(c: Local, end_ms: i64, offset_at: OffsetAt<'_>, extra_flags: i64) -> Placed {
    let day = (c.start_ms + c.off_min as i64 * 60_000).div_euclid(DAY_MS);
    let end_day = (end_ms + c.off_min as i64 * 60_000).div_euclid(DAY_MS);
    let mut f = c.flags | flags::IMPORTED | flags::OFFSET_ASSUMED | extra_flags;
    if end_day != day || offset_at(end_ms) != c.off_min {
        f |= flags::SPAN;
    }
    Placed { start_ms: c.start_ms, end_ms, off_min: c.off_min, flags: f, day }
}

/// The offsets of Europe/Berlin in 2026 (data-format 7.3), for the tests: +120 from 2026-03-29T01:00:00Z to
/// 2026-10-25T01:00:00Z, +60 otherwise.
#[cfg(test)]
pub(crate) fn berlin_2026(utc_ms: i64) -> i32 {
    if (1_774_746_000_000..1_792_890_000_000).contains(&utc_ms) { 120 } else { 60 }
}
