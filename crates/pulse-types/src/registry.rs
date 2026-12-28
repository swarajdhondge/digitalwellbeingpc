//! The list of every call and every event, with who may use it and how to check an example.
//!
//! `spec/door.md` is the written form of this list. The test in `tests/door_examples.rs` proves that
//! the two agree.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

use crate::account::*;
use crate::change::*;
use crate::confirm::*;
use crate::envelope::{Empty, ErrorResponse, Notification, Request, Response};
use crate::events::*;
use crate::family::*;
use crate::helper::*;
use crate::icon::*;
use crate::controls::*;
use crate::developer::*;
use crate::dashboards::*;
use crate::insights::*;
use crate::link::*;
use crate::model::*;
use crate::read::*;
use crate::session::*;
use crate::update::*;

type Check = fn(&Value) -> Result<Value, String>;

/// One call of the door.
pub struct CallSpec {
    pub name: &'static str,
    pub group: &'static str,
    pub class: CallClass,
    pub callers: &'static [CallerKind],
    /// When family mode is on, an `os_user` caller needs a PIN session for this call.
    pub family_lock: bool,
    pub summary: &'static str,
    /// Reads a request example and writes it back.
    pub request: Check,
    /// Reads a response example and writes it back.
    pub response: Check,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    /// Service to subscribers.
    Event,
    /// Service to the helper.
    Command,
}

