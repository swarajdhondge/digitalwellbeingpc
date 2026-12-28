//! The insights (`spec/insights.md`): `insights.list`, `insights.act` and `insights.dismiss`.
//!
//! The rules are pure functions of `pulse_core::insights`. This module reads the rows of the week from the store, asks the
//! rules, turns the plan of each finding into the one change call it names, and keeps the dismissals in the setting
//! `device.insights.dismissed`. Nothing here runs on a timer: a face asks.

use super::calls::{parse, to_value};
use super::reads::{day_number, local_date_of};
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_core::insights as ins;
use pulse_core::insights::{AppMs, Finding, Input, LimitIn, Plan, Span};
use pulse_core::reports::calendar::{week_end, week_start};
use pulse_core::reports::DayTotals;
use pulse_store::{SettingValue, UsageTable};
use pulse_types::insights::*;
use serde_json::json;

type R<T> = Result<T, StoreError>;

/// The setting that holds the dismissals: `id=day;id=day` (data-format 3.5).
const DISMISSED_KEY: &str = "device.insights.dismissed";

/// The setting that holds the last `insights.act`, for `insights.undo` (data-format 3.5): one JSON object with the id of
/// the insight, the Monday (local day number) of the week of the act, and the change call that puts the old value back.
const LAST_ACT_KEY: &str = "device.insights.last_act";

/// The word of a limit's enforcement in the parameters of `limit.put`.
fn enforcement_word(e: Enforcement) -> &'static str {
    match e {
        Enforcement::Block => "block",
        Enforcement::Hide => "hide",
        _ => "warn",
    }
}

/// The rule that a change call is about, as `rules.get` shows it, and the app it is about.
fn rule_of(call: &str, params: &Value, rules: &Rules) -> (Option<String>, Value) {
    let app = params.get("app").and_then(Value::as_str).map(str::to_string);
    let json = match call {
        "limit.put" | "limit.delete" => app
            .as_deref()
            .and_then(|a| rules.limits.iter().find(|l| l.app.as_str().eq_ignore_ascii_case(a)))
            .and_then(|l| serde_json::to_value(l).ok())
            .unwrap_or(Value::Null),
        "winddown.set" => serde_json::to_value(&rules.winddown).unwrap_or(Value::Null),
        "break.set" => serde_json::to_value(&rules.break_reminder).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    (app, json)
}

/// The change call that puts the rule back as it was before `call` ran, from the rules before. `None` when the call cannot be taken
/// back by a rule.
fn undo_of(call: &str, params: &Value, before: &Rules) -> Option<(String, Value)> {
    match call {
        "limit.put" => {
            let app = params.get("app").and_then(Value::as_str)?;
            match before.limits.iter().find(|l| l.app.as_str().eq_ignore_ascii_case(app)) {
                Some(l) => {
                    let mut p = json!({ "app": l.app.as_str(), "daily_minutes": l.daily_minutes, "enforcement": enforcement_word(l.enforcement), "enabled": l.enabled });
                    if let Some(w) = &l.schedule {
                        p["schedule"] = json!({ "start_minute": w.start_minute, "end_minute": w.end_minute });
                    }
                    if let Some(r) = l.remind_every_minutes {
                        p["remind_every_minutes"] = json!(r);
                    }
                    Some(("limit.put".to_string(), p))
                }
                None => Some(("limit.delete".to_string(), json!({ "app": app }))),
            }
        }
        "winddown.set" => {
            let w = &before.winddown;
            Some((
                "winddown.set".to_string(),
                json!({
                    "enabled": w.enabled, "start_minute": w.start_minute, "end_minute": w.end_minute,
                    "show_notification": w.show_notification, "show_visual_cue": w.show_visual_cue,
                    "visual_style": w.visual_style.wire_name(), "visual_opacity": w.visual_opacity, "lock": w.lock
                }),
            ))
        }
        "break.set" => {
            let b = &before.break_reminder;
            Some(("break.set".to_string(), json!({ "enabled": b.enabled, "interval_minutes": b.interval_minutes, "sound": b.sound })))
        }
        // A focus session that an insight started is taken back by ending it.
        "focus.start" => Some(("focus.stop".to_string(), json!({}))),
        _ => None,
    }
}

/// The rows of the weeks that the rules read, as plain values.
struct Data {
    days: Vec<DayTotals>,
    app_days: Vec<AppMs>,
    app_rows: Vec<Span>,
    segs: Vec<Span>,
    focus_days: Vec<i64>,
    limits: Vec<LimitIn>,
    names: BTreeMap<String, String>,
    goal_minutes: Option<i64>,
    winddown: (i64, i64),
}

impl Data {
    fn input(&self) -> Input<'_> {
        Input {
            days: &self.days,
            app_days: &self.app_days,
            app_rows: &self.app_rows,
            screen_segs: &self.segs,
            focus_days: &self.focus_days,
            limits: &self.limits,
            names: &self.names,
            goal_minutes: self.goal_minutes,
            winddown_start_min: self.winddown.0,
            winddown_end_min: self.winddown.1,
        }
    }
}

