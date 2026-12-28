//! The macOS helper program (user mode system mode).
//!
//! System mode (`PULSE_RUN_MODE=system`, the LaunchAgent of the full install): launchd starts the helper in the session of the
//! user. No token: the proof is the peer of the socket (the service checks the program path and the code signature of this
//! program). The door is the socket of the PC. The single-instance lock then sits in the temporary folder of the user, because
//! the full install writes nothing else in the folder of the user.
//!
//! Start (door E.6, row "macOS, user mode"): the service starts the helper as its child, with the one-time start token in
//! the environment of the helper (`PULSE_START_TOKEN`). The helper never takes the token from the command line. The door is
//! the Unix socket in the data folder of the user (`pulse_helper::paths`).
//!
//! Threads: the main thread runs the run loop of the system part (`MainLoop::run`: `NSWorkspace` delivers its notices
//! there). The helper loop runs on its own thread, with the system part. A reader thread reads the socket. When the helper
//! loop ends, it drops the system part, and that ends the run loop.
//!
//! One helper for each user: a lock on a file in the data folder. A helper that starts while the old one is still ending
//! (the service restarted) waits for it for up to 10 seconds.

use pulse_helper::paths;
use pulse_helper::pipe::{self, ServerMustBe};
use pulse_helper::run::{self, Config, Exit, Helper, Input, Proof};
use pulse_helper::shell;
use pulse_helper::testnotify;
use pulse_sys_macos::{MacSystemPart, language_tag, times_now, wait_for_click};
use std::ffi::c_int;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TOKEN_ENV: &str = shell::START_TOKEN_ENV;
const MODE_ENV: &str = "PULSE_RUN_MODE";
/// The socket of the system mode service (`spec/door.md` section A).
const SYSTEM_SOCKET: &str = "/Library/Application Support/Pulse/run/pulse3.sock";
/// How long the helper waits for the socket of a service that is still starting.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

unsafe extern "C" {
    fn flock(fd: c_int, operation: c_int) -> c_int;
}
const LOCK_EX: c_int = 2;
const LOCK_NB: c_int = 4;

fn log(text: &str) {
    eprintln!("pulse-helper: {text}");
}

