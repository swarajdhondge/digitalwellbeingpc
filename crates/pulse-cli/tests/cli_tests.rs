//! The ported `CliTests` of Pulse 2.6.0 (`pulse-cli/Tests/CliTests.cs`). The names are the 2.x names in snake
//! case. The command asks a fake door here; the real socket is in `real_door.rs`.

use pulse_cli::app::{CliApp, ERROR, NO_DATA, OK};
use pulse_cli::door::{Backend, CallError, ConnectError, Door, LaunchError, Launched};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

// ---------- the fake world ----------

type Answer = Result<Value, (String, String)>;

struct Inner {
    running: Cell<bool>,
    /// The next connections are refused: a server of the wrong kind answers (door A).
    wrong_server: Cell<bool>,
    answers: RefCell<Vec<(String, Answer)>>,
    calls: RefCell<Vec<(String, Value)>>,
    launched: Cell<u32>,
    /// What a launch does: `None` the service starts, `Some(e)` the launch fails, see below.
    launch_error: RefCell<Option<LaunchError>>,
    starts_on_launch: Cell<bool>,
    ends_early: Cell<bool>,
    stop_ends_service: Cell<bool>,
    data_dir: PathBuf,
    /// What the service says is the language setting, and what the system says.
    language: RefCell<Option<String>>,
    system: RefCell<String>,
}

#[derive(Clone)]
struct Fake(Rc<Inner>);

struct FakeDoor(Rc<Inner>);

struct FakeLaunch(Rc<Inner>);

impl Launched for FakeLaunch {
    fn failed(&mut self) -> Option<String> {
        self.0.ends_early.get().then(|| "the service ended with code 1; its log has the reason".to_string())
    }
}

impl Door for FakeDoor {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, CallError> {
        self.0.calls.borrow_mut().push((method.to_string(), params.clone()));
        if method == "service.stop" && self.0.stop_ends_service.get() {
            self.0.running.set(false);
            return Ok(json!({ "saved_at": { "utc_ms": 1797150600000i64, "offset_min": 60 } }));
        }
        if method == "service.stop" {
            return Ok(json!({ "saved_at": { "utc_ms": 1797150600000i64, "offset_min": 60 } }));
        }
        if let Some((_, a)) = self.0.answers.borrow().iter().rev().find(|(m, _)| m == method) {
            return a.clone().map_err(|(name, message)| CallError::Door { name, message });
        }
        default_answer(method, &params).ok_or(CallError::Door { name: "unknown_method".into(), message: "This call does not exist.".into() })
    }
}

impl Backend for Fake {
    fn data_dir(&self) -> Result<PathBuf, String> {
        Ok(self.0.data_dir.clone())
    }

    fn connect(&self) -> Result<Box<dyn Door>, ConnectError> {
        if self.0.wrong_server.get() {
            return Err(ConnectError::Refused("it runs as another user".to_string()));
        }
        if self.0.running.get() { Ok(Box::new(FakeDoor(self.0.clone()))) } else { Err(ConnectError::NotRunning) }
    }

    fn language_setting(&self) -> Option<String> {
        self.0.language.borrow().clone()
    }

    fn system_language(&self) -> String {
        self.0.system.borrow().clone()
    }

    fn launch_service(&self) -> Result<Box<dyn Launched>, LaunchError> {
        self.0.launched.set(self.0.launched.get() + 1);
        if let Some(e) = self.0.launch_error.borrow().clone() {
            return Err(e);
        }
        if self.0.starts_on_launch.get() {
            self.0.running.set(true);
        }
        Ok(Box::new(FakeLaunch(self.0.clone())))
    }
}

fn stamp(ms: i64) -> Value {
    json!({ "utc_ms": ms, "offset_min": 60 })
}

fn app(key: &str, name: &str, seconds: u32, max: u32) -> Value {
    json!({ "app": key, "name": name, "seconds": seconds, "category": "uncategorized",
            "percent": 50.0, "percent_of_max": f64::from(seconds) * 100.0 / f64::from(max) })
}

/// The answers of a service that holds three apps and an empty week, unless a test says otherwise.
fn default_answer(method: &str, params: &Value) -> Option<Value> {
    Some(match method {
        "hello" => json!({ "door_version": 1, "service_version": "3.0.0", "run_mode": "user",
                           "caller": { "kind": "os_user", "user": null, "admin": false } }),
        "status.get" => json!({ "state": "running", "service_version": "3.0.0", "door_version": 1, "run_mode": "user",
            "data_folder": "/data/Pulse", "started_at": stamp(1797145200000), "last_saved": stamp(1797173100000),
            "trackers": [], "helpers": [ { "session_id": "1", "user": "4f1c2b7e-9a3d-4e58-8c61-0d2f7a9b3e10", "present": true, "since": stamp(1797145200000) } ] }),
        "usage.today" => json!({ "day": "2026-12-14", "as_of": stamp(1797150600000), "screen_seconds": 7500, "goal": null,
            "top_apps": [ app("code", "Code", 5400, 5400), app("firefox", "firefox", 2100, 5400) ],
            "categories": { "work_seconds": 5400, "entertainment_seconds": 0, "other_seconds": 2100 },
            "breaks_taken": 0, "app_switches": 0, "average_focus_seconds": 0.0, "longest_focus_seconds": 0 }),
        "usage.week" => json!({ "week_start": "2026-12-14", "week_end": "2026-12-20",
            "days": [ day("2026-12-14", 3600), day("2026-12-15", 4200), day("2026-12-16", 4800), day("2026-12-17", 5400),
                      day("2026-12-18", 6000), day("2026-12-19", 6600), day("2026-12-20", 7200) ],
            "total_seconds": 37800, "average_seconds": 5400.0, "last_week_seconds": 0, "change_percent": 0.0,
            "improved": false, "focus_sessions_completed": 0, "focus_seconds": 0,
            "categories": { "work_seconds": 0, "entertainment_seconds": 0, "other_seconds": 0 } }),
        "usage.apps" => {
            let all = [app("alpha", "alpha", 3000, 3000), app("beta", "beta", 2000, 3000), app("gamma", "gamma", 1000, 3000)];
            let top = params["top"].as_u64().unwrap_or(5) as usize;
            json!({ "from": params["from"], "to": params["to"], "total_seconds": 6000, "apps": all.iter().take(top).collect::<Vec<_>>() })
        }
        _ => return None,
    })
}