/// One notification: an event for subscribers, or a command for the helper.
pub struct NotificationSpec {
    pub name: &'static str,
    pub kind: NotificationKind,
    pub summary: &'static str,
    pub check: Check,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExampleKind {
    Request,
    Response,
    Event,
}

impl ExampleKind {
    pub fn parse(word: &str) -> Option<ExampleKind> {
        match word {
            "request" => Some(ExampleKind::Request),
            "response" => Some(ExampleKind::Response),
            "event" => Some(ExampleKind::Event),
            _ => None,
        }
    }
}

fn round_trip<T: Serialize + DeserializeOwned>(v: &Value) -> Result<Value, String> {
    let typed: T = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    serde_json::to_value(&typed).map_err(|e| e.to_string())
}

fn round_trip_request<P: Serialize + DeserializeOwned>(v: &Value, name: &str) -> Result<Value, String> {
    let typed: Request<P> = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    if typed.method != name {
        return Err(format!("method is `{}`, the example is for `{name}`", typed.method));
    }
    serde_json::to_value(&typed).map_err(|e| e.to_string())
}

fn round_trip_response<R: Serialize + DeserializeOwned>(v: &Value) -> Result<Value, String> {
    round_trip::<Response<R>>(v)
}

fn round_trip_notification<P: Serialize + DeserializeOwned>(v: &Value, name: &str) -> Result<Value, String> {
    let typed: Notification<P> = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    if typed.method != name {
        return Err(format!("method is `{}`, the example is for `{name}`", typed.method));
    }
    serde_json::to_value(&typed).map_err(|e| e.to_string())
}

macro_rules! call {
    ($name:literal, $group:literal, $class:ident, [$($caller:ident),+], $lock:literal, $p:ty, $r:ty, $sum:literal) => {
        CallSpec {
            name: $name,
            group: $group,
            class: CallClass::$class,
            callers: &[$(CallerKind::$caller),+],
            family_lock: $lock,
            summary: $sum,
            request: |v| round_trip_request::<$p>(v, $name),
            response: |v| round_trip_response::<$r>(v),
        }
    };
}

macro_rules! note {
    ($name:literal, $kind:ident, $p:ty, $sum:literal) => {
        NotificationSpec {
            name: $name,
            kind: NotificationKind::$kind,
            summary: $sum,
            check: |v| round_trip_notification::<$p>(v, $name),
        }
    };
}

/// Every call of the door that is built in stage 1 or specified with a type. Section E of the spec.
pub static CALLS: &[CallSpec] = &[
    // E.1 session
    call!("hello", "session", Session, [OsUser, PinSession, LinkedDevice, ReadKey, Helper], false, HelloParams, HelloResult, "First call on every connection: versions and who you are."),
    call!("status.get", "session", Session, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, StatusResult, "Running state, versions, data folder, tracker health, helpers, last save."),
    call!("capabilities.get", "session", Session, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, CapabilitiesResult, "What this PC can do: yes, limited or no for each item."),
    call!("door.describe", "session", Session, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, DescribeResult, "The list of calls with their callers, for tools and prompts."),
    call!("service.stop", "session", Admin, [OsUser, PinSession], true, Empty, StopResult, "Save and stop the service."),
    // E.5 events
    call!("events.subscribe", "events", Events, [OsUser, PinSession, LinkedDevice, ReadKey], false, SubscribeParams, SubscribeResult, "Choose the events this connection receives."),
    // E.2 read
    call!("usage.today", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, UsageTodayParams, UsageTodayResult, "Today: screen time, goal progress, top apps, category split."),
    call!("usage.range", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, UsageRangeParams, UsageRangeResult, "Screen seconds for each day from a date to a date."),
    call!("usage.week", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, UsageWeekParams, UsageWeekResult, "A Monday to Sunday week with total, average and last week."),
    call!("usage.apps", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, UsageAppsParams, UsageAppsResult, "Top apps for a range of days."),
    call!("apps.icon", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, AppsIconParams, AppsIconResult, "The icon of one app as image bytes (base64), or found false."),
    call!("usage.sites", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, UsageSitesParams, UsageSitesResult, "Top websites for a range of days (when website tracking is on)."),
    call!("usage.sound", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, UsageSoundParams, UsageSoundResult, "Listening totals and sessions for a range of days."),
    call!("usage.days", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, UsageDaysParams, UsageDaysResult, "The facts of each day: first and last screen, breaks, longest stretch, the 24 hours, app switches, the goal."),
    call!("usage.timeline", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, UsageTimelineParams, UsageTimelineResult, "The active stretches of one day."),
    call!("focus.current", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, FocusCurrentResult, "The focus session that runs now, if any."),
    call!("focus.list", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, FocusListParams, FocusListResult, "Focus sessions in a range of days."),
    call!("import.state", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, ImportStateResult, "The state of the import of old data."),
    call!("update.status", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, UpdateStatusResult, "The state of the updater: current version, a newer version, the last check."),
    call!("rules.get", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, Rules, "Goal, app limits, break, wind-down, focus and hearing rules."),
    call!("settings.get", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, Settings, "The settings of the user."),
    call!("categories.get", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, CategoriesResult, "The category of each known app."),
    call!("alerts.recent", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, AlertsRecentParams, AlertsRecentResult, "The latest alerts, newest first."),
    call!("insights.list", "read", Read, [OsUser, PinSession], false, InsightsListParams, InsightsListResult, "The findings of the week with one action each (at most 3)."),
    call!("controls.get", "read", Read, [OsUser, PinSession, LinkedDevice, ReadKey], false, Empty, ControlsResult, "The five simple controls: a time limit, a block, a bedtime, a focus session and a break, each with one switch and one number."),
    call!("backup.inspect", "read", Read, [OsUser, PinSession], false, BackupInspectParams, BackupInspectResult, "Read the date, the version and the size of a backup file or folder, and whether it can be restored, without restoring it."),
    call!("dashboards.list", "read", Read, [OsUser, PinSession], false, Empty, DashboardsResult, "The dashboards that are kept, and which one is active."),
    call!("account.status", "read", Read, [OsUser, PinSession], false, Empty, AccountStatusResult, "The account of the paid sync on this PC: signed in or not, the plan, and how the sync is doing. It never calls the server."),
    call!("link.list", "read", Read, [OsUser, PinSession], false, Empty, LinkListResult, "The linked PCs and the ways."),
    call!("alias.list", "read", Read, [OsUser, PinSession, ReadKey], false, Empty, AliasListResult, "The alias groups and the open questions."),
    call!("dashboards.get", "read", Read, [OsUser, PinSession], false, DashboardsGetParams, DashboardsGetResult, "The file of one dashboard (the shell shows it in the locked box)."),
    // E.3 change
    call!("goal.set", "change", Change, [OsUser, PinSession, LinkedDevice], true, GoalSetParams, GoalRule, "Set or remove the daily screen time goal."),
    call!("limit.put", "change", Change, [OsUser, PinSession, LinkedDevice], true, LimitPutParams, LimitRule, "Create or replace the limit of one app."),
    call!("limit.delete", "change", Change, [OsUser, PinSession, LinkedDevice], true, LimitDeleteParams, LimitDeleteResult, "Remove the limit of one app."),
    call!("break.set", "change", Change, [OsUser, PinSession, LinkedDevice], true, BreakSetParams, BreakRule, "Change the break reminder."),
    call!("break.snooze", "change", Change, [OsUser, PinSession], false, Empty, BreakSnoozeResult, "Snooze the break reminder that waits."),
    call!("break.dismiss", "change", Change, [OsUser, PinSession], false, Empty, Empty, "Dismiss the break reminder that waits."),
    call!("winddown.set", "change", Change, [OsUser, PinSession, LinkedDevice], true, WindDownSetParams, WindDownRule, "Change the wind-down window."),
    call!("focus.start", "change", Change, [OsUser, PinSession, LinkedDevice], false, FocusStartParams, FocusStartResult, "Start a focus session."),
    call!("focus.stop", "change", Change, [OsUser, PinSession, LinkedDevice], false, Empty, FocusStopResult, "End the focus session that runs."),
    call!("focus.set", "change", Change, [OsUser, PinSession], true, FocusSetParams, FocusSettings, "Change the focus settings."),
    call!("focus.allow_app", "change", Change, [OsUser, PinSession], true, FocusAllowAppParams, FocusAllowAppResult, "Allow one app for the rest of the focus session."),
    call!("focus.back_to_work", "change", Change, [OsUser, PinSession], false, FocusBackToWorkParams, FocusBackToWorkResult, "Back to work: the distracting app warns again at once."),
    call!("category.set", "change", Change, [OsUser, PinSession], true, CategorySetParams, CategoryEntry, "Set the category of one app."),
    call!("hearing.set", "change", Change, [OsUser, PinSession, LinkedDevice], true, HearingSetParams, HearingSettings, "Change the hearing alert settings."),
    call!("settings.set", "change", Change, [OsUser, PinSession], true, SettingsSetParams, Settings, "Change settings."),
    call!("data.delete_range", "change", Change, [OsUser, PinSession], true, DataDeleteRangeParams, DeleteReport, "Delete the data of a range of days."),
    call!("data.delete_all", "change", Change, [OsUser, PinSession], true, DataDeleteParams, DeleteReport, "Delete all data of the user."),
    call!("data.forget_today", "change", Change, [OsUser, PinSession], true, DataDeleteParams, DeleteReport, "Delete today's data."),
    call!("data.export", "change", Change, [OsUser, PinSession], true, DataExportParams, DataExportResult, "Write an export to a folder that the caller names."),
    call!("data.export_for_pulse_2", "change", Change, [OsUser, PinSession], true, DataExportForPulse2Params, DataExportForPulse2Result, "Write the days that Pulse 3 tracked into the old Pulse 2 data folder."),
    call!("data.delete_pulse_2", "change", Change, [OsUser, PinSession], true, DataDeletePulse2Params, DeletePulse2Report, "Also delete my Pulse 2 data (a deliberate act of the person)."),
    call!("logs.export", "change", Change, [OsUser, PinSession], true, DataExportParams, DataExportResult, "Write the log files to a folder that the caller names, for a crash note."),
    call!("backup.create", "change", Change, [OsUser, PinSession], true, BackupCreateParams, BackupCreateResult, "Write a backup of the data (one zip file, or a folder) into a folder that the caller names."),
    call!("backup.restore", "change", Change, [OsUser, PinSession], true, BackupRestoreParams, BackupRestoreResult, "Restore a backup: the data of the backup replaces the data; the current data is kept as a safety copy."),
    call!("import.start", "change", Change, [OsUser, PinSession], true, Empty, ImportStartResult, "Start an import of old Pulse 2 data."),
    call!("import.light", "change", Change, [OsUser], false, ImportLightParams, ImportLightResult, "Move the data of the light version of this person into the file of the full version, and compare every day total."),
    call!("update.check", "change", Change, [OsUser, PinSession], false, Empty, UpdateStatusResult, "Look for a newer version now (in every update mode). The result comes as the event `update.changed`."),
    call!("update.install", "change", Change, [OsUser, PinSession], false, Empty, UpdateStatusResult, "Install the newer version: download it if needed, then hand over to the updater and restart."),
    call!("controls.set", "change", Change, [OsUser, PinSession, LinkedDevice], true, ControlsSetParams, ControlsResult, "Set one control: its switch, its number, and for a time limit or a block its target."),
    call!("limit.more_time", "change", Change, [OsUser, PinSession], true, LimitMoreTimeParams, LimitMoreTimeResult, "Take 5 more minutes for a reached limit, up to 1 hour in all a day for each limit."),
    call!("insights.act", "change", Change, [OsUser, PinSession], true, InsightsActParams, InsightsActResult, "Run the one action of an insight (the change call that it names)."),
    call!("insights.undo", "change", Change, [OsUser, PinSession], true, InsightsUndoParams, InsightsUndoResult, "Take back the last change of insights.act (the same week only)."),
    call!("insights.restore", "change", Change, [OsUser, PinSession], false, InsightsRestoreParams, InsightsRestoreResult, "Show a dismissed insight again."),
    call!("insights.dismiss", "change", Change, [OsUser, PinSession], false, InsightsDismissParams, InsightsDismissResult, "Hide an insight for 7 days."),
    call!("developer.set", "change", Change, [OsUser, PinSession], true, DeveloperSetParams, DeveloperSetResult, "Switch developer mode on or off. Off by default."),
    call!("keys.create", "change", Change, [OsUser, PinSession], true, KeysCreateParams, KeysCreateResult, "Make a read-only key. The key is shown once."),
    call!("keys.list", "change", Change, [OsUser, PinSession], true, Empty, KeysListResult, "List the read keys (never the keys) and the state of developer mode."),
    call!("keys.revoke", "change", Change, [OsUser, PinSession], true, KeysRevokeParams, KeysRevokeResult, "Remove a read key."),
    call!("dashboards.add", "change", Change, [OsUser, PinSession], true, DashboardsAddParams, DashboardInfo, "Keep the dashboard file that a person picked."),
    call!("dashboards.add_link", "change", Change, [OsUser, PinSession], true, DashboardsAddLinkParams, DashboardInfo, "Keep the dashboard file that the shell downloaded once from an address, after the person saw the source and the size and said yes."),
    call!("dashboards.approve", "change", Change, [OsUser, PinSession], true, DashboardsApproveParams, DashboardsResult, "Allow a dashboard that another PC sent, so that it can be shown on this PC."),
    call!("dashboards.propose", "change", Change, [OsUser, PinSession], true, DashboardsProposeParams, DashboardInfo, "Keep a dashboard file that an AI tool hands over. An `mcp` client gets `needs_confirm`: Pulse asks \"add this dashboard?\"."),
    call!("dashboards.activate", "change", Change, [OsUser, PinSession], true, DashboardsActivateParams, DashboardsResult, "Show one dashboard in the place of the main screen, or bring the main screen back (id null)."),
    call!("dashboards.remove", "change", Change, [OsUser, PinSession], true, DashboardsRemoveParams, DashboardsRemoveResult, "Delete one dashboard file."),
    // Linking (stage 6, E.3). `link.start` and `link.accept` are the pairing with a code: spec/linking.md sections 4.2 and 14.
    call!("link.start", "change", Change, [OsUser, PinSession], true, LinkStartParams, LinkStartResult, "Show a code of 8 letters and digits. The other PC types it within 10 minutes. The code works once."),
    call!("link.accept", "change", Change, [OsUser, PinSession], true, LinkAcceptParams, LinkMemberInfo, "Type the code that another PC shows. The answer comes when the two PCs are linked, or the link failed."),
    call!("link.remove", "change", Change, [OsUser, PinSession], true, LinkRemoveParams, LinkRemoveResult, "Remove a linked PC (or leave the group with this PC's own id)."),
    call!("link.way_set", "change", Change, [OsUser, PinSession], true, LinkWaySetParams, LinkWayInfo, "Switch a way (folder, home network) on or off."),
    // The account of the paid sync (stage 7). A sign-in or a sign-out is a person's act on the screen or the CLI.
    call!("account.sign_in", "change", Change, [OsUser, PinSession], true, AccountSignInParams, AccountStatusResult, "Start the sign-in of this PC to the account of the paid sync: the answer carries the 8 letters and the page to open."),
    call!("account.sign_out", "change", Change, [OsUser, PinSession], true, Empty, AccountStatusResult, "Sign this PC out of the account. The sync through the server stops and all data stays on the PC."),
    call!("alias.answer", "change", Change, [OsUser, PinSession], true, AliasAnswerParams, AliasGroup, "Say that some app keys are one app (or are not)."),
    // Family mode (stage 5, E.7). The PIN calls are for the faces of Pulse; no AI and no tool ever uses them (`is_family_call`).
    call!("pin.open", "change", Change, [OsUser], false, PinOpenParams, PinOpenResult, "A parent types the PIN: this connection becomes a PIN session, bound to the user."),
    call!("pin.close", "change", Change, [PinSession], false, Empty, Empty, "End the PIN session of this connection."),
    call!("family.set", "change", Change, [OsUser, PinSession], true, FamilySetParams, FamilyState, "Switch family mode on (with a PIN) or off, or change the PIN."),
    call!("family.users", "change", Change, [OsUser, PinSession], false, Empty, FamilyUsersResult, "The other accounts of this PC that an administrator may turn family mode on for."),
    call!("data.doctor", "admin", Admin, [OsUser, PinSession], false, Empty, DoctorResult, "Check the data file and its daily totals."),
    // E.4 confirm
    call!("confirm.answer", "confirm", Confirm, [OsUser, PinSession], true, ConfirmAnswerParams, ConfirmAnswerResult, "A person answers a change that an AI asked for."),
    call!("confirm.pending", "confirm", Confirm, [OsUser, PinSession], false, Empty, ConfirmPendingResult, "The confirm requests that wait."),
    // E.6 helper-only
    call!("helper.hello", "helper", Helper, [Helper], false, HelperHelloParams, HelperHelloResult, "The helper proves itself with its start token, or by its peer."),
    call!("sys.capabilities", "helper", Helper, [Helper], false, SysCapabilitiesParams, Empty, "The helper reports what the system part can do."),
    call!("sys.front_app", "helper", Helper, [Helper], false, SysFrontAppParams, Empty, "The front app changed."),
    call!("sys.idle_notice", "helper", Helper, [Helper], false, SysIdleNoticeParams, Empty, "The user was idle for a threshold, or input is back."),
    call!("sys.session", "helper", Helper, [Helper], false, SysSessionParams, Empty, "Lock, unlock, sleep, wake, sign-out, clock or zone change, remote session."),
    call!("sys.site", "helper", Helper, [Helper], false, SysSiteParams, Empty, "The helper read the address bar of the front browser: the host of the site, or no site."),
    call!("sys.app_icon", "helper", Helper, [Helper], false, SysAppIconParams, Empty, "The icon of an app, sent the first time the app is in front."),
    call!("sys.os_focus", "helper", Helper, [Helper], false, SysOsFocusParams, Empty, "The focus mode of the system was switched on or off."),
    call!("sys.sound", "helper", Helper, [Helper], false, SysSoundParams, Empty, "Sound level, playing flag, device and the apps that play."),
    call!("sys.alert_clicked", "helper", Helper, [Helper], false, SysAlertClickedParams, Empty, "A person clicked an alert."),
    call!("sys.tray_action", "helper", Helper, [Helper], false, SysTrayActionParams, Empty, "A person clicked an item of the tray menu."),
    call!("sys.safety_check", "helper", Helper, [Helper], false, SysSafetyCheckParams, Empty, "Front app and, where the system has a counter, idle seconds."),
    call!("sys.command_result", "helper", Helper, [Helper], false, SysCommandResultParams, Empty, "The result of a command from the service."),
    call!("sys.error", "helper", Helper, [Helper], false, SysErrorParams, Empty, "An item that the capability list said yes has failed."),
];

/// Every event and every command. Sections E.5 and E.6.
pub static NOTIFICATIONS: &[NotificationSpec] = &[
    note!("usage.changed", Event, UsageChanged, "Today's totals changed (at most once every 5 s)."),
    note!("front_app.changed", Event, FrontAppChanged, "The front app changed."),
    note!("session.changed", Event, SessionChanged, "The session became active, idle, locked or asleep."),
    note!("alert.raised", Event, AlertRaised, "An alert was raised."),
    note!("alert.cleared", Event, AlertCleared, "An alert ended."),
    note!("rules.changed", Event, RulesChanged, "A rule changed."),
    note!("settings.changed", Event, SettingsChanged, "A setting changed."),
    note!("capabilities.changed", Event, CapabilitiesChanged, "The capability list changed."),
    note!("helper.missing", Event, HelperMissing, "The helper of a session is gone."),
    note!("helper.back", Event, HelperBack, "The helper of a session is back."),
    note!("confirm.requested", Event, ConfirmRequested, "An AI asked for a change that a person must confirm."),
    note!("confirm.closed", Event, ConfirmClosed, "A confirm request was answered or expired."),
    note!("import.progress", Event, ImportProgress, "Progress of an import of old data."),
    note!("service.stopping", Event, ServiceStopping, "The service is about to stop."),
    note!("update.changed", Event, UpdateStatusResult, "The state of the updater changed."),
    note!("link.changed", Event, LinkChanged, "A PC was linked to this one."),
    note!("do.watch_idle", Command, DoWatchIdle, "Replace the list of idle thresholds."),
    note!("do.site_watch", Command, DoSiteWatch, "Turn the read of the address bar of the front browser on or off (website time)."),
    note!("do.os_focus_watch", Command, DoOsFocusWatch, "Turn the watch of the system's focus mode on or off."),
    note!("do.show_alert", Command, DoShowAlert, "Show an alert."),
    note!("do.clear_alert", Command, DoClearAlert, "Remove an alert."),
    note!("do.play_sound", Command, DoPlaySound, "Play a short system sound (a focus session ended)."),
    note!("do.minimize_app", Command, DoMinimizeApp, "Minimize an app."),
    note!("do.close_app", Command, DoCloseApp, "Close an app (stage 5)."),
    note!("do.tray_state", Command, DoTrayState, "Change the tray icon state and tooltip."),
    note!("do.screen_action", Command, DoScreenAction, "Lock the screen or grey it."),
    note!("do.poll", Command, DoPoll, "Report now: safety check or sound."),
];

pub fn find_call(name: &str) -> Option<&'static CallSpec> {
    CALLS.iter().find(|c| c.name == name)
}

