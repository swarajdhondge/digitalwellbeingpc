//! The rules and the settings in the data file (data-format 3.5): the keys of the `setting` table, the `app_limit`
//! table and the `app_category` table, read into the shapes of the door and written back from them.
//!
//! The rule engines of the core hold the live rules. This module is how they come out of the file at the start and go
//! back into it after a change call. The door's `focus.os_focus_integration` is the key `device.os.windows_focus_link`.

use pulse_core::rules::zone::ZoneRules;
use pulse_store::{LimitRow, Reader, SettingValue, StoreError, Tx};
use pulse_types::model::*;

type R<T> = Result<T, StoreError>;

fn int(r: &Reader, user: i64, key: &str, fallback: i64) -> R<i64> {
    Ok(r.setting_int(user, key)?.unwrap_or(fallback))
}

fn flag(r: &Reader, user: i64, key: &str, fallback: bool) -> R<bool> {
    Ok(r.setting_int(user, key)?.map_or(fallback, |v| v != 0))
}

fn real(r: &Reader, user: i64, key: &str, fallback: f64) -> R<f64> {
    Ok(r.setting_real(user, key)?.unwrap_or(fallback))
}

fn minute(h: i64, m: i64) -> u32 {
    (h * 60 + m).clamp(0, 1439) as u32
}

pub fn enforcement_of_level(level: i64) -> Enforcement {
    match level {
        1 => Enforcement::Block,
        2 => Enforcement::Hide,
        _ => Enforcement::Warn,
    }
}

pub fn level_of_enforcement(e: Enforcement) -> i64 {
    match e {
        Enforcement::Block => 1,
        Enforcement::Hide => 2,
        _ => 0,
    }
}

fn style_of(n: i64) -> VisualStyle {
    match n {
        1 => VisualStyle::Purple,
        2 => VisualStyle::Dim,
        _ => VisualStyle::Amber,
    }
}

fn style_number(s: VisualStyle) -> i64 {
    match s {
        VisualStyle::Purple => 1,
        VisualStyle::Dim => 2,
        _ => 0,
    }
}

fn device_override(text: Option<String>) -> DeviceKindOverride {
    match text.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("headphones") => DeviceKindOverride::Headphones,
        Some("earphones") => DeviceKindOverride::Earphones,
        Some("headsets") => DeviceKindOverride::Headsets,
        Some("speakers") => DeviceKindOverride::Speakers,
        _ => DeviceKindOverride::Auto,
    }
}

fn device_override_text(o: DeviceKindOverride) -> Option<&'static str> {
    match o {
        DeviceKindOverride::Headphones => Some("Headphones"),
        DeviceKindOverride::Earphones => Some("Earphones"),
        DeviceKindOverride::Headsets => Some("Headsets"),
        DeviceKindOverride::Speakers => Some("Speakers"),
        _ => None,
    }
}

/// The category of the store (0 Uncategorized, 1 Work, 2 Entertainment).
pub fn category_of(n: i64) -> Category {
    match n {
        1 => Category::Work,
        2 => Category::Entertainment,
        _ => Category::Uncategorized,
    }
}

pub fn category_number(c: Category) -> i64 {
    match c {
        Category::Work => 1,
        Category::Entertainment => 2,
        _ => 0,
    }
}

pub struct Loaded {
    pub rules: Rules,
    /// `device.goal.last_reminder_ms`.
    pub last_goal_reminder_ms: Option<i64>,
    pub categories: Vec<(AppKey, Category)>,
    /// `device.limits.more_time`: the limits that took "more time" today (`Limits::restore_more_time`).
    pub more_time: String,
}