fn day(d: &str, seconds: u32) -> Value {
    json!({ "day": d, "screen_seconds": seconds })
}

struct World {
    fake: Fake,
}

impl World {
    /// A service that runs, with the default answers.
    fn running() -> World {
        let w = World::stopped();
        w.fake.0.running.set(true);
        w
    }

    /// No service answers. The data folder is empty and must stay empty.
    fn stopped() -> World {
        let data_dir = std::env::temp_dir().join(format!("pulse-cli-tests-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&data_dir).expect("data folder");
        World {
            fake: Fake(Rc::new(Inner {
                running: Cell::new(false),
                wrong_server: Cell::new(false),
                answers: RefCell::new(Vec::new()),
                calls: RefCell::new(Vec::new()),
                launched: Cell::new(0),
                launch_error: RefCell::new(None),
                starts_on_launch: Cell::new(true),
                ends_early: Cell::new(false),
                stop_ends_service: Cell::new(true),
                data_dir,
                language: RefCell::new(None),
                system: RefCell::new(String::new()),
            })),
        }
    }

    fn answer(&self, method: &str, a: Answer) {
        self.fake.0.answers.borrow_mut().push((method.to_string(), a));
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        let code = CliApp::new(&self.fake, &mut out, &mut err, false)
            .with_wait(Duration::from_millis(100), Duration::from_millis(5))
            .run(&args);
        (code, String::from_utf8(out).expect("utf8"), String::from_utf8(err).expect("utf8"))
    }

    fn methods(&self) -> Vec<String> {
        self.fake.0.calls.borrow().iter().map(|(m, _)| m.clone()).collect()
    }

    fn data_dir_is_empty(&self) -> bool {
        std::fs::read_dir(&self.fake.0.data_dir).expect("data folder").next().is_none()
    }
}

static NEXT: AtomicU32 = AtomicU32::new(0);

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.fake.0.data_dir);
    }
}

// ---------- basics (rows 245 to 252) ----------

mod basics {
    use super::*;

    #[test]
    fn help_lists_every_command() {
        let (code, out, _) = World::stopped().run(&["help"]);
        assert_eq!(code, OK);
        for command in ["status", "today", "week", "apps", "start", "stop", "version", "help"] {
            assert!(out.contains(&format!("  {command} ")), "{command}: {out}");
        }
    }

    #[test]
    #[cfg(not(any(feature = "linking", feature = "accounts")))]
    fn help_hides_what_is_parked_for_3_1() {
        let (_, out, _) = World::stopped().run(&["help"]);
        assert!(!out.contains("  link ") && !out.contains("  account ") && !out.contains("category:"), "{out}");
        for command in ["link", "account"] {
            let (code, out, err) = World::stopped().run(&[command]);
            assert_eq!((code, out.as_str(), err.as_str()), (ERROR, "", "This command is not in this version of Pulse.\n"), "{command}");
        }
    }

    #[test]
    fn no_arguments_shows_help() {
        let w = World::stopped();
        assert_eq!(w.run(&["help"]).1, w.run(&[]).1);
    }

    #[test]
    fn unknown_command_fails_with_hint() {
        let (code, out, err) = World::stopped().run(&["frobnicate"]);
        assert_eq!(code, ERROR);
        assert_eq!(out, "");
        assert!(err.contains("frobnicate") && err.contains("pulse help"), "{err}");
    }

    #[test]
    fn version_prints_version() {
        let (code, out, _) = World::stopped().run(&["version"]);
        assert_eq!(code, OK);
        assert!(out.starts_with("pulse "), "{out}");
    }

    #[test]
    fn bad_option_fails() {
        // The two rows of the 2.x theory.
        for args in [&["today", "--week"][..], &["apps", "--bogus"][..]] {
            let (code, _, err) = World::stopped().run(args);
            assert_eq!(code, ERROR, "{args:?}");
            assert!(err.contains("isn't an option"), "{args:?}: {err}");
        }
    }

    #[test]
    fn apps_bad_count_says_a_number_is_needed() {
        // The four rows of the 2.x theory.
        for options in [&["-n", "zero"][..], &["-n", "0"][..], &["-n", "-3"][..], &["--top"][..]] {
            let mut args = vec!["apps"];
            args.extend_from_slice(options);
            let (code, _, err) = World::stopped().run(&args);
            assert_eq!(code, ERROR, "{args:?}");
            assert!(err.contains("needs a number"), "{args:?}: {err}");
        }
    }

    #[test]
    fn help_after_a_command_shows_help() {
        // The three rows of the 2.x theory.
        for args in [&["today", "--help"][..], &["apps", "-h"][..], &["stop", "/?"][..]] {
            let w = World::stopped();
            let (code, out, _) = w.run(args);
            assert_eq!(code, OK, "{args:?}");
            assert_eq!(w.run(&["help"]).1, out, "{args:?}");
        }
    }