pub fn find_notification(name: &str) -> Option<&'static NotificationSpec> {
    NOTIFICATIONS.iter().find(|n| n.name == name)
}

/// The list that `door.describe` returns.
pub fn describe_calls() -> Vec<CallInfo> {
    CALLS
        .iter()
        .filter(|c| !matches!(c.class, CallClass::Helper))
        .map(|c| CallInfo {
            name: c.name.to_string(),
            class: c.class,
            callers: c.callers.to_vec(),
            family_lock: c.family_lock,
            summary: c.summary.to_string(),
        })
        .collect()
}

/// What the service does with a call from a client kind (section E.4 and the client table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientRule {
    /// The call runs.
    Allowed,
    /// The call does not change anything. It returns `needs_confirm`.
    NeedsConfirm,
    /// The call is refused with `not_allowed`.
    Refused,
}

/// The rule for one client kind and one call. The caller check comes in addition to this.
pub fn client_rule(client: ClientKind, call: &CallSpec) -> ClientRule {
    use CallClass as C;
    use ClientKind as K;
    if call.name == "hello" {
        return ClientRule::Allowed;
    }
    // Developer mode and the keys are for the faces of Pulse only (section E.7): an AI, a dashboard or a tool never changes them.
    // An `mcp` client keeps the rule of every change call here (`NeedsConfirm`); the service refuses the four calls for it
    // before any confirm request is made (`mcp_refused`, `not_allowed`).
    if (is_developer_call(call.name) || is_family_call(call.name)) && !matches!(client, K::Mcp) {
        return match client {
            K::Tray | K::Screen | K::Cli => ClientRule::Allowed,
            _ => ClientRule::Refused,
        };
    }
    // The account changes are for the screen and the CLI only, as the linking changes are.
    if is_account_change(call.name) && !matches!(client, K::Mcp) {
        return match client {
            K::Screen | K::Cli => ClientRule::Allowed,
            _ => ClientRule::Refused,
        };
    }
    // Linking changes are for the screen and the CLI only (spec/linking.md section 14). An `mcp` client is refused before any
    // confirm request is made (`mcp_refused`).
    if is_link_change(call.name) && !matches!(client, K::Mcp) {
        return match client {
            K::Screen | K::Cli => ClientRule::Allowed,
            _ => ClientRule::Refused,
        };
    }
    // A dashboard (a file from anywhere, in the locked box) may use the allow-list only.
    if matches!(client, K::Dashboard) && !dashboard_may_call(call) {
        return ClientRule::Refused;
    }
    match (client, call.class) {
        (K::Unknown, _) | (_, C::Unknown) => ClientRule::Refused,
        (K::Helper, C::Helper) => ClientRule::Allowed,
        (K::Helper, _) | (_, C::Helper) => ClientRule::Refused,
        (K::Tray | K::Screen | K::Cli, C::Session | C::Read | C::Change | C::Events | C::Confirm) => ClientRule::Allowed,
        (K::Tray | K::Cli, C::Admin) => ClientRule::Allowed,
        (K::Screen, C::Admin) => ClientRule::Refused,
        (K::Mcp, C::Session | C::Read | C::Events) => ClientRule::Allowed,
        (K::Mcp, C::Change) => ClientRule::NeedsConfirm,
        (K::Mcp, C::Confirm | C::Admin) => ClientRule::Refused,
        (K::Dashboard | K::Tool, C::Session | C::Read | C::Events) => ClientRule::Allowed,
        (K::Dashboard | K::Tool, C::Change | C::Confirm | C::Admin) => ClientRule::Refused,
    }
}

