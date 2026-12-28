//! The five simple controls (`spec/door.md` E.2 and E.3): `controls.get`, `controls.set` and `limit.more_time`.
//!
//! The controls are one view of the rules of stage 1 (`pulse_core::controls`). `controls.set` makes the one change call that
//! the control stands for, through the same code as a call of that name: the same checks, the same store write, the same
//! `rules.changed` event, and the same confirm flow for an `mcp` client. Nothing here runs on a timer, and nothing needs a
//! screen: the engines act on their own.

use super::calls::{parse, to_value};
use super::change::Change;
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_core::controls::{plan_set, view, Step};
use pulse_types::controls::*;

impl Brain {
    /// The five controls as they are now.
    pub(crate) fn controls_at(&self, m: Moment) -> ControlsResult {
        let rules = self.rules_at(m);
        self.read_engines(m, |e, c| view(&rules, e.focus.is_in_focus_mode(), &|k| e.limits.status(k, c)))
    }

    pub(crate) fn controls_get(&self, m: Moment) -> CallResult {
        to_value(&self.controls_at(m))
    }

    /// `controls.set`: run the change call of the control, then answer with the controls.
    pub(crate) fn controls_set(&mut self, p: ControlsSetParams, by: CallerKind, m: Moment) -> CallResult {
        let rules = self.rules_at(m);
        let step = plan_set(&rules, &p).map_err(|e| DoorError::bad_params(e.0))?;
        let change = match step {
            Step::LimitPut(l) => Change::LimitPut(l),
            Step::WinddownSet(w) => Change::WinddownSet(w),
            Step::BreakSet(b) => Change::BreakSet(b),
            Step::FocusStart(f) => Change::FocusStart(f),
            Step::FocusStop => Change::FocusStop,
        };
        self.execute(by, change)?;
        self.controls_get(self.now())
    }

    /// `limit.more_time`: 5 more minutes for a reached limit, up to 1 hour in all for each limit and local day.
    pub(crate) fn limit_more_time(&mut self, p: LimitMoreTimeParams, m: Moment) -> CallResult {
        let (until, out) = self.with_engines(m, |e, c| e.limit_more_time(c, &p.app)).map_err(|e| DoorError::bad_params(e.reason()))?;
        self.apply_engine_out(out, m);
        to_value(&LimitMoreTimeResult { app: p.app, until: stamp_of(until, m) })
    }
}

/// A UTC moment as a stamp, with the offset of `m` (the offset of a moment 5 minutes away is the same, except at a clock change).
fn stamp_of(utc_ms: i64, m: Moment) -> Stamp {
    Stamp { utc_ms, offset_min: m.offset_min }
}

/// Check the parameters of `controls.set`.
pub(crate) fn parse_controls_set(params: Value) -> Result<ControlsSetParams, DoorError> {
    let p: ControlsSetParams = parse(params)?;
    if p.control == pulse_types::insights::InsightControl::Unknown {
        return Err(DoorError::bad_params("unknown_word"));
    }
    Ok(p)
}