    /// 2.x: no database file. Pulse 3: no service. The command says so and how to start it, exits with 2 and creates
    /// nothing; it does not start the service.
    #[test]
    fn data_commands_without_database_explain_and_return_no_data() {
        for command in ["today", "week", "apps"] {
            let w = World::stopped();
            let (code, out, err) = w.run(&[command]);
            assert_eq!(code, NO_DATA, "{command}");
            assert_eq!(out, "", "{command}");
            assert!(err.contains("Pulse is not running") && err.contains("pulse start"), "{command}: {err}");
            assert!(w.data_dir_is_empty(), "{command}: the data folder must stay empty");
            assert_eq!(w.fake.0.launched.get(), 0, "{command}: only `pulse start` starts the service");
            // `--json` too: the answer goes nowhere, nothing is printed on stdout.
            let (code, out, _) = w.run(&[command, "--json"]);
            assert_eq!((code, out.as_str()), (NO_DATA, ""), "{command} --json");
        }
    }
}

// ---------- numbers (rows 253 to 261) ----------

mod numbers {
    use super::*;

    #[test]
    fn today_shows_saved_screen_time_and_apps_longest_first() {
        let w = World::running();
        w.answer(
            "usage.today",
            Ok(json!({ "day": "2026-12-14", "as_of": stamp(1797150600000), "screen_seconds": 2 * 3600 + 5 * 60,
                "goal": { "goal_minutes": 240, "percent": 52, "over": false, "over_seconds": 0 },
                "top_apps": [ app("code", "Code", 90 * 60, 5400), app("firefox", "firefox", 35 * 60, 5400) ],
                "categories": { "work_seconds": 0, "entertainment_seconds": 0, "other_seconds": 0 },
            "breaks_taken": 0, "app_switches": 0, "average_focus_seconds": 0.0, "longest_focus_seconds": 0 })),
        );
        let (code, out, _) = w.run(&["today"]);
        assert_eq!(code, OK);
        assert!(out.contains("Today · Monday, December 14, 2026"), "{out}");
        assert!(out.contains("Screen time: 2h 5m"), "{out}");
        assert!(out.contains("52% of 4h 0m goal"), "{out}");
        assert!(out.find("1h 30m") < out.find("35m"), "{out}");
    }

    #[test]
    fn today_says_how_far_over_the_goal() {
        let w = World::running();
        w.answer(
            "usage.today",
            Ok(json!({ "day": "2026-12-14", "as_of": stamp(1797150600000), "screen_seconds": 4200,
                "goal": { "goal_minutes": 60, "percent": 116, "over": true, "over_seconds": 600 },
                "top_apps": [], "categories": { "work_seconds": 0, "entertainment_seconds": 0, "other_seconds": 0 },
            "breaks_taken": 0, "app_switches": 0, "average_focus_seconds": 0.0, "longest_focus_seconds": 0 })),
        );
        let (_, out, _) = w.run(&["today"]);
        assert!(out.contains("116% - Over goal by 10m"), "{out}");
        assert!(out.contains("No app time recorded yet."), "{out}");
    }

    #[test]
    fn week_matches_daily_totals() {
        let w = World::running();
        let (code, out, _) = w.run(&["week"]);
        assert_eq!(code, OK);
        // The default week holds 3600 + 600 * i seconds for i in 0..7: 37800 seconds = 10h 30m, 1h 30m a day.
        assert!(out.contains("Total 10h 30m · 1h 30m a day on average"), "{out}");
        assert_eq!(out.lines().filter(|l| l.starts_with("  ")).count(), 7, "{out}");
        assert!(out.contains("This week · December 14 – December 20"), "{out}");
        assert!(out.contains("  Mon  1h 0m"), "{out}");
        assert!(!out.contains("last week"), "nothing recorded last week to compare with: {out}");
    }

    #[test]
    fn week_compares_with_last_week_when_there_is_data() {
        let w = World::running();
        let mut week = default_answer("usage.week", &json!({})).expect("week");
        week["last_week_seconds"] = json!(3600);
        week["change_percent"] = json!(-50.0);
        week["improved"] = json!(true);
        w.answer("usage.week", Ok(week.clone()));
        assert!(w.run(&["week"]).1.contains("↓ 50% vs last week"));

        week["change_percent"] = json!(30.4);
        week["improved"] = json!(false);
        w.answer("usage.week", Ok(week.clone()));
        assert!(w.run(&["week"]).1.contains("↑ 30% vs last week"));

        // Under one percent: "same as last week".
        week["change_percent"] = json!(0.4);
        w.answer("usage.week", Ok(week));
        assert!(w.run(&["week"]).1.contains("same as last week"));
    }

    #[test]
    fn apps_respects_count_and_week() {
        let w = World::running();
        let one = w.run(&["apps", "-n", "1"]).1;
        assert!(one.contains("alpha") && !one.contains("beta"), "{one}");
        assert!(one.contains("Top apps today"), "{one}");

        let (code, week, _) = w.run(&["apps", "--week"]);
        assert_eq!(code, OK);
        assert!(week.contains("gamma"), "{week}");
        assert!(week.contains("Top apps this week · December 14 – December 20"), "{week}");
        // The days come from the service: this week from `usage.week`, today from `usage.today`.
        let calls = w.fake.0.calls.borrow();
        let asked: Vec<&Value> = calls.iter().filter(|(m, _)| m == "usage.apps").map(|(_, p)| p).collect();
        assert_eq!(asked[0], &json!({ "from": "2026-12-14", "to": "2026-12-14", "top": 1 }));
        assert_eq!(asked[1], &json!({ "from": "2026-12-14", "to": "2026-12-20", "top": 10 }));
        drop(calls);
        // The count is at most 100.
        w.run(&["apps", "-n", "500"]);
        assert_eq!(w.fake.0.calls.borrow().last().expect("call").1["top"], 100);
    }

