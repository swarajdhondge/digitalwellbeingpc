//! The five simple controls: a time limit, a block, a bedtime, a focus session and a break. Each is one
//! switch and one number. They are not new rules. They are one view of the rules of stage 1 ([`view`]) and one way to
//! change them ([`plan_set`]): every control makes the one change call that already exists, so a rule that a person set
//! before (a schedule, "remind every", "hide" instead of "block") stays in the data and keeps firing as it did (D3).
//!
//! | Control | The switch | The number | The rule under it |
//! |---|---|---|---|
//! | time limit | the limit is on | minutes a day | a limit with the level `warn`, on an app |
//! | block | the limit is on | minutes a day | a limit with the level `block` (or `hide`), on an app |
//! | bedtime | wind-down is on | the time it starts | the wind-down rule |
//! | focus session | a session runs | minutes of the session | `focus.start` and `focus.stop` |
//! | break | the reminder is on | minutes between two reminders | the break rule |
//!
//! The goal stays as it is: it is a number to reach, not a control. The code here has no clock, no store and no state.

use crate::rules::limits::{refused_key_reason, MAX_DAILY_MINUTES};
use pulse_types::change::{BreakSetParams, FocusStartParams, LimitPutParams, WindDownSetParams};
use pulse_types::controls::*;
use pulse_types::insights::InsightControl;
use pulse_types::model::{AppKey, Enforcement, LimitRule, Rules};

/// The breaks that a person can choose (as `break.set`).
pub const BREAK_MINUTES: [u32; 5] = [15, 20, 30, 45, 60];
/// The longest focus session (as `focus.start`).
pub const MAX_FOCUS_MINUTES: u32 = 240;

/// What a control does: the one change call, with its parameters.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    LimitPut(LimitPutParams),
    WinddownSet(WindDownSetParams),
    BreakSet(BreakSetParams),
    FocusStart(FocusStartParams),
    FocusStop,
}

/// Why a control cannot be set: a reason word of the door (`bad_params`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlError(pub &'static str);

fn is_block(e: Enforcement) -> bool {
    matches!(e, Enforcement::Block | Enforcement::Hide)
}

fn limit_control(l: &LimitRule, control: InsightControl, status: &dyn Fn(&AppKey) -> (bool, bool)) -> LimitControl {
    let (reached, more_time_available) = status(&l.app);
    LimitControl {
        control,
        target_kind: LimitTarget::App,
        target: l.app.clone(),
        name: l.name.clone(),
        enabled: l.enabled,
        minutes: l.daily_minutes,
        used_seconds_today: l.used_seconds_today,
        reached,
        more_time_available,
    }
}

/// The five controls out of the rules. `focus_running` says that a focus session runs. `status` gives, for the key of a
/// limit, whether it is reached now and whether "more time" can be taken (`Limits::status`).
pub fn view(rules: &Rules, focus_running: bool, status: &dyn Fn(&AppKey) -> (bool, bool)) -> ControlsResult {
    let mut time_limits = Vec::new();
    let mut blocks = Vec::new();
    for l in &rules.limits {
        if is_block(l.enforcement) {
            blocks.push(limit_control(l, InsightControl::Block, status));
        } else {
            time_limits.push(limit_control(l, InsightControl::TimeLimit, status));
        }
    }
    ControlsResult {
        time_limits,
        blocks,
        bedtime: BedtimeControl {
            enabled: rules.winddown.enabled,
            start_minute: rules.winddown.start_minute,
            end_minute: rules.winddown.end_minute,
            lock: rules.winddown.lock,
        },
        focus_session: FocusControl { enabled: focus_running, minutes: rules.focus.default_minutes },
        break_reminder: BreakControl { enabled: rules.break_reminder.enabled, minutes: rules.break_reminder.interval_minutes },
    }
}

/// The change call that `controls.set` makes. Nothing changes here: the caller runs the step.
pub fn plan_set(rules: &Rules, p: &ControlsSetParams) -> Result<Step, ControlError> {
    let out_of_range = ControlError("out_of_range");
    if p.enabled.is_none() && p.number.is_none() {
        return Err(ControlError("nothing_to_set"));
    }
    match p.control {
        InsightControl::TimeLimit | InsightControl::Block => {
            let target = p.target.as_ref().ok_or(ControlError("needs_target"))?;
            if let Some(reason) = refused_key_reason(target.as_str()) {
                return Err(ControlError(reason));
            }
            if p.number.is_some_and(|n| n > MAX_DAILY_MINUTES) {
                return Err(out_of_range);
            }
            let block = p.control == InsightControl::Block;
            let old = rules.limits.iter().find(|l| l.app.as_str().eq_ignore_ascii_case(target.as_str()));
            // A block keeps the level that the limit had when it was `hide`; every other change sets the level of the control.
            let enforcement = match old {
                Some(o) if block && o.enforcement == Enforcement::Hide => Enforcement::Hide,
                _ if block => Enforcement::Block,
                _ => Enforcement::Warn,
            };
            let daily_minutes = match (p.number, old) {
                (Some(n), _) => n,
                (None, Some(o)) => o.daily_minutes,
                (None, None) => return Err(ControlError("needs_number")),
            };
            Ok(Step::LimitPut(LimitPutParams {
                app: target.clone(),
                daily_minutes,
                name: None,
                enabled: Some(p.enabled.or(old.map(|o| o.enabled)).unwrap_or(true)),
                schedule: old.and_then(|o| o.schedule.clone()),
                enforcement: Some(enforcement),
                remind_every_minutes: old.and_then(|o| o.remind_every_minutes),
            }))
        }
        InsightControl::Bedtime => {
            if p.number.is_some_and(|n| n > 1439 || n % 30 != 0) {
                return Err(out_of_range);
            }
            Ok(Step::WinddownSet(WindDownSetParams {
                enabled: p.enabled,
                start_minute: p.number,
                end_minute: None,
                show_notification: None,
                show_visual_cue: None,
                visual_style: None,
                visual_opacity: None,
                lock: None,
            }))
        }
        InsightControl::Break => {
            if p.number.is_some_and(|n| !BREAK_MINUTES.contains(&n)) {
                return Err(out_of_range);
            }
            Ok(Step::BreakSet(BreakSetParams { enabled: p.enabled, interval_minutes: p.number, sound: None }))
        }
        InsightControl::FocusSession => match p.enabled {
            None => Err(ControlError("needs_enabled")),
            Some(false) => Ok(Step::FocusStop),
            Some(true) => {
                if p.number.is_some_and(|n| !(1..=MAX_FOCUS_MINUTES).contains(&n)) {
                    return Err(out_of_range);
                }
                Ok(Step::FocusStart(FocusStartParams { minutes: p.number, enforcement: None }))
            }
        },
        InsightControl::Unknown => Err(ControlError("unknown_word")),
    }
}
