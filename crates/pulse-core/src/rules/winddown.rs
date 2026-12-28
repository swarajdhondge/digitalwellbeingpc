//! Wind-down: quiet hours with an optional notice and an optional coloured border (port of
//! `Services/WindDownService.cs` and of the wind-down part of `MainWindow`). It never blocks anything.
//!
//! The window is `start <= t < end` in minutes of the local day and wraps past midnight. The events `Started` and
//! `Ended` fire on transitions only. The engine answers with the next start or end as its due moment (2.x looks
//! every 30 s;). The notice follows the 2.x throttle: once per window, and not within 60 minutes of the
//! last one; the time of the last one is the wall clock, as in 2.x, so a clock set back keeps the notice away until
//! the old time comes again. The visual cue is the `winddown` alert, which does not expire and clears when the window ends.
//!
//! Quirks of 2.x that this port keeps (each tested):
//! - A lock or a sleep calls `Stop`, which fires `Ended` when the window is active: the cue goes away. The way
//!   back calls `Start(false)`, which only reads the state and fires nothing. So after a lock inside the window
//!   the cue does not come back, and a window that starts while the PC is locked gives no notice and no cue.
//! - A change of the rule calls `Stop`, `LoadSettings`, `Start(false)` and then sets the cue from the new
//!   rule: no new notice.

use super::zone::{in_window, minute_of_day, next_window_change};
use super::{wake_at_utc, AlertDraft, AlertOp, Ctx, Out};
use crate::rules::alerts::args;
use pulse_types::change::WindDownSetParams;
use pulse_types::model::{AlertClearReason, AlertKind, ClickTarget, VisualStyle, WindDownRule};

/// 21:00 to 07:00 (WindDownService:30-33).
pub const DEFAULT_START_MINUTE: u32 = 21 * 60;
pub const DEFAULT_END_MINUTE: u32 = 7 * 60;
/// The notice throttle: not within 60 minutes of the last one (WindDownService:289).
pub const NOTICE_THROTTLE_MS: i64 = 60 * 60_000;

/// The defaults of 2.x: off, 21:00 to 07:00, notice and cue on, amber, opacity 0.3.
pub fn default_rule() -> WindDownRule {
    WindDownRule {
        enabled: false,
        start_minute: DEFAULT_START_MINUTE,
        end_minute: DEFAULT_END_MINUTE,
        show_notification: true,
        show_visual_cue: true,
        visual_style: VisualStyle::Amber,
        visual_opacity: 0.3,
        lock: true,
    }
}

#[derive(Debug, Clone)]
pub struct WindDown {
    rule: WindDownRule,
    /// `_wasActive`: fire events on transitions only.
    was_active: bool,
    /// `_notificationShownThisSession`.
    notice_shown_this_window: bool,
    /// `_lastNotificationTime`: the WALL clock (`DateTime.Now`), as in 2.x. If the clock goes back, the difference is
    /// negative and the throttle holds until the old time is reached again.
    last_notice_utc: Option<i64>,
    /// The timer of 2.x is stopped (lock or sleep).
    paused: bool,
}

impl WindDown {
    pub fn new(rule: WindDownRule) -> WindDown {
        WindDown { rule, was_active: false, notice_shown_this_window: false, last_notice_utc: None, paused: false }
    }

    pub fn rule(&self) -> &WindDownRule {
        &self.rule
    }

    /// `IsWindDownActive`: enabled, and the local time is inside the window.
    pub fn is_active(&self, ctx: &Ctx) -> bool {
        self.rule.enabled
            && in_window(minute_of_day(ctx.now.utc_ms, ctx.now.offset_min), self.rule.start_minute, self.rule.end_minute)
    }

    /// `HasNotificationBeenShown`: shown in this window, or within the last 60 minutes.
    pub fn has_notification_been_shown(&self, ctx: &Ctx) -> bool {
        self.notice_shown_this_window
            || self.last_notice_utc.is_some_and(|t| ctx.now.utc_ms - t < NOTICE_THROTTLE_MS)
    }

    /// `MarkNotificationShown`.
    pub fn mark_notification_shown(&mut self, ctx: &Ctx) {
        self.notice_shown_this_window = true;
        self.last_notice_utc = Some(ctx.now.utc_ms);
    }

    /// `Start(resetNotification: true)`, used when the service starts: inside the window it fires `Started`.
    pub fn start(&mut self, ctx: &Ctx) -> Out {
        self.was_active = self.is_active(ctx);
        self.notice_shown_this_window = false;
        let mut out = Out::default();
        if self.was_active && self.rule.enabled {
            self.started(ctx, &mut out);
        }
        out.next_wake_mono_ms = self.next_wake(ctx);
        out
    }