    /// 2.x: only the ScreenTimePeriod table existed. Pulse 3: an import of old data runs, so most calls give
    /// `data_not_ready`, but `status.get` still works (door D).
    #[test]
    fn status_works_before_the_app_has_created_every_table() {
        let w = World::running();
        let mut status = default_answer("status.get", &json!({})).expect("status");
        status["state"] = json!("importing");
        w.answer("status.get", Ok(status));
        let (code, out, err) = w.run(&["status"]);
        assert_eq!((code, err.as_str()), (OK, ""));
        assert!(out.contains("Version 3.0.0") && out.contains("Pulse is running and recording."), "{out}");
        assert!(out.contains("Data: /data/Pulse") && out.contains("Last saved: "), "{out}");
    }

    #[test]
    fn status_on_a_fresh_install_only_says_how_to_start() {
        let w = World::stopped();
        let (code, out, _) = w.run(&["status"]);
        assert_eq!(code, OK);
        assert!(out.contains("pulse start"), "{out}");
        assert!(out.contains("Pulse isn't running, so nothing is being recorded."), "{out}");
        assert!(out.contains(&format!("Data: {}", w.fake.0.data_dir.display())), "{out}");
        assert!(!out.contains("hasn't recorded"), "{out}");
        assert!(w.data_dir_is_empty(), "status creates nothing");
        assert_eq!(w.fake.0.launched.get(), 0);
    }

    #[test]
    fn status_says_when_the_service_runs_with_no_helper() {
        let w = World::running();
        let mut status = default_answer("status.get", &json!({})).expect("status");
        status["helpers"] = json!([]);
        w.answer("status.get", Ok(status));
        let (code, out, _) = w.run(&["status"]);
        assert_eq!(code, OK);
        assert!(out.contains("no helper is connected"), "{out}");
    }

    /// 2.x: tables of the app were missing, so the data was not ready. Pulse 3: the same moment is `data_not_ready`,
    /// and the service runs, so the hint is "try again", not "start Pulse".
    #[test]
    fn data_the_app_has_not_upgraded_yet_asks_to_start_pulse() {
        let w = World::running();
        w.answer(
            "usage.today",
            Err(("data_not_ready".to_string(), "The data is not ready yet. An import is running.".to_string())),
        );
        let (code, out, err) = w.run(&["today"]);
        assert_eq!(code, ERROR);
        assert_eq!(out, "");
        assert!(err.contains("Try again in a moment"), "{err}");
        assert!(!err.contains("hasn't recorded"), "{err}");
    }

    /// 2.x: a file that is not a database. Pulse 3: the service cannot open it, so it does not run; the command says
    /// so and how to start it. A fault inside a running service gives exit 1 and its words.
    #[test]
    fn unreadable_database_fails_with_a_message() {
        let w = World::stopped();
        std::fs::write(w.fake.0.data_dir.join("pulse.db"), "this is not a database").expect("file");
        let (code, _, err) = w.run(&["week"]);
        assert_eq!(code, NO_DATA);
        assert!(err.contains("pulse start"), "{err}");

        let w = World::running();
        w.answer("usage.week", Err(("internal".to_string(), "Pulse had an internal error. Nothing was changed.".to_string())));
        let (code, _, err) = w.run(&["week"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("Something went wrong: Pulse had an internal error"), "{err}");
    }

    /// 2.x: the file hash is unchanged. Pulse 3: the command never opens a data file, and it makes only read calls.
    #[test]
    fn commands_never_modify_the_database() {
        let w = World::stopped();
        let file = w.fake.0.data_dir.join("pulse.db");
        std::fs::write(&file, vec![7u8; 4096]).expect("file");
        let before = std::fs::read(&file).expect("read");
        for command in ["status", "today", "week", "apps"] {
            w.run(&[command]);
        }
        assert_eq!(std::fs::read(&file).expect("read"), before);
        assert_eq!(std::fs::read_dir(&w.fake.0.data_dir).expect("dir").count(), 1, "no file was made");

        let w = World::running();
        for command in ["status", "today", "week", "apps", "today --json"] {
            let args: Vec<&str> = command.split(' ').collect();
            w.run(&args);
        }
        for m in w.methods() {
            assert!(["hello", "status.get", "usage.today", "usage.week", "usage.apps"].contains(&m.as_str()), "a read command called {m}");
        }
    }
}

// ---------- live numbers (rows 262 to 267) ----------

mod live {
    use super::*;

    /// The service adds the live time (the open rows of the counting core) to its answer. The command prints the
    /// number of the door as it is: it adds nothing of its own, so nothing is counted twice.
    #[test]
    fn today_adds_fresh_live_snapshot() {
        let w = World::running();
        w.answer(
            "usage.today",
            Ok(json!({ "day": "2026-12-14", "as_of": stamp(1797150600000), "screen_seconds": 3600, "goal": null,
                "top_apps": [ app("code", "Code", 20 * 60, 1200) ],
                "categories": { "work_seconds": 0, "entertainment_seconds": 0, "other_seconds": 0 },
            "breaks_taken": 0, "app_switches": 0, "average_focus_seconds": 0.0, "longest_focus_seconds": 0 })),
        );
        let out = w.run(&["today"]).1;
        assert!(out.contains("Screen time: 1h 0m"), "{out}");
        assert!(out.contains("Code") && out.contains("20m"), "{out}");
    }
}

// ---------- language and layout (rows 268 to 270) ----------

mod layout {
    use super::*;
    use pulse_cli::fmt;

