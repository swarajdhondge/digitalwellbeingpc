//! The `pulse` commands: the same commands, words and exit codes as 2.x, in English, asking the door of the service
//! for every number. The command line never reads the data file and never starts the service by itself: only
//! `pulse start` starts it. With no service, a data command says so, exits with code 2 and creates nothing.

mod controls;

use crate::door::{version, Backend, CallError, ConnectError, Door, LaunchError};
use crate::fmt::{self, Civil};
use crate::texts;
use pulse_types::read::{UsageAppsResult, UsageTodayResult, UsageWeekResult};
use pulse_types::session::StatusResult;
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

/// Linking PCs: parked for 3.1. Off unless the cargo feature `linking` is on, as in pulse-service.
pub const LINKING_ON: bool = cfg!(feature = "linking");
/// The account of the paid sync: parked for 3.1. Off unless the cargo feature `accounts` is on.
pub const ACCOUNTS_ON: bool = cfg!(feature = "accounts");

pub const OK: i32 = 0;
pub const ERROR: i32 = 1;
/// A data command with no service: there is no data to show (2.x: no data file).
pub const NO_DATA: i32 = 2;

const BAR_WIDTH: usize = 24;
const DEFAULT_WAIT: Duration = Duration::from_secs(15);
/// The code of a sign-in lives 10 minutes (spec/sync-server.md 3); `pulse account sign-in` waits a little longer for the end.
const SIGN_IN_WAIT: Duration = Duration::from_secs(11 * 60);

/// The text key of a plan state of the server (`account.status`, `plan.state`).
fn account_plan_key(state: &str) -> &'static str {
    match state {
        "trial" => "Account_Plan_trial",
        "active" => "Account_Plan_active",
        "past_due" => "Account_Plan_past_due",
        "ended" => "Account_Plan_ended",
        _ => "Account_Plan_none",
    }
}

/// The text key of how the sync is doing, or none while it is off.
fn account_sync_key(sync: &str) -> Option<&'static str> {
    match sync {
        "ok" => Some("Account_Sync_ok"),
        "connecting" => Some("Account_Sync_connecting"),
        "down" => Some("Account_Sync_down"),
        "plan_required" => Some("Account_Sync_plan_required"),
        "version_too_old" => Some("Account_Sync_version_too_old"),
        _ => None,
    }
}

/// The text key of why a sign-in or an account ended.
fn account_ended_key(ended: &str) -> Option<&'static str> {
    match ended {
        "refused" => Some("Account_Ended_refused"),
        "expired" => Some("Account_Ended_expired"),
        "unreachable" => Some("Account_Ended_unreachable"),
        "removed" => Some("Account_Ended_removed"),
        "signed_out_by_server" => Some("Account_Ended_signed_out_by_server"),
        "clone" => Some("Account_Ended_clone"),
        _ => None,
    }
}

/// One run of the command line.
pub struct CliApp<'a> {
    backend: &'a dyn Backend,
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    color: bool,
    /// How long `start` and `stop` wait (15 seconds, as 2.x).
    wait: Duration,
    poll: Duration,
}

impl<'a> CliApp<'a> {
    pub fn new(backend: &'a dyn Backend, out: &'a mut dyn Write, err: &'a mut dyn Write, color: bool) -> CliApp<'a> {
        CliApp { backend, out, err, color, wait: DEFAULT_WAIT, poll: Duration::from_millis(250) }
    }

    /// A shorter wait for `start` and `stop` (the tests).
    pub fn with_wait(mut self, wait: Duration, poll: Duration) -> CliApp<'a> {
        self.wait = wait;
        self.poll = poll;
        self
    }

