//! The change calls (door E.3): check the parameters, change the rule or the data, write it to the store, answer with the
//! new value, and tell the subscribers (`rules.changed`, `settings.changed`) after the answer.
//!
//! A change is first read into a `Change` (the checks of the door). The confirm flow keeps a checked `Change`, builds its
//! summary, and runs it later (door E.4). A direct call runs it at once.

use super::calls::{check_range, parse, to_value};
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_core::reports::names::display_name;
use pulse_core::rules::alerts::HelperAlert;
use pulse_core::rules::engine::HelperCmd;
use pulse_core::rules::{AlertDraft, AlertOp, RulesError};
use pulse_core::time::local_day;
use pulse_types::change::*;
use pulse_types::controls::{ControlsSetParams, LimitMoreTimeParams};
use pulse_types::helper::DoClearAlert;
use pulse_types::insights::{InsightControl, InsightsDismissParams, InsightsRestoreParams, InsightsUndoParams};
use serde_json::json;

pub(crate) enum Change {
    GoalSet(GoalSetParams),
    LimitPut(LimitPutParams),
    LimitDelete(LimitDeleteParams),
    BreakSet(BreakSetParams),
    BreakSnooze,
    BreakDismiss,
    WinddownSet(WindDownSetParams),
    FocusStart(FocusStartParams),
    FocusSet(FocusSetParams),
    FocusStop,
    FocusAllowApp(FocusAllowAppParams),
    FocusBackToWork(FocusBackToWorkParams),
    CategorySet(CategorySetParams),
    HearingSet(HearingSetParams),
    SettingsSet(SettingsSetParams),
    DataDeleteRange(DataDeleteRangeParams),
    DataDeleteAll(DataDeleteParams),
    DataForgetToday(DataDeleteParams),
    DataExport(DataExportParams),
    LogsExport(DataExportParams),
    DataExportForPulse2(DataExportForPulse2Params),
    DataDeletePulse2(DataDeletePulse2Params),
    ImportStart,
    ImportLight(ImportLightParams),
    BackupCreate(BackupCreateParams),
    BackupRestore(BackupRestoreParams),
    InsightsDismiss(InsightsDismissParams),
    InsightsUndo(InsightsUndoParams),
    InsightsRestore(InsightsRestoreParams),
    UpdateCheck,
    UpdateInstall,
    ControlsSet(ControlsSetParams),
    LimitMoreTime(LimitMoreTimeParams),
    DashboardsAdd(pulse_types::dashboards::DashboardsAddParams),
    DashboardsPropose(pulse_types::dashboards::DashboardsProposeParams),
    DashboardsActivate(pulse_types::dashboards::DashboardsActivateParams),
    DashboardsRemove(pulse_types::dashboards::DashboardsRemoveParams),
}

/// The longest `window_state` text: it holds five numbers, so 200 bytes is far more than needed.
const MAX_WINDOW_STATE_BYTES: usize = 200;

/// Limits are on apps only: a key of a category (`category:`) or a site (`site:`) is refused.
fn check_limit_key(app: &AppKey) -> Result<(), DoorError> {
    match pulse_core::rules::limits::refused_key_reason(app.as_str()) {
        Some(reason) => Err(DoorError::bad_params(reason)),
        None => Ok(()),
    }
}

fn out_of_range() -> DoorError {
    DoorError::bad_params("out_of_range")
}

fn rules_error(e: RulesError) -> DoorError {
    DoorError::bad_params(e.reason())
}

fn one_of(v: u32, list: &[u32]) -> Result<(), DoorError> {
    if list.contains(&v) { Ok(()) } else { Err(out_of_range()) }
}

fn known<T: PartialEq + Copy>(v: Option<T>, unknown: T) -> Result<(), DoorError> {
    if v == Some(unknown) { Err(DoorError::bad_params("unknown_word")) } else { Ok(()) }
}