    /// `winddown.set`: `Stop`, `LoadSettings`, `Start(false)`, then the cue follows the new rule.
    pub fn set(&mut self, p: &WindDownSetParams, ctx: &Ctx) -> (WindDownRule, Out) {
        if let Some(v) = p.enabled {
            self.rule.enabled = v;
        }
        if let Some(v) = p.start_minute {
            self.rule.start_minute = v;
        }
        if let Some(v) = p.end_minute {
            self.rule.end_minute = v;
        }
        if let Some(v) = p.show_notification {
            self.rule.show_notification = v;
        }
        if let Some(v) = p.show_visual_cue {
            self.rule.show_visual_cue = v;
        }
        if let Some(v) = p.visual_style {
            self.rule.visual_style = v;
        }
        if let Some(v) = p.visual_opacity {
            self.rule.visual_opacity = v;
        }
        if let Some(v) = p.lock {
            self.rule.lock = v;
        }
        self.was_active = self.is_active(ctx);
        let mut out = Out::default();
        if self.was_active && self.rule.show_visual_cue {
            out.alerts.push(AlertOp::Ensure(self.cue_alert(ctx, false)));
        } else {
            out.alerts.push(ended());
        }
        out.next_wake_mono_ms = self.next_wake(ctx);
        (self.rule.clone(), out)
    }

    /// Lock, sleep, sign out, remote disconnect: `Stop`. It fires `Ended` when the window was active.
    pub fn pause(&mut self, _ctx: &Ctx) -> Out {
        self.paused = true;
        let mut out = Out::default();
        if self.was_active {
            self.was_active = false;
            out.alerts.push(ended());
        }
        out
    }

    /// The way back: `Start(resetNotification: false)`. It reads the state and fires nothing.
    pub fn resume(&mut self, ctx: &Ctx) -> Out {
        self.paused = false;
        self.was_active = self.is_active(ctx);
        Out { next_wake_mono_ms: self.next_wake(ctx), ..Out::default() }
    }

    /// The timer tick of 2.x, at the due moment: a transition fires its event. Call it at every step.
    pub fn evaluate(&mut self, ctx: &Ctx) -> Out {
        let mut out = Out::default();
        if self.paused || !self.rule.enabled {
            return out;
        }
        let now_active = self.is_active(ctx);
        if now_active && !self.was_active {
            self.was_active = true;
            self.started(ctx, &mut out);
        } else if !now_active && self.was_active {
            self.was_active = false;
            // Reset the notice flag when the window ends, so the next window can show a notice.
            self.notice_shown_this_window = false;
            out.alerts.push(ended());
        }
        out.next_wake_mono_ms = self.next_wake(ctx);
        out
    }

    fn started(&mut self, ctx: &Ctx, out: &mut Out) {
        let notice = self.rule.show_notification && !self.has_notification_been_shown(ctx);
        if notice {
            self.mark_notification_shown(ctx);
        }
        if notice || self.rule.show_visual_cue {
            out.alerts.push(AlertOp::Raise(self.cue_alert(ctx, notice)));
        }
    }

    /// The alert. `toast` is false for a cue with no notice. The body holds today's screen time
    /// (`WindDown_SummaryToday`).
    fn cue_alert(&self, ctx: &Ctx, toast: bool) -> AlertDraft {
        let today = ctx.usage.screen_ms_today();
        AlertDraft {
            kind: AlertKind::Winddown,
            title_key: "WindDown_NotifyTitle",
            body_key: "WindDown_NotifyBody",
            args: args(&[
                ("summary_hours", (today / 3_600_000).to_string()),
                ("summary_minutes", (today / 60_000 % 60).to_string()),
            ]),
            click: ClickTarget::Settings,
            toast,
            sound: true,
            buttons: Vec::new(),
        }
    }

    fn next_wake(&self, ctx: &Ctx) -> Option<u64> {
        if self.paused || !self.rule.enabled {
            return None;
        }
        next_window_change(ctx.now.utc_ms, ctx.zone, self.rule.start_minute, self.rule.end_minute)
            .map(|t| wake_at_utc(ctx.now, t))
    }
}

/// The 2.x event `WindDownEnded`: the cue goes away.
fn ended() -> AlertOp {
    AlertOp::Clear { kind: AlertKind::Winddown, reason: AlertClearReason::RuleEnded }
}
