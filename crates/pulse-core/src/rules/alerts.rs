//! The alerts: the kinds and their click targets as data (port of `Services/NotificationRouting.cs`), and the book
//! that turns what the engines ask for into the door's shapes (`spec/door.md` E.5): `alert.raised`,
//! `alert.cleared` and the commands for the helper.
//!
//! An alert has a random id (from [`IdSource`], never a counter), lives in memory only, and clears when a person
//! clicks it, when its rule ends it, when a newer alert of the same kind replaces it, or after 10 minutes. The
//! kinds `winddown`, `break` and `focus` never expire and a click does not clear them.

use super::{AlertDraft, AlertOp, ButtonDraft};
use crate::counting::Moment;
use pulse_types::model::{Alert, AlertButton, AlertClearReason, AlertKind, AlertState, ClickTarget, Stamp};
use std::collections::BTreeMap;

/// How long an alert that can expire stays raised: 10 minutes (door E.5).
pub const ALERT_EXPIRY_MS: u64 = 600_000;
/// The service keeps the latest 100 alerts in memory (door `alerts.recent`).
pub const ALERTS_KEPT: usize = 100;

/// One alert kind, as data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindInfo {
    pub kind: AlertKind,
    /// The `action` argument of a 2.x toast (`NotificationRouting.Goal` and the others).
    pub action: &'static str,
    /// The click target when the kind has no condition. For `break` and `focus` this is the target while the
    /// thing waits; otherwise the click shows Pulse only (`resolve_click`).
    pub click: ClickTarget,
    /// The alert clears itself after `ALERT_EXPIRY_MS`.
    pub expires: bool,
}

/// The kinds and their click targets (door E.5; 2.x `NotificationRouting.Resolve`). The 2.x target "Dashboard"
/// is `today`.
pub const KINDS: [KindInfo; 11] = [
    KindInfo { kind: AlertKind::Goal, action: "goal", click: ClickTarget::Today, expires: true },
    KindInfo { kind: AlertKind::Limit, action: "limit", click: ClickTarget::Limits, expires: true },
    KindInfo { kind: AlertKind::Break, action: "break", click: ClickTarget::BreakOverlay, expires: false },
    KindInfo { kind: AlertKind::Winddown, action: "winddown", click: ClickTarget::Settings, expires: false },
    KindInfo { kind: AlertKind::Focus, action: "focus", click: ClickTarget::FocusOverlay, expires: false },
    KindInfo { kind: AlertKind::Hearing, action: "hearing", click: ClickTarget::Sound, expires: true },
    KindInfo { kind: AlertKind::Hint, action: "hint", click: ClickTarget::ShowOnly, expires: true },
    KindInfo { kind: AlertKind::Update, action: "update", click: ClickTarget::Settings, expires: true },
    KindInfo { kind: AlertKind::Weekly, action: "weekly", click: ClickTarget::Week, expires: true },
    KindInfo { kind: AlertKind::LinkedChange, action: "linked_change", click: ClickTarget::ShowOnly, expires: false },
    KindInfo { kind: AlertKind::LinkedLate, action: "linked_late", click: ClickTarget::ShowOnly, expires: false },
];

/// The data of a kind.
pub fn info(kind: AlertKind) -> Option<&'static KindInfo> {
    KINDS.iter().find(|k| k.kind == kind)
}

/// `NotificationRouting.Resolve`: where a click on a toast with this `action` argument goes.
/// `break_pending`: the break reminder was not snoozed or dismissed meanwhile. `distraction_active`: there still
/// is a distracting app to warn about. An unknown or missing action shows Pulse only.
pub fn resolve_click(action: Option<&str>, break_pending: bool, distraction_active: bool) -> ClickTarget {
    let Some(k) = action.and_then(|a| KINDS.iter().find(|k| k.action == a)) else {
        return ClickTarget::ShowOnly;
    };
    match k.kind {
        AlertKind::Break => {
            if break_pending {
                ClickTarget::BreakOverlay
            } else {
                ClickTarget::ShowOnly
            }
        }
        AlertKind::Focus => {
            if distraction_active {
                ClickTarget::FocusOverlay
            } else {
                ClickTarget::ShowOnly
            }
        }
        _ => k.click,
    }
}