/// Read and check the parameters of a change call. Nothing changes here.
pub(crate) fn parse_change(method: &str, params: Value) -> Result<Change, DoorError> {
    Ok(match method {
        "goal.set" => {
            let p: GoalSetParams = parse(params)?;
            if let Some(e) = p.remind_every_minutes {
                one_of(e, &[0, 5, 15, 30, 60])?;
            }
            Change::GoalSet(p)
        }
        "limit.put" => {
            let p: LimitPutParams = parse(params)?;
            if p.daily_minutes > 1440 {
                return Err(out_of_range());
            }
            if let Some(e) = p.remind_every_minutes {
                one_of(e, &[0, 5, 15, 30, 60])?;
            }
            if let Some(w) = &p.schedule {
                if w.start_minute > 1439 || w.end_minute > 1439 {
                    return Err(out_of_range());
                }
            }
            known(p.enforcement, Enforcement::Unknown)?;
            check_limit_key(&p.app)?;
            Change::LimitPut(p)
        }
        "limit.delete" => Change::LimitDelete(parse(params)?),
        "limit.more_time" => {
            let p: LimitMoreTimeParams = parse(params)?;
            check_limit_key(&p.app)?;
            Change::LimitMoreTime(p)
        }
        "controls.set" => Change::ControlsSet(super::controls::parse_controls_set(params)?),
        "break.set" => {
            let p: BreakSetParams = parse(params)?;
            if let Some(i) = p.interval_minutes {
                one_of(i, &[15, 20, 30, 45, 60])?;
            }
            Change::BreakSet(p)
        }
        "break.snooze" => Change::BreakSnooze,
        "break.dismiss" => Change::BreakDismiss,
        "winddown.set" => {
            let p: WindDownSetParams = parse(params)?;
            for v in [p.start_minute, p.end_minute].into_iter().flatten() {
                if v > 1439 || v % 30 != 0 {
                    return Err(out_of_range());
                }
            }
            if p.visual_opacity.is_some_and(|o| !(0.0..=1.0).contains(&o)) {
                return Err(out_of_range());
            }
            known(p.visual_style, VisualStyle::Unknown)?;
            Change::WinddownSet(p)
        }
        "focus.start" => {
            let p: FocusStartParams = parse(params)?;
            if p.minutes.is_some_and(|m| !(1..=240).contains(&m)) {
                return Err(out_of_range());
            }
            known(p.enforcement, Enforcement::Unknown)?;
            Change::FocusStart(p)
        }
        "focus.set" => {
            let p: FocusSetParams = parse(params)?;
            if let Some(m) = p.default_minutes {
                if !(1..=240).contains(&m) {
                    return Err(out_of_range());
                }
            }
            known(p.enforcement, Enforcement::Unknown)?;
            Change::FocusSet(p)
        }
        "focus.stop" => Change::FocusStop,
        "focus.allow_app" => Change::FocusAllowApp(parse(params)?),
        "focus.back_to_work" => Change::FocusBackToWork(parse(params)?),
        "category.set" => {
            let p: CategorySetParams = parse(params)?;
            if p.category == Category::Unknown {
                return Err(DoorError::bad_params("unknown_word"));
            }
            Change::CategorySet(p)
        }
        "hearing.set" => {
            let p: HearingSetParams = parse(params)?;
            // The slider of the screen and the code agree on the range (`rules.get` gives it as `threshold_min_db` and
            // `threshold_max_db`).
            if p.threshold_db.is_some_and(|t| !t.is_finite() || !(HEARING_THRESHOLD_MIN_DB..=HEARING_THRESHOLD_MAX_DB).contains(&t)) {
                return Err(DoorError::bad_params("threshold_out_of_range"));
            }
            known(p.device_kind_override, DeviceKindOverride::Unknown)?;
            Change::HearingSet(p)
        }
        "settings.set" => {
            let p: SettingsSetParams = parse(params)?;
            if let Some(r) = p.retention_months {
                one_of(r, &[0, 3, 6, 12, 24])?;
            }
            if p.window_state.as_ref().is_some_and(|w| w.len() > MAX_WINDOW_STATE_BYTES) {
                return Err(out_of_range());
            }
            known(p.theme, Theme::Unknown)?;
            known(p.update_mode, UpdateMode::Unknown)?;
            Change::SettingsSet(p)
        }
        "data.delete_range" => {
            let p: DataDeleteRangeParams = parse(params)?;
            check_range(&p.from, &p.to)?;
            Change::DataDeleteRange(p)
        }
        "data.delete_all" => Change::DataDeleteAll(parse(params)?),
        "data.forget_today" => Change::DataForgetToday(parse(params)?),
        "data.export" => Change::DataExport(parse(params)?),
        "logs.export" => Change::LogsExport(parse(params)?),
        "data.export_for_pulse_2" => Change::DataExportForPulse2(parse(params)?),
        "data.delete_pulse_2" => Change::DataDeletePulse2(parse(params)?),
        "import.start" => Change::ImportStart,
        "import.light" => Change::ImportLight(parse(params)?),
        "backup.create" => Change::BackupCreate(parse(params)?),
        "backup.restore" => Change::BackupRestore(parse(params)?),
        "dashboards.add" => Change::DashboardsAdd(parse(params)?),
        "dashboards.propose" => {
            let p: pulse_types::dashboards::DashboardsProposeParams = parse(params)?;
            super::dashboards::check_propose(&p)?;
            Change::DashboardsPropose(p)
        }
        "dashboards.activate" => Change::DashboardsActivate(parse(params)?),
        "dashboards.remove" => Change::DashboardsRemove(parse(params)?),
        "update.check" => Change::UpdateCheck,
        "update.install" => Change::UpdateInstall,
        "insights.dismiss" => {
            let p: InsightsDismissParams = parse(params)?;
            if pulse_core::insights::def(&p.id).is_none() {
                return Err(DoorError::bad_params("unknown_insight"));
            }
            Change::InsightsDismiss(p)
        }
        "insights.undo" => {
            let p: InsightsUndoParams = parse(params)?;
            if pulse_core::insights::def(&p.id).is_none() {
                return Err(DoorError::bad_params("unknown_insight"));
            }
            Change::InsightsUndo(p)
        }
        "insights.restore" => {
            let p: InsightsRestoreParams = parse(params)?;
            if pulse_core::insights::def(&p.id).is_none() {
                return Err(DoorError::bad_params("unknown_insight"));
            }
            Change::InsightsRestore(p)
        }
        _ => return Err(DoorError::new(pulse_types::error::ErrorCode::UnknownMethod)),
    })
}

