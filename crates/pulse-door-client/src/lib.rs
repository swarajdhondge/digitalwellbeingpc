//! The client end of the door (`spec/door.md` section A), in one place for every program that talks to the service:
//! the helper, the `pulse` command, MCP and the tests.
//!
//! The rule of door A: **a client checks the server** before it sends anything. In user mode the server must run as
//! the same user. In system mode it must run as SYSTEM or root. Without this check a program of another account that
//! made the pipe or the socket first could receive what the client sends, and on Windows it could act as the user.
//!
//! - Windows: the named pipe. The door of a user is opened with `SECURITY_IDENTIFICATION` (the service may read who we are, and may not
//!   act as us). The system door is opened with `SECURITY_IMPERSONATION`, and the check that the server is the SYSTEM service comes before the first
//!   byte is sent, so that the service can write an export as the caller (door E.3, `data.export`, step 1). The user of the server process is read from its
//!   token, and system mode needs session 0.
//! - macOS and Linux: the Unix socket; the user of the server comes from `getpeereid` or `SO_PEERCRED`.
//!
//! The same names on both: [`connect`], [`Pipe`], [`PipeReader::read_line`], [`PipeWriter::send`].

/// The longest line of one message (`spec/door.md` section A).
pub(crate) const MAX_LINE: usize = pulse_types::MAX_LINE_BYTES;

/// What the server on the other end must be (door section A: "A client checks the server").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerMustBe {
    /// User mode: a program of the same user.
    SameUser,
    /// System mode: a service. Windows: it runs in session 0 (a program of a normal user cannot). macOS and Linux:
    /// it runs as root.
    SystemService,
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

/// The address of the system door of this PC (`spec/door.md` section A, "System mode").
pub fn system_address() -> &'static str {
    if cfg!(windows) {
        r"\\.\pipe\pulse3-system"
    } else if cfg!(target_os = "macos") {
        "/Library/Application Support/Pulse/run/pulse3.sock"
    } else {
        "/var/opt/pulse/run/pulse3.sock"
    }
}

/// Whether the system service of this PC (the full version) answers on the system door. A program that would start a user-mode
/// service of its own checks this first: two services on one PC count twice and break the family lock. A development build with
/// `PULSE_DATA_DIR` set (a test) never looks at the system door.
pub fn system_door_answers() -> bool {
    let tests_only = cfg!(debug_assertions) && std::env::var_os("PULSE_DATA_DIR").is_some_and(|v| !v.is_empty());
    !tests_only && connect(system_address(), ServerMustBe::SystemService, std::time::Duration::ZERO).is_ok()
}

/// Open the door that a program of the user must use: the system door if a system service answers on it, else the
/// door of the user's own service at `user_address`. A system door that is there but not run by SYSTEM or root is an
/// error (`PermissionDenied`), not a reason to fall back: the user's data must not go to a program that took the name.
/// A development build with `PULSE_DATA_DIR` set (a test) never looks at the system door.
pub fn connect_any(user_address: &str, timeout: std::time::Duration) -> std::io::Result<Pipe> {
    let tests_only = cfg!(debug_assertions) && std::env::var_os("PULSE_DATA_DIR").is_some_and(|v| !v.is_empty());
    if !tests_only {
        match connect(system_address(), ServerMustBe::SystemService, std::time::Duration::ZERO) {
            Ok(p) => return Ok(p),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => {}
            Err(e) => return Err(e),
        }
    }
    connect(user_address, ServerMustBe::SameUser, timeout)
}
