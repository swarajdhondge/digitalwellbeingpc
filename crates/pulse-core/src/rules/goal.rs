//! The daily goal and its reminder (port of the reminder part of `Services/GoalService.cs` and of
//! `MainWindow.OnGoalCheckTick`). The progress numbers (ratio, remaining time, text) belong to.
//!
//! 2.x looks every 60 s: the goal is set, today's active time is strictly over it, and the reminder is due. This
//! engine answers with the moment at which today's time passes the goal (while screen time counts) and, after a
//! reminder, the moment of the next one. It fires there (up to 60 s earlier than 2.x).

use super::{wake_at_utc, AlertDraft, AlertOp, Ctx, Out, Save};
use crate::rules::alerts::args;
use crate::time::{local_day, MS_PER_MINUTE};
use pulse_types::change::GoalSetParams;
use pulse_types::model::{AlertKind, ClickTarget, GoalRule};

/// The goal is cut to 1 minute to 24 hours (`SetDailyScreenTimeGoal`, GoalService:67).
pub const GOAL_MIN_MINUTES: u32 = 1;
pub const GOAL_MAX_MINUTES: u32 = 1440;
/// `GoalService.DefaultRemindEveryMinutes`: once a day.
pub const DEFAULT_REMIND_EVERY_MINUTES: u32 = 0;

#[derive(Debug, Clone)]
pub struct Goal {
    rule: GoalRule,
    /// `GoalLastReminder`: UTC ms of the last reminder, None when it has not fired since the goal was set.
    last_reminder_ms: Option<i64>,
}

/// The defaults of 2.x: no goal, reminder on, once a day.
pub fn default_rule() -> GoalRule {
    GoalRule { minutes: None, notify: true, remind_every_minutes: DEFAULT_REMIND_EVERY_MINUTES }
}

impl Goal {
    /// `last_reminder_ms` is the saved `device.goal.last_reminder_ms`: a restart keeps it, so it does not repeat.
    pub fn new(rule: GoalRule, last_reminder_ms: Option<i64>) -> Goal {
        Goal { rule, last_reminder_ms }
    }

    pub fn rule(&self) -> &GoalRule {
        &self.rule
    }

    pub fn last_reminder_ms(&self) -> Option<i64> {
        self.last_reminder_ms
    }

    /// `goal.set`. Minutes 0 removes the goal, more than 1440 is cut to 1440. Setting or removing the goal always
    /// deletes the last reminder, so the reminder can fire again today (`SetDailyScreenTimeGoal`, GoalService:86).
    pub fn set(&mut self, p: &GoalSetParams, ctx: &Ctx) -> (GoalRule, Out) {
        self.rule.minutes = if p.minutes == 0 { None } else { Some(p.minutes.clamp(GOAL_MIN_MINUTES, GOAL_MAX_MINUTES)) };
        if let Some(n) = p.notify {
            self.rule.notify = n;
        }
        if let Some(e) = p.remind_every_minutes {
            self.rule.remind_every_minutes = e;
        }
        self.last_reminder_ms = None;
        let mut out = Out { saves: vec![Save::GoalLastReminder(None)], ..Out::default() };
        out.merge(self.evaluate(ctx));
        (self.rule.clone(), out)
    }

    /// `MarkReminded`: save the time of a reminder, so that a restart does not repeat it.
    pub fn mark_reminded(&mut self, now_utc_ms: i64) -> Save {
        self.last_reminder_ms = Some(now_utc_ms);
        Save::GoalLastReminder(Some(now_utc_ms))
    }

    /// `GoalService.IsReminderDue`. A new local day always starts over; within a day the reminder repeats as often
    /// as the user chose (0 is only the first time of the day). `off_min` is the offset of the PC now: it gives the
    /// local day of both moments, as `DateTime.Date` does in 2.x.
    pub fn is_reminder_due(
        enabled: bool,
        remind_every_minutes: u32,
        last_reminder_ms: Option<i64>,
        now_utc_ms: i64,
        off_min: i32,
    ) -> bool {
        if !enabled {
            return false;
        }
        let Some(last) = last_reminder_ms else { return true };
        if local_day(last, off_min) != local_day(now_utc_ms, off_min) {
            return true;
        }
        remind_every_minutes > 0 && now_utc_ms - last >= i64::from(remind_every_minutes) * MS_PER_MINUTE
    }

    /// Decide now, and answer with the next due moment. Call it at every step of the service (it is cheap): the
    /// answer replaces the last wake of this engine.
    pub fn evaluate(&mut self, ctx: &Ctx) -> Out {
        let mut out = Out::default();
        let Some(goal_min) = self.rule.minutes else { return out };
        let goal_ms = i64::from(goal_min) * MS_PER_MINUTE;
        let today = ctx.usage.screen_ms_today();
        let now = ctx.now;
        if today > goal_ms {
            // `IsOverGoal`: strictly over (TotalMinutes > goal).
            if Self::is_reminder_due(
                self.rule.notify,
                self.rule.remind_every_minutes,
                self.last_reminder_ms,
                now.utc_ms,
                now.offset_min,
            ) {
                out.saves.push(self.mark_reminded(now.utc_ms));
                out.alerts.push(AlertOp::Raise(self.reached_alert(goal_min, today)));
            }
            if self.rule.notify && self.rule.remind_every_minutes > 0 {
                if let Some(last) = self.last_reminder_ms {
                    let due = last + i64::from(self.rule.remind_every_minutes) * MS_PER_MINUTE;
                    out.next_wake_mono_ms = Some(wake_at_utc(now, due));
                }
            }
        } else if ctx.usage.screen_counting() {
            // The first millisecond that is strictly over the goal, if the user stays active.
            out.next_wake_mono_ms = Some(now.mono_ms + (goal_ms + 1 - today) as u64);
        }
        out
    }

    fn reached_alert(&self, goal_min: u32, today_ms: i64) -> AlertDraft {
        // `ShowGoalReachedNotification`: current is (int)TotalHours and Minutes, the goal is in minutes.
        let current_hours = today_ms / (60 * MS_PER_MINUTE);
        let current_minutes = today_ms / MS_PER_MINUTE % 60;
        AlertDraft {
            kind: AlertKind::Goal,
            title_key: "Goal_ReachedTitle",
            body_key: "Goal_ReachedBody",
            args: args(&[
                ("current_hours", current_hours.to_string()),
                ("current_minutes", current_minutes.to_string()),
                ("goal_minutes", goal_min.to_string()),
            ]),
            click: ClickTarget::Today,
            toast: true,
            sound: true,
            buttons: Vec::new(),
        }
    }
}