/// What a person reads before they confirm (door E.4: the service builds the summary from the checked parameters and
/// from what it knows itself; text that an AI wrote never decides a word of it, except a folder, which is the target and
/// is shown in quotes). `app_name` gives the name that the service has stored for an app key.
pub(crate) fn summary_of(c: &Change, app_name: &dyn Fn(&str) -> Option<String>) -> String {
    let app = |key: &str| {
        let name = app_name(key).unwrap_or_else(|| display_name(key));
        if name.eq_ignore_ascii_case(key) || name.eq_ignore_ascii_case(key.trim_end_matches(".exe")) { name } else { format!("{name} ({key})") }
    };
    match c {
        Change::GoalSet(p) if p.minutes == 0 => "Remove the daily screen time goal.".to_string(),
        Change::GoalSet(p) => format!("Set the daily screen time goal to {} minutes.", p.minutes.min(1440)),
        Change::LimitPut(p) => {
            let name = app(p.app.as_str());
            let what = match p.enforcement.unwrap_or(Enforcement::Warn) {
                Enforcement::Block => "minimize the app",
                Enforcement::Hide => "hide the app",
                _ => "warn",
            };
            if p.daily_minutes == 0 {
                format!("Set a time window for {name}, and {what} inside it.")
            } else {
                format!("Set a limit of {} minutes a day for {name}, and {what} when it is reached.", p.daily_minutes)
            }
        }
        Change::LimitDelete(p) => format!("Remove the limit for {}.", app(p.app.as_str())),
        Change::BreakSet(p) => {
            let mut v = Vec::new();
            if let Some(e) = p.enabled {
                v.push(format!("turn the reminder {}", on_off(e)));
            }
            if let Some(i) = p.interval_minutes {
                v.push(format!("remind every {i} minutes"));
            }
            if let Some(s) = p.sound {
                v.push(format!("sound {}", on_off(s)));
            }
            list_sentence("Break reminder", v)
        }
        Change::BreakSnooze => "Snooze the break reminder for 5 minutes.".to_string(),
        Change::BreakDismiss => "Dismiss the break reminder.".to_string(),
        Change::WinddownSet(p) => {
            let mut v = Vec::new();
            if let Some(e) = p.enabled {
                v.push(format!("turn the wind-down {}", on_off(e)));
            }
            if p.start_minute.is_some() || p.end_minute.is_some() {
                let t = |m: Option<u32>| m.map_or("unchanged".to_string(), |m| format!("{:02}:{:02}", (m / 60) % 24, m % 60));
                v.push(format!("window from {} to {}", t(p.start_minute), t(p.end_minute)));
            }
            if let Some(n) = p.show_notification {
                v.push(format!("notification {}", on_off(n)));
            }
            if let Some(o) = p.visual_opacity {
                v.push(format!("border opacity {o}"));
            }
            if p.visual_style.is_some() || p.show_visual_cue.is_some() {
                v.push("change the visual cue".to_string());
            }
            if let Some(l) = p.lock {
                v.push(format!("screen lock at bedtime {}", on_off(l)));
            }
            list_sentence("Wind-down", v)
        }
        Change::FocusStart(p) => {
            let how = match p.enforcement {
                Some(Enforcement::Block) => ", and minimize apps that are not allowed",
                Some(Enforcement::Hide) => ", and hide apps that are not allowed",
                _ => "",
            };
            match p.minutes {
                Some(m) => format!("Start a focus session of {m} minutes{how}."),
                None => format!("Start a focus session{how}."),
            }
        }
        Change::FocusSet(p) => {
            let mut v = Vec::new();
            if let Some(m) = p.default_minutes {
                v.push(format!("default length {m} minutes"));
            }
            if p.enforcement.is_some() {
                v.push("change how distracting apps are handled".to_string());
            }
            if let Some(b) = p.block_entertainment {
                v.push(format!("entertainment apps are distracting {}", on_off(b)));
            }
            if let Some(b) = p.allow_work_apps {
                v.push(format!("always allow work apps {}", on_off(b)));
            }
            if let Some(b) = p.sound_on_complete {
                v.push(format!("sound at the end {}", on_off(b)));
            }
            if let Some(b) = p.os_focus_integration {
                v.push(format!("start from the system's focus mode {}", on_off(b)));
            }
            list_sentence("Focus", v)
        }
        Change::FocusStop => "End the focus session.".to_string(),
        Change::FocusAllowApp(p) => format!("Allow {} for the rest of the focus session.", app(p.app.as_str())),
        Change::FocusBackToWork(_) => "Go back to work.".to_string(),
        Change::CategorySet(p) => format!("Set the category of {} to {}.", app(p.app.as_str()), p.category.wire_name()),
        Change::HearingSet(p) => {
            let mut v = Vec::new();
            if let Some(a) = p.alerts_enabled {
                v.push(format!("hearing alerts {}", on_off(a)));
            }
            if let Some(t) = p.threshold_db {
                v.push(format!("alert above {t} dB"));
            }
            if p.device_kind_override.is_some() {
                v.push("change the device kind".to_string());
            }
            list_sentence("Hearing alerts", v)
        }
        Change::SettingsSet(p) => {
            let mut v = Vec::new();
            if let Some(r) = p.retention_months {
                v.push(if r == 0 {
                    "keep history for ever".to_string()
                } else {
                    let s = if r == 1 { "" } else { "s" };
                    format!("keep history for {r} month{s}. Data older than {r} month{s} will be deleted")
                });
            }
            if let Some(t) = p.theme {
                v.push(format!("theme {}", t.wire_name()));
            }
            if let Some(l) = p.launch_at_startup {
                v.push(format!("start at login {}", on_off(l)));
            }
            if let Some(l) = p.close_to_tray {
                v.push(format!("close to tray {}", on_off(l)));
            }
            if let Some(m) = p.update_mode {
                v.push(format!("update mode {}", m.wire_name()));
            }
            if let Some(w) = p.website_tracking {
                v.push(format!("website tracking {}", on_off(w)));
            }
            if p.language.is_some() {
                v.push("change the language".to_string());
            }
            if p.window_state.is_some() {
                v.push("change the window place".to_string());
            }
            if p.close_to_tray_hint_shown.is_some() || p.first_run_completed.is_some() || p.import_notice_closed.is_some() {
                v.push("change a setup flag".to_string());
            }
            list_sentence("Settings", v)
        }
        Change::DataDeleteRange(p) => format!("Delete the data from {} to {}.", p.from.as_str(), p.to.as_str()),
        Change::DataDeleteAll(_) => "Delete all usage data.".to_string(),
        Change::DataForgetToday(_) => "Delete today's usage data.".to_string(),
        Change::DataExport(p) => format!("Write an export of the usage data to the folder {}.", quoted(&p.folder)),
        Change::LogsExport(p) => format!("Write the log files to the folder {}.", quoted(&p.folder)),
        Change::DataExportForPulse2(p) => match &p.to {
            Some(t) => format!("Write the days that Pulse 3 tracked into the old Pulse 2 data file in the folder {}.", quoted(t)),
            None => "Write the days that Pulse 3 tracked into the old Pulse 2 data file.".to_string(),
        },
        Change::DataDeletePulse2(_) => "Delete the old Pulse 2 data folders.".to_string(),
        Change::ImportStart => "Import the old Pulse 2 data.".to_string(),
        Change::ImportLight(_) => "Move the data of the light version into the file of the full version.".to_string(),
        Change::BackupCreate(p) => format!("Write a backup of all usage data to the folder {}.", quoted(&p.folder)),
        Change::BackupRestore(p) => format!(
            "Replace all usage data with the backup {}. The data from before is kept as a safety copy.",
            quoted(&p.path)
        ),
        Change::InsightsDismiss(_) => "Hide an insight for 7 days.".to_string(),
        Change::InsightsUndo(_) => "Take back the change that an insight made.".to_string(),
        Change::InsightsRestore(_) => "Show a hidden insight again.".to_string(),
        Change::DashboardsAdd(_) => "Add a dashboard file.".to_string(),
        Change::DashboardsPropose(p) => format!("Add the dashboard {} to Pulse.", quoted(&p.name)),
        Change::DashboardsActivate(_) => "Show a dashboard in the place of the main screen.".to_string(),
        Change::DashboardsRemove(_) => "Delete a dashboard.".to_string(),
        Change::UpdateCheck => "Look for a newer version of Pulse.".to_string(),
        Change::UpdateInstall => "Install the newer version of Pulse. Pulse restarts.".to_string(),
        Change::LimitMoreTime(p) => format!("Set the limit of {} aside for 5 minutes.", app(p.app.as_str())),
        Change::ControlsSet(p) => {
            let what = match p.control {
                InsightControl::TimeLimit => "time limit",
                InsightControl::Block => "block",
                InsightControl::Bedtime => "bedtime",
                InsightControl::FocusSession => "focus session",
                InsightControl::Break => "break",
                _ => "control",
            };
            let mut v = Vec::new();
            if let Some(t) = &p.target {
                v.push(format!("for {}", app(t.as_str())));
            }
            if let Some(e) = p.enabled {
                v.push(format!("turn it {}", on_off(e)));
            }
            if let Some(n) = p.number {
                v.push(format!("number {n}"));
            }
            list_sentence(&format!("Control: {what}"), v)
        }
    }
}