/// Everything the engines need at the start of the service.
pub fn load(r: &Reader, user: i64, zone: &dyn ZoneRules) -> R<Loaded> {
    let goal = GoalRule {
        minutes: r.setting_int(user, "goal.minutes")?.filter(|m| *m > 0).map(|m| m as u32),
        notify: flag(r, user, "goal.notify", true)?,
        remind_every_minutes: int(r, user, "goal.remind_every_min", 0)?.max(0) as u32,
    };
    let apps = r.apps()?;
    let mut limits = Vec::new();
    for l in r.limits(user)? {
        let Some(app) = apps.iter().find(|a| a.id == l.app_id) else { continue };
        let Ok(key) = AppKey::new(&app.key) else { continue };
        limits.push(LimitRule {
            app: key,
            name: app.name.clone(),
            enabled: l.enabled,
            daily_minutes: l.daily_min.max(0) as u32,
            schedule: l.sched_on.then(|| TimeWindow {
                start_minute: minute(l.sched_sh, l.sched_sm),
                end_minute: minute(l.sched_eh, l.sched_em),
            }),
            enforcement: enforcement_of_level(l.level),
            remind_every_minutes: l.remind_min.map(|m| m.max(0) as u32),
            used_seconds_today: 0,
            updated: Stamp { utc_ms: l.changed_ms, offset_min: zone.offset_min(l.changed_ms) },
        });
    }
    let rules = Rules {
        goal,
        limits,
        break_reminder: BreakRule {
            enabled: flag(r, user, "rule.break.enabled", false)?,
            interval_minutes: int(r, user, "rule.break.interval_min", 20)?.max(1) as u32,
            sound: flag(r, user, "rule.break.sound", true)?,
        },
        winddown: WindDownRule {
            enabled: flag(r, user, "rule.winddown.enabled", false)?,
            start_minute: minute(int(r, user, "rule.winddown.start_hour", 21)?, int(r, user, "rule.winddown.start_minute", 0)?),
            end_minute: minute(int(r, user, "rule.winddown.end_hour", 7)?, int(r, user, "rule.winddown.end_minute", 0)?),
            show_notification: flag(r, user, "rule.winddown.show_notification", true)?,
            show_visual_cue: flag(r, user, "rule.winddown.show_visual_cue", true)?,
            visual_style: style_of(int(r, user, "rule.winddown.visual_style", 0)?),
            visual_opacity: real(r, user, "rule.winddown.visual_opacity", 0.3)?,
            lock: flag(r, user, "rule.winddown.lock", true)?,
        },
        focus: FocusSettings {
            enforcement: enforcement_of_level(int(r, user, "rule.focus.level", 0)?),
            default_minutes: int(r, user, "rule.focus.default_min", 25)?.max(1) as u32,
            block_entertainment: flag(r, user, "rule.focus.block_entertainment", true)?,
            allow_work_apps: flag(r, user, "rule.focus.allow_work", true)?,
            sound_on_complete: flag(r, user, "rule.focus.sound_on_complete", true)?,
            os_focus_integration: flag(r, user, "device.os.windows_focus_link", true)?,
        },
        hearing: HearingSettings {
            alerts_enabled: flag(r, user, "hearing.alerts", true)?,
            threshold_db: real(r, user, "hearing.threshold_db", 75.0)?,
            device_kind_override: device_override(r.setting_text(user, "hearing.device_type")?),
            threshold_min_db: HEARING_THRESHOLD_MIN_DB,
            threshold_max_db: HEARING_THRESHOLD_MAX_DB,
        },
    };
    let mut categories = Vec::new();
    for c in r.categories(user)? {
        if let Some(app) = apps.iter().find(|a| a.id == c.app_id) {
            if let Ok(key) = AppKey::new(&app.key) {
                categories.push((key, category_of(c.category)));
            }
        }
    }
    Ok(Loaded {
        rules,
        last_goal_reminder_ms: r.setting_int(user, "device.goal.last_reminder_ms")?,
        categories,
        more_time: r.setting_text(user, "device.limits.more_time")?.unwrap_or_default(),
    })
}

/// `settings.get`.
pub fn load_settings(r: &Reader, user: i64, zone: &dyn ZoneRules) -> R<Settings> {
    let theme = match r.setting_text(user, "ui.theme")?.unwrap_or_default().to_ascii_lowercase().as_str() {
        "light" => Theme::Light,
        "auto" => Theme::Auto,
        _ => Theme::Dark,
    };
    let update_mode = match r.setting_text(user, "update.mode")?.unwrap_or_default().as_str() {
        "Automatic" => UpdateMode::Automatic,
        "Manual" => UpdateMode::Manual,
        _ => UpdateMode::DownloadAndAsk,
    };
    Ok(Settings {
        theme,
        launch_at_startup: flag(r, user, "device.os.launch_at_login", false)?,
        close_to_tray: flag(r, user, "ui.close_to_tray", true)?,
        close_to_tray_hint_shown: flag(r, user, "ui.close_to_tray_hint_shown", false)?,
        language: r.setting_text(user, "ui.language")?.unwrap_or_default(),
        update_mode,
        website_tracking: flag(r, user, "track.websites", false)?,
        retention_months: int(r, user, "retention.months", 12)?.max(0) as u32,
        first_run_completed: flag(r, user, "ui.first_run_done", false)?,
        window_state: r.setting_text(user, "device.ui.window_state")?.unwrap_or_default(),
        import_notice_closed: flag(r, user, "device.ui.import_notice_closed", false)?,
        last_backup: r.setting_int(user, "device.backup.last_made_ms")?.filter(|ms| *ms > 0).map(|ms| stamp_at(ms, zone)),
        last_safety_copy: r.last_safety_copy_ms()?.map(|ms| stamp_at(ms, zone)),
        ai_last_used: r.setting_int(user, "device.ai.last_used_ms")?.filter(|ms| *ms > 0).map(|ms| stamp_at(ms, zone)),
    })
}