/// The calls that make developer mode and the read keys. No `tool` may use them, also with developer mode on.
pub fn is_developer_call(name: &str) -> bool {
    matches!(name, "developer.set" | "keys.create" | "keys.list" | "keys.revoke")
}

/// The calls of family mode: the PIN and the switch. For the faces of Pulse only: an AI or a tool never opens a PIN session,
/// and developer mode does not change that.
pub fn is_family_call(name: &str) -> bool {
    matches!(name, "pin.open" | "pin.close" | "family.set" | "family.users")
}

/// With developer mode on, a `tool` client may use a change call (section E.7), except the calls of developer mode itself.
pub fn tool_may_change_in_developer_mode(call: &CallSpec) -> bool {
    call.class == CallClass::Change && !is_developer_call(call.name) && !is_link_change(call.name) && !is_account_change(call.name) && !is_family_call(call.name)
}

/// Change calls that an `mcp` client may not even ask for (no confirm flow): a dashboard is added by `dashboards.propose` only,
/// and only a person shows or removes one. Developer mode and the keys and family mode are for a person too.
pub fn mcp_refused(name: &str) -> bool {
    matches!(name, "dashboards.add" | "dashboards.add_link" | "dashboards.approve" | "dashboards.activate" | "dashboards.remove")
        || is_developer_call(name)
        || is_link_change(name)
        || is_account_change(name)
        || is_family_call(name)
}

