//! Break reminders, the 20-20-20 rule (port of `Services/BreakReminderService.cs`).
//!
//! A reminder is due when `now - last_break >= interval` and the user is not idle. Being idle for more than 5
//! minutes counts as a break (2.x `IsUserIdle(300)`; here the idle notice of the system part, plan A6). While a
//! reminder is pending no second one fires. A snooze is 5 minutes, at most 3 times; the next snooze is a dismiss.
//! Lock, sleep, sign out and a remote disconnect pause the engine; the way back does not reset it (MainWindow
//! `OnSystemSessionSwitch` and `OnSystemPowerModeChanged` call `Stop` and `Start(false)`).
//!
//! Time is monotonic (it counts the time asleep, as the wall clock of 2.x does).
//!
//! The 2.x quirks that this port keeps, each tested:
//! - Start with the rule off: `Start` returns before it resets `_lastBreakTime`, so the first reminder after the
//!   rule is switched on comes at once if the interval has passed since the service started.
//! - While the rule is off, idle changes nothing (`Evaluate` returns first).
//! - The time of the pause counts: a reminder that became due while locked fires at the way back.
//! - Idle: 2.x resets "last break" at every 30 s check while the user is idle, so the last reset is just before
//!   the return. Pulse 3 resets it at the idle notice (A6) and again at the return.

use super::{AlertDraft, AlertOp, Ctx, Out};
use pulse_types::change::{BreakSetParams, BreakSnoozeResult};
use pulse_types::model::{AlertClearReason, AlertKind, BreakRule, ClickTarget, Stamp};
use std::collections::BTreeMap;

/// `IntervalMinutes` default 20 (BreakReminderService:29).
pub const DEFAULT_INTERVAL_MINUTES: u32 = 20;
/// A snooze is 5 minutes (MainWindow `OverlaySnoozeButton_Click`).
pub const SNOOZE_MS: u64 = 5 * 60_000;
/// `MaxSnoozeCount` 3 (BreakReminderService:47).
pub const MAX_SNOOZES: u32 = 3;

/// The defaults of 2.x: off, 20 minutes, sound on.
pub fn default_rule() -> BreakRule {
    BreakRule { enabled: false, interval_minutes: DEFAULT_INTERVAL_MINUTES, sound: true }
}

#[derive(Debug, Clone)]
pub struct Breaks {
    rule: BreakRule,
    /// `MaxSnoozeCount`. A field, not a setting: the old test changes it.
    pub max_snoozes: u32,
    last_break_mono: u64,
    snooze_until_mono: Option<u64>,
    snooze_count: u32,
    pending: bool,
    idle: bool,
    paused: bool,
}

impl Breaks {
    /// `new BreakReminderService` sets the last break to now.
    pub fn new(rule: BreakRule, ctx: &Ctx) -> Breaks {
        Breaks {
            rule,
            max_snoozes: MAX_SNOOZES,
            last_break_mono: ctx.now.mono_ms,
            snooze_until_mono: None,
            snooze_count: 0,
            pending: false,
            idle: false,
            paused: false,
        }
    }

    pub fn rule(&self) -> &BreakRule {
        &self.rule
    }

    /// `IsBreakPending`.
    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// `SnoozeCount`.
    pub fn snooze_count(&self) -> u32 {
        self.snooze_count
    }

    /// `CanSnooze`.
    pub fn can_snooze(&self) -> bool {
        self.snooze_count < self.max_snoozes
    }

    /// `Start(resetState: true)`, used when the service starts. With the rule off it does nothing (2.x returns
    /// before the reset).
    pub fn start(&mut self, ctx: &Ctx) -> Out {
        if self.rule.enabled {
            self.last_break_mono = ctx.now.mono_ms;
            self.snooze_until_mono = None;
            self.pending = false;
        }
        self.evaluate(ctx)
    }

    /// `break.set`: `Stop`, `LoadSettings`, `Start(resetState: false)`. Nothing is reset.
    pub fn set(&mut self, p: &BreakSetParams, ctx: &Ctx) -> (BreakRule, Out) {
        if let Some(e) = p.enabled {
            self.rule.enabled = e;
        }
        if let Some(i) = p.interval_minutes {
            self.rule.interval_minutes = i;
        }
        if let Some(s) = p.sound {
            self.rule.sound = s;
        }
        (self.rule.clone(), self.evaluate(ctx))
    }

    /// Lock, sleep, sign out, remote disconnect: `Stop`. A pending reminder stays pending.
    pub fn pause(&mut self, ctx: &Ctx) -> Out {
        self.paused = true;
        let _ = ctx;
        Out::default()
    }

    /// Unlock, wake, sign in, remote connect: `Start(resetState: false)`. The user is back at the keyboard, so the
    /// idle flag is cleared (an unlock needs input).
    pub fn resume(&mut self, ctx: &Ctx) -> Out {
        self.paused = false;
        self.idle = false;
        self.evaluate(ctx)
    }