    #[test]
    fn app_names_are_printed_without_control_characters() {
        let w = World::running();
        w.answer(
            "usage.today",
            Ok(json!({ "day": "2026-12-14", "as_of": stamp(1797150600000), "screen_seconds": 600, "goal": null,
                "top_apps": [ app("evil", "evil\u{1b}]0;pwned\u{7}name", 600, 600) ],
                "categories": { "work_seconds": 0, "entertainment_seconds": 0, "other_seconds": 0 },
            "breaks_taken": 0, "app_switches": 0, "average_focus_seconds": 0.0, "longest_focus_seconds": 0 })),
        );
        for args in [&["today"][..], &["apps"][..]] {
            let out = w.run(args).1;
            assert!(!out.contains('\u{1b}') && !out.contains('\u{7}'), "{args:?}: {out:?}");
        }
        assert_eq!(fmt::printable("a\u{9b}b"), "a?b");
    }

    #[test]
    fn wide_characters_are_measured_as_two_columns() {
        assert_eq!(fmt::display_width("微信"), 4);
        assert_eq!(fmt::pad_right("微信", 6), "微信  ");
        assert_eq!(fmt::display_width(&fmt::truncate("Visual Studio Code", 5)), 5);
    }
}

// ---------- new in Pulse 3 ----------

mod door {
    use super::*;

    /// `--json` on every data command prints the answer of the door, and nothing else.
    #[test]
    fn json_prints_the_answer_of_the_door() {
        let w = World::running();
        for (args, method) in [(&["today", "--json"][..], "usage.today"), (&["week", "--json"][..], "usage.week"), (&["apps", "--json", "-n", "2"][..], "usage.apps")] {
            let (code, out, err) = w.run(args);
            assert_eq!((code, err.as_str()), (OK, ""), "{args:?}");
            let printed: Value = serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{args:?}: {e}: {out}"));
            let asked = w.fake.0.calls.borrow().iter().rev().find(|(m, _)| m == method).map(|(_, p)| p.clone()).expect("call");
            assert_eq!(printed, default_answer(method, &asked).expect("answer"), "{args:?}");
            assert_eq!(out.lines().count(), 1, "one line of JSON: {out}");
        }
        // `status --json` prints the answer of `status.get` (added in stage 2, as the plan says).
        let (code, out, err) = w.run(&["status", "--json"]);
        assert_eq!((code, err.as_str()), (OK, ""));
        let printed: Value = serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("status: {e}: {out}"));
        let asked = w.fake.0.calls.borrow().iter().rev().find(|(m, _)| m == "status.get").map(|(_, p)| p.clone()).expect("call");
        assert_eq!(printed, default_answer("status.get", &asked).expect("answer"));
        assert_eq!(out.lines().count(), 1, "one line of JSON: {out}");
    }

    /// Door A: a client checks the server. A server of the wrong kind is refused; nothing is printed as data.
    #[test]
    fn a_server_of_the_wrong_kind_is_refused() {
        let w = World::running();
        w.fake.0.wrong_server.set(true);
        for command in ["today", "week", "apps", "status", "start", "stop"] {
            let (code, out, err) = w.run(&[command]);
            assert_eq!(code, ERROR, "{command}");
            assert_eq!(out, "", "{command}");
            assert!(err.contains("not the Pulse service of this user"), "{command}: {err}");
        }
        assert!(w.methods().is_empty(), "no call went to the refused server");
        assert_eq!(w.fake.0.launched.get(), 0);
    }

    #[test]
    fn a_broken_connection_is_a_plain_message() {
        let w = World::running();
        // A call that fails inside the connection.
        struct Broken;
        impl Backend for Broken {
            fn data_dir(&self) -> Result<PathBuf, String> {
                Ok(PathBuf::from("/nowhere"))
            }
            fn connect(&self) -> Result<Box<dyn Door>, ConnectError> {
                struct D;
                impl Door for D {
                    fn call(&mut self, _: &str, _: Value) -> Result<Value, CallError> {
                        Err(CallError::Io("Pulse closed the connection".to_string()))
                    }
                }
                Ok(Box::new(D))
            }
            fn launch_service(&self) -> Result<Box<dyn Launched>, LaunchError> {
                Err(LaunchError::NotFound)
            }
        }
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = CliApp::new(&Broken, &mut out, &mut err, false).run(&["today".to_string()]);
        assert_eq!(code, ERROR);
        assert!(String::from_utf8(err).expect("utf8").contains("Something went wrong: Pulse closed the connection"));
        drop(w);
    }

    #[test]
    fn start_starts_the_service_and_says_so() {
        let w = World::stopped();
        let (code, out, _) = w.run(&["start"]);
        assert_eq!(code, OK);
        assert_eq!(w.fake.0.launched.get(), 1);
        assert!(out.contains("Starting Pulse in the notification area…") && out.contains("Pulse is running and recording."), "{out}");
        // Now it runs: a second `start` does not start another.
        let (code, out, _) = w.run(&["start"]);
        assert_eq!((code, out.trim()), (OK, "Pulse is already running."));
        assert_eq!(w.fake.0.launched.get(), 1);
    }

