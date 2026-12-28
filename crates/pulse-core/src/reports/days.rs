//! The facts of each day (`usage.days`) and the goal in force on each day.
//!
//! Pure logic like the rest of `reports`: the caller gives the screen rows of a day as `(start_ms, end_ms, off_min)` and the app
//! spans of the day, and gets the numbers back. The rules for the breaks, the sessions and the app switches are the ones of
//! `usage.today` (`metrics`), so a face that shows today and a face that shows a past day agree.

use super::metrics::{break_gaps, calculate, screen_sessions_with_start, AppSpan};
use crate::time::MS_PER_DAY;

/// What one local day of screen rows says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DayCalc {
    /// The start of the first row and the end of the last row; `None` for a day with no row.
    pub first_start_ms: Option<i64>,
    pub last_end_ms: Option<i64>,
    /// The offset (minutes east of UTC) of the first and of the last row, for the two stamps.
    pub first_off_min: i32,
    pub last_off_min: i32,
    pub breaks_taken: u32,
    /// The longest screen session (rows less than 5 minutes apart) in ms, and where it began (with its offset).
    pub longest_ms: i64,
    pub longest_start_ms: Option<i64>,
    pub longest_off_min: i32,
    /// The screen ms in each of the 24 local hours.
    pub hours_ms: [i64; 24],
    pub app_switches: u32,
}

/// Join the rows of several PCs into one set of intervals: rows that overlap or touch are one. The offset of the first of them
/// stays. A single PC has no overlap, so its rows come back as they were (sorted by start; a row that does not end after its start
/// is left out).
pub fn merge_rows(rows: &[(i64, i64, i32)]) -> Vec<(i64, i64, i32)> {
    let mut sorted: Vec<(i64, i64, i32)> = rows.iter().copied().filter(|r| r.1 > r.0).collect();
    sorted.sort_by_key(|r| (r.0, r.1));
    let mut out: Vec<(i64, i64, i32)> = Vec::new();
    for r in sorted {
        match out.last_mut() {
            Some(last) if r.0 < last.1 => last.1 = last.1.max(r.1),
            _ => out.push(r),
        }
    }
    out
}

/// The numbers of one local day `day` (days since 1970-01-01) from its screen rows and its app spans.
pub fn day_calc(day: i64, screen: &[(i64, i64, i32)], apps: &[AppSpan]) -> DayCalc {
    let rows = merge_rows(screen);
    let plain: Vec<(i64, i64)> = rows.iter().map(|r| (r.0, r.1)).collect();
    let mut calc = DayCalc { breaks_taken: break_gaps(&plain).len() as u32, ..DayCalc::default() };
    if let Some(first) = rows.first() {
        calc.first_start_ms = Some(first.0);
        calc.first_off_min = first.2;
    }
    if let Some(last) = rows.last() {
        calc.last_end_ms = Some(last.1);
        calc.last_off_min = last.2;
    }
    let (_, longest, start) = screen_sessions_with_start(&plain);
    calc.longest_ms = longest;
    calc.longest_start_ms = start;
    if let Some(s) = start {
        calc.longest_off_min = rows.iter().find(|r| r.0 == s).map_or(0, |r| r.2);
    }
    // The hours: each row is cut at the local hours of its own offset, and at the local day.
    let day_start = day * MS_PER_DAY;
    for (s, e, off) in &rows {
        let shift = i64::from(*off) * 60_000;
        let (ls, le) = ((s + shift - day_start).clamp(0, MS_PER_DAY), (e + shift - day_start).clamp(0, MS_PER_DAY));
        for (h, slot) in calc.hours_ms.iter_mut().enumerate() {
            let (hs, he) = (h as i64 * 3_600_000, (h as i64 + 1) * 3_600_000);
            let overlap = le.min(he) - ls.max(hs);
            if overlap > 0 {
                *slot += overlap;
            }
        }
    }
    calc.app_switches = calculate(apps, None, 0).switch_count;
    calc
}

// ---------------------------------------------------------------------------------------------------------------------
// The goal in force on each day

/// The day number of the first entry of a history that was seeded with the goal from before the first change: "from the start".
pub const FROM_THE_START: i64 = 0;

/// Read the setting `device.goal.history`: `day=minutes;day=minutes`, oldest first. `minutes` 0 means no goal. A part that is
/// not of this shape is left out.
pub fn parse_goal_history(text: &str) -> Vec<(i64, u32)> {
    let mut list: Vec<(i64, u32)> = text
        .split(';')
        .filter_map(|part| {
            let (day, minutes) = part.split_once('=')?;
            Some((day.trim().parse().ok()?, minutes.trim().parse().ok()?))
        })
        .collect();
    list.sort_by_key(|e| e.0);
    list.dedup_by_key(|e| e.0);
    list
}