pub fn main() -> i32 {
    // The test switch for alerts: a development build only.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(kind) = testnotify::requested(&args, std::env::var(testnotify::MODE_VARIABLE).ok().as_deref()) {
        return test_notify(kind, &args);
    }
    let system_mode = std::env::var(MODE_ENV).is_ok_and(|m| m == "system");
    let proof = if system_mode {
        Proof::Peer
    } else {
        match std::env::var(TOKEN_ENV) {
            Ok(token) => Proof::StartToken(token),
            Err(_) => {
                // No start token: macOS started the app for a click on an alert that was left in the notification center.
                return activated_by_click();
            }
        }
    };
    let env = |name: &str| std::env::var(name).ok();
    let data_dir = match paths::data_dir(&env) {
        Ok(d) => d,
        Err(e) => {
            log(&format!("the data folder could not be found: {e}"));
            return 2;
        }
    };
    // System mode: launchd keeps one helper for each user session. A lock file in the folder of the user would let a program of
    // the user hold it first and keep the helper from starting (door item 1), so there is none.
    let _single = if system_mode {
        None
    } else {
        match single_instance(&data_dir.join("helper.lock")) {
            Ok(f) => Some(f),
            Err(code) => return code,
        }
    };
    let (socket, must) = if system_mode {
        (SYSTEM_SOCKET.to_string(), ServerMustBe::SystemService)
    } else {
        (data_dir.join("pulse3.sock").to_string_lossy().into_owned(), ServerMustBe::SameUser)
    };
    let pipe = match pipe::connect(&socket, must, CONNECT_TIMEOUT) {
        Ok(p) => p,
        Err(e) => {
            log(&format!("the door could not be opened: {e}"));
            return 6;
        }
    };
    let (reader, writer) = match (pipe.reader(), pipe.writer()) {
        (Ok(r), Ok(w)) => (r, w),
        (Err(e), _) | (_, Err(e)) => {
            log(&format!("the door could not be set up: {e}"));
            return 6;
        }
    };
    let session_id = pipe::own_uid().to_string();

    let (tx, rx) = mpsc::channel::<Input>();
    let wake_tx = tx.clone();
    let waker: pulse_sys_macos::Waker = Arc::new(move || {
        let _ = wake_tx.send(Input::Wake);
    });
    // The reader thread: lines in, until the service closes the socket.
    std::thread::spawn(move || {
        let mut reader = reader;
        loop {
            match reader.read_line() {
                Ok(Some(line)) => {
                    if tx.send(Input::Line(line)).is_err() {
                        return;
                    }
                }
                Ok(None) => {
                    let _ = tx.send(Input::Closed("the service closed the socket".to_string()));
                    return;
                }
                Err(e) => {
                    let _ = tx.send(Input::Closed(format!("read failed: {e}")));
                    return;
                }
            }
        }
    });

    let (part, main_loop) = MacSystemPart::new(Some(waker));
    let loop_thread = std::thread::Builder::new().name("pulse-helper-loop".into()).spawn(move || {
        let config = Config {
            proof,
            session_id,
            version: env!("CARGO_PKG_VERSION").to_string(),
            // The helper runs as the user: macOS tells it the language of that user.
            language: Some(language_tag()).filter(|l| !l.is_empty()),
            now: Box::new(times_now),
        };
        let mut helper = Helper::new(part, writer, config);
        helper.set_on_click(Box::new(|click| match shell::open(click) {
            Ok(true) => {}
            Ok(false) => log("no screen shell is installed next to the helper"),
            Err(e) => log(&format!("the screen shell could not be started: {e}")),
        }));
        helper.set_on_due(Box::new(|overlay| match shell::open_due(overlay) {
            Ok(true) => {}
            Ok(false) => log("no screen shell is installed next to the helper"),
            Err(e) => log(&format!("the screen shell could not be started: {e}")),
        }));
        let exit = run::run(&mut helper, &rx);
        match &exit {
            Exit::DoorClosed => {}
            other => log(&format!("ended: {other:?}")),
        }
        // The system part stops here: the run loop of the main thread ends and removes its notices.
        drop(helper);
        exit.code()
    });
    let loop_thread = match loop_thread {
        Ok(t) => t,
        Err(e) => {
            log(&format!("the helper loop could not start: {e}"));
            return 2;
        }
    };
    main_loop.run();
    match loop_thread.join() {
        Ok(code) => code,
        Err(_) => {
            log("the helper loop stopped with a panic");
            1
        }
    }
}