    pub fn run(&mut self, args: &[String]) -> i32 {
        // Until a connection reads the setting, the words follow the system.
        texts::set_current(&self.backend.system_language());
        let command = args.first().map_or_else(|| "help".to_string(), |c| c.to_lowercase());
        let options: Vec<String> = args.iter().skip(1).cloned().collect();

        // `pulse today --help` and the like show the help instead of an error.
        if options.iter().any(|o| matches!(o.as_str(), "-h" | "--help" | "/?")) {
            return self.help();
        }
        match command.as_str() {
            "help" | "-h" | "--help" | "/?" => self.help(),
            "version" | "--version" | "-v" => match self.only_json(&command, &options) {
                Ok(json) => self.version(json),
                Err(code) => code,
            },
            "status" => match self.only_json(&command, &options) {
                Ok(true) => self.with_door(|me, door| match me.ask::<StatusResult>(door, "status.get", json!({})) {
                    Ok((raw, _)) => me.print_json(&raw),
                    Err(code) => code,
                }),
                Ok(false) => self.status(),
                Err(code) => code,
            },
            "today" | "week" => match self.only_json(&command, &options) {
                Ok(json) => self.with_door(|me, door| if command == "today" { me.today(door, json) } else { me.week(door, json) }),
                Err(code) => code,
            },
            "apps" => self.apps(&options),
            "export" => self.export(&options),
            "controls" => self.controls(&options),
            "limit" => self.limit(&options),
            "bedtime" => self.bedtime(&options),
            "break" => self.break_reminder(&options),
            "focus" => self.focus(&options),
            "insights" => self.insights(&options),
            "confirm" => self.confirm(&options),
            "link" if LINKING_ON => self.link(&options),
            "account" if ACCOUNTS_ON => self.account(&options),
            "link" | "account" => self.fail(texts::get("Cli_NotInThisVersion")),
            "start" => self.no_options(&command, &options).unwrap_or_else(|| self.start()),
            "stop" => self.no_options(&command, &options).unwrap_or_else(|| self.stop()),
            _ => self.fail(texts::format("Cli_UnknownCommand", &[&args[0]])),
        }
    }

    // ---------------- commands ----------------

    fn help(&mut self) -> i32 {
        self.line(&texts::get("Cli_Usage"));
        self.line("");
        self.line(&texts::get("Cli_CommandsHeader"));
        for (name, key) in [
            ("status", "Cli_Help_Status"),
            ("today", "Cli_Help_Today"),
            ("week", "Cli_Help_Week"),
            ("apps", "Cli_Help_Apps"),
            ("export", "Cli_Help_ExportForPulse2"),
            ("controls", "Cli_Help_Controls"),
            ("limit", "Cli_Help_Limit"),
            ("bedtime", "Cli_Help_Bedtime"),
            ("break", "Cli_Help_Break"),
            ("focus", "Cli_Help_Focus"),
            ("insights", "Cli_Help_Insights"),
            ("confirm", "Cli_Help_Confirm"),
            ("link", "Cli_Help_Link"),
            ("account", "Cli_Help_Account"),
            ("start", "Cli_Help_Start"),
            ("stop", "Cli_Help_Stop"),
            ("mcp", "Cli_Help_Mcp"),
            ("version", "Cli_Help_Version"),
            ("help", "Cli_Help_Help"),
        ] {
            if (name == "link" && !LINKING_ON) || (name == "account" && !ACCOUNTS_ON) {
                continue;
            }
            self.line(&format!("  {name:<9}{}", texts::get(key)));
        }
        self.line("");
        self.line(&texts::get("Cli_HelpFooter"));
        OK
    }

    /// `pulse version` prints the version of this program. With `--json` it also prints the version of the service that
    /// answers on the door (null when none runs): after an update both show the new number.
    fn version(&mut self, json: bool) -> i32 {
        let program = version();
        if !json {
            self.line(&format!("pulse {program}"));
            return OK;
        }
        let service = match self.backend.connect() {
            Ok(mut door) => match self.ask::<StatusResult>(&mut *door, "status.get", json!({})) {
                Ok((_, s)) => Some(s.service_version),
                Err(code) => return code,
            },
            Err(ConnectError::NotRunning) => None,
            Err(e) => return self.connect_failed(e),
        };
        self.print_json(&json!({ "program": program, "service": service }))
    }

