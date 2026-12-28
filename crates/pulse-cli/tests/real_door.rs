//! The command line on the real door: a socket (Unix) or a pipe (Windows) held by a test server. It proves the framing
//! (`hello` first, one line for each message), that nothing is created when no service runs, and that a server of the
//! wrong kind is refused.

#[cfg(unix)]
mod unix {
    use pulse_cli::app::{CliApp, NO_DATA, OK};
    use pulse_cli::door::RealBackend;
    use pulse_door_client::{ServerMustBe, connect};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;

    /// The tests set `PULSE_DATA_DIR` (read in a development build only): one at a time.
    static ENV: Mutex<()> = Mutex::new(());

    fn run(args: &[&str]) -> (i32, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        let code = CliApp::new(&RealBackend::cli(), &mut out, &mut err, false).run(&args);
        (code, String::from_utf8(out).expect("utf8"), String::from_utf8(err).expect("utf8"))
    }

    fn data_dir(tag: &str) -> PathBuf {
        // A short path: a Unix socket path may have at most 100 bytes.
        let dir = std::env::temp_dir().join(format!("pcli-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("data folder");
        dir
    }

    /// A service of the test: answers `hello` and `usage.today` on every connection, and logs every method it saw.
    fn serve(listener: UnixListener, seen: std::sync::Arc<Mutex<Vec<String>>>) {
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let seen = seen.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                    let mut writer = stream;
                    let mut line = String::new();
                    while reader.read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
                        let request: serde_json::Value = serde_json::from_str(&line).expect("one JSON object for each line");
                        let method = request["method"].as_str().unwrap_or("").to_string();
                        seen.lock().expect("lock").push(method.clone());
                        let result = match method.as_str() {
                            "hello" => serde_json::json!({ "door_version": 1, "service_version": "3.0.0", "run_mode": "user",
                                "caller": { "kind": "os_user", "user": null, "admin": false } }),
                            "usage.today" => serde_json::json!({ "day": "2026-12-14",
                                "as_of": { "utc_ms": 1797150600000i64, "offset_min": 60 }, "screen_seconds": 5400, "goal": null,
                                "top_apps": [], "categories": { "work_seconds": 0, "entertainment_seconds": 0, "other_seconds": 0 },
                                "breaks_taken": 0, "app_switches": 0, "average_focus_seconds": 0.0, "longest_focus_seconds": 0 }),
                            _ => serde_json::json!({}),
                        };
                        // An event between the answers: the command must skip it.
                        let event = serde_json::json!({ "jsonrpc": "2.0", "method": "usage.changed", "params": {} });
                        let answer = serde_json::json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
                        if writeln!(writer, "{event}").and_then(|()| writeln!(writer, "{answer}")).is_err() {
                            return;
                        }
                        line.clear();
                    }
                });
            }
        });
    }

    #[test]
    fn the_command_talks_to_a_service_on_the_real_socket_and_creates_nothing_without_one() {
        if !cfg!(debug_assertions) {
            eprintln!("skipped: a release build ignores PULSE_DATA_DIR (plan P10)");
            return;
        }
        let _guard = ENV.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = data_dir("real");
        // SAFETY: the tests of this file take the ENV lock; no other thread of this process reads the environment.
        unsafe { std::env::set_var("PULSE_DATA_DIR", &dir) };

        // No service: exit 2, a message, and the folder stays empty (no socket, no file).
        let (code, out, err) = run(&["today"]);
        assert_eq!((code, out.as_str()), (NO_DATA, ""));
        assert!(err.contains("Pulse is not running") && err.contains("pulse start"), "{err}");
        assert_eq!(std::fs::read_dir(&dir).expect("dir").count(), 0, "nothing was created");
        // A stale socket file (a service that was killed): nobody answers, so the same.
        let sock = dir.join("pulse3.sock");
        drop(UnixListener::bind(&sock).expect("bind"));
        let (code, _, _) = run(&["week"]);
        assert_eq!(code, NO_DATA);
        std::fs::remove_file(&sock).expect("remove the stale socket");

        // A service answers.
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        serve(UnixListener::bind(&sock).expect("bind"), seen.clone());
        let (code, out, err) = run(&["today"]);
        assert_eq!((code, err.as_str()), (OK, ""));
        assert!(out.contains("Screen time: 1h 30m"), "{out}");
        let (code, out, _) = run(&["today", "--json"]);
        assert_eq!(code, OK);
        assert_eq!(serde_json::from_str::<serde_json::Value>(out.trim()).expect("json")["screen_seconds"], 5400);
        assert_eq!(seen.lock().expect("lock").iter().filter(|m| *m == "hello").count(), 2, "one hello for each connection");

        // A server of the wrong kind: the same socket is held by a program of this user, but the door asks for a system
        // service (root). The client refuses before it sends a byte.
        if pulse_door_client::own_uid() != 0 {
            let before = seen.lock().expect("lock").len();
            let err = connect(sock.to_str().expect("utf8"), ServerMustBe::SystemService, Duration::from_secs(1)).err().expect("refused");
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(seen.lock().expect("lock").len(), before, "the refused client sent nothing");
        }
        unsafe { std::env::remove_var("PULSE_DATA_DIR") };
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(windows)]
mod windows {
    use pulse_door_client::{ServerMustBe, connect, own_session_id, own_sid_text, serve_one};
    use std::time::Duration;

    /// A pipe held by a program of a normal user is not a system service: the client refuses it.
    #[test]
    fn a_pipe_of_the_wrong_kind_is_refused() {
        if own_session_id().expect("session") == 0 {
            eprintln!("skipped: this test runs in session 0");
            return;
        }
        let name = format!(r"\\.\pipe\pulse3-test-cli-{}-{}", own_sid_text().expect("sid"), std::process::id());
        let server = {
            let name = name.clone();
            std::thread::spawn(move || serve_one(&name, Duration::from_secs(10)))
        };
        let err = match connect(&name, ServerMustBe::SystemService, Duration::from_secs(5)) {
            Ok(_) => panic!("the client must refuse a pipe that no system service holds"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        let _ = server.join();
    }
}