/// The one change call of a plan, as the door will get it. `None` when the insight has no action, or when the limit that a
/// block would change is gone.
fn action_of(plan: &Plan, rules: &Rules) -> Option<InsightAction> {
    let control = plan.control()?;
    let limit_of = |app: &str| rules.limits.iter().find(|l| l.app.as_str().eq_ignore_ascii_case(app));
    let (call, params) = match plan {
        Plan::TimeLimit { app, daily_minutes } => {
            // `limit.put` replaces the whole rule: an app that has a limit keeps its schedule, its reminder, its off switch and its
            // stronger level, and only the daily minutes change (as `BlockLimit` and `BlockWindow` do).
            let mut p = json!({ "app": app, "daily_minutes": daily_minutes, "enforcement": "warn" });
            if let Some(l) = limit_of(app) {
                p["enforcement"] = json!(match l.enforcement {
                    Enforcement::Block => "block",
                    Enforcement::Hide => "hide",
                    _ => "warn",
                });
                if let Some(w) = &l.schedule {
                    p["schedule"] = json!({ "start_minute": w.start_minute, "end_minute": w.end_minute });
                }
                if let Some(r) = l.remind_every_minutes {
                    p["remind_every_minutes"] = json!(r);
                }
                if !l.enabled {
                    p["enabled"] = json!(false);
                }
            }
            ("limit.put", p)
        }
        Plan::BlockLimit { app } => {
            let l = limit_of(app)?;
            let mut p = json!({ "app": app, "daily_minutes": l.daily_minutes, "enforcement": "block" });
            if let Some(w) = &l.schedule {
                p["schedule"] = json!({ "start_minute": w.start_minute, "end_minute": w.end_minute });
            }
            if let Some(r) = l.remind_every_minutes {
                p["remind_every_minutes"] = json!(r);
            }
            if !l.enabled {
                p["enabled"] = json!(false);
            }
            ("limit.put", p)
        }
        Plan::BlockWindow { app } => {
            let mut p = json!({
                "app": app,
                "daily_minutes": 0,
                "schedule": { "start_minute": rules.winddown.start_minute, "end_minute": rules.winddown.end_minute },
                "enforcement": "block"
            });
            if let Some(l) = limit_of(app) {
                p["daily_minutes"] = json!(l.daily_minutes);
                if let Some(r) = l.remind_every_minutes {
                    p["remind_every_minutes"] = json!(r);
                }
                if !l.enabled {
                    p["enabled"] = json!(false);
                }
            }
            ("limit.put", p)
        }
        Plan::Bedtime => ("winddown.set", json!({ "enabled": true })),
        Plan::FocusSession => ("focus.start", json!({})),
        Plan::Break => ("break.set", json!({ "enabled": true })),
        Plan::NoAction => return None,
    };
    Some(InsightAction { control, call: call.to_string(), params })
}

impl Brain {
    /// The rows of the days `from..=to` for the rules.
    fn insight_data(&self, from: i64, to: i64, m: Moment) -> R<Data> {
        let uid = self.user.store_id;
        let days = self
            .store
            .day_totals(uid, from, to)?
            .iter()
            .map(|r| DayTotals { day: r.day, screen_ms: r.screen_ms, harm_ms: r.harm_ms, ..DayTotals::default() })
            .collect();
        let app_days = self
            .store
            .day_apps(uid, from, to)?
            .into_iter()
            .filter(|a| !a.app_key.is_empty())
            .map(|a| AppMs { day: a.day, app: a.app_key, ms: a.ms })
            .collect();
        // Closed rows only: the open row of the moment is not counted (spec/insights.md section 3).
        let spans = |table: UsageTable| -> R<Vec<Span>> {
            Ok(self
                .store
                .rows_for_range(table, uid, from, to)?
                .into_iter()
                .filter(|r| !r.is_open())
                .map(|r| Span { day: r.day, start_ms: r.start_ms, end_ms: r.end_ms, off_min: i64::from(r.off_min), app: r.app_key })
                .collect())
        };
        let app_rows = spans(UsageTable::AppUse)?;
        let segs = spans(UsageTable::ScreenSeg)?;
        let focus_days = self.store.rows_for_range(UsageTable::FocusSession, uid, from, to)?.into_iter().map(|r| r.day).collect();
        let names = self.store.apps()?.into_iter().map(|a| (a.key, a.name)).collect();
        let rules = self.rules_at(m);
        let limits = rules
            .limits
            .iter()
            .map(|l| LimitIn { app: l.app.as_str().to_string(), daily_minutes: i64::from(l.daily_minutes), enabled: l.enabled })
            .collect();
        Ok(Data {
            days,
            app_days,
            app_rows,
            segs,
            focus_days,
            limits,
            names,
            goal_minutes: rules.goal.minutes.map(i64::from),
            winddown: (i64::from(rules.winddown.start_minute), i64::from(rules.winddown.end_minute)),
        })
    }