    fn status(&mut self) -> i32 {
        match self.backend.connect() {
            Ok(mut door) => {
                self.apply_language_setting();
                let status: StatusResult = match self.ask(&mut *door, "status.get", json!({})) {
                    Ok((_, s)) => s,
                    Err(code) => return code,
                };
                let recording = status.helpers.iter().any(|h| h.present);
                if recording {
                    self.colored(&texts::get("Cli_StatusRecording"), GREEN);
                } else {
                    self.colored(&texts::get("Cli_StatusNoHelper"), YELLOW);
                }
                self.line(&texts::format("Settings_VersionFormat", &[&status.service_version]));
                self.line(&texts::format("Cli_DataFolder", &[&status.data_folder]));
                if let Some(saved) = &status.last_saved {
                    self.line(&texts::format("Cli_LastSaved", &[&fmt::when(saved, now_utc_ms())]));
                }
                OK
            }
            Err(ConnectError::NotRunning) => {
                self.colored(&texts::get("Cli_StatusNotRunning"), YELLOW);
                self.line(&texts::format("Settings_VersionFormat", &[&version()]));
                match self.backend.data_dir() {
                    Ok(dir) => self.line(&texts::format("Cli_DataFolder", &[&dir.to_string_lossy()])),
                    Err(why) => return self.fail(texts::format("Cli_Failed", &[&why])),
                }
                self.line(&texts::get("Cli_StartHint"));
                OK
            }
            Err(e) => self.connect_failed(e),
        }
    }

    fn today(&mut self, door: &mut dyn Door, json: bool) -> i32 {
        let (raw, today): (Value, UsageTodayResult) = match self.ask(door, "usage.today", json!({})) {
            Ok(v) => v,
            Err(code) => return code,
        };
        if json {
            return self.print_json(&raw);
        }
        let date = Civil::parse(today.day.as_str()).map_or_else(|| today.day.as_str().to_string(), Civil::long);
        self.title(&format!("{} · {date}", texts::get("Common_Today")));
        let screen = u64::from(today.screen_seconds);
        self.line(&format!("{}: {}", texts::get("Common_ScreenTime"), fmt::compact(screen)));
        if let Some(goal) = today.goal.as_ref().filter(|g| g.goal_minutes > 0) {
            let percent = goal.percent.to_string();
            self.line(&if goal.over {
                texts::format("Goal_ProgressOver", &[&percent, &fmt::compact(u64::from(goal.over_seconds))])
            } else {
                texts::format("Goal_ProgressOf", &[&percent, &fmt::compact(u64::from(goal.goal_minutes) * 60)])
            });
        }
        self.line("");
        self.title(&texts::get("Cli_TopAppsToday"));
        let rows: Vec<(String, u64)> = today.top_apps.iter().take(5).map(|a| (a.name.clone(), u64::from(a.seconds))).collect();
        self.app_rows(&rows);
        OK
    }

    fn week(&mut self, door: &mut dyn Door, json: bool) -> i32 {
        let (raw, week): (Value, UsageWeekResult) = match self.ask(door, "usage.week", json!({})) {
            Ok(v) => v,
            Err(code) => return code,
        };
        if json {
            return self.print_json(&raw);
        }
        self.title(&format!("{} · {}", texts::get("Cli_ThisWeek"), range(&week.week_start.as_str(), &week.week_end.as_str())));
        // Only the colour needs to know which day is today.
        let today = if self.color {
            self.ask::<UsageTodayResult>(door, "usage.today", json!({})).ok().map(|(_, t)| t.day.as_str().to_string())
        } else {
            None
        };
        let days: Vec<(String, u64, bool)> = week
            .days
            .iter()
            .map(|d| {
                let label = Civil::parse(d.day.as_str()).map_or_else(|| d.day.as_str().to_string(), Civil::short_weekday);
                (label, u64::from(d.screen_seconds), today.as_deref() == Some(d.day.as_str()))
            })
            .collect();
        let max = days.iter().map(|d| d.1).max().unwrap_or(0).max(1);
        let label_width = days.iter().map(|d| fmt::display_width(&d.0)).max().unwrap_or(0);
        for (label, seconds, is_today) in &days {
            let value = fmt::compact(*seconds);
            let mut line = format!("  {}  {value:<8} ", fmt::pad_right(label, label_width));
            line.push_str(&self.bar(*seconds as f64 / max as f64, *is_today));
            self.line(&line);
        }
        self.line("");
        let average = week.average_seconds.max(0.0) as u64;
        self.line(&texts::format("Cli_WeekTotal", &[&fmt::compact(u64::from(week.total_seconds)), &fmt::compact(average)]));

        // Nothing recorded last week (the first week with Pulse): there is nothing to compare.
        if week.last_week_seconds > 0 {
            let change = week.change_percent;
            self.line(&if change.abs() < 1.0 {
                texts::get("Dashboard_SameAsLastWeek")
            } else {
                texts::format("Dashboard_WeeklyChange", &[if week.improved { "↓" } else { "↑" }, &fmt::f0(change)])
            });
        }
        OK
    }

