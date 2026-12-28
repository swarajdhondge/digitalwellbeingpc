//! The MCP server, tested through the real `pulse` program on its standard input and output, and a test
//! service on a real socket. Unix only: the Windows variant needs a pipe server (the Windows run is a later check).

#[cfg(unix)]
mod mcp {
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// The one list of names the server may offer. A tool outside it fails the test.
    const READ_LIST: [&str; 7] = ["today", "week", "apps", "sound", "focus", "goal", "limits"];

    /// The second fixed list: the tools that only ask for a change. Each ends in `needs_confirm`.
    const CHANGE_LIST: [&str; 3] = ["ask_control", "ask_more_time", "ask_drop_limit"];

    fn data_dir(tag: &str) -> PathBuf {
        // A short path: a Unix socket path may have at most 100 bytes.
        let dir = std::env::temp_dir().join(format!("pmcp-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("data folder");
        dir
    }

    /// The program `pulse mcp` and a way to talk to it.
    struct Client {
        child: Child,
        stdin: Option<ChildStdin>,
        lines: Receiver<String>,
        next_id: i64,
    }

    impl Client {
        fn start(dir: &Path) -> Client {
            Client::start_with(dir, &[])
        }

        fn start_with(dir: &Path, env: &[(&str, &str)]) -> Client {
            let mut child = Command::new(env!("CARGO_BIN_EXE_pulse"))
                .arg("mcp")
                .envs(env.iter().copied())
                .env("PULSE_DATA_DIR", dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .expect("start pulse mcp");
            let stdout = child.stdout.take().expect("stdout");
            let (tx, lines) = channel();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        return;
                    }
                }
            });
            let stdin = child.stdin.take();
            let mut client = Client { child, stdin, lines, next_id: 1 };
            let init = client.request(
                "initialize",
                json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }),
            );
            assert!(init["result"]["capabilities"]["tools"].is_object(), "the server offers tools: {init}");
            client.notify("notifications/initialized");
            client
        }

        fn send(&mut self, message: &Value) {
            let stdin = self.stdin.as_mut().expect("stdin open");
            writeln!(stdin, "{message}").and_then(|()| stdin.flush()).expect("write to pulse mcp");
        }

        fn notify(&mut self, method: &str) {
            self.send(&json!({ "jsonrpc": "2.0", "method": method }));
        }

        fn request(&mut self, method: &str, params: Value) -> Value {
            let id = self.next_id;
            self.next_id += 1;
            self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
            loop {
                let line = self.lines.recv_timeout(Duration::from_secs(20)).expect("an answer within 20 s");
                // Every line of standard output must be one JSON message.
                let value: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("stdout holds only JSON, got {line:?}: {e}"));
                if value["id"] == json!(id) {
                    return value;
                }
            }
        }

        fn tool_names(&mut self) -> Vec<String> {
            let answer = self.request("tools/list", json!({}));
            answer["result"]["tools"].as_array().expect("tools").iter().map(|t| t["name"].as_str().expect("name").to_string()).collect()
        }

        /// A tool call: `(is_error, text)`.
        fn call(&mut self, name: &str, arguments: Value) -> (bool, String) {
            let answer = self.request("tools/call", json!({ "name": name, "arguments": arguments }));
            assert!(answer["error"].is_null(), "the call is answered, not refused: {answer}");
            let result = &answer["result"];
            (result["isError"].as_bool().unwrap_or(false), result["content"][0]["text"].as_str().expect("text").to_string())
        }

        fn finish(mut self) {
            drop(self.stdin.take());
            let status = self.child.wait().expect("wait");
            assert!(status.success(), "pulse mcp ends cleanly when the client closes: {status}");
        }
    }

    /// A test service: answers every call with `answer(method, params)` and logs the methods it saw.
    fn serve(listener: UnixListener, seen: Arc<Mutex<Vec<String>>>, answer: fn(&str, &Value) -> Value) {
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let seen = seen.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                    let mut writer = stream;
                    let mut line = String::new();
                    while reader.read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
                        let request: Value = serde_json::from_str(&line).expect("one JSON object for each line");
                        let method = request["method"].as_str().unwrap_or("").to_string();
                        seen.lock().expect("lock").push(method.clone());
                        let result = if method == "hello" && request["params"]["client"] != json!("mcp") {
                            // The door refuses an unknown kind; here the test refuses every kind but `mcp`.
                            let reply = json!({ "jsonrpc": "2.0", "id": request["id"],
                                "error": { "code": -32602, "name": "bad_params", "message": "the client kind must be mcp" } });
                            if writeln!(writer, "{reply}").is_err() {
                                return;
                            }
                            line.clear();
                            continue;
                        } else if method == "hello" {
                            json!({ "door_version": 1, "service_version": "3.0.0", "run_mode": "user",
                                    "caller": { "kind": "os_user", "user": null, "admin": false } })
                        } else {
                            answer(&method, &request["params"])
                        };
                        // A test service answers a change call with an error: `{ "__error": <the error object> }`.
                        let reply = match result.get("__error") {
                            Some(error) => json!({ "jsonrpc": "2.0", "id": request["id"], "error": error }),
                            None => json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }),
                        };
                        if writeln!(writer, "{reply}").is_err() {
                            return;
                        }
                        line.clear();
                    }
                });
            }
        });
    }

    fn stamp(ms: i64) -> Value {
        json!({ "utc_ms": ms, "offset_min": 60 })
    }

    fn today_result() -> Value {
        json!({ "day": "2026-12-14", "as_of": stamp(1797150600000), "screen_seconds": 5400,
                "goal": { "goal_minutes": 240, "percent": 37, "over": false, "over_seconds": 0 },
                "top_apps": [ { "app": "code", "name": "Code", "seconds": 3600, "category": "work", "percent": 66.7, "percent_of_max": 100.0 } ],
                "categories": { "work_seconds": 3600, "entertainment_seconds": 0, "other_seconds": 1800 },
            "breaks_taken": 0, "app_switches": 0, "average_focus_seconds": 0.0, "longest_focus_seconds": 0 })
    }

    fn canned(method: &str, params: &Value) -> Value {
        match method {
            "usage.today" => today_result(),
            "usage.week" => json!({ "week_start": "2026-12-14", "week_end": "2026-12-20", "asked": params, "total_seconds": 37800 }),
            "usage.apps" | "usage.sound" => json!({ "asked": params, "from": params["from"], "to": params["to"] }),
            "focus.current" => json!({ "session": null }),
            "focus.list" => json!({ "sessions": [ { "id": "1:41", "day": "2026-12-14" } ] }),
            "rules.get" => json!({
                "goal": { "minutes": 240, "notify": true, "remind_every_minutes": 0 },
                "limits": [ { "app": "discord", "name": "Discord", "enabled": true, "daily_minutes": 60, "used_seconds_today": 1200 } ] }),
            other => panic!("the MCP server called {other}, which is not a read call it may make"),
        }
    }

    fn with_service(tag: &str, test: impl FnOnce(&mut Client, &Mutex<Vec<String>>)) {
        let dir = data_dir(tag);
        let listener = UnixListener::bind(dir.join("pulse3.sock")).expect("bind");
        let seen = Arc::new(Mutex::new(Vec::new()));
        serve(listener, seen.clone(), canned);
        let mut client = Client::start(&dir);
        test(&mut client, &seen);
        client.finish();
    }

    #[test]
    fn only_the_fixed_read_tools_exist() {
        let dir = data_dir("list");
        let mut client = Client::start(&dir);
        let mut names = client.tool_names();
        names.sort();
        let mut want: Vec<String> = READ_LIST.iter().chain(CHANGE_LIST.iter()).map(|s| (*s).to_string()).collect();
        want.sort();
        assert_eq!(names, want, "the server offers a tool outside the two fixed lists, or lacks one");
        // The library lists are the same lists.
        let mut lib: Vec<String> = pulse_cli::mcp::READ_TOOLS.iter().chain(pulse_cli::mcp::CHANGE_TOOLS.iter()).map(|s| (*s).to_string()).collect();
        lib.sort();
        assert_eq!(lib, want);
        client.finish();
    }

    #[test]
    fn no_tool_name_says_change() {
        let dir = data_dir("verbs");
        let mut client = Client::start(&dir);
        for name in client.tool_names() {
            for verb in ["set", "put", "delete", "stop", "start", "add", "remove", "change", "update", "write", "block"] {
                assert!(!name.contains(verb), "tool {name} looks like a change tool");
            }
        }
        client.finish();
    }

    #[test]
    fn with_no_service_every_tool_says_pulse_is_not_running_and_creates_nothing() {
        let dir = data_dir("none");
        let mut client = Client::start(&dir);
        for name in READ_LIST {
            let (is_error, text) = client.call(name, json!({}));
            assert!(is_error, "{name} is an error result when no service runs");
            assert_eq!(text, "Pulse is not running, so there is nothing to show. Start it with: pulse start", "{name}");
        }
        client.finish();
        assert_eq!(std::fs::read_dir(&dir).expect("dir").count(), 0, "the folder stays empty: nothing started, nothing created");
    }

    #[test]
    fn the_today_tool_gives_the_door_result_unchanged() {
        with_service("today", |client, _| {
            let (is_error, text) = client.call("today", json!({}));
            assert!(!is_error);
            assert_eq!(serde_json::from_str::<Value>(&text).expect("JSON"), today_result());
        });
    }

    #[test]
    fn every_tool_answers_from_the_door_and_only_reads() {
        with_service("all", |client, seen| {
            let ask = |client: &mut Client, name: &str, args: Value| -> Value {
                let (is_error, text) = client.call(name, args);
                assert!(!is_error, "{name}: {text}");
                serde_json::from_str(&text).expect("JSON")
            };
            // The day comes from the service (usage.today), so the tool needs no clock.
            // The tools that read the rows of the PCs ask for all linked PCs; the others ask as they did.
            assert_eq!(ask(client, "apps", json!({}))["asked"], json!({ "from": "2026-12-14", "to": "2026-12-14", "pcs": ["all"] }));
            assert_eq!(ask(client, "apps", json!({ "top": 3 }))["asked"], json!({ "from": "2026-12-14", "to": "2026-12-14", "top": 3, "pcs": ["all"] }));
            assert_eq!(
                ask(client, "sound", json!({ "from": "2026-12-10", "to": "2026-12-12" }))["asked"],
                json!({ "from": "2026-12-10", "to": "2026-12-12" })
            );
            assert_eq!(ask(client, "week", json!({}))["asked"], json!({ "pcs": ["all"] }));
            assert_eq!(ask(client, "week", json!({ "date": "2026-12-01" }))["asked"], json!({ "date": "2026-12-01", "pcs": ["all"] }));
            let focus = ask(client, "focus", json!({}));
            assert_eq!(focus["current"], Value::Null);
            assert_eq!(focus["sessions"][0]["id"], "1:41");
            let goal = ask(client, "goal", json!({}));
            assert_eq!(goal["rule"]["minutes"], 240);
            assert_eq!(goal["progress"]["percent"], 37);
            assert_eq!(goal["screen_seconds"], 5400);
            let limits = ask(client, "limits", json!({}));
            assert_eq!(limits["limits"][0]["used_seconds_today"], 1200);

            let allowed = ["hello", "usage.today", "usage.week", "usage.apps", "usage.sound", "focus.current", "focus.list", "rules.get"];
            for method in seen.lock().expect("lock").iter() {
                assert!(allowed.contains(&method.as_str()), "the server called {method}, which is not a read call");
            }
        });
    }

    /// A service that holds every change call for a person, as the door does for the client kind `mcp`.
    fn holds_changes(method: &str, params: &Value) -> Value {
        match method {
            "controls.set" | "limit.more_time" | "limit.delete" => json!({ "__error": { "code": -32002, "name": "needs_confirm",
                "message": "A person must confirm this change first.",
                "data": { "confirm_id": "c7d2f0aa51e84b3f9a6c", "summary": format!("asked: {method} {params}"), "expires_at": stamp(1797150900000) } } }),
            other => panic!("the MCP server called {other}, which a change tool may not call"),
        }
    }

    #[test]
    fn every_change_tool_only_asks_and_says_that_a_person_must_confirm() {
        let dir = data_dir("ask");
        let listener = UnixListener::bind(dir.join("pulse3.sock")).expect("bind");
        let seen = Arc::new(Mutex::new(Vec::new()));
        serve(listener, seen.clone(), holds_changes);
        let mut client = Client::start(&dir);
        let cases = [
            ("ask_control", json!({ "control": "time_limit", "target": "discord", "number": 60 }), "controls.set"),
            ("ask_more_time", json!({ "target": "discord" }), "limit.more_time"),
            ("ask_drop_limit", json!({ "target": "discord" }), "limit.delete"),
        ];
        for (tool, args, method) in &cases {
            let (is_error, text) = client.call(tool, args.clone());
            assert!(!is_error, "{tool}: waiting for a person is not a failure: {text}");
            let answer: Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(answer["status"], "waiting_for_a_person", "{tool}");
            assert_eq!(answer["changed"], false, "{tool}");
            assert_eq!(answer["confirm_id"], "c7d2f0aa51e84b3f9a6c", "{tool}");
            assert!(answer["summary"].as_str().expect("summary").contains(method), "the summary is the one of the door: {answer}");
            assert!(answer["next"].as_str().expect("next").contains("You cannot confirm"), "{tool}");
        }
        // The calls went to the door as the change calls, and no confirm call was ever made.
        let seen = seen.lock().expect("lock").clone();
        for method in &seen {
            assert!(["hello", "controls.set", "limit.more_time", "limit.delete"].contains(&method.as_str()), "the server called {method}");
        }
        assert_eq!(seen.iter().filter(|m| m.as_str() != "hello").count(), 3);
        client.finish();
    }

    #[test]
    fn a_service_that_starts_later_is_found_by_the_next_call() {
        let dir = data_dir("late");
        let mut client = Client::start(&dir);
        assert!(client.call("today", json!({})).0, "an error while no service runs");
        let listener = UnixListener::bind(dir.join("pulse3.sock")).expect("bind");
        serve(listener, Arc::new(Mutex::new(Vec::new())), canned);
        let (is_error, text) = client.call("today", json!({}));
        assert!(!is_error, "{text}");
        client.finish();
    }

    #[test]
    fn a_tool_call_to_a_hung_service_times_out_and_pulse_mcp_ends_when_the_client_closes() {
        let dir = data_dir("hung");
        let listener = UnixListener::bind(dir.join("pulse3.sock")).expect("bind");
        // Accepts, reads, never answers.
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                std::thread::spawn(move || {
                    let mut line = String::new();
                    while reader.read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
                        line.clear();
                    }
                });
                kept.push(stream);
            }
        });
        let mut client = Client::start_with(&dir, &[("PULSE_MCP_READ_TIMEOUT_MS", "500")]);
        let began = std::time::Instant::now();
        let (is_error, text) = client.call("today", json!({}));
        assert!(is_error, "a hung service gives an error result: {text}");
        assert!(began.elapsed() < Duration::from_secs(5), "the tool answers within the limit: {:?}", began.elapsed());
        let began = std::time::Instant::now();
        client.finish();
        assert!(began.elapsed() < Duration::from_secs(2), "pulse mcp ends within 2 s of the close: {:?}", began.elapsed());
    }
}
