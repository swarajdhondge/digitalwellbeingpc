//! The test peer of the door, for a Windows test machine (the test script). On macOS (the test script) only the modes for the REAL service run: `watch`, `call` and `check-service`.
//!
//! It plays the service for the real helper: it makes the user pipe, starts the helper with a start token, answers
//! `hello` and `helper.hello`, sends `do.watch_idle`, a `do.poll` of the safety check every 5 s and a `do.poll` of the
//! sound every 10 s (door E.6), and writes every line that the helper sends to `events.jsonl`. The real service is card
//! an earlier step; this peer exists so that the helper can be tested before and without it.
//!
//! `door_peer serve --out DIR --helper EXE [--seconds N] [--threshold S] [--token T]`
//! `door_peer check --out DIR [--switch-log FILE] [--phases FILE] [--threshold S]`  (the logs default to DIR\switch.log and DIR\phases.log)
//!
//! With the REAL service (the test script) there is no peer: the service starts the
//! helper. Then:
//! `door_peer watch --out DIR`  is a client of the service (kind tray): it subscribes to every event, asks `usage.today` every
//!   second and `status.get` every 5 s, writes `DIR\events.jsonl`, and at `DIR\stop` asks `capabilities.get` and ends the
//!   service with `service.stop`.
//! `door_peer check-service --out DIR [--threshold S]`  reads that record and gives the verdicts (`result.json`).
//!
//! Control: a file `DIR\control\<name>.json` with one JSON-RPC notification (a `do.*` command) is sent to the helper
//! and renamed to `.sent`. The file `DIR\stop` ends the run.

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
    eprintln!("door_peer runs on Windows and macOS only");
    std::process::exit(2);
}

#[cfg(any(windows, target_os = "macos"))]
fn main() {
    std::process::exit(imp::main());
}