    fn apps(&mut self, options: &[String]) -> i32 {
        let (mut week, mut json, mut count) = (false, false, 10i32);
        let mut i = 0;
        while i < options.len() {
            let option = options[i].to_lowercase();
            if option == "--week" || option == "-w" {
                week = true;
            } else if option == "--json" {
                json = true;
            } else if option == "-n" || option == "--top" {
                match options.get(i + 1).and_then(|n| n.parse::<i32>().ok()).filter(|n| *n >= 1) {
                    Some(n) => count = n.min(100),
                    None => return self.fail(texts::format("Cli_BadNumber", &[&options[i]])),
                }
                i += 1;
            } else {
                return self.fail(texts::format("Cli_BadOption", &[&options[i], "apps"]));
            }
            i += 1;
        }
        self.with_door(|me, door| {
            // The days: this week, or today (the day comes from the service, so the command needs no clock or zone).
            let (from, to) = if week {
                match me.ask::<UsageWeekResult>(door, "usage.week", json!({})) {
                    Ok((_, w)) => (w.week_start.as_str().to_string(), w.week_end.as_str().to_string()),
                    Err(code) => return code,
                }
            } else {
                match me.ask::<UsageTodayResult>(door, "usage.today", json!({})) {
                    Ok((_, t)) => (t.day.as_str().to_string(), t.day.as_str().to_string()),
                    Err(code) => return code,
                }
            };
            let (raw, apps): (Value, UsageAppsResult) = match me.ask(door, "usage.apps", json!({ "from": from, "to": to, "top": count })) {
                Ok(v) => v,
                Err(code) => return code,
            };
            if json {
                return me.print_json(&raw);
            }
            if week {
                me.title(&format!("{} · {}", texts::get("Cli_TopAppsWeek"), range(&from, &to)));
            } else {
                me.title(&texts::get("Cli_TopAppsToday"));
            }
            let rows: Vec<(String, u64)> = apps.apps.iter().map(|a| (a.name.clone(), u64::from(a.seconds))).collect();
            me.app_rows(&rows);
            OK
        })
    }

    /// `pulse export --for-pulse-2 [--to <folder>] [--from <date>] [--dry-run]` (data-format 8.1).
    fn export(&mut self, options: &[String]) -> i32 {
        let (mut for_pulse_2, mut dry_run) = (false, false);
        let mut params = serde_json::Map::new();
        let mut i = 0;
        while i < options.len() {
            let option = options[i].to_lowercase();
            match option.as_str() {
                "--for-pulse-2" => for_pulse_2 = true,
                "--dry-run" => dry_run = true,
                "--to" | "--from" => {
                    let Some(value) = options.get(i + 1) else { return self.fail(texts::format("Cli_BadOption", &[&options[i], "export"])) };
                    if option == "--from" && pulse_types::model::LocalDate::new(value).is_err() {
                        return self.fail(texts::format("Cli_BadDate", &[value]));
                    }
                    params.insert(option.trim_start_matches("--").to_string(), json!(value));
                    i += 1;
                }
                _ => return self.fail(texts::format("Cli_BadOption", &[&options[i], "export"])),
            }
            i += 1;
        }
        if !for_pulse_2 {
            return self.fail(texts::get("Cli_ExportNeedsFor"));
        }
        if dry_run {
            params.insert("dry_run".to_string(), json!(true));
        }
        self.with_door(|me, door| {
            if !dry_run {
                me.line(&texts::get("Cli_ExportPlain"));
            }
            let (_, r): (Value, pulse_types::change::DataExportForPulse2Result) = match me.ask(door, "data.export_for_pulse_2", Value::Object(params)) {
                Ok(v) => v,
                Err(code) => return code,
            };
            let (w, s, n) = (r.written.to_string(), r.skipped_overlap.to_string(), r.not_written.to_string());
            if r.dry_run {
                me.line(&texts::format("Cli_ExportDryRun", &[&w, &s, &n]));
            } else if r.written == 0 {
                me.line(&texts::get("Cli_ExportNothing"));
            } else {
                me.line(&texts::format("Cli_ExportDone", &[&w, &s, &n, &r.target]));
                if let Some(copy) = &r.undo_copy {
                    me.line(&texts::format("Cli_ExportUndo", &[copy]));
                }
            }
            OK
        })
    }

