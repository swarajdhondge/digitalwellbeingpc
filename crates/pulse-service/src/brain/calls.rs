//! The calls: the line in, the checks (who calls, which client kind, the version, the confirm rule), the answer out.
//! Section C, D and E of `spec/door.md`.

use super::reads::day_number;
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_core::time::local_day;
use pulse_store::StoreError;
use pulse_types::change::{DoctorCheck, DoctorResult};
use pulse_types::envelope::Id;
use pulse_types::error::ErrorCode;
use pulse_types::helper::*;
use pulse_types::read::*;
use pulse_types::registry::{client_rule, dashboard_may_subscribe, describe_calls, find_call, tool_may_change_in_developer_mode, CallSpec, ClientRule};
use pulse_types::session::*;
use pulse_types::{DOOR_VERSION, MAX_RANGE_DAYS, OLDEST_DOOR_VERSION};
use serde::de::DeserializeOwned;
use serde_json::json;
use std::time::Instant;

/// Read the parameters of a call into their type. The error says which field is wrong, and never repeats a value
/// (a value may be an app name; door section G).
pub(crate) fn parse<T: DeserializeOwned>(params: Value) -> Result<T, DoorError> {
    serde_json::from_value(params).map_err(|e| {
        let text = e.to_string();
        // serde says: missing field `name`
        match text.strip_prefix("missing field `").and_then(|r| r.split('`').next()) {
            Some(field) => DoorError::bad_field("field_missing", field),
            None => DoorError::bad_params("bad_value"),
        }
    })
}

pub(crate) fn to_value<T: serde::Serialize>(v: &T) -> CallResult {
    serde_json::to_value(v).map_err(|_| DoorError::internal())
}

/// A range of days from `from` to `to`, both included (door E: `from` not after `to`, at most `MAX_RANGE_DAYS`).
pub(crate) fn check_range(from: &LocalDate, to: &LocalDate) -> Result<(i64, i64), DoorError> {
    let (f, t) = (day_number(from), day_number(to));
    if f > t {
        return Err(DoorError::bad_params("from_after_to"));
    }
    if t - f + 1 > i64::from(MAX_RANGE_DAYS) {
        return Err(DoorError::bad_params("range_too_long"));
    }
    Ok((f, t))
}

fn check_top(top: Option<u32>, default: usize) -> Result<usize, DoorError> {
    match top {
        None => Ok(default),
        Some(n) if (1..=100).contains(&n) => Ok(n as usize),
        Some(_) => Err(DoorError::bad_params("top_out_of_range")),
    }
}

impl Brain {
    /// A fault of the store inside a call: log it (no usage data), answer `internal`.
    pub(crate) fn store_fault(&self, what: &str, e: &StoreError) -> DoorError {
        self.log.error(what, Some(e));
        DoorError::internal()
    }