pub fn format_goal_history(list: &[(i64, u32)]) -> String {
    list.iter().map(|(d, m)| format!("{d}={m}")).collect::<Vec<_>>().join(";")
}

/// The history after the goal went from `old` to `new` on the local day `today`. The first change seeds the history with the old
/// goal "from the start", so the days before the change keep the goal that was set then. A change that puts the goal back to what
/// it was the day before leaves no entry for today.
pub fn with_goal_change(history: &[(i64, u32)], today: i64, old: Option<u32>, new: Option<u32>) -> Vec<(i64, u32)> {
    let mut list: Vec<(i64, u32)> = history.to_vec();
    if list.is_empty() {
        list.push((FROM_THE_START, old.unwrap_or(0)));
    }
    list.retain(|e| e.0 != today);
    let new = new.unwrap_or(0);
    if list.last().is_some_and(|e| e.1 == new) {
        return list;
    }
    list.push((today, new));
    list
}

/// The goal in force on `day`, in minutes (`None`: no goal). With no history it is `current`, the goal setting now. The entry that is
/// last in the history holds for every later day, and it is read from `current`, so a goal that arrived some other way (a change of
/// another PC of the person) shows from the day of the last entry on.
pub fn goal_on(history: &[(i64, u32)], day: i64, current: Option<u32>) -> Option<u32> {
    if history.is_empty() {
        return current;
    }
    let pos = history.iter().rposition(|e| e.0 <= day).unwrap_or(0);
    if pos + 1 == history.len() {
        return current;
    }
    Some(history[pos].1).filter(|m| *m > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_goal_change_keeps_the_goal_of_the_days_before() {
        // 240 minutes until day 100; on day 101 the person sets 120; on day 105 removes the goal.
        let h = with_goal_change(&[], 101, Some(240), Some(120));
        assert_eq!(h, vec![(FROM_THE_START, 240), (101, 120)]);
        let h = with_goal_change(&h, 105, Some(120), None);
        assert_eq!(h, vec![(FROM_THE_START, 240), (101, 120), (105, 0)]);
        assert_eq!(goal_on(&h, 50, None), Some(240));
        assert_eq!(goal_on(&h, 100, None), Some(240));
        assert_eq!(goal_on(&h, 101, None), Some(120));
        assert_eq!(goal_on(&h, 104, None), Some(120));
        // the last entry follows the setting now
        assert_eq!(goal_on(&h, 105, None), None);
        assert_eq!(goal_on(&h, 400, None), None);
        assert_eq!(goal_on(&h, 400, Some(60)), Some(60));
    }

    #[test]
    fn a_goal_changed_back_on_the_same_day_leaves_nothing() {
        let h = with_goal_change(&[], 101, Some(240), Some(120));
        let h = with_goal_change(&h, 101, Some(120), Some(240));
        assert_eq!(h, vec![(FROM_THE_START, 240)]);
        assert_eq!(parse_goal_history(&format_goal_history(&h)), h);
        // no history at all: the goal setting counts for every day (a Pulse 2 goal)
        assert_eq!(goal_on(&[], 20_000, Some(180)), Some(180));
        assert_eq!(goal_on(&[], 20_000, None), None);
    }

    #[test]
    fn the_numbers_of_one_day() {
        // Day 10, UTC+1. Rows 08:00-09:00 and 09:03-09:30 (a session), then 12:00-13:00 (a break of 2.5 hours).
        let day = 10;
        let local = |h: i64, m: i64| day * MS_PER_DAY + (h * 60 + m) * 60_000 - 3_600_000;
        let rows = [(local(8, 0), local(9, 0), 60), (local(9, 3), local(9, 30), 60), (local(12, 0), local(13, 0), 60)];
        let c = day_calc(day, &rows, &[]);
        assert_eq!(c.first_start_ms, Some(local(8, 0)));
        assert_eq!(c.last_end_ms, Some(local(13, 0)));
        assert_eq!(c.breaks_taken, 1);
        assert_eq!(c.longest_ms, 87 * 60_000);
        assert_eq!(c.longest_start_ms, Some(local(8, 0)));
        assert_eq!(c.hours_ms[8], 3_600_000);
        assert_eq!(c.hours_ms[9], 27 * 60_000);
        assert_eq!(c.hours_ms[12], 3_600_000);
        assert_eq!(c.hours_ms.iter().sum::<i64>(), (60 + 27 + 60) * 60_000);
        // two PCs that overlap count once
        let both = [(local(8, 0), local(9, 0), 60), (local(8, 30), local(9, 30), 60)];
        assert_eq!(day_calc(day, &both, &[]).hours_ms.iter().sum::<i64>(), 90 * 60_000);
    }
}
