//! The settings catalogue of data-format 3.5: 53 keys, each with its type, its default and its scope.
//! A setting with no row has its default. NULL means "back to the default"; the row stays so that a later
//! sync can see the change.

use crate::error::{Result, StoreError};

#[derive(Debug, Clone, PartialEq)]
pub enum SettingValue {
    Int(i64),
    Real(f64),
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingType {
    Int,
    Real,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DefaultValue {
    /// No row means "not set" (no goal, detect the device type).
    None,
    Int(i64),
    Real(f64),
    Text(&'static str),
}

/// U = one row per person; M = one row for the PC (`user_id` 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    User,
    Machine,
}

#[derive(Debug, Clone, Copy)]
pub struct SettingDef {
    pub key: &'static str,
    pub ty: SettingType,
    pub default: DefaultValue,
    pub scope: Scope,
}

use DefaultValue as D;
use Scope::{Machine as M, User as U};
use SettingType::{Int as I, Real as R, Text as T};

const fn def(key: &'static str, ty: SettingType, default: DefaultValue, scope: Scope) -> SettingDef {
    SettingDef { key, ty, default, scope }
}

/// The 53 keys of data-format 3.5, in the order of the table there.
pub const CATALOGUE: &[SettingDef] = &[
    def("ui.theme", T, D::Text("Dark"), U),
    def("ui.language", T, D::Text(""), U),
    def("ui.close_to_tray", I, D::Int(1), U),
    def("ui.close_to_tray_hint_shown", I, D::Int(0), U),
    def("ui.first_run_done", I, D::Int(0), U),
    def("device.ui.window_state", T, D::Text(""), U),
    def("device.ui.import_notice_closed", I, D::Int(0), U),
    def("device.os.launch_at_login", I, D::Int(0), U),
    def("device.os.windows_focus_link", I, D::Int(1), U),
    def("hearing.alerts", I, D::Int(1), U),
    def("hearing.threshold_db", R, D::Real(75.0), U),
    def("hearing.device_type", T, D::None, U),
    def("track.websites", I, D::Int(0), U),
    def("retention.months", I, D::Int(12), M),
    def("device.retention.done_day", I, D::Int(0), U),
    def("rule.break.enabled", I, D::Int(0), U),
    def("rule.break.interval_min", I, D::Int(20), U),
    def("rule.break.sound", I, D::Int(1), U),
    def("rule.focus.level", I, D::Int(0), U),
    def("rule.focus.default_min", I, D::Int(25), U),
    def("rule.focus.block_entertainment", I, D::Int(1), U),
    def("rule.focus.allow_work", I, D::Int(1), U),
    def("rule.focus.sound_on_complete", I, D::Int(1), U),
    def("rule.winddown.enabled", I, D::Int(0), U),
    def("rule.winddown.start_hour", I, D::Int(21), U),
    def("rule.winddown.start_minute", I, D::Int(0), U),
    def("rule.winddown.end_hour", I, D::Int(7), U),
    def("rule.winddown.end_minute", I, D::Int(0), U),
    def("rule.winddown.show_notification", I, D::Int(1), U),
    def("rule.winddown.show_visual_cue", I, D::Int(1), U),
    def("rule.winddown.visual_style", I, D::Int(0), U),
    def("rule.winddown.visual_opacity", R, D::Real(0.3), U),
    def("rule.winddown.lock", I, D::Int(1), U),
    def("update.mode", T, D::Text("DownloadAndAsk"), M),
    def("device.update.last_notified", T, D::Text(""), M),
    def("device.update.auto_install", T, D::Text(""), M),
    def("goal.minutes", I, D::None, U),
    def("goal.notify", I, D::Int(1), U),
    def("goal.remind_every_min", I, D::Int(0), U),
    def("device.goal.last_reminder_ms", I, D::None, U),
    def("device.weekly.last_shown_week", I, D::None, U),
    def("device.insights.dismissed", T, D::Text(""), U),
    def("device.limits.more_time", T, D::Text(""), U),
    def("device.goal.history", T, D::Text(""), U),
    def("device.insights.last_act", T, D::Text(""), U),
    def("device.backup.last_made_ms", I, D::None, M),
    def("device.ai.last_used_ms", I, D::None, U),
    def("device.family.on", I, D::Int(0), U),
    def("device.family.pin", T, D::Text(""), U),
    def("device.family.wrong", I, D::Int(0), U),
    def("device.family.wait_until_ms", I, D::Int(0), U),
    def("device.family.unlock_minutes", I, D::Int(10), U),
    def("device.family.set_by", T, D::Text(""), U),
    def("device.family.last_wrong_ms", I, D::Int(0), U),
];

pub fn lookup(key: &str) -> Result<&'static SettingDef> {
    CATALOGUE.iter().find(|d| d.key == key).ok_or_else(|| StoreError::UnknownSetting(key.to_string()))
}

impl SettingDef {
    /// The default as a value (None when "not set").
    pub fn default_value(&self) -> Option<SettingValue> {
        match self.default {
            DefaultValue::None => None,
            DefaultValue::Int(i) => Some(SettingValue::Int(i)),
            DefaultValue::Real(r) => Some(SettingValue::Real(r)),
            DefaultValue::Text(t) => Some(SettingValue::Text(t.to_string())),
        }
    }

    /// The `user_id` of the row: 0 for a setting of this PC, else the person.
    pub fn row_user(&self, user: i64) -> i64 {
        match self.scope {
            Scope::Machine => 0,
            Scope::User => user,
        }
    }

    /// Check the value against the type of the key. An integer is accepted for a REAL key.
    /// The empty text is the same as "not set" for `hearing.device_type` (data-format 3.5).
    pub fn check(&self, v: Option<SettingValue>) -> Result<Option<SettingValue>> {
        let bad = |why: &str| StoreError::BadSettingValue { key: self.key.to_string(), why: why.to_string() };
        Ok(match (v, self.ty) {
            (None, _) => None,
            (Some(SettingValue::Int(i)), SettingType::Int) => Some(SettingValue::Int(i)),
            (Some(SettingValue::Int(i)), SettingType::Real) => Some(SettingValue::Real(i as f64)),
            (Some(SettingValue::Real(r)), SettingType::Real) if r.is_finite() => Some(SettingValue::Real(r)),
            (Some(SettingValue::Real(_)), SettingType::Real) => return Err(bad("not a finite number")),
            (Some(SettingValue::Text(t)), SettingType::Text) => {
                if self.key == "hearing.device_type" && t.is_empty() {
                    None
                } else {
                    Some(SettingValue::Text(t))
                }
            }
            (Some(_), SettingType::Int) => return Err(bad("an integer is needed")),
            (Some(_), SettingType::Real) => return Err(bad("a number is needed")),
            (Some(_), SettingType::Text) => return Err(bad("a text is needed")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_has_54_keys_and_five_machine_keys() {
        assert_eq!(CATALOGUE.len(), 54);
        let m: Vec<_> = CATALOGUE.iter().filter(|d| d.scope == Scope::Machine).map(|d| d.key).collect();
        assert_eq!(m, ["retention.months", "update.mode", "device.update.last_notified", "device.update.auto_install", "device.backup.last_made_ms"]);
        let mut keys: Vec<_> = CATALOGUE.iter().map(|d| d.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), 54);
    }
}