/// The change calls of linking. An AI tool never links or unlinks a PC: after a confirm the code would go back to the AI
/// (spec/linking.md section 14). With developer mode on a `tool` may not either.
pub fn is_link_change(name: &str) -> bool {
    matches!(name, "link.start" | "link.accept" | "link.remove" | "link.way_set")
}

/// The change calls of the account. An AI tool never signs a PC in or out (spec/sync-server.md section 3): the sign-in is a
/// person's act on the website and the screen.
pub fn is_account_change(name: &str) -> bool {
    matches!(name, "account.sign_in" | "account.sign_out")
}

/// The two allow-lists of the forwarder inside the screen shell (section E.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwarderProfile {
    /// The main screen: read and change calls.
    MainScreen,
    /// A dashboard in the locked box: read calls only.
    Dashboard,
}

/// The allow-list of a dashboard: `usage.*`, `focus.*`, `rules.get`, `categories.get`, `alerts.recent`, `apps.icon`, the session calls and the
/// events. Only a call of the class session, read or events can pass. `account.status`, `link.list`, `dashboards.get` and the
/// rest of the read calls are refused: a dashboard from the internet must not read the sign-in code, PC labels or other dashboards.
pub fn dashboard_may_call(call: &CallSpec) -> bool {
    match call.class {
        CallClass::Session | CallClass::Events => true,
        CallClass::Read => call.name.starts_with("usage.") || call.name.starts_with("focus.") || matches!(call.name, "rules.get" | "categories.get" | "alerts.recent" | "apps.icon"),
        _ => false,
    }
}