    /// The system part says the user passed the idle threshold (300 s) at `ctx.now` (A6). Being away is the break:
    /// it resolves a pending reminder, clears the snooze and restarts the interval.
    pub fn idle_notice(&mut self, ctx: &Ctx) -> Out {
        self.idle = true;
        if self.paused {
            return Out::default();
        }
        let mut out = Out::default();
        self.apply_idle(ctx, &mut out);
        out
    }

    /// Input is back. 2.x has reset "last break" at the last check while idle, so the interval counts from the
    /// return.
    pub fn input_returned(&mut self, ctx: &Ctx) -> Out {
        let was_idle = self.idle;
        self.idle = false;
        if was_idle && self.rule.enabled && !self.paused {
            self.last_break_mono = ctx.now.mono_ms;
        }
        self.evaluate(ctx)
    }

    fn apply_idle(&mut self, ctx: &Ctx, out: &mut Out) {
        if !self.rule.enabled {
            return;
        }
        self.last_break_mono = ctx.now.mono_ms;
        self.snooze_until_mono = None;
        self.snooze_count = 0;
        if self.pending {
            self.pending = false;
            out.alerts.push(dismissed());
        }
    }

    /// `Snooze(5)`. When no snooze is left it is a dismiss and `snoozed` is false.
    pub fn snooze(&mut self, ctx: &Ctx) -> (BreakSnoozeResult, Out) {
        if self.snooze_count >= self.max_snoozes {
            let out = self.dismiss(ctx);
            return (BreakSnoozeResult { snoozed: false, snoozes_left: 0, until: None }, out);
        }
        self.snooze_count += 1;
        self.pending = false;
        let until = ctx.now.mono_ms + SNOOZE_MS;
        self.snooze_until_mono = Some(until);
        let mut out = Out { alerts: vec![dismissed()], ..Out::default() };
        out.merge(self.evaluate(ctx));
        let until_stamp = Stamp { utc_ms: ctx.now.utc_ms + SNOOZE_MS as i64, offset_min: ctx.now.offset_min };
        (
            BreakSnoozeResult {
                snoozed: true,
                snoozes_left: self.max_snoozes - self.snooze_count,
                until: Some(until_stamp),
            },
            out,
        )
    }

    /// `Dismiss`: the timer starts again and the snooze count goes back to 0. The 2.x event fires always.
    pub fn dismiss(&mut self, ctx: &Ctx) -> Out {
        self.pending = false;
        self.last_break_mono = ctx.now.mono_ms;
        self.snooze_until_mono = None;
        self.snooze_count = 0;
        let mut out = Out { alerts: vec![dismissed()], ..Out::default() };
        out.merge(self.evaluate(ctx));
        out
    }

    /// `TimeUntilNextBreak`, in ms.
    pub fn time_until_next_break_ms(&self, ctx: &Ctx) -> u64 {
        let now = ctx.now.mono_ms;
        if let Some(s) = self.snooze_until_mono {
            if s > now {
                return s - now;
            }
        }
        let next = self.last_break_mono + u64::from(self.rule.interval_minutes) * 60_000;
        next.saturating_sub(now)
    }

    /// One decision (`Evaluate`), then the next due moment. Call it at every step of the service.
    pub fn evaluate(&mut self, ctx: &Ctx) -> Out {
        let mut out = Out::default();
        if !self.rule.enabled || self.paused {
            return out;
        }
        let now = ctx.now.mono_ms;
        if self.idle {
            // Away counts as the break, also while a reminder waits unanswered (issue #60).
            self.apply_idle(ctx, &mut out);
            return out;
        }
        if self.pending {
            return out;
        }
        let interval_ms = u64::from(self.rule.interval_minutes) * 60_000;
        let snoozed = self.snooze_until_mono.is_some_and(|s| now < s);
        if !snoozed && now.saturating_sub(self.last_break_mono) >= interval_ms {
            self.pending = true;
            out.alerts.push(AlertOp::Raise(AlertDraft {
                kind: AlertKind::Break,
                title_key: "Shell_TimeBreak",
                body_key: "Break_FollowRule",
                args: BTreeMap::new(),
                click: ClickTarget::BreakOverlay,
                toast: true,
                sound: true,
                buttons: Vec::new(),
            }));
            return out;
        }
        let due = (self.last_break_mono + interval_ms).max(self.snooze_until_mono.unwrap_or(0));
        out.next_wake_mono_ms = Some(due.max(now + 1));
        out
    }
}

/// The 2.x event `BreakDismissed`: the overlay and the toast go away.
fn dismissed() -> AlertOp {
    AlertOp::Clear { kind: AlertKind::Break, reason: AlertClearReason::RuleEnded }
}