/// Makes the random id of an alert. The service gives a real random source; the core has none.
pub trait IdSource {
    fn next_alert_id(&mut self) -> String;
}

/// Ids `a1`, `a2`,... for tests. A real service must not use it: an id must not be guessable.
#[derive(Debug, Default)]
pub struct SequentialIds(pub u64);

impl IdSource for SequentialIds {
    fn next_alert_id(&mut self) -> String {
        self.0 += 1;
        format!("a{}", self.0)
    }
}

/// An alert event of the door.
#[derive(Debug, Clone, PartialEq)]
pub enum AlertEvent {
    /// `alert.raised`
    Raised(Alert),
    /// `alert.cleared`
    Cleared { id: String, reason: AlertClearReason, at: Stamp },
}

/// A command for the helper that the book makes.
#[derive(Debug, Clone, PartialEq)]
pub enum HelperAlert {
    /// `do.show_alert`. The service adds the command id and the words of the title and the body.
    Show { alert: Alert, sound: bool },
    /// `do.clear_alert`.
    Clear { id: String },
}

/// What the book answers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BookOut {
    pub events: Vec<AlertEvent>,
    pub helper: Vec<HelperAlert>,
}

impl BookOut {
    fn merge(&mut self, o: BookOut) {
        self.events.extend(o.events);
        self.helper.extend(o.helper);
    }
}

#[derive(Debug, Clone)]
struct Live {
    id: String,
    kind: AlertKind,
    raised_mono_ms: u64,
    toast: bool,
}

/// The alerts of one user, in memory.
#[derive(Debug, Default)]
pub struct AlertBook {
    live: Vec<Live>,
    /// Newest first.
    recent: Vec<Alert>,
    /// What the buttons of the latest alerts act on, newest first (kept as long as `recent`, so a press after the alert expired
    /// still finds its target).
    buttons: Vec<(String, Vec<ButtonDraft>)>,
}

fn stamp(now: Moment) -> Stamp {
    Stamp { utc_ms: now.utc_ms, offset_min: now.offset_min }
}

impl AlertBook {
    pub fn new() -> AlertBook {
        AlertBook::default()
    }

    /// Do what the engines asked, in order.
    pub fn apply(&mut self, ops: Vec<AlertOp>, now: Moment, ids: &mut dyn IdSource) -> BookOut {
        let mut out = BookOut::default();
        for op in ops {
            match op {
                AlertOp::Raise(d) => out.merge(self.raise(d, now, ids)),
                AlertOp::Ensure(d) => {
                    if !self.is_raised(d.kind) {
                        out.merge(self.raise(d, now, ids));
                    }
                }
                AlertOp::Clear { kind, reason } => out.merge(self.clear_kind(kind, reason, now)),
            }
        }
        out
    }

    fn raise(&mut self, d: AlertDraft, now: Moment, ids: &mut dyn IdSource) -> BookOut {
        let mut out = self.clear_kind(d.kind, AlertClearReason::Replaced, now);
        let alert = Alert {
            id: ids.next_alert_id(),
            kind: d.kind,
            title_key: d.title_key.to_string(),
            body_key: d.body_key.to_string(),
            args: d.args,
            click: d.click,
            state: AlertState::Raised,
            raised_at: stamp(now),
            cleared_at: None,
            buttons: d.buttons.iter().map(|b| AlertButton { id: b.id.to_string(), text_key: b.text_key.to_string() }).collect(),
        };
        if !d.buttons.is_empty() {
            self.buttons.insert(0, (alert.id.clone(), d.buttons));
            self.buttons.truncate(ALERTS_KEPT);
        }
        self.live.push(Live { id: alert.id.clone(), kind: alert.kind, raised_mono_ms: now.mono_ms, toast: d.toast });
        self.recent.insert(0, alert.clone());
        self.recent.truncate(ALERTS_KEPT);
        out.events.push(AlertEvent::Raised(alert.clone()));
        if d.toast {
            out.helper.push(HelperAlert::Show { alert, sound: d.sound });
        }
        out
    }