    /// The week that a face shows and every finding of it, in the fixed order, before the dismissals and the cap of 3. With
    /// no `date` the week is this week, or the week before when this one has too few days. The weekly summary (stage 2) takes
    /// the first of these.
    pub(crate) fn insights_for_week(&self, m: Moment, date: Option<i64>) -> R<(i64, Vec<Finding>)> {
        let today = local_day(m.utc_ms, m.offset_min);
        let base = week_start(date.unwrap_or(today));
        let data = self.insight_data(base - 14, base + 6, m)?;
        let input = data.input();
        let monday = if date.is_some() { base } else { ins::week_to_show(&input, today) };
        Ok((monday, ins::evaluate_week(&input, monday).unwrap_or_default()))
    }

    fn dismissed(&self) -> R<Vec<(String, i64)>> {
        Ok(ins::parse_dismissed(&self.store.setting_text(self.user.store_id, DISMISSED_KEY)?.unwrap_or_default()))
    }

    /// Hide an insight from today on. Returns the local day number of today.
    fn save_dismissal(&mut self, id: &str, m: Moment) -> Result<i64, DoorError> {
        let today = local_day(m.utc_ms, m.offset_min);
        let old = self.dismissed().map_err(|e| self.store_fault("could not read the dismissed insights", &e))?;
        let text = ins::format_dismissed(&ins::with_dismissal(&old, id, today), today);
        let uid = self.user.store_id;
        if let Err(e) = self.store.transaction(|t| t.set_setting(uid, DISMISSED_KEY, Some(SettingValue::Text(text.clone())), m.utc_ms)) {
            return Err(self.store_fault("could not save the dismissed insights", &e));
        }
        Ok(today)
    }

    pub(crate) fn insights_list(&self, params: Value, m: Moment) -> CallResult {
        let p: InsightsListParams = parse(params)?;
        let (monday, findings) =
            self.insights_for_week(m, p.date.as_ref().map(day_number)).map_err(|e| self.store_fault("could not read the insights", &e))?;
        let dismissed = self.dismissed().map_err(|e| self.store_fault("could not read the dismissed insights", &e))?;
        let shown = ins::visible(findings, &dismissed, local_day(m.utc_ms, m.offset_min));
        let setting = super::rulesdb::load_settings(&self.store, self.user.store_id, &*self.zone)
            .map_err(|e| self.store_fault("could not read the settings", &e))?
            .language;
        let lang = crate::texts::language_for(&setting, &self.session_language);
        let rules = self.rules_at(m);
        let insights = shown
            .iter()
            .map(|f| Insight {
                id: f.id.to_string(),
                text_key: f.text_key.to_string(),
                args: f.args.clone(),
                text: crate::texts::text_for(lang, f.text_key, &f.args),
                action: action_of(&f.plan, &rules),
            })
            .collect();
        to_value(&InsightsListResult { week_start: local_date_of(monday), week_end: local_date_of(week_end(monday)), insights })
    }

    /// The insight that a call names and its action. An id that is not on the list, an insight that does not hold this week, and an
    /// insight with no action are `bad_params`.
    fn resolve_insight(&self, params: Value, m: Moment) -> Result<(String, InsightAction), DoorError> {
        let p: InsightsActParams = parse(params)?;
        if ins::def(&p.id).is_none() {
            return Err(DoorError::bad_params("unknown_insight"));
        }
        let (_, findings) = self.insights_for_week(m, None).map_err(|e| self.store_fault("could not read the insights", &e))?;
        let Some(f) = findings.iter().find(|f| f.id == p.id) else {
            return Err(DoorError::bad_params("insight_not_found"));
        };
        let Some(action) = action_of(&f.plan, &self.rules_at(m)) else {
            return Err(DoorError::bad_params("no_action"));
        };
        Ok((p.id, action))
    }

    /// The change call that an insight names: its id, the call and its parameters.
    pub(crate) fn resolve_insight_action(&self, params: Value, m: Moment) -> Result<(String, String, Value), DoorError> {
        let (id, action) = self.resolve_insight(params, m)?;
        Ok((id, action.call, action.params))
    }