    fn start(&mut self) -> i32 {
        match self.backend.connect() {
            Ok(_) => {
                self.line(&texts::get("Cli_AlreadyRunning"));
                return OK;
            }
            Err(ConnectError::NotRunning) => {}
            Err(e) => return self.connect_failed(e),
        }
        let mut launched = match self.backend.launch_service() {
            Ok(l) => l,
            Err(LaunchError::NotFound) => return self.fail(texts::get("Cli_AppNotFound")),
            Err(LaunchError::Failed(why)) => return self.fail(texts::format("Cli_StartFailed", &[&why])),
        };
        self.line(&texts::get("Cli_Starting"));
        let begin = Instant::now();
        loop {
            match self.backend.connect() {
                Ok(_) => break,
                Err(ConnectError::NotRunning) => {}
                Err(e) => return self.connect_failed(e),
            }
            if let Some(why) = launched.failed() {
                return self.fail(texts::format("Cli_StartFailed", &[&why]));
            }
            if begin.elapsed() >= self.wait {
                return self.fail(texts::format("Cli_StartTimeout", &[&self.wait.as_secs().to_string()]));
            }
            std::thread::sleep(self.poll);
        }
        self.colored(&texts::get("Cli_StatusRecording"), GREEN);
        OK
    }

    fn stop(&mut self) -> i32 {
        let mut door = match self.backend.connect() {
            Ok(d) => d,
            Err(ConnectError::NotRunning) => {
                self.line(&texts::get("Cli_StatusNotRunning"));
                return OK;
            }
            Err(e) => return self.connect_failed(e),
        };
        self.line(&texts::get("Cli_Stopping"));
        match door.call("service.stop", json!({})) {
            Ok(_) => {}
            Err(e) if e.is("not_allowed") || e.is("unknown_method") => return self.fail(texts::get("Cli_StopUnsupported")),
            Err(e) => return self.call_failed(&e),
        }
        drop(door);
        let begin = Instant::now();
        loop {
            match self.backend.connect() {
                Err(ConnectError::NotRunning) => break,
                Err(e @ ConnectError::Refused(_)) => return self.connect_failed(e),
                // The door answers or closes while the service ends (a `hello` that is cut off is not a fault now).
                Err(ConnectError::Failed(_)) | Ok(_) => {}
            }
            if begin.elapsed() >= self.wait {
                return self.fail(texts::format("Cli_StopTimeout", &[&self.wait.as_secs().to_string()]));
            }
            std::thread::sleep(self.poll);
        }
        self.line(&texts::get("Cli_Stopped"));
        OK
    }