/// A lock on `path` for the life of the process. `Err(0)`: another helper of this user runs (a normal end).
fn single_instance(path: &std::path::Path) -> Result<File, i32> {
    let file = match OpenOptions::new().create(true).append(true).open(path) {
        Ok(f) => f,
        Err(e) => {
            log(&format!("the lock file {} could not be opened: {e}", path.display()));
            return Err(2);
        }
    };
    let start = Instant::now();
    loop {
        // SAFETY: a valid open file; the lock is released when the file is closed (when the process ends).
        if unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0 {
            return Ok(file);
        }
        if start.elapsed() > Duration::from_secs(10) {
            log("another helper runs for this user");
            return Err(0);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// macOS started the helper for a click on an alert that had left the screen (no start token). The service may not run. Open
/// the screen shell with the click target and end. (A running helper gets the click itself and never comes here.) A helper
/// that is started by hand without a token ends in the same way after 10 seconds and says why.
fn activated_by_click() -> i32 {
    match wait_for_click(Duration::from_secs(10)) {
        Ok(Some((_alert_id, _kind, click))) => match shell::open(click) {
            Ok(true) => 0,
            Ok(false) => {
                log("a click came, and no screen shell is installed next to the helper");
                0
            }
            Err(e) => {
                log(&format!("the screen shell could not be started: {e}"));
                1
            }
        },
        Ok(None) => {
            log(&format!("{TOKEN_ENV} is not set and no click came: the service starts the helper with its start token"));
            2
        }
        Err(e) => {
            log(&format!("{TOKEN_ENV} is not set and the click handler failed: {e}"));
            2
        }
    }
}

/// `pulse-helper --test-notify <alert> [--hold <seconds>]` with `PULSE_TEST_MODE=1` (a development build only): show one real
/// alert through the macOS system part, with the English words of 2.x and the id, kind and click target in its `userInfo`.
/// It needs no service. It plays no sound. After the alert is shown the helper ends, unless `--hold` keeps it alive for that many
/// seconds to take a click itself (then it starts the shell as the real helper does). One line for each step goes to the error
/// output: `test-notify shown <kind>`, `test-notify click <kind> <target>`. This is the test machine check the test script.
fn test_notify(kind: pulse_types::model::AlertKind, args: &[String]) -> i32 {
    use pulse_sys::{SysEventKind, SystemPart};
    use pulse_types::helper::{CommandOutcome, DoShowAlert};
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let hold = value("--hold").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    // `--queue <file>`: the helper stays alive and shows one more alert for each new line (an alert name) that is added to the
    // file, as the one long-lived helper of a real user does. The test script needs it: macOS refuses a second helper process
    // that asks for the quiet permission (test runs 2026-12-17, macOS 26.6).
    let queue = value("--queue");
    if testnotify::sample(kind).is_none() {
        log("test-notify: no sample for this kind");
        return 2;
    }
    let (part, main_loop) = MacSystemPart::new(None);
    let worker = std::thread::spawn(move || {
        let mut part = part;
        if let Err(e) = part.start() {
            log(&format!("test-notify: the system part could not start: {e}"));
            return 4;
        }
        // One alert: the command id says which kind a result belongs to.
        let mut kinds: Vec<pulse_types::model::AlertKind> = Vec::new();
        fn show(part: &mut MacSystemPart, kinds: &mut Vec<pulse_types::model::AlertKind>, kind: pulse_types::model::AlertKind) -> Result<(), String> {
            let sample = testnotify::sample(kind).ok_or_else(|| "no sample for this kind".to_string())?;
            let (title, body) = testnotify::english_texts(kind, &sample);
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            kinds.push(kind);
            let command = DoShowAlert { command_id: kinds.len() as u64, alert_id: format!("{:016x}", nanos as u64), kind, title, body, click: sample.click, sound: false, buttons: Vec::new() };
            part.show_alert(command).map_err(|e| e.to_string())
        }
        if let Err(e) = show(&mut part, &mut kinds, kind) {
            log(&format!("test-notify: the alert was refused: {e}"));
            return 5;
        }
        let started = std::time::Instant::now();
        let mut shown = false;
        let mut queued = 0usize;
        loop {
            while let Some(event) = part.poll_event() {
                match event.kind {
                    SysEventKind::CommandResult { command_id, outcome, detail } => {
                        let of = kinds.get((command_id as usize).saturating_sub(1)).copied().unwrap_or(kind);
                        shown = outcome == CommandOutcome::Done;
                        log(&format!("test-notify {} {} {detail}", if shown { "shown" } else { "failed" }, of.wire_name()));
                        if !shown {
                            return 5;
                        }
                    }
                    SysEventKind::AlertClicked { kind, click, .. } => {
                        log(&format!("test-notify click {} {}", kind.wire_name(), click.wire_name()));
                        if let Err(e) = shell::open(click) {
                            log(&format!("the screen shell could not be started: {e}"));
                        }
                    }
                    _ => {}
                }
            }
            if let Some(path) = &queue {
                let text = std::fs::read_to_string(path).unwrap_or_default();
                let lines: Vec<&str> = text.lines().collect();
                while queued < lines.len() {
                    let name = lines[queued].trim().to_string();
                    queued += 1;
                    match pulse_types::model::AlertKind::ALL.iter().copied().find(|k| k.wire_name() == name) {
                        Some(next) => {
                            if let Err(e) = show(&mut part, &mut kinds, next) {
                                log(&format!("test-notify: the alert was refused: {e}"));
                                return 5;
                            }
                        }
                        None => log(&format!("test-notify: the queue names no alert: {name}")),
                    }
                }
            }
            let waited = started.elapsed();
            if (shown && hold == 0 && queue.is_none()) || waited > Duration::from_secs(hold.max(10)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // The part ends here: the run loop of the main thread ends too.
        drop(part);
        if shown { 0 } else { 5 }
    });
    main_loop.run();
    worker.join().unwrap_or(1)
}
