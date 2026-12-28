//! The Windows helper program.
//!
//! Start (door E.6, row "Windows, user mode" and "Windows, system mode"): the service starts the helper as its
//! child, or in each desktop session, with the one-time start token in the environment of the helper
//! (`PULSE_START_TOKEN`) and, in system mode, `PULSE_RUN_MODE=system`. The helper never takes the token from the
//! command line.
//!
//! One helper for each desktop session. System mode: the service itself keeps one helper for each session, so there is no
//! mutex (a program of the user could hold a mutex in its own session first and keep the helper from starting: review
//! 2026-12-20, door item 1). User mode (no service): a mutex in the session's own name space; a helper that starts while the
//! old one of the same session is still ending waits for it for up to 10 seconds. There the user only blocks their own helper.

use pulse_helper::pipe::{self, ServerMustBe};
use pulse_helper::run::{self, Config, Exit, Helper, Input, Proof};
use pulse_helper::shell;
use pulse_helper::testnotify;
use pulse_sys_windows::win::{self, WindowsSystemPart};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

const TOKEN_ENV: &str = shell::START_TOKEN_ENV;
const MODE_ENV: &str = "PULSE_RUN_MODE";
/// How long the helper waits for the pipe of a service that is still starting.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

fn log(text: &str) {
    eprintln!("pulse-helper: {text}");
}

pub fn main() -> i32 {
    if std::env::args().any(|a| a == win::toast::ACTIVATED_ARG) {
        return activated_by_click();
    }
    // The check of rows 75 and 76 of the checklist, for a Windows test machine: no door, no token.
    if std::env::args().any(|a| a == "--os-focus-check") {
        return match win::os_focus::self_check() {
            Ok(line) => {
                println!("os_focus: pass {line}");
                0
            }
            Err(e) => {
                println!("os_focus: FAIL {e}");
                1
            }
        };
    }
    // The test switch for alerts: a development build only.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(kind) = testnotify::requested(&args, std::env::var(testnotify::MODE_VARIABLE).ok().as_deref()) {
        return test_notify(kind, &args);
    }
    let Ok(token) = std::env::var(TOKEN_ENV) else {
        log(&format!("{TOKEN_ENV} is not set: the service starts the helper with its start token"));
        return 2;
    };
    // The token is read once and then removed from the environment, so a program of the user cannot read it later from this
    // process or from a child of it (door item 4).
    // SAFETY: still the only thread of the program: no other thread reads or writes the environment at this point.
    unsafe { std::env::remove_var(TOKEN_ENV) };
    let system_mode = std::env::var(MODE_ENV).is_ok_and(|m| m == "system");

    let _single = if uses_session_mutex(system_mode) {
        match single_instance() {
            Ok(m) => Some(m),
            Err(code) => return code,
        }
    } else {
        None
    };

    let (name, must) = if system_mode {
        (pipe::SYSTEM_PIPE.to_string(), ServerMustBe::SystemService)
    } else {
        match pipe::user_pipe_name() {
            Ok(n) => (n, ServerMustBe::SameUser),
            Err(e) => {
                log(&format!("the name of the door could not be made: {e}"));
                return 2;
            }
        }
    };
    let pipe = match pipe::connect(&name, must, CONNECT_TIMEOUT) {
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
    let session_id = pipe::own_session_id().map(|s| s.to_string()).unwrap_or_default();

    let (tx, rx) = mpsc::channel::<Input>();
    let wake_tx = tx.clone();
    let waker: win::Waker = Arc::new(move || {
        let _ = wake_tx.send(Input::Wake);
    });
    // The reader thread: lines in, until the service closes the pipe.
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
                    let _ = tx.send(Input::Closed("the service closed the pipe".to_string()));
                    return;
                }
                Err(e) => {
                    let _ = tx.send(Input::Closed(format!("read failed: {e}")));
                    return;
                }
            }
        }
    });

    let part = WindowsSystemPart::new(Some(waker));
    let config = Config {
        proof: Proof::StartToken(token),
        session_id,
        version: pulse_update::version::app_version(),
        // The helper runs as the user: Windows tells it the display language of that user.
        language: Some(pulse_texts::system_language()).filter(|l| !l.is_empty()),
        now: Box::new(win::times_now),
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
    // The system part stops here: the hook is removed on its own thread.
    drop(helper);
    exit.code()
}

/// System mode has no session mutex: the service keeps one helper for each session, and a user program must not be able to block it.
fn uses_session_mutex(system_mode: bool) -> bool {
    !system_mode
}