    /// `pulse link`: the same four things as the screen, with the same calls (spec/linking.md section 14).
    ///   pulse link                      the linked PCs
    ///   pulse link show [--kind K]      shows a code to type on the other PC (K: self, child or parent; default self)
    ///   pulse link <code> [--kind K]    types the code that the other PC shows
    ///   pulse link remove <id>          removes a linked PC (the id is the one that `pulse link` prints)
    fn link(&mut self, options: &[String]) -> i32 {
        let mut words: Vec<&str> = Vec::new();
        let mut kind = "self".to_string();
        let mut it = options.iter();
        while let Some(o) = it.next() {
            if o == "--kind" {
                match it.next() {
                    Some(k) if matches!(k.as_str(), "self" | "child" | "parent") => kind = k.clone(),
                    _ => return self.fail(texts::get("Cli_LinkUsage")),
                }
            } else if o.starts_with("--") {
                return self.fail(texts::format("Cli_BadOption", &[o, "link"]));
            } else {
                words.push(o);
            }
        }
        match words.as_slice() {
            [] => self.with_door(|me, door| me.link_list(door)),
            ["show"] => self.with_door(|me, door| me.link_show(door, &kind)),
            ["remove", id] => {
                let id = id.to_string();
                self.with_door(|me, door| match me.ask::<Value>(door, "link.remove", json!({ "member": id })) {
                    Ok(_) => {
                        me.line(&texts::get("Cli_LinkRemoved"));
                        OK
                    }
                    Err(code) => code,
                })
            }
            [code] if *code != "remove" && *code != "show" => {
                let code = code.to_uppercase();
                self.with_door(|me, door| match me.ask::<Value>(door, "link.accept", json!({ "code": code, "kind": kind })) {
                    Ok((_, member)) => {
                        let label = member["label"].as_str().unwrap_or("").to_string();
                        me.line(&texts::format("Cli_LinkDone", &[&label]));
                        OK
                    }
                    Err(code) => code,
                })
            }
            _ => self.fail(texts::get("Cli_LinkUsage")),
        }
    }

    /// `pulse account`: the account of the paid sync, with the same calls as the screen.
    ///   pulse account            the state of the account on this PC (it never calls the server)
    ///   pulse account sign-in    starts the sign-in, prints the page and the code, and waits until the person has added this PC
    ///   pulse account sign-out   signs this PC out (all data stays)
    fn account(&mut self, options: &[String]) -> i32 {
        let words: Vec<&str> = options.iter().map(String::as_str).collect();
        match words.as_slice() {
            [] | ["status"] => self.with_door(|me, door| match me.ask::<Value>(door, "account.status", json!({})) {
                Ok((_, st)) => me.account_lines(&st),
                Err(code) => code,
            }),
            ["sign-in"] => self.with_door(|me, door| me.account_sign_in(door)),
            ["sign-out"] => self.with_door(|me, door| match me.ask::<Value>(door, "account.sign_out", json!({})) {
                Ok(_) => {
                    me.line(&texts::get("Cli_AccountOut"));
                    OK
                }
                Err(code) => code,
            }),
            _ => self.fail(texts::get("Cli_AccountUsage")),
        }
    }

    fn account_lines(&mut self, st: &Value) -> i32 {
        if st["available"] != true {
            self.line(&texts::get("Account_NotYet"));
            return OK;
        }
        match st["state"].as_str() {
            Some("signed_in") => {
                self.line(&texts::get("Account_SignedIn"));
                if let Some(p) = st["plan"]["state"].as_str() {
                    self.line(&texts::format("Account_Plan", &[&texts::get(account_plan_key(p))]));
                }
                if let Some(k) = st["sync"].as_str().and_then(account_sync_key) {
                    self.line(&texts::get(k));
                }
                if let Some(n) = st["pcs"].as_u64() {
                    self.line(&texts::format("Account_Pcs", &[&n.to_string()]));
                }
            }
            Some("signing_in") => self.line(&texts::get("Account_Waiting")),
            _ => {
                self.line(&texts::get("Cli_AccountNone"));
                if let Some(k) = st["ended"].as_str().and_then(account_ended_key) {
                    self.line(&texts::get(k));
                }
            }
        }
        OK
    }

