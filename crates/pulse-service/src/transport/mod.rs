//! The door as a transport: a Unix socket (macOS and Linux) or a named pipe (Windows), door section A.
//!
//! The rest of the service sees only these types. A connection gives a reader, a writer, a way to close both, and a
//! way to learn who is on the other end. The identity comes from the socket or the pipe, never from a message.

use crate::os::Identity;
use std::io::{self, Read, Write};
use std::sync::Arc;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

/// Stops the reading and the writing of one connection, and wakes the threads that wait in them.
pub trait Closer: Send + Sync {
    fn close(&self);
}

/// One new connection.
pub struct Accepted {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub closer: Arc<dyn Closer>,
    /// Who is on the other end. The reader thread calls it after it has read the first line (on Windows the server
    /// may impersonate the client only after a read).
    pub resolve: Box<dyn FnOnce() -> io::Result<Identity> + Send>,
}

pub trait Listener: Send {
    /// The next connection. `Ok(None)` after the waker has been called: the service stops.
    fn accept(&mut self) -> io::Result<Option<Accepted>>;
}

/// The door that is open.
pub struct Door {
    pub listener: Box<dyn Listener>,
    /// Makes `accept` return `None`.
    pub waker: Arc<dyn Fn() + Send + Sync>,
    pub address: String,
}

/// The words for a door that another account holds.
pub const OTHER_ACCOUNT_TEXT: &str = "another account of this PC holds the door of Pulse";

/// Who holds a door name that the service could not take (Windows: the error was 5 or 231). `checked` is the result of
/// a client connection with the check "the server runs as this user" (`pulse-door-client`). The same user means a
/// service of this user runs. Refused (also "access denied", the other account's pipe lets only that account in) means
/// another account. Anything else is a fault that the text names, never a false "already running".
#[cfg_attr(not(windows), allow(dead_code))]
pub fn classify_holder(checked: std::io::Result<()>) -> BindError {
    match checked {
        Ok(()) => BindError::AlreadyRunning,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => BindError::OtherAccount,
        Err(e) => BindError::Failed(format!("the door of Pulse is taken, and its holder could not be checked: {e}")),
    }
}

#[derive(Debug)]
pub enum BindError {
    /// Another service answers on this door: a second service of the same user does not start.
    AlreadyRunning,
    /// A program of another account of this PC holds the name of the door. Only the pipe of Windows has
    /// this case; the folder of a Unix socket is mode 0700.
    #[cfg_attr(not(windows), allow(dead_code))]
    OtherAccount,
    Failed(String),
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BindError::AlreadyRunning => write!(f, "another Pulse service of this user already answers on the door"),
            BindError::OtherAccount => write!(f, "{OTHER_ACCOUNT_TEXT}"),
            BindError::Failed(s) => write!(f, "{s}"),
        }
    }
}

/// Open the door of the user (or, with `system`, the door of the PC). A stale socket file is removed only when no service
/// answers on it (door A).
pub fn bind(address: &str, own: &Identity, system: bool) -> Result<Door, BindError> {
    #[cfg(unix)]
    {
        let _ = own;
        unix::bind(address, system)
    }
    #[cfg(windows)]
    {
        windows::bind(address, own, system)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_door_is_told_apart_by_its_holder() {
        assert!(matches!(classify_holder(Ok(())), BindError::AlreadyRunning));
        let refused = io::Error::new(io::ErrorKind::PermissionDenied, "it runs as another user");
        assert!(matches!(classify_holder(Err(refused)), BindError::OtherAccount));
        let busy = io::Error::from_raw_os_error(231);
        match classify_holder(Err(busy)) {
            BindError::Failed(s) => assert!(s.contains("could not be checked"), "{s}"),
            other => panic!("a busy pipe is a fault, not a holder: {other}"),
        }
        assert_eq!(BindError::OtherAccount.to_string(), "another account of this PC holds the door of Pulse");
    }
}