    pub(crate) fn handle_line(&mut self, conn: ConnId, bytes: Vec<u8>) {
        let started = Instant::now();
        if !self.conns.contains_key(&conn) {
            return;
        }
        let size = bytes.len();
        let value: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                self.bad_line(conn, None, DoorError::new(ErrorCode::ParseError));
                return;
            }
        };
        let Some(obj) = value.as_object() else {
            // Also a batch (an array): the door has no batches (door A).
            self.bad_line(conn, None, DoorError::new(ErrorCode::InvalidRequest));
            return;
        };
        let id: Option<Id> = obj.get("id").and_then(|v| serde_json::from_value(v.clone()).ok());
        let version_ok = obj.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
        let method = obj.get("method").and_then(Value::as_str).map(str::to_string);
        let params = match obj.get("params") {
            None => Some(json!({})),
            Some(p) if p.is_object() => Some(p.clone()),
            Some(_) => None,
        };
        let (Some(method), Some(params), true) = (method, params, version_ok) else {
            self.bad_line(conn, id, DoorError::new(ErrorCode::InvalidRequest));
            return;
        };
        let Some(id) = id else {
            // A message with no id is a notification. A client sends none to the service; there is nothing to answer.
            return;
        };
        let known = find_call(&method).is_some();
        // The caller of this call, for the calls that act as the caller (the exports of system mode).
        self.call_identity = self.conns.get(&conn).map(|c| c.identity.clone());
        let result = self.dispatch(conn, &method, params);
        self.call_identity = None;
        let failed = result.as_ref().err().map(|e| e.code);
        // A call that started a job on a thread of its own is answered when the job ends.
        let deferred = self.deferred.take();
        // `link.accept` answers when the pairing ends (`pairing.rs`).
        let pair_held = result.is_ok() && std::mem::take(&mut self.link.pair_deferred);
        match result {
            Ok(_) if deferred.is_some() => {
                if let Some(d) = deferred {
                    self.register_job(conn, id, d);
                }
            }
            Ok(_) if pair_held => self.pair_hold_reply(conn, id),
            Ok(v) => self.reply_ok(conn, id, v),
            Err(e) => self.reply_error(conn, Some(id), e),
        }
        if let Some(session) = self.pending_ready.take() {
            self.helper_ready(&session);
        }
        self.send_polls();
        self.flush_events();
        if let Some(code) = failed {
            // The call name, the caller kind, the client kind, the error name, the time and the size (door G).
            let (caller, client) =
                self.conns.get(&conn).map_or(("gone", "gone"), |c| (c.caller.wire_name(), c.client.map_or("none", |k| k.wire_name())));
            self.log.info(&format!(
                "call {} caller={caller} client={client} error={} took={}us size={size}B",
                if known { method.as_str() } else { "unknown" },
                code.wire_name(),
                started.elapsed().as_micros()
            ));
        }
        if self.stop_after_reply {
            self.stop_after_reply = false;
            let reason = std::mem::replace(&mut self.stop_reason, StopReason::UserRequest);
            self.shutdown(reason);
            self.stopping = true;
        }
    }

    fn dispatch(&mut self, conn: ConnId, method: &str, params: Value) -> CallResult {
        if method == "hello" {
            return self.call_hello(conn, params);
        }
        // A PIN session ends 10 minutes after `pin.open`, before this call is judged; a call does not keep it alive (door C).
        let now = self.now();
        self.pin_session_tick(conn, method, now);
        let Some((client, caller)) = self.conns.get(&conn).map(|c| (c.client, c.caller)) else {
            return Err(DoorError::internal());
        };
        // Door B: any call before `hello` gets `hello_required`, an unknown name too.
        let Some(client) = client else { return Err(DoorError::new(ErrorCode::HelloRequired)) };
        let Some(spec) = find_call(method) else { return Err(DoorError::new(ErrorCode::UnknownMethod)) };
        // Who may use the call: the caller kind (door C) and then the client kind (door C table).
        let helper_ok = if spec.class == CallClass::Helper {
            // A second `helper.hello` on one connection gets `bad_params`, so the call is open to every connection of a helper.
            if method == "helper.hello" { client == ClientKind::Helper } else { caller == CallerKind::Helper }
        } else {
            spec.callers.contains(&caller)
        };
        if !helper_ok {
            return Err(DoorError::not_allowed("caller"));
        }
        // The optional field `person` of a read call (door C). A PC with no family link has no person to name, so every value
        // is refused; on a call that is not a read the field is not allowed at all.
        if params.get("person").is_some() {
            return Err(DoorError::not_allowed(if spec.class == CallClass::Read { "person" } else { "person_on_change" }));
        }
        if client == ClientKind::Mcp && pulse_types::registry::mcp_refused(method) {
            return Err(DoorError::not_allowed("client_kind"));
        }
        // The time an AI last used the door, for `settings.get` `ai_last_used`. A fault is logged; the call goes on.
        if client == ClientKind::Mcp {
            let (uid, at) = (self.user.store_id, now.utc_ms);
            if let Err(e) = self.store.transaction(|t| t.set_setting(uid, "device.ai.last_used_ms", Some(pulse_store::SettingValue::Int(at)), at)) {
                self.log.error("could not save the time of the AI call", Some(&e));
            }
        }
        let rule = match client_rule(client, spec) {
            // Developer mode on: a `tool` may use the change calls, but not developer mode and the keys (door E.7). In system mode a
            // stored developer flag counts for nothing (review finding L1): nobody can switch it off there.
            ClientRule::Refused if client == ClientKind::Tool && self.run_mode != RunMode::System && self.dev.developer() && tool_may_change_in_developer_mode(spec) => ClientRule::Allowed,
            r => r,
        };
        match rule {
            ClientRule::Refused => return Err(DoorError::not_allowed("client_kind")),
            ClientRule::NeedsConfirm => return self.need_confirm(conn, spec, client, params),
            ClientRule::Allowed => {}
        }
        // The family lock (door C): in family mode a call with `Family lock: yes` needs the PIN session. The child's own connection
        // is an `os_user` connection, so it gets `pin_required`. An `mcp` change never reaches this line: it waits for a confirm,
        // and `confirm.answer` has the lock, so the child cannot approve what an AI asked for.
        if spec.family_lock && caller == CallerKind::OsUser && self.user.family.on && super::family::lock_applies(method, &params) {
            return Err(DoorError::new(ErrorCode::PinRequired));
        }
        // While an import runs, only a few calls work (door D).
        if (self.importer.running() || self.restoring) && !data_free(method) {
            return Err(DoorError::new(ErrorCode::DataNotReady));
        }
        self.run_call(conn, spec, caller, params)
    }

    fn call_hello(&mut self, conn: ConnId, params: Value) -> CallResult {
        if self.conns.get(&conn).is_some_and(|c| c.client.is_some()) {
            return Err(DoorError::bad_params("already_said_hello"));
        }
        let p: HelloParams = parse(params)?;
        if p.client == ClientKind::Unknown {
            return Err(DoorError::bad_params("unknown_client_kind"));
        }
        if p.door_version == 0 || p.door_version > DOOR_VERSION || p.door_version < OLDEST_DOOR_VERSION {
            let mut e = DoorError::new(ErrorCode::DoorVersionNotSupported);
            e.data = Some(pulse_types::error::ErrorData {
                supported_door_versions: Some((OLDEST_DOOR_VERSION..=DOOR_VERSION).collect()),
                ..Default::default()
            });
            return Err(e);
        }
        let admin = self.conns.get(&conn).is_some_and(|c| c.identity.admin);
        let caller = self.conns.get(&conn).map_or(CallerKind::OsUser, |c| c.caller);
        if let Some(c) = self.conns.get_mut(&conn) {
            c.client = Some(p.client);
            c.client_version = p.client_version;
        }
        to_value(&HelloResult {
            door_version: DOOR_VERSION,
            service_version: self.service_version.clone(),
            run_mode: self.run_mode,
            caller: CallerInfo { kind: caller, user: Some(self.user.id.clone()), admin },
        })
    }

    fn run_call(&mut self, conn: ConnId, spec: &CallSpec, caller: CallerKind, params: Value) -> CallResult {
        let m = self.now();
        let method = spec.name;
        // Parked for 3.1: linking and accounts are off in 3.0 (cargo features `linking`, `accounts`).
        if (!crate::LINKING_ON && (method.starts_with("link.") || method.starts_with("alias.")))
            || (!crate::ACCOUNTS_ON && method.starts_with("account."))
        {
            let mut e = DoorError::new(ErrorCode::NotAvailable);
            e.detail = Some("parked for 3.1".to_string());
            return Err(e);
        }
        match method {
            // E.1
            "status.get" => self.status_get(conn, m),
            "capabilities.get" => to_value(&self.capabilities_result()),
            "door.describe" => to_value(&DescribeResult { door_version: DOOR_VERSION, calls: describe_calls() }),
            "service.stop" => {
                // User mode: any caller of the user may stop the service. System mode: the service serves every user of the PC,
                // so only an admin may stop it (door E.1).
                if self.run_mode == RunMode::System && !self.call_admin {
                    return Err(DoorError::not_allowed("admin_needed"));
                }
                self.stop_after_reply = true;
                to_value(&StopResult { saved_at: stamp(m) })
            }
            "events.subscribe" => self.subscribe(conn, params),
            // E.2
            "usage.today" => {
                let p: UsageTodayParams = parse(params)?;
                let scope = self.resolve_pcs(p.pcs.as_deref())?;
                let r = self.usage_today_in(m, &scope).map_err(|e| self.store_fault("could not read today's usage", &e))?;
                to_value(&r)
            }
            "usage.range" => {
                let p: UsageRangeParams = parse(params)?;
                let scope = self.resolve_pcs(p.pcs.as_deref())?;
                let (f, t) = check_range(&p.from, &p.to)?;
                let r = self.usage_range_in(f, t, m, &scope).map_err(|e| self.store_fault("could not read the range", &e))?;
                to_value(&r)
            }
            "usage.days" => {
                let p: UsageDaysParams = parse(params)?;
                let scope = self.resolve_pcs(p.pcs.as_deref())?;
                let (f, t) = check_range(&p.from, &p.to)?;
                let r = self.usage_days_in(f, t, m, &scope).map_err(|e| self.store_fault("could not read the days", &e))?;
                to_value(&r)
            }
            "usage.week" => {
                let p: UsageWeekParams = parse(params)?;
                let scope = self.resolve_pcs(p.pcs.as_deref())?;
                let date = p.date.as_ref().map_or_else(|| local_day(m.utc_ms, m.offset_min), day_number);
                let r = self.usage_week_in(date, m, &scope).map_err(|e| self.store_fault("could not read the week", &e))?;
                to_value(&r)
            }
            "usage.apps" => {
                let p: UsageAppsParams = parse(params)?;
                let scope = self.resolve_pcs(p.pcs.as_deref())?;
                let (f, t) = check_range(&p.from, &p.to)?;
                let top = check_top(p.top, 5)?;
                let r = self.usage_apps_in(f, t, top, m, &scope).map_err(|e| self.store_fault("could not read the apps", &e))?;
                to_value(&r)
            }
            "apps.icon" => self.apps_icon_call(params),
            "usage.sites" => {
                let p: UsageSitesParams = parse(params)?;
                let (f, t) = check_range(&p.from, &p.to)?;
                let top = check_top(p.top, 5)?;
                let r = self.usage_sites_at(f, t, top).map_err(|e| self.store_fault("could not read the sites", &e))?;
                to_value(&r)
            }
            "usage.sound" => {
                let p: UsageSoundParams = parse(params)?;
                let (f, t) = check_range(&p.from, &p.to)?;
                let r = self.usage_sound_at(f, t).map_err(|e| self.store_fault("could not read the sound sessions", &e))?;
                to_value(&r)
            }
            "usage.timeline" => {
                let p: UsageTimelineParams = parse(params)?;
                let r = self.usage_timeline_at(day_number(&p.day), m).map_err(|e| self.store_fault("could not read the timeline", &e))?;
                to_value(&r)
            }
            "focus.current" => self.focus_current(m),
            "focus.list" => {
                let p: FocusListParams = parse(params)?;
                let (f, t) = check_range(&p.from, &p.to)?;
                let r = self.focus_list_at(f, t).map_err(|e| self.store_fault("could not read the focus sessions", &e))?;
                to_value(&r)
            }
            "import.state" => to_value(&self.importer.state()),
            "backup.inspect" => self.backup_inspect(parse(params)?),
            "update.status" => self.update_status(),
            "link.list" => self.link_list(m),
            "link.start" => self.link_start_call(params),
            "link.accept" => self.link_accept_call(params),
            "link.remove" => self.link_remove_call(params),
            "link.way_set" => self.link_way_set_call(params),
            "dashboards.add_link" => {
                let p: pulse_types::dashboards::DashboardsAddLinkParams = parse(params)?;
                self.dashboards_add_link(p, m)
            }
            "dashboards.approve" => {
                let p: pulse_types::dashboards::DashboardsApproveParams = parse(params)?;
                self.dashboards_approve(p)
            }
            "account.status" => self.account_status_call(m),
            "account.sign_in" => self.account_sign_in_call(params, m),
            "account.sign_out" => self.account_sign_out_call(m),
            "alias.list" => self.alias_list_call(),
            "alias.answer" => self.alias_answer_call(params),
            "dashboards.list" => self.dashboards_list(),
            "dashboards.get" => self.dashboards_get(params),
            "rules.get" => self.rules_with_set_by(m),
            "settings.get" => {
                let s = super::rulesdb::load_settings(&self.store, self.user.store_id, &*self.zone).map_err(|e| self.store_fault("could not read the settings", &e))?;
                to_value(&s)
            }
            "categories.get" => {
                let r = self.categories_at().map_err(|e| self.store_fault("could not read the categories", &e))?;
                to_value(&r)
            }
            "controls.get" => self.controls_get(m),
            "insights.list" => self.insights_list(params, m),
            "insights.act" => self.insights_act(caller, params, m),
            "alerts.recent" => {
                let p: AlertsRecentParams = parse(params)?;
                let limit = match p.limit {
                    None => 20,
                    Some(n) if (1..=100).contains(&n) => n as usize,
                    Some(_) => return Err(DoorError::bad_params("limit_out_of_range")),
                };
                to_value(&AlertsRecentResult { alerts: self.user.engines.book.recent(limit) })
            }
            // E.7
            "pin.open" => self.pin_open(conn, params, m),
            "pin.close" => self.pin_close(conn),
            "family.set" => self.family_set(conn, params, m),
            "family.users" => self.family_users(conn, m),
            // Developer mode and the keys are one setting of the whole service, not of a user, and the web address that uses the
            // keys never runs in system mode: refuse them there, so one user cannot change or list another user's keys.
            "developer.set" | "keys.create" | "keys.list" | "keys.revoke" if self.run_mode == RunMode::System => {
                let mut e = DoorError::new(pulse_types::error::ErrorCode::NotAvailable);
                e.detail = Some("Developer mode and read keys are not offered when Pulse serves every user of the PC.".to_string());
                Err(e)
            }
            "developer.set" => self.developer_set(params),
            "keys.create" => self.keys_create(params, m),
            "keys.list" => self.keys_list(),
            "keys.revoke" => self.keys_revoke(params),
            // E.4
            "confirm.answer" => self.confirm_answer(conn, params),
            "confirm.pending" => self.confirm_pending(),
            // E.3 and the data calls
            "data.doctor" => self.doctor(m),
            // E.6
            "helper.hello" => {
                let p: HelperHelloParams = parse(params)?;
                self.call_helper_hello(conn, p)
            }
            "sys.capabilities" => self.helper_call(|b| b.call_sys_capabilities(conn, parse(params)?)),
            "sys.front_app" => self.helper_data_call(conn, |b| b.call_sys_front_app(conn, parse(params)?)),
            "sys.idle_notice" => self.helper_data_call(conn, |b| b.call_sys_idle_notice(conn, parse(params)?)),
            "sys.session" => self.helper_data_call(conn, |b| b.call_sys_session(conn, parse(params)?)),
            "sys.app_icon" => self.helper_call(|b| b.call_sys_app_icon(conn, parse(params)?)),
            "sys.os_focus" => self.helper_data_call(conn, |b| b.call_sys_os_focus(conn, parse(params)?)),
            "sys.site" => self.helper_data_call(conn, |b| b.call_sys_site(conn, parse(params)?)),
            "sys.sound" => self.helper_data_call(conn, |b| b.call_sys_sound(conn, parse(params)?)),
            "sys.alert_clicked" => self.helper_call(|b| b.call_sys_alert_clicked(conn, parse(params)?)),
            "sys.tray_action" => self.helper_call(|b| b.call_sys_tray_action(conn, parse(params)?)),
            "sys.safety_check" => self.helper_data_call(conn, |b| b.call_sys_safety_check(conn, parse(params)?)),
            "sys.command_result" => self.helper_call(|b| b.call_sys_command_result(conn, parse(params)?)),
            "sys.error" => self.helper_call(|b| b.call_sys_error(conn, parse(params)?)),
            _ => self.run_change(caller, method, params),
        }
    }

    /// A call that carries data of the system (not an answer to a command): the helper is alive and its trackers work, so a
    /// helper that was missing is back with this call.
    fn helper_data_call(&mut self, conn: ConnId, f: impl FnOnce(&mut Brain) -> CallResult) -> CallResult {
        self.stats.helper_calls += 1;
        self.helper_alive(conn);
        f(self)
    }

    fn helper_call(&mut self, f: impl FnOnce(&mut Brain) -> CallResult) -> CallResult {
        self.stats.helper_calls += 1;
        f(self)
    }

    fn status_get(&mut self, conn: ConnId, m: Moment) -> CallResult {
        let mut helpers: Vec<HelperPresence> = self
            .helpers
            .iter()
            .map(|(s, l)| HelperPresence { session_id: s.clone(), user: self.user.id.clone(), present: !l.missing, since: l.since.clone() })
            .collect();
        for (s, (since, _)) in &self.missing {
            helpers.push(HelperPresence { session_id: s.clone(), user: self.user.id.clone(), present: false, since: since.clone() });
        }
        let state = if self.importer.running() { ServiceState::Importing } else { self.state };
        let family = self.family_state(conn, m);
        to_value(&StatusResult {
            state,
            service_version: self.service_version.clone(),
            door_version: DOOR_VERSION,
            run_mode: self.run_mode,
            data_folder: self.data_dir.display().to_string(),
            started_at: self.started_at.clone(),
            last_saved: self.health.last_saved(),
            trackers: self.health.statuses(m.mono_ms),
            helpers,
            family: Some(family),
            tracking: self.tracking_now(),
        })
    }

    fn subscribe(&mut self, conn: ConnId, params: Value) -> CallResult {
        let p: SubscribeParams = parse(params)?;
        if p.topics.contains(&Topic::Unknown) {
            return Err(DoorError::bad_params("unknown_topic"));
        }
        let client = self.conns.get(&conn).and_then(|c| c.client);
        if client == Some(ClientKind::Dashboard) && p.topics.iter().any(|t| !dashboard_may_subscribe(*t)) {
            return Err(DoorError::not_allowed("topic_not_allowed"));
        }
        let mut seen: Vec<Topic> = Vec::new();
        for t in p.topics {
            if !seen.contains(&t) {
                seen.push(t);
            }
        }
        if let Some(c) = self.conns.get_mut(&conn) {
            c.topics = seen.iter().copied().collect();
        }
        to_value(&SubscribeResult { topics: seen })
    }

    fn focus_current(&self, m: Moment) -> CallResult {
        let snap = self.read_engines(m, |e, c| e.focus.current(c));
        let session = snap.map(|s| {
            let id = self.user.persist.rule_row_id(s.row).map(|r| r.to_string()).unwrap_or_default();
            s.to_door(id)
        });
        to_value(&FocusCurrentResult { session })
    }

    pub(crate) fn rules_at(&self, m: Moment) -> Rules {
        self.read_engines(m, |e, c| e.rules_get(c))
    }

    /// Read from the engines with the usage as it is at `m`.
    pub(crate) fn read_engines<T>(&self, m: Moment, f: impl FnOnce(&Engines, &Ctx) -> T) -> T {
        let snap = super::reads::snapshot(&self.store, &self.user, m);
        let ctx = Ctx { now: m, zone: &*self.zone, usage: &snap };
        f(&self.user.engines, &ctx)
    }

    /// `data.doctor` scans the whole data file on the one brain thread, and in system mode counts rows of every user. So: an admin
    /// only in system mode, and one a minute (door item 3). The brain runs one call at a time, so none is in flight
    /// beside it.
    fn doctor(&mut self, m: Moment) -> CallResult {
        if self.run_mode == RunMode::System && !self.call_admin {
            return Err(DoorError::not_allowed("admin_needed"));
        }
        if let Some(last) = self.doctor_last {
            let wait = DOCTOR_EVERY_MS.saturating_sub(m.mono_ms.saturating_sub(last));
            if wait > 0 {
                return Err(DoorError::busy(u32::try_from(wait).unwrap_or(u32::MAX)));
            }
        }
        self.doctor_last = Some(m.mono_ms);
        let quick = self.store.quick_check();
        let totals = self.store.totals_mismatches();
        let checks = vec![
            DoctorCheck {
                name: "quick_check".to_string(),
                ok: quick.is_ok(),
                // The first complaint of SQLite names no row data; a short word is enough for a person.
                detail: quick.err().map(|_| "the data file did not pass the check".to_string()),
            },
            match totals {
                Ok(list) => DoctorCheck {
                    name: "day_totals".to_string(),
                    ok: list.is_empty(),
                    detail: (!list.is_empty()).then(|| format!("{} daily totals differ from the rows", list.len())),
                },
                Err(e) => {
                    self.log.error("the check of the daily totals failed", Some(&e));
                    DoctorCheck { name: "day_totals".to_string(), ok: false, detail: Some("the check could not run".to_string()) }
                }
            },
        ];
        to_value(&DoctorResult { ok: checks.iter().all(|c| c.ok), checks })
    }
}

/// The least time between two runs of `data.doctor`.
const DOCTOR_EVERY_MS: u64 = 60_000;

/// The calls that work while an import runs (door D).
fn data_free(method: &str) -> bool {
    matches!(
        method,
        "hello" | "status.get" | "capabilities.get" | "door.describe" | "events.subscribe" | "import.state" | "service.stop"
    ) || method.starts_with("helper.")
        || method.starts_with("sys.")
}
