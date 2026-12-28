//! The settings of 2.x: `settings.json`, `theme.json` and the `UserSettings` table (data-format 6.4, 10).

use std::fs;
use std::path::Path;

use rusqlite::types::Value;

use super::old::mtime_ms;
use super::parse::{Fate, SettingCand, T_SETTINGS_JSON, T_THEME_JSON, T_USER, reason, text};
use super::time::{Fold, OffsetAt, convert};
use crate::civil::days_from_civil;
use crate::settings::SettingValue;

#[derive(Clone, Copy)]
enum Kind {
    Bool,
    Int,
    Real,
    Text,
    /// `LastRetentionPurgeDay`: a.NET day number to a Unix day (data-format 6.4).
    DotNetDay,
}

use Kind::*;

/// The 32 `settings.json` keys that land in `setting`: (2.x key, Pulse 3 key, kind).
const MAP: &[(&str, &str, Kind)] = &[
    ("LaunchAtStartup", "device.os.launch_at_login", Bool),
    ("CloseToTray", "ui.close_to_tray", Bool),
    ("CloseToTrayHintShown", "ui.close_to_tray_hint_shown", Bool),
    ("WindowsFocusIntegrationEnabled", "device.os.windows_focus_link", Bool),
    ("HearingDeviceTypeOverride", "hearing.device_type", Text),
    ("HearingAlertsEnabled", "hearing.alerts", Bool),
    ("HarmfulThreshold", "hearing.threshold_db", Real),
    ("Language", "ui.language", Text),
    ("UpdateMode", "update.mode", Text),
    ("LastNotifiedUpdateVersion", "device.update.last_notified", Text),
    ("AutoInstallVersion", "device.update.auto_install", Text),
    ("WebsiteTrackingEnabled", "track.websites", Bool),
    ("BreakReminder_Enabled", "rule.break.enabled", Bool),
    ("BreakReminder_Interval", "rule.break.interval_min", Int),
    ("BreakReminder_Sound", "rule.break.sound", Bool),
    ("Focus_EnforcementLevel", "rule.focus.level", Int),
    ("Focus_DefaultDuration", "rule.focus.default_min", Int),
    ("Focus_BlockEntertainment", "rule.focus.block_entertainment", Bool),
    ("Focus_AllowWorkApps", "rule.focus.allow_work", Bool),
    ("Focus_SoundOnComplete", "rule.focus.sound_on_complete", Bool),
    ("FirstRunCompleted", "ui.first_run_done", Bool),
    ("RetentionMonths", "retention.months", Int),
    ("LastRetentionPurgeDay", "device.retention.done_day", DotNetDay),
    ("WindDown_Enabled", "rule.winddown.enabled", Bool),
    ("WindDown_StartHour", "rule.winddown.start_hour", Int),
    ("WindDown_StartMinute", "rule.winddown.start_minute", Int),
    ("WindDown_EndHour", "rule.winddown.end_hour", Int),
    ("WindDown_EndMinute", "rule.winddown.end_minute", Int),
    ("WindDown_ShowNotification", "rule.winddown.show_notification", Bool),
    ("WindDown_ShowVisualCue", "rule.winddown.show_visual_cue", Bool),
    ("WindDown_VisualStyle", "rule.winddown.visual_style", Int),
    ("WindDown_VisualOpacity", "rule.winddown.visual_opacity", Real),
];

fn parse_object(path: &Path) -> Option<serde_json::Map<String, serde_json::Value>> {
    let text = fs::read_to_string(path).ok()?;
    match serde_json::from_str::<serde_json::Value>(&text).ok()? {
        serde_json::Value::Object(m) => Some(m),
        _ => None,
    }
}

/// Read `settings.json` as 2.x does: the file; when it is empty or damaged, `settings.json.bak`. No file: nothing.
pub(crate) fn read_settings_json(dir: &Path) -> Vec<SettingCand> {
    let main = dir.join("settings.json");
    let bak = dir.join("settings.json.bak");
    let (map, file) = match parse_object(&main).filter(|m| !m.is_empty()) {
        Some(m) => (m, main),
        None => match parse_object(&bak).filter(|m| !m.is_empty()) {
            Some(m) => (m, bak),
            None => return Vec::new(),
        },
    };
    let changed_ms = mtime_ms(&file).unwrap_or(0);
    let mut out = Vec::new();
    for (k, v) in &map {
        let json = serde_json::json!({ k.as_str(): v }).to_string();
        let mut c = SettingCand {
            src_table: T_SETTINGS_JSON,
            src_key: k.clone(),
            new_key: None,
            value: None,
            changed_ms,
            fate: Fate::Dropped,
            json,
        };
        if let Some((_, new_key, kind)) = MAP.iter().find(|(s, _, _)| s == k) {
            c.new_key = Some(new_key);
            match convert_value(*kind, v) {
                Ok(Some(val)) => {
                    c.value = Some(val);
                    c.fate = Fate::Carry;
                }
                Ok(None) => {} // an empty override: not carried
                Err(()) => c.fate = Fate::Quarantine(reason::OUT_OF_RANGE),
            }
        }
        out.push(c);
    }
    out
}