pub fn forwarder_allows(profile: ForwarderProfile, name: &str) -> bool {
    let Some(call) = find_call(name) else { return false };
    match profile {
        ForwarderProfile::MainScreen => {
            matches!(call.class, CallClass::Session | CallClass::Read | CallClass::Change | CallClass::Confirm | CallClass::Events)
        }
        ForwarderProfile::Dashboard => dashboard_may_call(call),
    }
}

/// The events that a dashboard in the locked box may subscribe to.
pub fn dashboard_may_subscribe(topic: Topic) -> bool {
    !matches!(topic, Topic::ConfirmRequested | Topic::ConfirmClosed | Topic::ImportProgress | Topic::ServiceStopping | Topic::HelperMissing | Topic::HelperBack | Topic::LinkChanged | Topic::Unknown)
}

/// Read an example from the spec and write it back. This is the check of the round-trip test.
///
/// `name` is the call or event name. The name `error` with kind `Response` is the error example.
pub fn check_example(name: &str, kind: ExampleKind, example: &Value) -> Result<Value, String> {
    if name == "error" {
        return match kind {
            ExampleKind::Response => {
                let back = round_trip::<ErrorResponse>(example)?;
                let typed: ErrorResponse = serde_json::from_value(example.clone()).map_err(|e| e.to_string())?;
                if !typed.error.is_consistent() {
                    return Err("the error code number does not match the error name".to_string());
                }
                Ok(back)
            }
            _ => Err("`error` has only a response example".to_string()),
        };
    }
    match kind {
        ExampleKind::Request | ExampleKind::Response => {
            let call = find_call(name).ok_or_else(|| format!("no type for call `{name}`"))?;
            if kind == ExampleKind::Request {
                (call.request)(example)
            } else {
                (call.response)(example)
            }
        }
        ExampleKind::Event => {
            let note = find_notification(name).ok_or_else(|| format!("no type for event `{name}`"))?;
            (note.check)(example)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> = CALLS.iter().map(|c| c.name).collect();
        names.extend(NOTIFICATIONS.iter().map(|n| n.name));
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "a call or event name is used twice");
    }

    #[test]
    fn every_topic_has_an_event_and_back() {
        for topic in Topic::ALL {
            let n = find_notification(topic.wire_name()).expect("a topic has no event type");
            assert_eq!(n.kind, NotificationKind::Event);
        }
        let events = NOTIFICATIONS.iter().filter(|n| n.kind == NotificationKind::Event).count();
        assert_eq!(events, Topic::ALL.len());
    }

    #[test]
    fn an_mcp_change_never_runs_directly() {
        for call in CALLS {
            if mcp_refused(call.name) {
                continue;
            }
            let rule = client_rule(ClientKind::Mcp, call);
            match call.class {
                CallClass::Change => assert_eq!(rule, ClientRule::NeedsConfirm, "{}", call.name),
                CallClass::Confirm | CallClass::Admin | CallClass::Helper => assert_eq!(rule, ClientRule::Refused, "{}", call.name),
                _ => {}
            }
        }
    }

    #[test]
    fn only_tray_screen_and_cli_may_answer_a_confirm() {
        let answer = find_call("confirm.answer").unwrap();
        for kind in ClientKind::ALL {
            let allowed = client_rule(*kind, answer) == ClientRule::Allowed;
            let expected = matches!(kind, ClientKind::Tray | ClientKind::Screen | ClientKind::Cli);
            assert_eq!(allowed, expected, "{kind:?}");
        }
    }

    #[test]
    fn a_dashboard_can_only_read() {
        for call in CALLS {
            if forwarder_allows(ForwarderProfile::Dashboard, call.name) {
                assert!(matches!(call.class, CallClass::Session | CallClass::Read | CallClass::Events), "{}", call.name);
            }
            if matches!(call.class, CallClass::Change | CallClass::Confirm | CallClass::Admin | CallClass::Helper) {
                assert!(!forwarder_allows(ForwarderProfile::Dashboard, call.name), "{}", call.name);
                assert_eq!(client_rule(ClientKind::Dashboard, call), ClientRule::Refused, "{}", call.name);
            }
        }
    }

    #[test]
    fn a_dashboard_has_the_allow_list_only() {
        for name in ["usage.today", "usage.timeline", "focus.current", "focus.list", "rules.get", "categories.get", "alerts.recent", "apps.icon", "status.get", "door.describe", "events.subscribe"] {
            assert!(forwarder_allows(ForwarderProfile::Dashboard, name), "{name}");
            assert_eq!(client_rule(ClientKind::Dashboard, find_call(name).expect("call")), ClientRule::Allowed, "{name}");
        }
        for name in ["account.status", "link.list", "backup.inspect", "dashboards.get", "dashboards.list", "settings.get", "alias.list", "insights.list", "controls.get", "import.state", "update.status", "focus.start", "service.stop"] {
            assert!(!forwarder_allows(ForwarderProfile::Dashboard, name), "{name}");
            assert_eq!(client_rule(ClientKind::Dashboard, find_call(name).expect("call")), ClientRule::Refused, "{name}");
        }
    }

    #[test]
    fn helper_calls_are_for_the_helper_only() {
        for call in CALLS {
            if call.class == CallClass::Helper {
                assert_eq!(call.callers, &[CallerKind::Helper], "{}", call.name);
            } else if call.name != "hello" {
                assert!(!call.callers.contains(&CallerKind::Helper), "{}", call.name);
            }
        }
    }

    #[test]
    fn a_read_key_can_only_read() {
        for call in CALLS {
            if call.callers.contains(&CallerKind::ReadKey) {
                assert!(matches!(call.class, CallClass::Session | CallClass::Read | CallClass::Events), "{}", call.name);
            }
        }
    }

    #[test]
    fn error_codes_have_distinct_numbers() {
        let mut numbers: Vec<i32> = ErrorCodeAll::numbers();
        let count = numbers.len();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), count);
    }

    struct ErrorCodeAll;
    impl ErrorCodeAll {
        fn numbers() -> Vec<i32> {
            crate::error::ErrorCode::ALL.iter().map(|c| c.number()).collect()
        }
    }
}