    fn account_sign_in(&mut self, door: &mut dyn Door) -> i32 {
        let (_, mut st) = match self.ask::<Value>(door, "account.sign_in", json!({})) {
            Ok(v) => v,
            Err(code) => return code,
        };
        let begin = Instant::now();
        let mut shown = false;
        loop {
            if !shown {
                if let Some(code) = st["sign_in"]["user_code"].as_str() {
                    let page = st["sign_in"]["page"].as_str().unwrap_or("");
                    self.line(&texts::format("Cli_AccountOpen", &[page]));
                    // Sign in with Google has no code to show: only the page.
                    if !code.is_empty() {
                        self.line(&texts::format("Account_Code", &[code]));
                    }
                    self.line(&texts::get("Account_CodeBody"));
                    shown = true;
                }
            }
            if st["state"] != "signing_in" {
                break;
            }
            if begin.elapsed() >= SIGN_IN_WAIT {
                return self.fail(texts::get("Account_Ended_expired"));
            }
            std::thread::sleep(self.poll);
            st = match self.ask::<Value>(door, "account.status", json!({})) {
                Ok((_, v)) => v,
                Err(code) => return code,
            };
        }
        if st["state"] == "signed_in" {
            self.line(&texts::get("Account_SignedIn"));
            return OK;
        }
        let why = st["ended"].as_str().and_then(account_ended_key).unwrap_or("Account_Err");
        self.fail(texts::get(why))
    }

    fn link_list(&mut self, door: &mut dyn Door) -> i32 {
        let (_, list) = match self.ask::<Value>(door, "link.list", json!({})) {
            Ok(v) => v,
            Err(code) => return code,
        };
        let members = list["members"].as_array().cloned().unwrap_or_default();
        if members.is_empty() {
            self.line(&texts::get("Cli_LinkNone"));
            return OK;
        }
        self.title(&texts::get("Link_YourPCs"));
        for m in &members {
            let seen = m["last_seen"]
                .get("utc_ms")
                .and_then(Value::as_i64)
                .map_or_else(|| texts::get("Link_NeverSeen"), |ms| texts::format("Link_LastSeen", &[&fmt::when(&pulse_types::model::Stamp { utc_ms: ms, offset_min: m["last_seen"]["offset_min"].as_i64().unwrap_or(0) as i32 }, now_utc_ms())]));
            self.line(&format!(
                "{}  {}  {}  {}  {}",
                m["member"].as_str().unwrap_or(""),
                m["label"].as_str().unwrap_or(""),
                m["os"].as_str().unwrap_or(""),
                texts::get(match m["state"].as_str() { Some("removed") => "Link_State_Removed", Some("left") => "Link_State_Left", _ => "Link_State_Active" }),
                seen
            ));
        }
        OK
    }

    fn link_show(&mut self, door: &mut dyn Door, kind: &str) -> i32 {
        let (_, started) = match self.ask::<Value>(door, "link.start", json!({ "kind": kind })) {
            Ok(v) => v,
            Err(code) => return code,
        };
        self.line(&texts::format("Cli_LinkCode", &[started["code"].as_str().unwrap_or("")]));
        self.line(&texts::get("Link_CodeOnce"));
        OK
    }

    // ---------------- helpers ----------------

    /// Run a data command on an open door. With no service: say so, exit 2, create nothing.
    fn with_door(&mut self, command: impl FnOnce(&mut Self, &mut dyn Door) -> i32) -> i32 {
        match self.backend.connect() {
            Ok(mut door) => {
                self.apply_language_setting();
                command(self, &mut *door)
            }
            Err(ConnectError::NotRunning) => {
                self.error_line(&texts::get("Cli_NotRunning"));
                NO_DATA
            }
            Err(e) => self.connect_failed(e),
        }
    }

    /// A language setting that is not empty replaces the system language (the language setting of 2.x).
    fn apply_language_setting(&mut self) {
        if let Some(tag) = self.backend.language_setting().filter(|t| !t.is_empty()) {
            texts::set_current(&tag);
        }
    }

    /// One call, and its answer as the door wrote it and as a typed value.
    fn ask<T: serde::de::DeserializeOwned>(&mut self, door: &mut dyn Door, method: &str, params: Value) -> Result<(Value, T), i32> {
        match door.call(method, params) {
            Ok(raw) => match serde_json::from_value::<T>(raw.clone()) {
                Ok(typed) => Ok((raw, typed)),
                Err(e) => Err(self.fail(texts::format("Cli_Failed", &[&format!("the answer of {method} is not what this tool expects: {e}")]))),
            },
            Err(e) => Err(self.call_failed(&e)),
        }
    }