/// The mutex of this desktop session. `Local\` is the name space of one session, so each session has its own.
fn single_instance() -> Result<SessionMutex, i32> {
    let name: Vec<u16> = "Local\\Pulse3.Helper".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: NUL-terminated name; not owned at first.
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if h.is_null() {
        log(&format!("the session mutex could not be made: {}", std::io::Error::last_os_error()));
        return Err(2);
    }
    let existed = std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32);
    let mutex = SessionMutex(h);
    // SAFETY: valid mutex handle. Wait for the helper that is ending (it releases the mutex when it exits).
    let r = unsafe { WaitForSingleObject(h, if existed { 10_000 } else { 0 }) };
    if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
        Ok(mutex)
    } else {
        log("another helper runs in this session");
        Err(0)
    }
}

struct SessionMutex(windows_sys::Win32::Foundation::HANDLE);

impl Drop for SessionMutex {
    fn drop(&mut self) {
        // SAFETY: owned handle, closed once (an owned mutex is released when its owner ends).
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// Windows started the helper for a click on a toast that had left the screen. The service may not run. Open the
/// screen shell with the click target and end. (A running helper gets the click itself and never comes here.)
fn activated_by_click() -> i32 {
    click_log("started for a click");
    let code = activated_by_click_inner();
    click_log(&format!("ends with code {code}"));
    code
}

/// One line of `logs\helper-click.log` (data folder): the path of a click that Windows starts this helper for. The helper has no console.
fn click_log(text: &str) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("Pulse3").join("logs")) else { return };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let result = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::OpenOptions::new().create(true).append(true).open(dir.join("helper-click.log")))
        .and_then(|mut f| writeln!(f, "{now} pid{} {text}", std::process::id()));
    if let Err(e) = result {
        log(&format!("the click log line could not be written: {e}"));
    }
}

fn activated_by_click_inner() -> i32 {
    match win::toast::wait_for_click(Duration::from_secs(10)) {
        Ok(Some((_alert_id, _kind, click))) => match {
            click_log(&format!("click {}: starting the shell with Command::spawn, no creation flags, handles inherited, not waited for", click.wire_name()));
            shell::open(click)
        } {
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
            log("started for a click, but no click came");
            0
        }
        Err(e) => {
            log(&format!("the click handler failed: {e}"));
            1
        }
    }
}

/// `pulse-helper --test-notify <alert> [--hold <seconds>]` with `PULSE_TEST_MODE=1` (a development build only): show one real
/// toast through the Windows system part, with the English words of 2.x and the id, kind and click target in its `launch` text.
/// It needs no service. It plays no sound. After the toast is shown the helper ends, unless `--hold` keeps it alive for that many
/// seconds to take a click itself (then it starts the shell as the real helper does). One line for each step goes to the error
/// output: `test-notify shown <kind>`, `test-notify click <kind> <target>`. Nothing but the kind and the target is written.
fn test_notify(kind: pulse_types::model::AlertKind, args: &[String]) -> i32 {
    use pulse_sys::{SysEventKind, SystemPart};
    use pulse_types::helper::{CommandOutcome, DoShowAlert};
    let hold = args
        .iter()
        .position(|a| a == "--hold")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let Some(sample) = testnotify::sample(kind) else {
        log("test-notify: no sample for this kind");
        return 2;
    };
    let lang = pulse_texts::resolve("en");
    let title = pulse_texts::get_in(lang, sample.title_key);
    let body = if kind == pulse_types::model::AlertKind::Weekly {
        let compare = pulse_texts::format_in(lang, "Notify_WeeklyDown", &["12"]);
        let longest = pulse_texts::format_in(lang, "Notify_WeeklyLongest", &["Tuesday", "5h 50m"]);
        pulse_texts::format_in(lang, "Notify_WeeklyBody", &[&compare, &longest])
    } else {
        pulse_texts::format_in(lang, sample.body_key, sample.args)
    };
    let title = if kind == pulse_types::model::AlertKind::Weekly { pulse_texts::format_in(lang, sample.title_key, sample.args) } else { title };
    let mut part = WindowsSystemPart::new(None);
    if let Err(e) = part.start() {
        log(&format!("test-notify: the system part could not start: {e}"));
        return 4;
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let alert_id = format!("{:016x}", nanos as u64);
    let command = DoShowAlert { command_id: 1, alert_id, kind, title, body, click: sample.click, sound: false, buttons: Vec::new() };
    if let Err(e) = part.show_alert(command) {
        log(&format!("test-notify: the toast was refused: {e}"));
        return 5;
    }
    let started = std::time::Instant::now();
    let mut shown = false;
    loop {
        while let Some(event) = part.poll_event() {
            match event.kind {
                SysEventKind::CommandResult { outcome, .. } => {
                    shown = outcome == CommandOutcome::Done;
                    log(&format!("test-notify {} {}", if shown { "shown" } else { "failed" }, kind.wire_name()));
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
        let waited = started.elapsed();
        if (shown && hold == 0) || waited > Duration::from_secs(hold.max(10)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if shown { 0 } else { 5 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_mode_has_no_session_mutex_that_a_user_program_could_hold() {
        assert!(!uses_session_mutex(true));
        assert!(uses_session_mutex(false));
    }
}