/// A UTC moment as a stamp with the offset of the zone at that moment.
fn stamp_at(ms: i64, zone: &dyn ZoneRules) -> Stamp {
    Stamp { utc_ms: ms, offset_min: zone.offset_min(ms) }
}

/// Write one number, only when it differs from the old one: a setting keeps the time of its last change (P3), and a
/// call that sets one field must not touch the others.
fn put_int<T: PartialEq + Copy>(t: &mut Tx<'_>, user: i64, key: &str, old: T, new: T, as_int: impl Fn(T) -> i64, now: i64) -> R<()> {
    if old == new {
        return Ok(());
    }
    t.set_setting(user, key, Some(SettingValue::Int(as_int(new))), now)
}

fn put_flag(t: &mut Tx<'_>, user: i64, key: &str, old: bool, new: bool, now: i64) -> R<()> {
    put_int(t, user, key, old, new, i64::from, now)
}

fn put_u32(t: &mut Tx<'_>, user: i64, key: &str, old: u32, new: u32, now: i64) -> R<()> {
    put_int(t, user, key, old, new, i64::from, now)
}

fn put_real(t: &mut Tx<'_>, user: i64, key: &str, old: f64, new: f64, now: i64) -> R<()> {
    if old == new {
        return Ok(());
    }
    t.set_setting(user, key, Some(SettingValue::Real(new)), now)
}

fn put_text(t: &mut Tx<'_>, user: i64, key: &str, old: &str, new: &str, now: i64) -> R<()> {
    if old == new {
        return Ok(());
    }
    t.set_setting(user, key, Some(SettingValue::Text(new.to_string())), now)
}

pub fn save_goal(t: &mut Tx<'_>, user: i64, old: &GoalRule, new: &GoalRule, now: i64) -> R<()> {
    if old.minutes != new.minutes {
        match new.minutes {
            Some(m) => t.set_setting(user, "goal.minutes", Some(SettingValue::Int(i64::from(m))), now)?,
            None => t.set_setting(user, "goal.minutes", None, now)?,
        }
    }
    put_flag(t, user, "goal.notify", old.notify, new.notify, now)?;
    put_u32(t, user, "goal.remind_every_min", old.remind_every_minutes, new.remind_every_minutes, now)
}

pub fn save_break(t: &mut Tx<'_>, user: i64, old: &BreakRule, new: &BreakRule, now: i64) -> R<()> {
    put_flag(t, user, "rule.break.enabled", old.enabled, new.enabled, now)?;
    put_u32(t, user, "rule.break.interval_min", old.interval_minutes, new.interval_minutes, now)?;
    put_flag(t, user, "rule.break.sound", old.sound, new.sound, now)
}

pub fn save_winddown(t: &mut Tx<'_>, user: i64, old: &WindDownRule, new: &WindDownRule, now: i64) -> R<()> {
    put_flag(t, user, "rule.winddown.enabled", old.enabled, new.enabled, now)?;
    put_u32(t, user, "rule.winddown.start_hour", old.start_minute / 60, new.start_minute / 60, now)?;
    put_u32(t, user, "rule.winddown.start_minute", old.start_minute % 60, new.start_minute % 60, now)?;
    put_u32(t, user, "rule.winddown.end_hour", old.end_minute / 60, new.end_minute / 60, now)?;
    put_u32(t, user, "rule.winddown.end_minute", old.end_minute % 60, new.end_minute % 60, now)?;
    put_flag(t, user, "rule.winddown.show_notification", old.show_notification, new.show_notification, now)?;
    put_flag(t, user, "rule.winddown.show_visual_cue", old.show_visual_cue, new.show_visual_cue, now)?;
    put_int(t, user, "rule.winddown.visual_style", old.visual_style, new.visual_style, style_number, now)?;
    put_real(t, user, "rule.winddown.visual_opacity", old.visual_opacity, new.visual_opacity, now)?;
    put_flag(t, user, "rule.winddown.lock", old.lock, new.lock, now)
}

