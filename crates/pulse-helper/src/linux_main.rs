//! The Linux helper program.
//!
//! Start (door E.6, rows "Linux, user mode" and "Linux, system mode"): in user mode the service starts the helper as
//! its child, with the one-time start token in the environment (`PULSE_START_TOKEN`). In system mode a systemd user
//! unit or the XDG autostart starts it, with `PULSE_RUN_MODE=system`; the proof is then the peer of the socket (the
//! service checks `/proc/<pid>/exe`), and no token is needed. The helper never takes the token from the command line.
//!
//! One helper for each desktop session: an exclusive lock on a file in the runtime folder of the user. A helper that
//! starts while the old one of the same session is still ending (the service restarted) waits for it for up to 10
//! seconds.

use pulse_helper::pipe::{self, ServerMustBe};
use pulse_helper::run::{self, Config, Exit, Helper, Input, Proof};
use pulse_helper::shell;
use pulse_sys_linux::linux::{self, LinuxSystemPart, Waker};
use std::ffi::c_int;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TOKEN_ENV: &str = shell::START_TOKEN_ENV;
const MODE_ENV: &str = "PULSE_RUN_MODE";
/// The development switch of the data folder, read in a development build only, as the service does.
const DEV_DATA_DIR: &str = "PULSE_DATA_DIR";
/// The socket of the system mode service (`spec/door.md` section A).
const SYSTEM_SOCKET: &str = "/var/opt/pulse/run/pulse3.sock";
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

/// The socket of the user mode service: `<data folder>/pulse3.sock`, the folder that `pulse-shell` and `pulse` use.
fn user_socket() -> Result<String, String> {
    let dir = match std::env::var(DEV_DATA_DIR).ok().filter(|_| cfg!(debug_assertions)) {
        Some(d) => PathBuf::from(d),
        None => match std::env::var("XDG_DATA_HOME").ok().filter(|x| !x.is_empty()) {
            Some(x) => PathBuf::from(x).join("pulse"),
            None => {
                let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
                PathBuf::from(home).join(".local").join("share").join("pulse")
            }
        },
    };
    Ok(dir.join("pulse3.sock").to_string_lossy().into_owned())
}

pub fn main() -> i32 {
    let system_mode = std::env::var(MODE_ENV).is_ok_and(|m| m == "system");
    let proof = if system_mode {
        Proof::Peer
    } else {
        match std::env::var(TOKEN_ENV) {
            Ok(token) => Proof::StartToken(token),
            Err(_) => {
                log(&format!("{TOKEN_ENV} is not set: the service starts the helper with its start token"));
                return 2;
            }
        }
    };

    // One helper for each desktop session. In system mode the service keeps one helper for each session itself, and a user-mode
    // helper of the same user (started from the menu) must not hold the lock so that the system helper cannot come back.
    let _single = if system_mode {
        None
    } else {
        match single_instance() {
            Ok(f) => Some(f),
            Err(code) => return code,
        }
    };

    let (address, must) = if system_mode {
        (SYSTEM_SOCKET.to_string(), ServerMustBe::SystemService)
    } else {
        match user_socket() {
            Ok(a) => (a, ServerMustBe::SameUser),
            Err(e) => {
                log(&format!("the address of the door could not be made: {e}"));
                return 2;
            }
        }
    };
    let pipe = match pipe::connect(&address, must, CONNECT_TIMEOUT) {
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
    // The number that the system gives the session of this program: the user id (as the service reports it).
    let session_id = pipe::own_uid().to_string();

    let (tx, rx) = mpsc::channel::<Input>();
    let wake_tx = tx.clone();
    let waker: Waker = Arc::new(move || {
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

    let part = LinuxSystemPart::new(Some(waker));
    let config = Config {
        proof,
        session_id,
        version: env!("CARGO_PKG_VERSION").to_string(),
        // The helper runs as the user: the language of the session comes from the environment of that user (door E.6).
        language: Some(pulse_texts::system_language()).filter(|l| !l.is_empty()),
        now: Box::new(linux::times_now),
    };
    let mut helper = Helper::new(part, writer, config);
    helper.set_on_click(Box::new(|click| match shell::open(click) {
        Ok(true) => {}
        Ok(false) => log("no screen shell is installed next to the helper"),
        Err(e) => log(&format!("the screen shell could not be started: {e}")),
    }));
    let exit = run::run(&mut helper, &rx);
    match &exit {
        Exit::DoorClosed => {}
        other => log(&format!("ended: {other:?}")),
    }
    // The system part stops here: its threads see the stop flag.
    drop(helper);
    exit.code()
}

/// The lock file of this desktop session. The runtime folder of the user (`/run/user/<uid>`) is one for each user,
/// and a second login of the same user shares it: that is one helper for each user on this PC, which is the same
/// as one for each session on a PC with one graphical session for each user.
fn single_instance() -> Result<File, i32> {
    let dir = std::env::var("XDG_RUNTIME_DIR").ok().filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("pulse3-helper-{}.lock", pipe::own_uid()));
    let file = match File::options().create(true).append(true).open(&path) {
        Ok(f) => f,
        Err(e) => {
            log(&format!("the lock file {} could not be made: {e}", path.display()));
            return Err(2);
        }
    };
    let start = Instant::now();
    loop {
        // SAFETY: `file` is open and owned; the lock goes away when the file closes or the process ends.
        if unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0 {
            return Ok(file);
        }
        if start.elapsed() > Duration::from_secs(10) {
            log("another helper runs in this session");
            return Err(0);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