fn on_off(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

/// "Settings: a, b." (or "Change the <what>." when no field is set).
fn list_sentence(what: &str, v: Vec<String>) -> String {
    if v.is_empty() {
        format!("Change the {} (no value is set).", what.to_lowercase())
    } else {
        format!("{what}: {}.", v.join(", "))
    }
}

/// A path from the request, made safe to show: no control characters, at most 200 characters, in quotes.
fn quoted(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect();
    format!("\"{t}\"")
}

impl Brain {
    /// A change call from a client that may change things. The checks come first; the change is made, written, and the
    /// event follows the answer.
    pub(crate) fn run_change(&mut self, by: CallerKind, method: &str, params: Value) -> CallResult {
        let change = parse_change(method, params)?;
        self.execute(by, change)
    }

    /// Run a checked change.
    pub(crate) fn execute(&mut self, by: CallerKind, change: Change) -> CallResult {
        let m = self.now();
        match change {
            Change::GoalSet(p) => {
                let old = self.rules_at(m);
                let (rule, out) = self.with_engines(m, |e, c| e.goal_set(c, &p));
                self.after_rules(&old, out, m, by, None)?;
                to_value(&rule)
            }
            Change::LimitPut(mut p) => {
                let old = self.rules_at(m);
                // The name of a rule is the service's own name for the app, never the `name` of the request: a name that
                // an AI wrote would show in alerts and in `rules.get`.
                p.name = None;
                let default_name = match self.store.app_by_key(p.app.as_str()) {
                    Ok(Some(a)) => a.name,
                    _ => display_name(p.app.as_str()),
                };
                let (rule, out) = self
                    .with_engines(m, |e, c| e.limit_put(c, &p, &default_name))
                    .map_err(rules_error)?;
                self.after_rules(&old, out, m, by, Some(Limit::Put(rule.clone())))?;
                to_value(&rule)
            }
            Change::LimitDelete(p) => {
                let old = self.rules_at(m);
                let (had, out) = self.with_engines(m, |e, c| e.limit_delete(c, &p.app));
                self.after_rules(&old, out, m, by, Some(Limit::Delete(p.app.clone())))?;
                to_value(&LimitDeleteResult { deleted: had })
            }
            Change::BreakSet(p) => {
                let old = self.rules_at(m);
                let (rule, out) = self.with_engines(m, |e, c| e.break_set(c, &p));
                self.after_rules(&old, out, m, by, None)?;
                to_value(&rule)
            }
            Change::BreakSnooze => {
                let (r, out) = self.with_engines(m, |e, c| e.break_snooze(c)).map_err(rules_error)?;
                self.apply_engine_out(out, m);
                to_value(&r)
            }
            Change::BreakDismiss => {
                let out = self.with_engines(m, |e, c| e.break_dismiss(c)).map_err(rules_error)?;
                self.apply_engine_out(out, m);
                Ok(json!({}))
            }
            Change::WinddownSet(p) => {
                let old = self.rules_at(m);
                let (rule, out) = self.with_engines(m, |e, c| e.winddown_set(c, &p));
                self.after_rules(&old, out, m, by, None)?;
                to_value(&rule)
            }
            Change::FocusStart(p) => {
                let (snap, out) = self.with_engines(m, |e, c| e.focus_start(c, &p));
                self.apply_engine_out(out, m);
                let id = self.user.persist.rule_row_id(snap.row).map(|r| r.to_string()).unwrap_or_default();
                to_value(&FocusStartResult { session: snap.to_door(id) })
            }
            Change::FocusSet(p) => {
                let old = self.rules_at(m);
                let (settings, out) = self.with_engines(m, |e, c| e.focus_set(c, &p));
                self.after_rules(&old, out, m, by, None)?;
                to_value(&settings)
            }
            Change::FocusStop => {
                let (done, out) = self.with_engines(m, |e, c| e.focus_stop(c)).map_err(rules_error)?;
                // The row id is read before the close is written: a closed row is no longer in the map.
                let id = self.user.persist.rule_row_id(done.row).map(|r| r.to_string()).unwrap_or_default();
                self.apply_engine_out(out, m);
                to_value(&FocusStopResult { session: done.to_door(id) })
            }
            Change::FocusAllowApp(p) => {
                let (allowed, out) = self.with_engines(m, |e, c| e.focus_allow_app(c, &p.app)).map_err(rules_error)?;
                self.apply_engine_out(out, m);
                to_value(&FocusAllowAppResult { allowed_apps: allowed })
            }
            Change::FocusBackToWork(p) => {
                let out = self.with_engines(m, |e, c| e.focus_back_to_work(c, &p.app)).map_err(rules_error)?;
                self.apply_engine_out(out, m);
                to_value(&FocusBackToWorkResult { app: p.app })
            }
            Change::CategorySet(p) => self.category_set(p, m),
            Change::HearingSet(p) => {
                let old = self.rules_at(m);
                let (settings, out) = self.with_engines(m, |e, c| e.hearing_set(c, &p));
                self.after_rules(&old, out, m, by, None)?;
                to_value(&settings)
            }
            Change::SettingsSet(p) => self.settings_set(p, m, by),
            Change::DataDeleteRange(p) => {
                if !p.confirmed {
                    return Err(DoorError::bad_params("not_confirmed"));
                }
                let (f, t) = check_range(&p.from, &p.to)?;
                self.delete_days(f, t, m, false)
            }
            Change::DataDeleteAll(p) => {
                if !p.confirmed {
                    return Err(DoorError::bad_params("not_confirmed"));
                }
                let report = self.delete_days(i64::MIN, pulse_store::DAY_END_OF_TIME, m, false);
                if report.is_ok() {
                    self.forget_icons();
                }
                report
            }
            Change::DataForgetToday(p) => {
                if !p.confirmed {
                    return Err(DoorError::bad_params("not_confirmed"));
                }
                let today = local_day(m.utc_ms, m.offset_min);
                self.delete_days(today, today, m, true)
            }
            // These answer when a thread of their own has written the files.
            Change::DataExport(p) => self.export_data(&p.folder, m),
            Change::LogsExport(p) => self.export_logs(&p.folder, m),
            Change::BackupCreate(p) => self.backup_create(p, m),
            Change::BackupRestore(p) => {
                // A restore replaces the one data file of the PC, with every user's data in it, and the other users' state
                // holds numbers of the old file. an earlier step does not build it for system mode: it is refused, not half done.
                if self.run_mode == RunMode::System {
                    return Err(DoorError::not_allowed("restore_not_in_system_mode"));
                }
                self.backup_restore(p, by)
            }
            Change::DataExportForPulse2(p) => {
                // It writes into a folder that the caller names, and it opens a file that the caller made. In system mode the service
                // reads the rows with its own rights, and the writing into the old folder is done as the caller, on a thread of its own
                // (door E.3, `data.export_for_pulse_2`: the same rules as `data.export`, steps 1, 2 and 6).
                if self.run_mode != RunMode::User {
                    let job = self.with_importer(|imp, env| imp.export_for_pulse_2_job(env, &p))?;
                    return self.pulse2_as_caller(job);
                }
                let r = self.with_importer(|imp, env| imp.export_for_pulse_2(env, &p))?;
                to_value(&r)
            }
            Change::DataDeletePulse2(p) => {
                if !p.confirmed {
                    return Err(DoorError::bad_params("not_confirmed"));
                }
                let r = self.with_importer(|imp, env| imp.delete_pulse_2(env))?;
                to_value(&r)
            }
            Change::ImportStart => {
                // A new import gets its own notice: the "closed" mark of the one before ends.
                let uid = self.user.store_id;
                let reset =
                    self.store.transaction(|t| t.set_setting(uid, "device.ui.import_notice_closed", Some(pulse_store::SettingValue::Int(0)), m.utc_ms));
                if let Err(e) = reset {
                    self.log.error("could not reset the import notice", Some(&e));
                }
                to_value(&self.importer.start())
            }
            Change::ImportLight(p) => self.import_light(m, by, p.move_token),
            Change::InsightsDismiss(p) => self.insights_dismiss(p, m),
            Change::InsightsUndo(p) => self.insights_undo(by, p, m),
            Change::InsightsRestore(p) => self.insights_restore(p, m),
            Change::DashboardsAdd(p) => self.dashboards_add(p, m),
            Change::DashboardsPropose(p) => self.dashboards_propose(p, m),
            Change::DashboardsActivate(p) => self.dashboards_activate(p),
            Change::DashboardsRemove(p) => self.dashboards_remove(p),
            Change::UpdateCheck => self.update_check(),
            Change::UpdateInstall => self.update_install(),
            Change::ControlsSet(p) => self.controls_set(p, by, m),
            Change::LimitMoreTime(p) => self.limit_more_time(p, m),
        }
    }

    /// The `changed_ms` of a config change made now on this PC (spec/linking.md 9 rule 3).
    fn config_time(&self, uid: i64, m: Moment) -> Result<i64, DoorError> {
        pulse_link::next_changed_ms(self.store.conn(), uid, m.utc_ms).map_err(|e| self.link_fault("could not read the time of the change", e))
    }

    /// Apply what the engines said for a change of the rules, write the changed rules to the store, and keep the
    /// event `rules.changed` for after the answer.
    fn after_rules(&mut self, old: &Rules, out: EngineOut, m: Moment, by: CallerKind, limit: Option<Limit>) -> Result<(), DoorError> {
        let new = self.rules_at(m);
        let uid = self.user.store_id;
        // The time of the change follows the clock of spec/linking.md 9 rule 3: it is after every change this PC holds, so a PC with a
        // fast clock does not win every conflict, and a change made after seeing another PC's change wins.
        let at = self.config_time(uid, m)?;
        // The goal in force on each day: a change of the goal adds one entry for today to the history.
        let goal_history = if old.goal.minutes != new.goal.minutes {
            Some(self.goal_history_after(old.goal.minutes, new.goal.minutes, m).map_err(|e| self.store_fault("could not read the goal history", &e))?)
        } else {
            None
        };
        let saved = self.store.transaction(|t| {
            super::rulesdb::save_goal(t, uid, &old.goal, &new.goal, at)?;
            if let Some(text) = &goal_history {
                t.set_setting(uid, super::reads::GOAL_HISTORY_KEY, Some(pulse_store::SettingValue::Text(text.clone())), at)?;
            }
            super::rulesdb::save_break(t, uid, &old.break_reminder, &new.break_reminder, at)?;
            super::rulesdb::save_winddown(t, uid, &old.winddown, &new.winddown, at)?;
            super::rulesdb::save_hearing(t, uid, &old.hearing, &new.hearing, at)?;
            super::rulesdb::save_focus(t, uid, &old.focus, &new.focus, at)?;
            match &limit {
                Some(Limit::Put(l)) => super::rulesdb::save_limit(t, uid, l, at)?,
                Some(Limit::Delete(_)) | None => {}
            }
            Ok(())
        });
        if let Err(e) = saved {
            return Err(self.store_fault("could not save the rules", &e));
        }
        if let Some(Limit::Delete(app)) = &limit {
            match self.store.app_by_key(app.as_str()) {
                Ok(Some(a)) => {
                    // With linking on, the removal is also a `config_tombstone` (spec 9 rule 4), so the limit does not come back.
                    if let Err(e) = pulse_link::remove_limit(&mut self.store, uid, a.id, m.utc_ms) {
                        return Err(self.link_fault("could not remove the limit", e));
                    }
                }
                Ok(None) => {}
                Err(e) => return Err(self.store_fault("could not find the app of the limit", &e)),
            }
        }
        self.apply_engine_out(out, m);
        if old.focus.os_focus_integration != new.focus.os_focus_integration {
            self.sync_os_focus_watch(m);
        }
        let admin = self.call_is_admin(m);
        self.record_set_by(old, &new, limit.as_ref(), by, admin, m);
        let by = if by == CallerKind::Unknown { CallerKind::OsUser } else { by };
        self.emit(Topic::RulesChanged, &RulesChanged { rules: new, changed_by: by });
        Ok(())
    }

    fn category_set(&mut self, p: CategorySetParams, m: Moment) -> CallResult {
        let uid = self.user.store_id;
        let name = match self.store.app_by_key(p.app.as_str()) {
            Ok(Some(a)) => a.name,
            Ok(None) => display_name(p.app.as_str()),
            Err(e) => return Err(self.store_fault("could not read the app", &e)),
        };
        let number = super::rulesdb::category_number(p.category);
        let key = p.app.as_str().to_string();
        let n = name.clone();
        let at = self.config_time(uid, m)?;
        let saved = self.store.transaction(|t| {
            let id = t.app_id(&key, &n, "")?;
            t.set_category(uid, id, number, 0, at)
        });
        if let Err(e) = saved {
            return Err(self.store_fault("could not save the category", &e));
        }
        let out = self.with_engines(m, |e, c| e.category_set(c, &p.app, p.category));
        self.apply_engine_out(out, m);
        to_value(&CategoryEntry { app: p.app, name, category: p.category, source: CategorySource::Manual })
    }

    fn settings_set(&mut self, p: SettingsSetParams, m: Moment, by: CallerKind) -> CallResult {
        let uid = self.user.store_id;
        let old = super::rulesdb::load_settings(&self.store, uid, &*self.zone).map_err(|e| self.store_fault("could not read the settings", &e))?;
        let mut new = old.clone();
        if let Some(v) = p.theme {
            new.theme = v;
        }
        if let Some(v) = p.launch_at_startup {
            new.launch_at_startup = v;
        }
        if let Some(v) = p.close_to_tray {
            new.close_to_tray = v;
        }
        if let Some(v) = p.close_to_tray_hint_shown {
            new.close_to_tray_hint_shown = v;
        }
        if let Some(v) = p.language {
            new.language = v;
        }
        if let Some(v) = p.update_mode {
            // `update_mode` is a setting of the PC. In system mode only an admin may change it (door E.3).
            if v != old.update_mode && self.run_mode == RunMode::System && !self.caller_is_admin() {
                return Err(DoorError::not_allowed("admin_needed"));
            }
            new.update_mode = v;
        }
        // `retention_months` is a key of the PC too (scope M, data-format 3.5): one value for all users.
        if let Some(v) = p.retention_months {
            if v != old.retention_months && self.run_mode == RunMode::System && !self.caller_is_admin() {
                return Err(DoorError::not_allowed("admin_needed"));
            }
        }
        if let Some(v) = p.website_tracking {
            new.website_tracking = v;
        }
        if let Some(v) = p.retention_months {
            new.retention_months = v;
        }
        if let Some(v) = p.first_run_completed {
            new.first_run_completed = v;
        }
        if let Some(v) = p.window_state {
            new.window_state = v;
        }
        if let Some(v) = p.import_notice_closed {
            new.import_notice_closed = v;
        }
        let at = self.config_time(uid, m)?;
        if let Err(e) = self.store.transaction(|t| super::rulesdb::save_settings(t, uid, &old, &new, at)) {
            return Err(self.store_fault("could not save the settings", &e));
        }
        if old.launch_at_startup != new.launch_at_startup {
            self.apply_login_entry(new.launch_at_startup);
        }
        if old.website_tracking != new.website_tracking {
            self.set_web_enabled(new.website_tracking, m);
        }
        self.update_mode = new.update_mode;
        // The first close to the tray shows the hint (door E.3, kind `hint`).
        if !old.close_to_tray_hint_shown && new.close_to_tray_hint_shown {
            self.raise_hint(m);
        }
        let by = if by == CallerKind::Unknown { CallerKind::OsUser } else { by };
        self.emit(Topic::SettingsChanged, &SettingsChanged { settings: new.clone(), changed_by: by });
        to_value(&new)
    }

    /// Make the start-at-login entry of the system match the setting. A failure is logged, and the setting stays:
    /// the person asked for it, and the next start tries again.
    fn apply_login_entry(&mut self, enabled: bool) {
        let Some(entry) = self.login_entry.as_mut() else { return };
        if let Err(e) = entry.set(enabled) {
            self.log.error("could not change the start at login entry", Some(&e));
        }
    }

    /// At the start of the service: the entry follows the saved setting. This also repairs an entry that an update or a
    /// 2.x Pulse left behind (the value `Pulse` of 2.x names the old program).
    pub(crate) fn sync_login_entry(&mut self) {
        if self.login_entry.is_none() {
            return;
        }
        match super::rulesdb::load_settings(&self.store, self.user.store_id, &*self.zone) {
            Ok(s) => self.apply_login_entry(s.launch_at_startup),
            Err(e) => self.log.error("could not read the settings for the start at login entry", Some(&e)),
        }
    }

    /// The connection that makes the call has an elevated token or uid 0 (door C). It is set for the line that is handled. In user
    /// mode this is never asked: the one user owns the PC's Pulse.
    fn caller_is_admin(&self) -> bool {
        self.call_admin
    }

    /// The alert of kind `hint`: the service raises it itself.
    fn raise_hint(&mut self, m: Moment) {
        let draft = AlertDraft {
            kind: AlertKind::Hint,
            title_key: "Tray_StillRunningTitle",
            body_key: "Tray_StillRunningBody",
            args: Default::default(),
            click: ClickTarget::ShowOnly,
            toast: true,
            sound: false,
            buttons: Vec::new(),
        };
        let book = self.user.engines.book.apply(vec![AlertOp::Raise(draft)], m, &mut self.ids);
        for e in book.events {
            match e {
                pulse_core::rules::alerts::AlertEvent::Raised(a) => self.emit(Topic::AlertRaised, &AlertRaised { alert: a }),
                pulse_core::rules::alerts::AlertEvent::Cleared { id, reason, at } => {
                    self.emit(Topic::AlertCleared, &AlertCleared { id, reason, at })
                }
            }
        }
        let cmds: Vec<HelperCmd> = book
            .helper
            .into_iter()
            .map(|h| match h {
                HelperAlert::Show { alert, sound } => HelperCmd::ShowAlert { command_id: 0, alert, sound },
                HelperAlert::Clear { id } => HelperCmd::ClearAlert(DoClearAlert { command_id: 0, alert_id: id }),
            })
            .collect();
        self.send_engine_commands(&cmds);
    }

    /// Delete days of the data (`data.delete_range`, `data.delete_all`, `data.forget_today`).
    fn delete_days(&mut self, from: i64, to: i64, m: Moment, forget_today: bool) -> CallResult {
        let uid = self.user.store_id;
        let when = self.when(m);
        let days_before = match self.store.day_totals(uid, from.max(-1_000_000), to.min(4_000_000)) {
            Ok(rows) => rows.iter().map(|r| r.day).collect::<std::collections::BTreeSet<_>>().len() as u32,
            Err(e) => return Err(self.store_fault("could not count the days to delete", &e)),
        };
        let report = if forget_today {
            self.store.forget_today(uid, &when)
        } else if to == pulse_store::DAY_END_OF_TIME {
            self.store.delete_all(uid, &when)
        } else {
            self.store.delete_range(uid, from, to, &when)
        };
        let report = report.map_err(|e| self.store_fault("could not delete the data", &e))?;
        self.user.persist.rows_deleted(&report.open_rows_deleted);
        // The open rows of the core are gone from the file: the core opens new ones from now (data-format 5.4).
        let counting_rows_gone = report
            .open_rows_deleted
            .iter()
            .any(|r| matches!(r.table, pulse_store::UsageTable::AppUse | pulse_store::UsageTable::ScreenSeg));
        let web_rows_gone = report.open_rows_deleted.iter().any(|r| matches!(r.table, pulse_store::UsageTable::WebUse));
        if self.user.counting_on && counting_rows_gone {
            let out = self.user.core.step(Input::ForgetToday(m));
            self.apply_core_out(out, m);
        }
        if self.user.counting_on && web_rows_gone {
            self.forget_today_web(m);
        }
        let days = if forget_today && report.rows_deleted > 0 { days_before.max(1) } else { days_before };
        self.maybe_usage_changed(m, false);
        to_value(&DeleteReport { rows_deleted: report.rows_deleted, days_affected: days })
    }
}

/// A change to the limits table that goes with a change of the rules.
pub(super) enum Limit {
    Put(LimitRule),
    Delete(AppKey),
}