    #[test]
    fn start_failures_say_why() {
        let w = World::stopped();
        *w.fake.0.launch_error.borrow_mut() = Some(LaunchError::NotFound);
        let (code, _, err) = w.run(&["start"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("Couldn't find Pulse next to this tool"), "{err}");

        *w.fake.0.launch_error.borrow_mut() = None;
        w.fake.0.starts_on_launch.set(false);
        w.fake.0.ends_early.set(true);
        let (code, _, err) = w.run(&["start"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("Pulse didn't start: the service ended with code 1"), "{err}");

        w.fake.0.ends_early.set(false);
        let (code, _, err) = w.run(&["start"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("Pulse didn't start within 0 seconds"), "{err}");
    }

    #[test]
    fn stop_saves_and_waits_for_the_service_to_end() {
        let w = World::running();
        let (code, out, _) = w.run(&["stop"]);
        assert_eq!(code, OK);
        assert_eq!(out, "Asking Pulse to save and quit…\nPulse has saved and quit.\n");
        assert!(w.methods().contains(&"service.stop".to_string()));

        // Not running: say so, exit 0, start nothing.
        let (code, out, _) = w.run(&["stop"]);
        assert_eq!((code, out.trim()), (OK, "Pulse isn't running, so nothing is being recorded."));
        assert_eq!(w.fake.0.launched.get(), 0);
    }

    #[test]
    fn stop_failures_say_why() {
        let w = World::running();
        w.answer("service.stop", Err(("not_allowed".to_string(), "This caller may not use this call.".to_string())));
        // The fake answers `service.stop` itself; a refusal needs a door that refuses.
        struct Refusing(Fake);
        impl Backend for Refusing {
            fn data_dir(&self) -> Result<PathBuf, String> {
                self.0.data_dir()
            }
            fn connect(&self) -> Result<Box<dyn Door>, ConnectError> {
                struct D;
                impl Door for D {
                    fn call(&mut self, m: &str, _: Value) -> Result<Value, CallError> {
                        Err(CallError::Door { name: if m == "service.stop" { "not_allowed" } else { "unknown_method" }.into(), message: "no".into() })
                    }
                }
                Ok(Box::new(D))
            }
            fn launch_service(&self) -> Result<Box<dyn Launched>, LaunchError> {
                self.0.launch_service()
            }
        }
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = CliApp::new(&Refusing(w.fake.clone()), &mut out, &mut err, false).run(&["stop".to_string()]);
        assert_eq!(code, ERROR);
        assert!(String::from_utf8(err).expect("utf8").contains("can't be stopped from the command line"));

        // The door closes while the service ends: a `hello` that is cut off is not a fault.
        struct Closing(Cell<u32>);
        impl Backend for Closing {
            fn data_dir(&self) -> Result<PathBuf, String> {
                Ok(PathBuf::from("/nowhere"))
            }
            fn connect(&self) -> Result<Box<dyn Door>, ConnectError> {
                struct D;
                impl Door for D {
                    fn call(&mut self, _: &str, _: Value) -> Result<Value, CallError> {
                        Ok(json!({}))
                    }
                }
                self.0.set(self.0.get() + 1);
                match self.0.get() {
                    1 => Ok(Box::new(D)),
                    2 => Err(ConnectError::Failed("the service did not accept hello: Pulse closed the connection".to_string())),
                    _ => Err(ConnectError::NotRunning),
                }
            }
            fn launch_service(&self) -> Result<Box<dyn Launched>, LaunchError> {
                Err(LaunchError::NotFound)
            }
        }
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = CliApp::new(&Closing(Cell::new(0)), &mut out, &mut err, false)
            .with_wait(Duration::from_millis(100), Duration::from_millis(5))
            .run(&["stop".to_string()]);
        assert_eq!((code, String::from_utf8(err).expect("utf8").as_str()), (OK, ""));
        assert!(String::from_utf8(out).expect("utf8").ends_with("Pulse has saved and quit.\n"));

        // The service answers but does not end.
        let w = World::running();
        w.fake.0.stop_ends_service.set(false);
        let (code, _, err) = w.run(&["stop"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("Pulse didn't quit within 0 seconds"), "{err}");
    }

    /// The card's wrong way: the command reads the data file itself. It must not even be able to.
    #[test]
    fn the_command_has_no_dependency_on_the_store() {
        let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).expect("Cargo.toml");
        for banned in ["pulse-store", "rusqlite", "pulse-service", "pulse-core"] {
            assert!(!toml.contains(banned), "pulse-cli must not depend on {banned}");
        }
        let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock")).expect("Cargo.lock");
        let block = lock.split("[[package]]").find(|b| b.contains("name = \"pulse-cli\"")).expect("pulse-cli in the lock file");
        assert!(!block.contains("pulse-store") && !block.contains("rusqlite"), "{block}");
    }
}

// ---------- language (row 268) ----------

mod language {
    use super::*;

    /// 2.x `FollowsTheAppsLanguageSetting`: the setting `zh-Hans` gives the Chinese words of 2.x.
    #[test]
    fn follows_the_apps_language_setting() {
        let w = World::running();
        *w.fake.0.language.borrow_mut() = Some("zh-Hans".to_string());
        let (code, out, _) = w.run(&["help"]);
        assert_eq!(code, OK);
        // `help` opens no door: the setting is not read, the system (empty here) decides, so English.
        assert!(out.contains("Usage: pulse"), "{out}");
        // A data command opens the door, reads the setting and speaks Chinese.
        let (code, out, _) = w.run(&["today"]);
        assert_eq!(code, OK);
        assert!(out.starts_with("今天 · 2026年12月14日星期一\n"), "{out}");
        assert!(out.contains("屏幕使用时间: "), "{out}");
    }

    #[test]
    fn german_today_has_the_german_words_and_date() {
        let w = World::running();
        *w.fake.0.language.borrow_mut() = Some("de".to_string());
        let (_, out, _) = w.run(&["today"]);
        assert!(out.starts_with("Heute · Montag, 14. Dezember 2026\n"), "{out}");
    }

    /// An empty setting follows the system; a tag of a region follows its language (`de-AT` gives German).
    #[test]
    fn an_empty_setting_follows_the_system() {
        let w = World::stopped();
        *w.fake.0.system.borrow_mut() = "de-AT".to_string();
        let (code, _, err) = w.run(&["today"]);
        assert_eq!(code, NO_DATA);
        assert!(err.contains("Pulse läuft nicht"), "{err}");
        let w = World::running();
        *w.fake.0.language.borrow_mut() = Some(String::new());
        *w.fake.0.system.borrow_mut() = "fr_FR".to_string();
        let (_, out, _) = w.run(&["today"]);
        assert!(out.starts_with("Aujourd'hui · lundi 14 décembre 2026\n"), "{out}");
    }

    #[test]
    fn help_lists_mcp() {
        let w = World::running();
        let (_, out, _) = w.run(&["help"]);
        assert!(out.contains("  mcp      "), "{out}");
    }
}

// ---------- the way back (data-format 8.1) ----------

mod way_back {
    use super::*;

    fn answer_of(written: u64, dry_run: bool, undo: Option<&str>) -> Value {
        json!({ "target": "C:\\Users\\anna\\AppData\\Local\\Pulse", "dry_run": dry_run, "written": written,
                "skipped_overlap": 2, "not_written": 3, "undo_copy": undo })
    }

    fn params_of(w: &World) -> Value {
        w.fake.0.calls.borrow().iter().rev().find(|(m, _)| m == "data.export_for_pulse_2").expect("the call was made").1.clone()
    }

    #[test]
    fn export_for_pulse_2_asks_the_door_with_the_options_and_prints_the_numbers() {
        let w = World::running();
        w.answer("data.export_for_pulse_2", Ok(answer_of(5, false, Some("digital_wellbeing.db.before-pulse3"))));
        let (code, out, _) = w.run(&["export", "--for-pulse-2", "--to", "C:\\Pulse", "--from", "2026-12-01"]);
        assert_eq!(code, OK, "{out}");
        assert_eq!(params_of(&w), json!({ "to": "C:\\Pulse", "from": "2026-12-01" }));
        assert!(out.contains("plain file"), "the person is told before the write: {out}");
        assert!(out.contains("Wrote 5 rows") && out.contains("Skipped 2") && out.contains("3 rows cannot be written"), "{out}");
        assert!(out.contains("digital_wellbeing.db.before-pulse3"), "{out}");
    }

    #[test]
    fn export_for_pulse_2_dry_run_says_nothing_was_written() {
        let w = World::running();
        w.answer("data.export_for_pulse_2", Ok(answer_of(4, true, None)));
        let (code, out, _) = w.run(&["export", "--for-pulse-2", "--dry-run"]);
        assert_eq!(code, OK);
        assert_eq!(params_of(&w), json!({ "dry_run": true }));
        assert!(out.contains("Dry run. Would write 4 rows") && out.contains("Nothing was written"), "{out}");
    }

    #[test]
    fn export_for_pulse_2_shows_the_reason_when_pulse_2_runs_and_needs_the_service() {
        let w = World::running();
        w.answer("data.export_for_pulse_2", Err(("bad_params".into(), "The parameters are wrong. Pulse 2 is running. Close it and try again. Nothing was written.".into())));
        let (code, _, err) = w.run(&["export", "--for-pulse-2"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("Pulse 2 is running"), "{err}");
        let (code, _, err) = World::stopped().run(&["export", "--for-pulse-2"]);
        assert_eq!(code, NO_DATA, "{err}");
    }

    #[test]
    fn export_without_for_pulse_2_or_with_a_bad_date_fails_before_any_call() {
        let w = World::running();
        assert_eq!(w.run(&["export"]).0, ERROR);
        assert_eq!(w.run(&["export", "--for-pulse-2", "--from", "yesterday"]).0, ERROR);
        assert_eq!(w.run(&["export", "--for-pulse-2", "--to"]).0, ERROR);
        assert_eq!(w.run(&["export", "--for-pulse-2", "--nope"]).0, ERROR);
        assert!(!w.methods().iter().any(|m| m == "data.export_for_pulse_2"));
    }
}

// ---------- linking: the same calls as the screen, with clicks replaced by words ----------

#[cfg(feature = "linking")]
mod link {
    use super::*;

    fn stamp() -> Value {
        json!({ "utc_ms": 1797150600000i64, "offset_min": 60 })
    }

    #[test]
    fn a_code_is_shown_and_the_kind_is_sent() {
        let w = World::running();
        w.answer("link.start", Ok(json!({ "code": "KQTM-RXCF", "expires_at": stamp(), "ways": ["home_network"] })));
        let (code, out, _) = w.run(&["link", "show", "--kind", "child"]);
        assert_eq!(code, OK);
        assert!(out.contains("KQTM-RXCF"), "{out}");
        let calls = w.fake.0.calls.borrow();
        let (_, params) = calls.iter().find(|(m, _)| m == "link.start").expect("link.start");
        assert_eq!(params, &json!({ "kind": "child" }));
    }

    #[test]
    fn a_typed_code_is_accepted_in_capitals() {
        let w = World::running();
        w.answer("link.accept", Ok(json!({ "member": "6f1c", "label": "PC 1", "os": "windows", "kind": "self", "state": "active", "last_seen": null, "ways": [] })));
        let (code, out, _) = w.run(&["link", "kqtm-rxcf"]);
        assert_eq!(code, OK);
        assert!(out.contains("PC 1"), "{out}");
        let calls = w.fake.0.calls.borrow();
        let (_, params) = calls.iter().find(|(m, _)| m == "link.accept").expect("link.accept");
        assert_eq!(params, &json!({ "code": "KQTM-RXCF", "kind": "self" }));
    }

    #[test]
    fn the_list_and_the_removal() {
        let w = World::running();
        w.answer("link.list", Ok(json!({ "members": [ { "member": "6f1c", "label": "PC 1", "os": "windows", "kind": "self", "state": "active", "last_seen": stamp(), "ways": [], "waiting": 0 } ], "ways": [] })));
        let (code, out, _) = w.run(&["link"]);
        assert_eq!(code, OK);
        assert!(out.contains("6f1c") && out.contains("PC 1") && out.contains("Linked"), "{out}");
        w.answer("link.remove", Ok(json!({ "removed": true })));
        let (code, out, _) = w.run(&["link", "remove", "6f1c"]);
        assert_eq!(code, OK);
        assert!(out.contains("Removed"), "{out}");
        assert!(w.methods().contains(&"link.remove".to_string()));
    }

    #[test]
    fn a_wrong_code_fails_with_the_door_message_and_a_bad_kind_is_refused() {
        let w = World::running();
        w.answer("link.accept", Err(("code_wrong".to_string(), "The code did not match.".to_string())));
        let (code, _, err) = w.run(&["link", "ABCD-EFGH"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("code did not match"), "{err}");
        let (code, _, err) = w.run(&["link", "show", "--kind", "cousin"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("Usage: pulse link"), "{err}");
    }

    #[test]
    fn with_no_service_it_says_so() {
        let (code, _, err) = World::stopped().run(&["link"]);
        assert_eq!(code, NO_DATA);
        assert!(!err.is_empty());
    }
}

// ---------- the account of the paid sync: the same calls as the screen ----------

#[cfg(feature = "accounts")]
mod account {
    use super::*;

    fn status(state: &str, ended: Value) -> Value {
        let on = state == "signed_in";
        let sync = if on { "ok" } else { "off" };
        let plan = if on { json!({ "state": "trial", "until": null }) } else { Value::Null };
        let pcs = if on { json!(2) } else { Value::Null };
        json!({ "available": true, "state": state, "sync": sync, "sign_in": null, "plan": plan, "pcs": pcs, "ended": ended })
    }

    #[test]
    fn the_state_is_printed_from_the_door_and_never_calls_anything_else() {
        let w = World::running();
        w.answer("account.status", Ok(status("signed_in", Value::Null)));
        let (code, out, _) = w.run(&["account"]);
        assert_eq!(code, OK);
        assert!(out.contains("Signed in.") && out.contains("free trial") && out.contains("Syncing") && out.contains("Other PCs in the account: 2"), "{out}");
        assert!(w.methods().iter().all(|m| ["hello", "account.status"].contains(&m.as_str())), "{:?}", w.methods());
        w.answer("account.status", Ok(status("signed_out", json!("removed"))));
        let (code, out, _) = w.run(&["account", "status"]);
        assert_eq!(code, OK);
        assert!(out.contains("Not signed in.") && out.contains("removed from the account"), "{out}");
        let mut none = status("signed_out", Value::Null);
        none["available"] = json!(false);
        w.answer("account.status", Ok(none));
        assert!(w.run(&["account"]).1.contains("not open yet"));
    }

    #[test]
    fn sign_in_prints_the_page_and_the_code_and_waits_for_the_end() {
        let w = World::running();
        let mut started = status("signing_in", Value::Null);
        started["sign_in"] = json!({ "user_code": "ABCD-EFGH", "page": "https://account.example/account/add-pc?code=ABCD-EFGH", "expires": stamp(1797150600000) });
        w.answer("account.sign_in", Ok(started));
        w.answer("account.status", Ok(status("signed_in", Value::Null)));
        let (code, out, _) = w.run(&["account", "sign-in"]);
        assert_eq!(code, OK, "{out}");
        assert!(out.contains("https://account.example/account/add-pc?code=ABCD-EFGH") && out.contains("ABCD-EFGH") && out.contains("Signed in."), "{out}");
        // A refused sign-in ends with the reason and an error code.
        let w = World::running();
        w.answer("account.sign_in", Ok(status("signing_in", Value::Null)));
        w.answer("account.status", Ok(status("signed_out", json!("refused"))));
        let (code, _, err) = w.run(&["account", "sign-in"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("refused on the website"), "{err}");
    }

    #[test]
    fn sign_out_says_that_the_data_stays_and_a_wrong_word_shows_the_usage() {
        let w = World::running();
        w.answer("account.sign_out", Ok(status("signed_out", Value::Null)));
        let (code, out, _) = w.run(&["account", "sign-out"]);
        assert_eq!(code, OK);
        assert!(out.contains("Your data stays on this PC"), "{out}");
        assert!(w.methods().contains(&"account.sign_out".to_string()));
        let (code, _, err) = w.run(&["account", "delete"]);
        assert_eq!(code, ERROR);
        assert!(err.contains("Usage: pulse account"), "{err}");
        let (code, _, _) = World::stopped().run(&["account"]);
        assert_eq!(code, NO_DATA);
    }
}