    fn call_failed(&mut self, e: &CallError) -> i32 {
        // An import of old data runs: the door says `data_not_ready` (door D). Try again in a moment.
        if e.is("data_not_ready") {
            return self.fail(texts::get("Cli_DataBusy"));
        }
        self.fail(texts::format("Cli_Failed", &[&e.text()]))
    }

    fn connect_failed(&mut self, e: ConnectError) -> i32 {
        let why = match e {
            ConnectError::NotRunning => return self.fail(texts::get("Cli_NotRunning")),
            ConnectError::Refused(why) => format!("the program that answers on the door of Pulse is not the Pulse service of this user ({why})"),
            ConnectError::Failed(why) => why,
        };
        self.fail(texts::format("Cli_Failed", &[&why]))
    }

    fn no_options(&mut self, command: &str, options: &[String]) -> Option<i32> {
        options.first().map(|o| self.fail(texts::format("Cli_BadOption", &[o, command])))
    }

    /// The options of `today` and `week`: only `--json`.
    fn only_json(&mut self, command: &str, options: &[String]) -> Result<bool, i32> {
        let mut json = false;
        for o in options {
            if o.eq_ignore_ascii_case("--json") {
                json = true;
            } else {
                return Err(self.fail(texts::format("Cli_BadOption", &[o, command])));
            }
        }
        Ok(json)
    }

    fn print_json(&mut self, raw: &Value) -> i32 {
        self.line(&raw.to_string());
        OK
    }

    fn fail(&mut self, message: String) -> i32 {
        self.error_line(&message);
        ERROR
    }

    // A write to a closed output (for example `pulse today | head -1`) has nowhere to report to, so it is dropped.
    fn line(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
    }

    fn error_line(&mut self, text: &str) {
        let _ = writeln!(self.err, "{text}");
    }

    fn colored(&mut self, text: &str, code: &str) {
        if self.color {
            self.line(&format!("\x1b[{code}m{text}\x1b[0m"));
        } else {
            self.line(text);
        }
    }

    fn title(&mut self, text: &str) {
        self.colored(text, WHITE);
    }

    fn bar(&self, fraction: f64, highlight: bool) -> String {
        let mut cells = (fraction.clamp(0.0, 1.0) * BAR_WIDTH as f64).round_ties_even() as usize;
        if fraction > 0.0 && cells == 0 {
            cells = 1;
        }
        let blocks = "█".repeat(cells);
        if self.color { format!("\x1b[{}m{blocks}\x1b[0m", if highlight { CYAN } else { DARK_CYAN }) } else { blocks }
    }

    fn app_rows(&mut self, apps: &[(String, u64)]) {
        if apps.is_empty() {
            self.line(&format!("  {}", texts::get("Cli_NoAppTime")));
            return;
        }
        let apps: Vec<(String, u64)> = apps.iter().map(|(n, s)| (fmt::printable(n), *s)).collect();
        let name_width = apps.iter().map(|a| fmt::display_width(&a.0)).max().unwrap_or(0).min(28);
        let max = apps.iter().map(|a| a.1).max().unwrap_or(0).max(1);
        for (name, seconds) in &apps {
            let mut line = format!("  {}  {:<8} ", fmt::pad_right(&fmt::truncate(name, name_width), name_width), fmt::compact(*seconds));
            line.push_str(&self.bar(*seconds as f64 / max as f64, false));
            self.line(&line);
        }
    }
}

const WHITE: &str = "97";
const GREEN: &str = "32";
const YELLOW: &str = "33";
const CYAN: &str = "96";
const DARK_CYAN: &str = "36";

fn range(start: &str, end: &str) -> String {
    let day = |d: &str| Civil::parse(d).map_or_else(|| d.to_string(), Civil::month_day);
    format!("{} – {}", day(start), day(end))
}

fn now_utc_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