fn convert_value(kind: Kind, v: &serde_json::Value) -> Result<Option<SettingValue>, ()> {
    use serde_json::Value as J;
    match (kind, v) {
        (Bool, J::Bool(b)) => Ok(Some(SettingValue::Int(*b as i64))),
        (Int, J::Number(n)) => n.as_i64().map(|i| Some(SettingValue::Int(i))).ok_or(()),
        (DotNetDay, J::Number(n)) => n.as_i64().map(|i| Some(SettingValue::Int((i - 719_162).max(0)))).ok_or(()),
        (Real, J::Number(n)) => n.as_f64().map(|f| Some(SettingValue::Real(f))).ok_or(()),
        (Text, J::String(s)) => Ok(if s.is_empty() { None } else { Some(SettingValue::Text(s.clone())) }),
        _ => Err(()),
    }
}

/// `theme.json`: `{"Mode": "Dark"}`. A missing or unreadable file is not carried.
pub(crate) fn read_theme_json(dir: &Path) -> Option<SettingCand> {
    let path = dir.join("theme.json");
    let m = parse_object(&path)?;
    let v = m.get("Mode")?;
    let mut c = SettingCand {
        src_table: T_THEME_JSON,
        src_key: "Mode".to_string(),
        new_key: Some("ui.theme"),
        value: None,
        changed_ms: mtime_ms(&path).unwrap_or(0),
        fate: Fate::Quarantine(reason::OUT_OF_RANGE),
        json: serde_json::json!({ "Mode": v }).to_string(),
    };
    if let serde_json::Value::String(s) = v {
        if !s.is_empty() {
            c.value = Some(SettingValue::Text(s.clone()));
            c.fate = Fate::Carry;
        }
    }
    Some(c)
}

pub(crate) struct UserOut {
    pub cands: Vec<SettingCand>,
    pub dropped_invalid: i64,
}

/// The `UserSettings` table: four goal keys, read as the 2.x code reads them (data-format 6.4). A key that 2.x never
/// writes goes aside (reason 4).
pub(crate) fn user_settings(rows: &[Vec<Value>], db_mtime_ms: i64, offset_at: OffsetAt<'_>) -> UserOut {
    let mut cands = Vec::new();
    let mut dropped_invalid = 0;
    for raw in rows {
        let key = text(&raw[0]);
        let val = text(&raw[1]);
        let json = serde_json::json!({ "Key": key, "Value": val }).to_string();
        let mut c = SettingCand {
            src_table: T_USER,
            src_key: key.clone(),
            new_key: None,
            value: None,
            changed_ms: db_mtime_ms,
            fate: Fate::Quarantine(reason::BAD_TIME),
            json,
        };
        let mut invalid = |c: &mut SettingCand| {
            c.fate = Fate::Dropped;
            dropped_invalid += 1;
        };
        match key.as_str() {
            "ScreenTimeGoal" => {
                c.new_key = Some("goal.minutes");
                match val.trim().parse::<i32>() {
                    Ok(n) if n > 0 => {
                        c.value = Some(SettingValue::Int(n as i64));
                        c.fate = Fate::Carry;
                    }
                    _ => invalid(&mut c),
                }
            }
            "GoalNotificationsEnabled" => {
                c.new_key = Some("goal.notify");
                c.value = Some(SettingValue::Int(if val == "False" { 0 } else { 1 }));
                c.fate = Fate::Carry;
            }
            "GoalRemindEveryMinutes" => {
                c.new_key = Some("goal.remind_every_min");
                match val.trim().parse::<i32>() {
                    Ok(n) if n >= 0 => {
                        c.value = Some(SettingValue::Int(n as i64));
                        c.fate = Fate::Carry;
                    }
                    _ => invalid(&mut c),
                }
            }
            "GoalLastReminder" => {
                c.new_key = Some("device.goal.last_reminder_ms");
                match parse_round_trip(val.trim(), offset_at) {
                    Some(ms) => {
                        c.value = Some(SettingValue::Int(ms));
                        c.fate = Fate::Carry;
                    }
                    None => invalid(&mut c),
                }
            }
            _ => {}
        }
        cands.push(c);
    }
    UserOut { cands, dropped_invalid }
}

/// A round-trip date text of.NET (`DateTime.ToString("o")`): `2026-12-12T14:03:22.1234567+01:00`, with `Z`, or with
/// no offset. UTC ms; with no offset the text is a local time and data-format 7 applies.
pub(crate) fn parse_round_trip(s: &str, offset_at: OffsetAt<'_>) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> { s.get(a..z)?.parse::<i64>().ok() };
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 59 {
        return None;
    }
    let mut i = 19;
    let mut frac_ms = 0;
    if b.get(i) == Some(&b'.') {
        let start = i + 1;
        let mut end = start;
        while end < b.len() && b[end].is_ascii_digit() {
            end += 1;
        }
        let digits = &s[start..end];
        if digits.is_empty() {
            return None;
        }
        let first3: String = digits.chars().chain(std::iter::repeat('0')).take(3).collect();
        frac_ms = first3.parse::<i64>().ok()?;
        i = end;
    }
    let naive = (days_from_civil(y, mo as u32, d as u32) * 86_400 + h * 3600 + mi * 60 + se) * 1000 + frac_ms;
    let rest = &s[i..];
    let ms = if rest.is_empty() {
        convert(naive, &mut Fold::default(), offset_at).start_ms
    } else if rest == "Z" {
        naive
    } else {
        let sign = match rest.as_bytes()[0] {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let r = &rest[1..];
        let (oh, om) = (r.get(0..2)?.parse::<i64>().ok()?, r.get(3..5)?.parse::<i64>().ok()?);
        if r.len() != 5 || r.as_bytes()[2] != b':' {
            return None;
        }
        naive - sign * (oh * 60 + om) * 60_000
    };
    (ms > 0).then_some(ms)
}
