//! The weekly summary: one alert of the kind `weekly`, once a week, with the click target `week`.
//!
//! Rule: "Monday, at the first active minute after 09:00 local time". The service raises it when the local
//! time is at or after Monday 09:00 of a week that has no summary yet, and the person is active (counting runs and the state
//! is Active). A PC that is not used on Monday gives the summary at the first active minute after that, later in the same
//! week (the reading of the review file the project notes, point 19). The summary is for the week that just ended.
//! The week that it was shown in is kept in the setting `device.weekly.last_shown_week` (data-format 3.5), so a restart of the
//! service never shows it twice. The suggestion line stays empty until stage 4 (`insights.list`).

use super::Brain;
use pulse_core::counting::{Moment, TrackingState};
use pulse_core::reports::calendar::{add_days, week_start};
use pulse_core::insights::Plan;
use pulse_core::rules::{AlertDraft, ButtonDraft};
use pulse_core::time::{local_day, local_midnight_utc};
use pulse_store::SettingValue;
use pulse_types::model::{AlertKind, ClickTarget};

/// The setting key of the Monday (local day number) of the week in which the summary was last shown.
pub const LAST_SHOWN_KEY: &str = "device.weekly.last_shown_week";
/// 09:00 local time, in milliseconds after local midnight.
const SHOW_AFTER_MS: i64 = 9 * 3_600_000;

/// The arguments of the alert, from the week that ended. `None` when nothing was recorded that week (no summary to give).
pub fn alert_args(week: &pulse_types::read::UsageWeekResult) -> Option<std::collections::BTreeMap<String, String>> {
    if week.total_seconds == 0 {
        return None;
    }
    // The first longest day (Monday first); `days` always has 7 entries.
    let (mut longest, mut longest_s) = (0usize, 0u32);
    for (i, d) in week.days.iter().enumerate() {
        if d.screen_seconds > longest_s {
            longest = i;
            longest_s = d.screen_seconds;
        }
    }
    // `Format_DayNames` starts with Sunday: Monday 0 here is index 1 there.
    let sunday_first = (longest + 1) % 7;
    Some(pulse_core::rules::alerts::args(&[
        ("total_seconds", week.total_seconds.to_string()),
        ("last_week_seconds", week.last_week_seconds.to_string()),
        ("change_percent", format!("{:.1}", week.change_percent)),
        ("longest_day", sunday_first.to_string()),
        ("longest_seconds", longest_s.to_string()),
    ]))
}

impl Brain {
    /// The Monday of the week of `m`, and the UTC moment from which the summary of that week may show.
    fn weekly_window(m: Moment) -> (i64, i64) {
        let monday = week_start(local_day(m.utc_ms, m.offset_min));
        (monday, local_midnight_utc(monday, m.offset_min) + SHOW_AFTER_MS)
    }

    /// The monotonic moment at which the service must look again (Monday 09:00 of a week that has no summary yet), or None.
    pub(crate) fn weekly_wake(&self) -> Option<u64> {
        self.weekly_due
    }

    /// Raise the summary when it is due. Cheap when it is not: a few sums, no store read.
    pub(crate) fn check_weekly(&mut self, m: Moment) {
        if self.restoring || self.first_import {
            return;
        }
        let (monday, from_utc) = Self::weekly_window(m);
        if !self.weekly_loaded {
            self.weekly_loaded = true;
            match self.store.setting_int(self.user.store_id, LAST_SHOWN_KEY) {
                Ok(v) => self.weekly_last = v,
                Err(e) => self.log.error("could not read the week of the last summary", Some(&e)),
            }
        }
        if self.weekly_last == Some(monday) {
            self.weekly_due = None;
            return;
        }
        if m.utc_ms < from_utc {
            self.weekly_due = Some(m.mono_ms + (from_utc - m.utc_ms).max(1) as u64);
            return;
        }
        self.weekly_due = None;
        if !(self.user.counting_on && self.user.core.state() == TrackingState::Active) {
            return;
        }
        // Mark the week first: a fault below must not make the summary come at every step.
        self.weekly_last = Some(monday);
        if let Err(e) = self.store.set_setting(self.user.store_id, LAST_SHOWN_KEY, Some(SettingValue::Int(monday)), m.utc_ms) {
            self.log.error("could not save the week of the summary", Some(&e));
        }
        let week = match self.usage_week_at(add_days(monday, -1), m) {
            Ok(w) => w,
            Err(e) => {
                self.log.error("could not read the week for the summary", Some(&e));
                return;
            }
        };
        let Some(args) = alert_args(&week) else { return };
        // "Start" when the first insight of the week is a focus session: the door call `focus.start`.
        let focus_first = match self.insights_for_week(m, Some(add_days(monday, -1))) {
            Ok((_, findings)) => findings.first().is_some_and(|f| matches!(f.plan, Plan::FocusSession)),
            Err(e) => {
                self.log.error("could not read the insights for the summary", Some(&e));
                false
            }
        };
        let draft = AlertDraft {
            kind: AlertKind::Weekly,
            title_key: "Notify_WeeklyTitle",
            body_key: "Notify_WeeklyBody",
            args,
            click: ClickTarget::Week,
            toast: true,
            sound: true,
            buttons: if focus_first {
                vec![ButtonDraft { id: "start_focus", text_key: "Notify_StartButton", target: None }]
            } else {
                Vec::new()
            },
        };
        let out = self.with_engines(m, |e, c| e.raise_alert(c, draft));
        self.apply_engine_out(out, m);
    }
}
