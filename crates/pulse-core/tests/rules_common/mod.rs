//! Helpers for the tests of the rule engines. They use the day and clock constants of `tests/common`
//! (`MONO0`, `D0`, `OFF`: local time of 2026-12-12 in Berlin, +01:00).
#![allow(dead_code)]

use crate::common::*;
use pulse_core::rules::zone::FixedZone;
use pulse_core::rules::{AlertOp, Ctx, Out, UsageView};
use pulse_types::model::{AlertKind, AppKey};

/// The usage view of a test: the numbers are set by the test.
#[derive(Debug, Clone, Default)]
pub struct TestUsage {
    pub screen_ms: i64,
    pub counting: bool,
    pub apps: Vec<(String, i64)>,
    pub current: Option<(AppKey, String)>,
}

impl UsageView for TestUsage {
    fn screen_ms_today(&self) -> i64 {
        self.screen_ms
    }
    fn screen_counting(&self) -> bool {
        self.counting
    }
    fn app_ms_today(&self, app: &AppKey) -> i64 {
        self.apps.iter().filter(|(k, _)| k.eq_ignore_ascii_case(app.as_str())).map(|(_, v)| v).sum()
    }
    fn current_app(&self) -> Option<(AppKey, String)> {
        self.current.clone()
    }
    fn apps_ms_today(&self) -> Vec<(AppKey, i64)> {
        self.apps.iter().filter_map(|(k, v)| AppKey::new(k).ok().map(|a| (a, *v))).collect()
    }
}

/// A usage view and a zone, and the contexts at moments of the test day.
pub struct Fx {
    pub usage: TestUsage,
    pub zone: FixedZone,
}

impl Fx {
    pub fn new() -> Fx {
        Fx { usage: TestUsage { counting: true, ..TestUsage::default() }, zone: FixedZone(OFF) }
    }

    /// The context `ms` after local midnight of the test day.
    pub fn ctx(&self, ms: i64) -> Ctx<'_> {
        Ctx { now: mo(ms), zone: &self.zone, usage: &self.usage }
    }
}

pub fn key(s: &str) -> AppKey {
    AppKey::new(s).expect("a good app key")
}

/// How many alerts of a kind the output raises (a `Raise` or an `Ensure`).
pub fn raised(out: &Out, kind: AlertKind) -> usize {
    out.alerts
        .iter()
        .filter(|a| matches!(a, AlertOp::Raise(d) | AlertOp::Ensure(d) if d.kind == kind))
        .count()
}

/// How many times the output clears the alert of a kind.
pub fn cleared(out: &Out, kind: AlertKind) -> usize {
    out.alerts.iter().filter(|a| matches!(a, AlertOp::Clear { kind: k, .. } if *k == kind)).count()
}

/// The monotonic moment `ms` after local midnight of the test day (an alias that reads well in asserts).
pub fn wake(ms: i64) -> Option<u64> {
    Some(mono(ms))
}

pub mod rig;