    /// `insights.act`: run the one change call of the insight, with the caller of this connection. When it worked, the insight
    /// is hidden for 7 days, and the answer says what changed. The last act is kept so that `insights.undo` can take it
    /// back until the end of the week.
    pub(crate) fn insights_act(&mut self, caller: CallerKind, params: Value, m: Moment) -> CallResult {
        let (id, action) = self.resolve_insight(params, m)?;
        let before = self.rules_at(m);
        let result = self.run_change(caller, &action.call, action.params.clone())?;
        let after = self.rules_at(m);
        let (target, before_json) = rule_of(&action.call, &action.params, &before);
        let (_, mut after_json) = rule_of(&action.call, &action.params, &after);
        if action.call == "focus.start" {
            after_json = result.get("session").cloned().unwrap_or(Value::Null);
        }
        // Only the last act can be taken back: a new act replaces the record, also one that cannot be undone.
        let undo = undo_of(&action.call, &action.params, &before);
        let week = week_start(local_day(m.utc_ms, m.offset_min));
        let record = undo.as_ref().map(|(call, params)| json!({ "id": id, "week": week, "call": call, "params": params }).to_string()).unwrap_or_default();
        let uid = self.user.store_id;
        let kept = self.store.transaction(|t| t.set_setting(uid, LAST_ACT_KEY, Some(SettingValue::Text(record.clone())), m.utc_ms));
        if let Err(e) = &kept {
            self.log.error("could not save the last insight change for the undo", Some(e));
        }
        let undoable = undo.is_some() && kept.is_ok();
        self.save_dismissal(&id, m)?;
        let changed = InsightChanged { control: action.control, target, before: before_json, after: after_json, undoable };
        to_value(&InsightsActResult { id, call: action.call, result, changed })
    }

    /// `insights.undo`: the last `insights.act` of this insight, in the week of the act, is taken back by the change call that puts
    /// the old value back, run with the caller of this call (same family and confirm rules as the act). The insight shows again.
    pub(crate) fn insights_undo(&mut self, by: CallerKind, p: InsightsUndoParams, m: Moment) -> CallResult {
        let uid = self.user.store_id;
        let text = self.store.setting_text(uid, LAST_ACT_KEY).map_err(|e| self.store_fault("could not read the last insight change", &e))?.unwrap_or_default();
        let record: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if record.get("id").and_then(Value::as_str) != Some(p.id.as_str()) {
            return Err(DoorError::bad_params("nothing_to_undo"));
        }
        if record.get("week").and_then(Value::as_i64) != Some(week_start(local_day(m.utc_ms, m.offset_min))) {
            return Err(DoorError::bad_params("too_late"));
        }
        let (Some(call), Some(params)) = (record.get("call").and_then(Value::as_str).map(str::to_string), record.get("params").cloned()) else {
            return Err(DoorError::bad_params("nothing_to_undo"));
        };
        let result = self.run_change(by, &call, params)?;
        // It is done once: the record goes, and the insight is no longer hidden.
        if let Err(e) = self.store.transaction(|t| t.set_setting(uid, LAST_ACT_KEY, Some(SettingValue::Text(String::new())), m.utc_ms)) {
            self.log.error("could not clear the last insight change", Some(&e));
        }
        self.drop_dismissal(&p.id, m)?;
        to_value(&InsightsUndoResult { id: p.id, call, result })
    }

    /// Take an insight out of the list of the hidden ones. Returns whether it was hidden now.
    fn drop_dismissal(&mut self, id: &str, m: Moment) -> Result<bool, DoorError> {
        let today = local_day(m.utc_ms, m.offset_min);
        let old = self.dismissed().map_err(|e| self.store_fault("could not read the dismissed insights", &e))?;
        let was_hidden = ins::is_dismissed(&old, id, today);
        let kept: Vec<(String, i64)> = old.into_iter().filter(|(d, _)| d != id).collect();
        let text = ins::format_dismissed(&kept, today);
        let uid = self.user.store_id;
        if let Err(e) = self.store.transaction(|t| t.set_setting(uid, DISMISSED_KEY, Some(SettingValue::Text(text.clone())), m.utc_ms)) {
            return Err(self.store_fault("could not save the dismissed insights", &e));
        }
        Ok(was_hidden)
    }

    /// `insights.restore`: show a hidden insight again.
    pub(crate) fn insights_restore(&mut self, p: InsightsRestoreParams, m: Moment) -> CallResult {
        let was_hidden = self.drop_dismissal(&p.id, m)?;
        to_value(&InsightsRestoreResult { id: p.id, was_hidden })
    }

    /// `insights.dismiss`.
    pub(crate) fn insights_dismiss(&mut self, p: InsightsDismissParams, m: Moment) -> CallResult {
        let today = self.save_dismissal(&p.id, m)?;
        to_value(&InsightsDismissResult { id: p.id, back_on: local_date_of(today + ins::DISMISS_DAYS) })
    }
}