#[cfg(any(windows, target_os = "macos"))]
mod imp {
    use pulse_helper::pipe;
    #[cfg_attr(not(windows), allow(unused_imports))]
    use pulse_helper::roomcheck::{self, Ending, Verdict};
    use serde_json::{Value, json};
    #[cfg_attr(not(windows), allow(unused_imports))]
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::path::{Path, PathBuf};
    #[cfg_attr(not(windows), allow(unused_imports))]
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn now_ms() -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
    }

    fn arg(args: &[String], name: &str) -> Option<String> {
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
    }

    pub fn main() -> i32 {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("call") {
            return call(&args);
        }
        let Some(out) = arg(&args, "--out").map(PathBuf::from) else {
            eprintln!("door_peer: --out DIR is required");
            return 2;
        };
        let threshold: i64 = arg(&args, "--threshold").and_then(|t| t.parse().ok()).unwrap_or(20);
        match args.first().map(String::as_str) {
            #[cfg(windows)]
            Some("serve") => serve(&args, &out, threshold),
            #[cfg(windows)]
            Some("check") => check(&args, &out, threshold),
            Some("watch") => watch(&args, &out),
            Some("check-service") => check_service(&args, &out, threshold),
            _ => {
                eprintln!("door_peer: serve or check");
                2
            }
        }
    }

    /// The address of the door of this user: the named pipe on Windows, the socket in the data folder on macOS.
    fn door_name() -> Result<String, String> {
        #[cfg(windows)]
        return pipe::user_pipe_name().map_err(|e| e.to_string());
        #[cfg(target_os = "macos")]
        return pulse_helper::paths::door_socket_path(&|n| std::env::var(n).ok()).map(|p| p.to_string_lossy().into_owned());
    }

    /// The capability list of the helper of this system, as the door shows it.
    fn want_capabilities() -> Value {
        #[cfg(windows)]
        return serde_json::to_value(pulse_sys_windows::caps::windows_capabilities().to_door()).unwrap_or(Value::Null);
        #[cfg(target_os = "macos")]
        return serde_json::to_value(pulse_sys_macos::caps::macos_capabilities().to_door()).unwrap_or(Value::Null);
    }

    /// Items whose state the system part decides at run time (spec 2.7 and 2.8; `crates/pulse-sys-macos/src/caps.rs`): the test machine
    /// has no app bundle (alerts `limited`) and may have no output device (sound all `no`). The rest must equal the column.
    fn either_states() -> &'static [(&'static str, &'static [&'static str])] {
        #[cfg(target_os = "macos")]
        return &[
            ("sound_level", &["limited", "no"]),
            ("sound_device", &["yes", "no"]),
            ("show_alert", &["yes", "limited"]),
            ("alert_click", &["yes", "limited"]),
        ];
        #[cfg(windows)]
        return &[];
    }

    #[cfg(windows)]
    struct Record {
        file: File,
    }

    #[cfg(windows)]
    impl Record {
        fn line(&mut self, dir: &str, text: &str) {
            let msg: Value = serde_json::from_str(text).unwrap_or(Value::String(text.to_string()));
            let line = json!({"t": now_ms(), "dir": dir, "msg": msg});
            if let Err(e) = writeln!(self.file, "{line}").and_then(|()| self.file.flush()) {
                eprintln!("door_peer: the record could not be written: {e}");
            }
        }
    }

    #[cfg(windows)]
    fn serve(args: &[String], out: &Path, threshold: i64) -> i32 {
        let Some(helper) = arg(args, "--helper") else {
            eprintln!("door_peer: --helper EXE is required");
            return 2;
        };
        let seconds: u64 = arg(args, "--seconds").and_then(|t| t.parse().ok()).unwrap_or(120);
        let token = arg(args, "--token").unwrap_or_else(|| "0f3a9c51d27e4b86a1c05d9e7b2f4a63".to_string());
        if let Err(e) = std::fs::create_dir_all(out.join("control")) {
            eprintln!("door_peer: {e}");
            return 2;
        }
        let file = match OpenOptions::new().create(true).append(true).open(out.join("events.jsonl")) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("door_peer: {e}");
                return 2;
            }
        };
        let mut record = Record { file };
        let name = match pipe::user_pipe_name() {
            Ok(n) => n,
            Err(e) => {
                eprintln!("door_peer: {e}");
                return 2;
            }
        };
        // The pipe exists before the helper starts.
        let (tx_ready, rx_ready) = mpsc::channel();
        let name2 = name.clone();
        let accept = std::thread::spawn(move || {
            let _ = tx_ready.send(());
            pipe::serve_one(&name2, Duration::from_secs(60))
        });
        let _ = rx_ready.recv();
        std::thread::sleep(Duration::from_millis(300));
        let log_out = File::create(out.join("helper.out.txt")).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
        let log_err = File::create(out.join("helper.err.txt")).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
        let mut child = match Command::new(&helper).env("PULSE_START_TOKEN", &token).stdout(log_out).stderr(log_err).spawn() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("door_peer: the helper did not start: {e}");
                return 2;
            }
        };
        let pipe = match accept.join() {
            Ok(Ok(p)) => p,
            Ok(Err(e)) => {
                eprintln!("door_peer: no helper came to the pipe: {e}");
                let _ = child.kill();
                return 2;
            }
            Err(_) => return 2,
        };
        let (reader, mut writer) = match (pipe.reader(), pipe.writer()) {
            (Ok(r), Ok(w)) => (r, w),
            _ => return 2,
        };
        let (tx, rx) = mpsc::channel::<Option<String>>();
        std::thread::spawn(move || {
            let mut reader = reader;
            loop {
                match reader.read_line() {
                    Ok(Some(l)) => {
                        if tx.send(Some(l)).is_err() {
                            return;
                        }
                    }
                    _ => {
                        let _ = tx.send(None);
                        return;
                    }
                }
            }
        });

        let started = Instant::now();
        let mut command_id = 1000u64;
        let mut polls_sent = 0usize;
        let mut last_safety = Instant::now();
        let mut last_sound = Instant::now();
        let mut ready = false;
        let send = |writer: &mut pipe::PipeWriter, record: &mut Record, text: String| {
            record.line("out", &text);
            let _ = writer.send(&format!("{text}\n"));
        };
        let result = |id: &Value, result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string();
        loop {
            if started.elapsed() > Duration::from_secs(seconds) || out.join("stop").exists() {
                break;
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Some(line)) => {
                    record.line("in", &line);
                    let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                    let id = v.get("id").cloned().unwrap_or(Value::Null);
                    match v.get("method").and_then(Value::as_str) {
                        Some("hello") => send(&mut writer, &mut record, result(&id, json!({"door_version": 1, "service_version": "door-peer", "run_mode": "user"}))),
                        Some("helper.hello") => {
                            let good = v.pointer("/params/start_token").and_then(Value::as_str) == Some(token.as_str());
                            if good {
                                send(&mut writer, &mut record, result(&id, json!({"user": "00000000-0000-4000-8000-000000000000", "now": {"utc_ms": now_ms(), "offset_min": 0}})));
                            } else {
                                let e = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32001, "name": "not_allowed", "message": "bad token"}});
                                send(&mut writer, &mut record, e.to_string());
                            }
                        }
                        Some("sys.capabilities") => {
                            if !ready {
                                ready = true;
                                let items = v.pointer("/params/items").cloned().unwrap_or(Value::Null);
                                let _ = std::fs::write(out.join("capabilities.json"), serde_json::to_string_pretty(&items).unwrap_or_default());
                                command_id += 1;
                                let c = json!({"jsonrpc": "2.0", "method": "do.watch_idle", "params": {"command_id": command_id, "thresholds_s": [threshold]}});
                                send(&mut writer, &mut record, c.to_string());
                                last_safety = Instant::now() - Duration::from_secs(5);
                            }
                            send(&mut writer, &mut record, result(&id, json!({})));
                        }
                        Some(_) if !id.is_null() => send(&mut writer, &mut record, result(&id, json!({}))),
                        _ => {}
                    }
                }
                Ok(None) => {
                    record.line("in", "{\"note\":\"the helper closed the pipe\"}");
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if ready && last_safety.elapsed() >= Duration::from_secs(5) {
                last_safety = Instant::now();
                command_id += 1;
                polls_sent += 1;
                let c = json!({"jsonrpc": "2.0", "method": "do.poll", "params": {"command_id": command_id, "what": ["safety_check"]}});
                send(&mut writer, &mut record, c.to_string());
            }
            if ready && last_sound.elapsed() >= Duration::from_secs(10) {
                last_sound = Instant::now();
                command_id += 1;
                let c = json!({"jsonrpc": "2.0", "method": "do.poll", "params": {"command_id": command_id, "what": ["sound"]}});
                send(&mut writer, &mut record, c.to_string());
            }
            // control files
            if let Ok(rd) = std::fs::read_dir(out.join("control")) {
                let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
                files.sort();
                for f in files {
                    if let Ok(text) = std::fs::read_to_string(&f) {
                        send(&mut writer, &mut record, text.trim().to_string());
                    }
                    let _ = std::fs::rename(&f, f.with_extension("sent"));
                }
            }
        }
        // Let the helper finish an answer that it is writing now. A poll that this peer sent in the last loop turn (the stop file came in
        // the same 100 ms) was answered in 0 to 3 ms; when the door closed in the same millisecond the helper's write failed and it ended
        // with exit code 5 (run 20261218-015809, M9). The lines are recorded; no answer is sent.
        let drain_end = Instant::now() + Duration::from_millis(500);
        while Instant::now() < drain_end {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Some(line)) => record.line("in", &line),
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        // Close the door and see how the helper ends.
        pipe.disconnect();
        let wait = Instant::now();
        let exit_code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) if wait.elapsed() < Duration::from_secs(10) => std::thread::sleep(Duration::from_millis(100)),
                _ => {
                    let _ = child.kill();
                    break None;
                }
            }
        };
        let _ = std::fs::write(out.join("helper-exit.json"), json!({"exit_code": exit_code, "safety_polls_sent": polls_sent}).to_string());
        println!("door_peer: helper exit code {exit_code:?}, safety polls sent {polls_sent}");
        0
    }

    /// A client of the real service. Everything it hears is written to `events.jsonl` (see `roomcheck::parse_service_record`).
    /// With `--setup FILE` it first sends each line of the file as one call (`{"method":..., "params": {...}}`), and with
    /// `--kind` it says hello as that kind (the setup of the parity run needs `screen`). With `--passive` it asks nothing
    /// by itself (no `usage.today` every second), so that it costs the service nothing: it only listens, until the
    /// door closes or `--seconds` pass. The parity run uses it to write down the moment of every alert.
    fn watch(args: &[String], out: &Path) -> i32 {
        let passive = args.iter().any(|a| a == "--passive");
        let kind = arg(args, "--kind").unwrap_or_else(|| "tray".to_string());
        let max_seconds: u64 = arg(args, "--seconds").and_then(|s| s.parse().ok()).unwrap_or(1500);
        let setup: Vec<Value> = arg(args, "--setup")
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| t.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect())
            .unwrap_or_default();
        use pulse_helper::pipe::ServerMustBe;
        use std::collections::HashMap;
        let file = match OpenOptions::new().create(true).append(true).open(out.join("events.jsonl")) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("door_peer: {e}");
                return 2;
            }
        };
        let mut file = file;
        let name = match door_name() {
            Ok(n) => n,
            Err(e) => {
                eprintln!("door_peer: {e}");
                return 2;
            }
        };
        let door = match pipe::connect(&name, ServerMustBe::SameUser, Duration::from_secs(90)) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("door_peer: the service door could not be opened: {e}");
                return 2;
            }
        };
        let (reader, mut writer) = match (door.reader(), door.writer()) {
            (Ok(r), Ok(w)) => (r, w),
            _ => return 2,
        };
        let (tx, rx) = mpsc::channel::<Option<String>>();
        std::thread::spawn(move || {
            let mut reader = reader;
            loop {
                match reader.read_line() {
                    Ok(Some(l)) => {
                        if tx.send(Some(l)).is_err() {
                            return;
                        }
                    }
                    _ => {
                        let _ = tx.send(None);
                        return;
                    }
                }
            }
        });
        let mut calls: HashMap<i64, &'static str> = HashMap::new();
        let mut next_id = 1i64;
        let mut ask = |writer: &mut pipe::PipeWriter, calls: &mut HashMap<i64, &'static str>, method: &'static str, params: Value| {
            let id = next_id;
            next_id += 1;
            calls.insert(id, method);
            let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
            let _ = writer.send(&format!("{line}\n"));
        };
        let topics: Vec<&str> = pulse_types::session::Topic::ALL.iter().map(|t| t.wire_name()).collect();
        ask(&mut writer, &mut calls, "hello", json!({"door_version": 1, "client": kind, "client_version": "3.0.0"}));
        ask(&mut writer, &mut calls, "events.subscribe", json!({"topics": topics}));
        for call in &setup {
            let method: &'static str = Box::leak(call["method"].as_str().unwrap_or("").to_string().into_boxed_str());
            ask(&mut writer, &mut calls, method, call["params"].clone());
        }
        let mut last_today = Instant::now();
        let mut last_status = Instant::now() - Duration::from_secs(10);
        let mut stopping: Option<Instant> = None;
        let mut stop_sent = false;
        let started = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Some(line)) => {
                    let msg: Value = serde_json::from_str(&line).unwrap_or(Value::String(line));
                    let mut rec = json!({"t": now_ms(), "dir": "in", "msg": msg});
                    if let Some(c) = rec["msg"].get("id").and_then(Value::as_i64).and_then(|i| calls.get(&i)) {
                        rec["call"] = json!(c);
                    }
                    let _ = writeln!(file, "{rec}").and_then(|()| file.flush());
                }
                Ok(None) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if passive {
                if started.elapsed() > Duration::from_secs(max_seconds) {
                    break;
                }
                continue;
            }
            if stopping.is_none() && out.join("stop").exists() {
                // the last questions, then the end of the service
                ask(&mut writer, &mut calls, "capabilities.get", json!({}));
                ask(&mut writer, &mut calls, "status.get", json!({}));
                stopping = Some(Instant::now());
            } else if stopping.is_none() {
                if last_today.elapsed() >= Duration::from_secs(1) {
                    last_today = Instant::now();
                    ask(&mut writer, &mut calls, "usage.today", json!({}));
                }
                if last_status.elapsed() >= Duration::from_secs(5) {
                    last_status = Instant::now();
                    ask(&mut writer, &mut calls, "status.get", json!({}));
                }
            }
            if let Some(at) = stopping {
                if !stop_sent && at.elapsed() >= Duration::from_secs(2) {
                    stop_sent = true;
                    ask(&mut writer, &mut calls, "service.stop", json!({}));
                }
                if at.elapsed() > Duration::from_secs(30) {
                    break;
                }
            }
            if started.elapsed() > Duration::from_secs(1500) {
                break;
            }
        }
        0
    }

    /// One call to the service as a `screen` client; the `result` object goes to stdout on one line (an earlier step reads the
    /// numbers of Pulse 3 after the stop with `usage.apps`, `usage.range`, `usage.week`, `rules.get`). Exit 0 for a result.
    fn call(args: &[String]) -> i32 {
        use pulse_helper::pipe::ServerMustBe;
        let Some(method) = arg(args, "--method") else {
            eprintln!("door_peer call: --method M is required");
            return 2;
        };
        let params: Value = arg(args, "--params").and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_else(|| json!({}));
        let name = match door_name() {
            Ok(n) => n,
            Err(e) => {
                eprintln!("door_peer: {e}");
                return 2;
            }
        };
        let door = match pipe::connect(&name, ServerMustBe::SameUser, Duration::from_secs(20)) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("door_peer: the service door could not be opened: {e}");
                return 2;
            }
        };
        let (mut reader, mut writer) = match (door.reader(), door.writer()) {
            (Ok(r), Ok(w)) => (r, w),
            _ => return 2,
        };
        let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "hello", "params": {"door_version": 1, "client": "screen", "client_version": "3.0.0"}});
        let ask = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
        if writer.send(&format!("{hello}\n{ask}\n")).is_err() {
            eprintln!("door_peer: the write failed");
            return 2;
        }
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(60) {
            match reader.read_line() {
                Ok(Some(line)) => {
                    let msg: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                    if msg["id"] == json!(2) {
                        if msg.get("result").is_some() {
                            println!("{}", msg["result"]);
                            return 0;
                        }
                        println!("{}", msg);
                        return 1;
                    }
                }
                _ => break,
            }
        }
        eprintln!("door_peer: no answer");
        2
    }

    /// The verdicts of the run with the real service.
    fn check_service(args: &[String], out: &Path, threshold: i64) -> i32 {
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let rec = roomcheck::parse_service_record(&read(&out.join("events.jsonl")));
        let switch_log = roomcheck::parse_log(&read(&arg(args, "--switch-log").map(PathBuf::from).unwrap_or_else(|| out.join("switch.log"))));
        let phases = roomcheck::parse_log(&read(&arg(args, "--phases").map(PathBuf::from).unwrap_or_else(|| out.join("phases.log"))));
        let exit: Value = serde_json::from_str(&read(&out.join("helper-exit.json"))).unwrap_or(Value::Null);
        let helper_exit = exit.get("exit_code").and_then(Value::as_i64).map(|c| c as i32);
        let want = want_capabilities();
        let mut verdicts: Vec<Verdict> = vec![
            roomcheck::m1(&rec.front, &switch_log),
            roomcheck::m2_service(&rec, &switch_log),
            roomcheck::m9_service(&rec, helper_exit),
            roomcheck::m10_service(&rec, &phases, threshold),
        ];
        // The desktop case is Windows only: on a Mac the desktop is the Finder, which is an app like the others.
        #[cfg(windows)]
        verdicts.push(roomcheck::desktop_service(&rec, &switch_log, &phases));
        verdicts.push(roomcheck::capabilities_via_service_either(rec.capabilities.as_ref(), &want, either_states()));
        let mut pass = true;
        for v in &verdicts {
            println!("{} {}: {}", if v.pass { "PASS" } else { "FAIL" }, v.id, v.text);
            pass &= v.pass;
        }
        let doc = json!({"pass": pass, "real_service": true, "verdicts": verdicts.iter().map(Verdict::to_json).collect::<Vec<_>>()});
        let _ = std::fs::write(out.join("result.json"), serde_json::to_string_pretty(&doc).unwrap_or_default());
        i32::from(!pass)
    }

    #[cfg(windows)]
    fn check(args: &[String], out: &Path, threshold: i64) -> i32 {
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let record = roomcheck::parse_record(&read(&out.join("events.jsonl")));
        let from_arg_or = |name: &str, default: &str| arg(args, name).map(PathBuf::from).unwrap_or_else(|| out.join(default));
        let switch_log = roomcheck::parse_log(&read(&from_arg_or("--switch-log", "switch.log")));
        let phases = roomcheck::parse_log(&read(&from_arg_or("--phases", "phases.log")));
        let alerts_log = roomcheck::parse_log(&read(&out.join("alerts.log")));
        let exit: Value = serde_json::from_str(&read(&out.join("helper-exit.json"))).unwrap_or(Value::Null);
        let ending = Ending {
            exit_code: exit.get("exit_code").and_then(Value::as_i64).map(|c| c as i32),
            safety_polls_sent: exit.get("safety_polls_sent").and_then(Value::as_u64).unwrap_or(0) as usize,
        };
        let mut verdicts: Vec<Verdict> = vec![
            roomcheck::m1(&record, &switch_log),
            roomcheck::m2(&record, &switch_log),
            roomcheck::m9(&record, &ending),
            roomcheck::m10(&record, &phases, threshold),
            roomcheck::desktop(&record, &phases),
            roomcheck::checks_match_the_log(&record, &switch_log),
            roomcheck::sound(&record),
            roomcheck::sessions(&record, &phases),
            roomcheck::alerts(&record, &alerts_log),
        ];
        verdicts.push(capability_verdict(out));
        let mut pass = true;
        for v in &verdicts {
            println!("{} {}: {}", if v.pass { "PASS" } else { "FAIL" }, v.id, v.text);
            pass &= v.pass;
        }
        let doc = json!({"pass": pass, "verdicts": verdicts.iter().map(Verdict::to_json).collect::<Vec<_>>()});
        let _ = std::fs::write(out.join("result.json"), serde_json::to_string_pretty(&doc).unwrap_or_default());
        i32::from(!pass)
    }

    /// The capability list that the helper sent equals the one of `pulse_sys_windows::caps` (which a test on the Mac
    /// holds against the Windows column of `spec/system-part.md`). It is printed too.
    #[cfg(windows)]
    fn capability_verdict(out: &Path) -> Verdict {
        let sent: Value = std::fs::read_to_string(out.join("capabilities.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        let want = serde_json::to_value(pulse_sys_windows::caps::windows_capabilities().to_door()).unwrap_or(Value::Null);
        let lines: Vec<String> = sent
            .as_array()
            .map(|a| a.iter().map(|e| format!("{}={}", e["item"].as_str().unwrap_or("?"), e["state"].as_str().unwrap_or("?"))).collect())
            .unwrap_or_default();
        println!("capability list sent by the helper: {}", lines.join(" "));
        Verdict { id: "C", pass: !sent.is_null() && sent == want, text: format!("{} items; equals the Windows column: {}", lines.len(), sent == want) }
    }
}