    fn clear_kind(&mut self, kind: AlertKind, reason: AlertClearReason, now: Moment) -> BookOut {
        let ids: Vec<String> = self.live.iter().filter(|l| l.kind == kind).map(|l| l.id.clone()).collect();
        let mut out = BookOut::default();
        for id in ids {
            out.merge(self.clear_id(&id, reason, now));
        }
        out
    }

    fn clear_id(&mut self, id: &str, reason: AlertClearReason, now: Moment) -> BookOut {
        let mut out = BookOut::default();
        let Some(pos) = self.live.iter().position(|l| l.id == id) else {
            return out;
        };
        let live = self.live.remove(pos);
        if let Some(a) = self.recent.iter_mut().find(|a| a.id == live.id) {
            a.state = AlertState::Cleared;
            a.cleared_at = Some(stamp(now));
        }
        out.events.push(AlertEvent::Cleared { id: live.id.clone(), reason, at: stamp(now) });
        if live.toast {
            out.helper.push(HelperAlert::Clear { id: live.id });
        }
        out
    }

    /// A person clicked the toast (`sys.alert_clicked`). The alert clears with the reason `clicked` when the book
    /// knows it and its kind can expire. The kinds `winddown`, `break` and `focus` stay raised: the click opens
    /// the thing the alert stands for (2.x `HandleNotificationClick`). An alert that the book does not know (the
    /// service restarted) changes nothing.
    pub fn clicked(&mut self, alert_id: &str, now: Moment) -> BookOut {
        let stays = self.live.iter().find(|l| l.id == alert_id).is_some_and(|l| info(l.kind).is_some_and(|k| !k.expires));
        if stays {
            return BookOut::default();
        }
        self.clear_id(alert_id, AlertClearReason::Clicked, now)
    }

    /// Clear the alerts that stayed too long. Call it at the wake that `next_expiry_mono_ms` gave.
    pub fn expire(&mut self, now: Moment) -> BookOut {
        let due: Vec<String> = self
            .live
            .iter()
            .filter(|l| info(l.kind).is_some_and(|k| k.expires) && now.mono_ms >= l.raised_mono_ms + ALERT_EXPIRY_MS)
            .map(|l| l.id.clone())
            .collect();
        let mut out = BookOut::default();
        for id in due {
            out.merge(self.clear_id(&id, AlertClearReason::Expired, now));
        }
        out
    }

    /// What the button `button` of the alert `alert_id` acts on: `Some(target)` when the alert has that button (the target is the
    /// app, or `None` when the button needs none); `None` when the alert has no such button or is not known any more.
    pub fn button_target(&self, alert_id: &str, button: &str) -> Option<Option<String>> {
        let (_, list) = self.buttons.iter().find(|(id, _)| id == alert_id)?;
        list.iter().find(|b| b.id == button).map(|b| b.target.clone())
    }

    /// The monotonic moment of the first expiry, or None when no raised alert can expire.
    pub fn next_expiry_mono_ms(&self) -> Option<u64> {
        self.live
            .iter()
            .filter(|l| info(l.kind).is_some_and(|k| k.expires))
            .map(|l| l.raised_mono_ms + ALERT_EXPIRY_MS)
            .min()
    }

    /// An alert of this kind is raised now.
    pub fn is_raised(&self, kind: AlertKind) -> bool {
        self.live.iter().any(|l| l.kind == kind)
    }

    /// `alerts.recent`: newest first, at most `limit`.
    pub fn recent(&self, limit: usize) -> Vec<Alert> {
        self.recent.iter().take(limit).cloned().collect()
    }
}

/// Arguments for a draft, from pairs.
pub fn args(pairs: &[(&str, String)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect()
}