pub fn save_hearing(t: &mut Tx<'_>, user: i64, old: &HearingSettings, new: &HearingSettings, now: i64) -> R<()> {
    put_flag(t, user, "hearing.alerts", old.alerts_enabled, new.alerts_enabled, now)?;
    put_real(t, user, "hearing.threshold_db", old.threshold_db, new.threshold_db, now)?;
    if old.device_kind_override != new.device_kind_override {
        let text = device_override_text(new.device_kind_override).map(|s| SettingValue::Text(s.to_string()));
        t.set_setting(user, "hearing.device_type", text, now)?;
    }
    Ok(())
}

pub fn save_focus(t: &mut Tx<'_>, user: i64, old: &FocusSettings, new: &FocusSettings, now: i64) -> R<()> {
    put_int(t, user, "rule.focus.level", old.enforcement, new.enforcement, level_of_enforcement, now)?;
    put_u32(t, user, "rule.focus.default_min", old.default_minutes, new.default_minutes, now)?;
    put_flag(t, user, "rule.focus.block_entertainment", old.block_entertainment, new.block_entertainment, now)?;
    put_flag(t, user, "rule.focus.allow_work", old.allow_work_apps, new.allow_work_apps, now)?;
    put_flag(t, user, "rule.focus.sound_on_complete", old.sound_on_complete, new.sound_on_complete, now)?;
    put_flag(t, user, "device.os.windows_focus_link", old.os_focus_integration, new.os_focus_integration, now)
}

pub fn save_limit(t: &mut Tx<'_>, user: i64, l: &LimitRule, now: i64) -> R<()> {
    let app_id = t.app_id(l.app.as_str(), &l.name, "")?;
    let (sched_on, sh, sm, eh, em) = match &l.schedule {
        Some(w) => (true, i64::from(w.start_minute / 60), i64::from(w.start_minute % 60), i64::from(w.end_minute / 60), i64::from(w.end_minute % 60)),
        None => (false, 9, 0, 17, 0),
    };
    let row = LimitRow {
        user,
        app_id,
        enabled: l.enabled,
        daily_min: i64::from(l.daily_minutes),
        sched_on,
        sched_sh: sh,
        sched_sm: sm,
        sched_eh: eh,
        sched_em: em,
        level: level_of_enforcement(l.enforcement),
        remind_min: l.remind_every_minutes.map(i64::from),
        changed_ms: 0,
        changed_dev: 0,
    };
    t.set_limit(&row, now)
}

pub fn save_settings(t: &mut Tx<'_>, user: i64, old: &Settings, new: &Settings, now: i64) -> R<()> {
    let theme = |x: Theme| match x {
        Theme::Light => "Light",
        Theme::Auto => "Auto",
        _ => "Dark",
    };
    put_text(t, user, "ui.theme", theme(old.theme), theme(new.theme), now)?;
    put_text(t, user, "ui.language", &old.language, &new.language, now)?;
    put_flag(t, user, "ui.close_to_tray", old.close_to_tray, new.close_to_tray, now)?;
    put_flag(t, user, "ui.close_to_tray_hint_shown", old.close_to_tray_hint_shown, new.close_to_tray_hint_shown, now)?;
    put_flag(t, user, "ui.first_run_done", old.first_run_completed, new.first_run_completed, now)?;
    put_text(t, user, "device.ui.window_state", &old.window_state, &new.window_state, now)?;
    put_flag(t, user, "device.ui.import_notice_closed", old.import_notice_closed, new.import_notice_closed, now)?;
    put_flag(t, user, "device.os.launch_at_login", old.launch_at_startup, new.launch_at_startup, now)?;
    put_flag(t, user, "track.websites", old.website_tracking, new.website_tracking, now)?;
    put_u32(t, user, "retention.months", old.retention_months, new.retention_months, now)?;
    let mode = |x: UpdateMode| match x {
        UpdateMode::Automatic => "Automatic",
        UpdateMode::Manual => "Manual",
        _ => "DownloadAndAsk",
    };
    put_text(t, user, "update.mode", mode(old.update_mode), mode(new.update_mode), now)
}
