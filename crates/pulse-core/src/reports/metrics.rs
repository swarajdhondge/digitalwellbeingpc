//! Focus stretches and app switches. Port of `Helpers/AppUsageMetrics.cs` (2.6.0).
//!
//! 2.x closed and reopened the same app every 5 minutes, so adjacent rows of one app are one stretch, not a switch.
//! Pulse 3 writes one row per stretch, but the rule stays, because an imported 2.x file holds the chunks.

use crate::identity::normalize_key_pair;

/// Two rows of one app that are at most this far apart are one stretch (2.x `JoinTolerance`, 2 s).
pub const JOIN_TOLERANCE_MS: i64 = 2_000;

/// One row of app usage: the path and name as 2.x holds them, and the span in UTC ms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSpan {
    pub executable_path: String,
    pub app_name: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// The running app row that is not saved yet: its start; it ends at "now".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSpan {
    pub executable_path: String,
    pub app_name: String,
    pub start_ms: i64,
}

/// `AppFocusMetrics`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppFocusMetrics {
    /// The number of stretches minus one, not below 0.
    pub switch_count: u32,
    /// The mean length of a stretch, in seconds (2.x: the average of `TotalSeconds`).
    pub average_focus_seconds: f64,
    /// The longest stretch, in ms.
    pub longest_focus_ms: i64,
}

struct Interval {
    key: String,
    start: i64,
    end: i64,
}

/// `AppUsageMetrics.Calculate`.
///
/// - Rows with an end that is not after the start, and rows with the empty key, are left out.
/// - The live row counts when `now_ms` is after its start, and it has a key.
/// - The rows are sorted by start, then by end (stable), and a row joins the stretch before it when both have the
///   same key and the gap between them is at most 2 s (a negative gap, an overlap, also joins). A joined stretch ends
///   at the later of the two ends.
pub fn calculate(persisted: &[AppSpan], live: Option<&LiveSpan>, now_ms: i64) -> AppFocusMetrics {
    let mut intervals: Vec<Interval> = persisted
        .iter()
        .filter(|s| s.end_ms > s.start_ms)
        .map(|s| Interval {
            key: normalize_key_pair(Some(&s.executable_path), Some(&s.app_name)),
            start: s.start_ms,
            end: s.end_ms,
        })
        .filter(|i| !i.key.is_empty())
        .collect();

    if let Some(live) = live {
        if now_ms > live.start_ms {
            let key = normalize_key_pair(Some(&live.executable_path), Some(&live.app_name));
            if !key.is_empty() {
                intervals.push(Interval { key, start: live.start_ms, end: now_ms });
            }
        }
    }

    intervals.sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
    if intervals.is_empty() {
        return AppFocusMetrics { switch_count: 0, average_focus_seconds: 0.0, longest_focus_ms: 0 };
    }

    let mut stretches: Vec<Interval> = Vec::new();
    for interval in intervals {
        if let Some(previous) = stretches.last_mut() {
            let gap = interval.start - previous.end;
            if previous.key == interval.key && gap <= JOIN_TOLERANCE_MS {
                previous.end = previous.end.max(interval.end);
                continue;
            }
        }
        stretches.push(interval);
    }

    let durations: Vec<i64> = stretches.iter().map(|s| s.end - s.start).collect();
    let average_seconds = durations.iter().map(|d| *d as f64 / 1000.0).sum::<f64>() / durations.len() as f64;
    AppFocusMetrics {
        switch_count: u32::try_from(stretches.len() - 1).unwrap_or(u32::MAX),
        average_focus_seconds: average_seconds,
        longest_focus_ms: durations.iter().copied().max().unwrap_or(0),
    }
}

/// Two screen rows less than this many minutes apart are one session (2.x `ScreenViewModel.UpdateQuickStats`).
pub const SESSION_JOIN_MIN: i64 = 5;

/// The screen sessions of a day: the rows sorted by start; a row joins the session before it when the gap from the end of
/// that session to its start is less than `SESSION_JOIN_MIN` minutes (an overlap joins too). Returns the number of sessions
/// and the longest one in ms. The length of a session is the sum of the lengths of its rows, not the gaps ("only add active
/// time, NOT gap time"). `(start_ms, end_ms)` for each row; a row that does not end after its start is left out.
/// Port of 2.x `LongestSession`; the count is the number of merged sessions (2.x counts the tracker's own sessions).
pub fn screen_sessions(screen: &[(i64, i64)]) -> (u32, i64) {
    let (count, longest, _) = screen_sessions_with_start(screen);
    (count, longest)
}

/// [`screen_sessions`] and the start of the longest session (the first of them when two are as long); `None` for no session.
pub fn screen_sessions_with_start(screen: &[(i64, i64)]) -> (u32, i64, Option<i64>) {
    let mut rows: Vec<(i64, i64)> = screen.iter().copied().filter(|r| r.1 > r.0).collect();
    rows.sort_by_key(|r| r.0);
    let mut count = 0u32;
    let mut longest = (0i64, None::<i64>);
    let mut current: Option<(i64, i64, i64)> = None; // (active ms, end of the session, start of the session)
    for (start, end) in rows {
        match current {
            Some((active, last_end, s0)) if start - last_end < SESSION_JOIN_MIN * 60_000 => current = Some((active + (end - start), end, s0)),
            _ => {
                if let Some((active, _, s0)) = current {
                    if active > longest.0 {
                        longest = (active, Some(s0));
                    }
                }
                count += 1;
                current = Some((end - start, end, start));
            }
        }
    }
    if let Some((active, _, s0)) = current {
        if active > longest.0 {
            longest = (active, Some(s0));
        }
    }
    (count, longest.0, longest.1)
}

/// A gap of this many minutes or more between two screen rows is a break (2.x `ScreenViewModel.UpdateQuickStats`).
pub const BREAK_GAP_MIN: i64 = 15;

/// "Breaks taken": the screen rows of the day sorted by start; each gap from the end of the row before to the start
/// of the next of `BREAK_GAP_MIN` minutes or more is one break. The end of the row before is the end of that row (2.x
/// start plus duration), not the latest end so far. `(start_ms, end_ms)` for each row.
pub fn breaks_taken(screen: &[(i64, i64)]) -> u32 {
    break_gaps(screen).len() as u32
}

/// The breaks themselves: `(end of the row before, start of the next row)` of each gap of `BREAK_GAP_MIN` minutes or more, oldest
/// first. The end of a break is the moment the screen came back (`last_break_ms` of `usage.today`).
pub fn break_gaps(screen: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut rows: Vec<(i64, i64)> = screen.to_vec();
    rows.sort_by_key(|r| r.0);
    rows.windows(2).filter(|pair| pair[1].0 - pair[0].1 >= BREAK_GAP_MIN * 60_000).map(|pair| (pair[0].1, pair[1].0)).collect()
}
