//! Tracker health (port of `Services/TrackingHealthService.cs` of 2.x checklist rows 218 to 224).
//!
//! 2.x writes a heartbeat row for each of three trackers and reads a traffic light from its age (5 and 15 minutes).
//! Pulse 3 keeps the board in memory (a heartbeat is the "last seen" note that the service writes anyway)
//! and answers with the four states of the door (`status.get`, door E.1): `ok`, `stale`, `error` and `off`. The
//! door says that a tracker is `stale` when it has not reported for more than three times its normal period.
//! Differences from 2.x are in the project notes.

use pulse_types::model::{Stamp, TrackerHealth, TrackerName, TrackerState};

/// How often each tracker reports when it works: the "last seen" note, every 10 s (the sound poll is 10 s too).
pub const NORMAL_PERIOD_MS: u64 = 10_000;
/// A tracker is `stale` when its last report is older than this: three times its normal period.
pub const STALE_AFTER_MS: u64 = 3 * NORMAL_PERIOD_MS;

/// The three trackers, in the order of the door (2.x `KnownTrackers`).
pub const KNOWN: [TrackerName; 3] = [TrackerName::ScreenTime, TrackerName::AppUsage, TrackerName::Sound];

#[derive(Debug, Clone)]
struct Entry {
    last_seen: Stamp,
    last_seen_mono_ms: u64,
    ticks: u64,
    last_error: Option<String>,
    /// The latest report carried an error.
    failing: bool,
}

#[derive(Debug, Default)]
pub struct HealthBoard {
    entries: [Option<Entry>; 3],
}

fn index(t: TrackerName) -> Option<usize> {
    KNOWN.iter().position(|k| *k == t)
}

impl HealthBoard {
    pub fn new() -> HealthBoard {
        HealthBoard::default()
    }

    /// `RecordHeartbeat`: the tracker is alive at this moment. `error` is a short fault text (never usage data); it
    /// stays as `last_error`, as in 2.x, until a later error replaces it. A report with no error ends the `error`
    /// state.
    pub fn record_heartbeat(&mut self, tracker: TrackerName, at: Stamp, mono_ms: u64, error: Option<&str>) {
        let Some(i) = index(tracker) else { return };
        let old = self.entries[i].take();
        let (ticks, last_error) = old.map_or((0, None), |e| (e.ticks, e.last_error));
        self.entries[i] = Some(Entry {
            last_seen: at,
            last_seen_mono_ms: mono_ms,
            ticks: ticks + 1,
            last_error: error.map(str::to_string).or(last_error),
            failing: error.is_some(),
        });
    }

    /// How many heartbeats a tracker has recorded.
    pub fn tick_count(&self, tracker: TrackerName) -> u64 {
        index(tracker).and_then(|i| self.entries[i].as_ref()).map_or(0, |e| e.ticks)
    }

    /// `GetHealthStatuses`: one entry for each known tracker, in the order of `KNOWN`. A tracker that never reported
    /// is `off` (2.x: Unknown, not Down).
    pub fn statuses(&self, now_mono_ms: u64) -> Vec<TrackerHealth> {
        KNOWN
            .iter()
            .enumerate()
            .map(|(i, name)| match &self.entries[i] {
                None => TrackerHealth { tracker: *name, state: TrackerState::Off, last_seen: None, last_error: None },
                Some(e) => {
                    let age = now_mono_ms.saturating_sub(e.last_seen_mono_ms);
                    let state = if e.failing {
                        TrackerState::Error
                    } else if age > STALE_AFTER_MS {
                        TrackerState::Stale
                    } else {
                        TrackerState::Ok
                    };
                    TrackerHealth { tracker: *name, state, last_seen: Some(e.last_seen.clone()), last_error: e.last_error.clone() }
                }
            })
            .collect()
    }

    /// The latest report of any tracker (`last_saved` of `status.get`), or None.
    pub fn last_saved(&self) -> Option<Stamp> {
        self.entries.iter().flatten().map(|e| e.last_seen.clone()).max_by_key(|s| s.utc_ms)
    }
}
