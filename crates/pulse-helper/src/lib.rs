//! The helper: the small program in each signed-in desktop session. It holds one system part and speaks the helper
//! side of the door (`spec/door.md` E.6) for it. The service decides; the helper only sees the system.
//!
//! - [`wire`]: how the calls and commands are written and read.
//! - [`run`]: the helper loop, generic over the system part and the link, so a macOS test machine tests it with the fake.
//! - [`roomcheck`]: the checks of a Windows test machine run.
//! - `pipe`: the client end of the door (`pulse-door-client`: the named pipe on Windows, the Unix socket elsewhere).

pub mod paths;
pub mod roomcheck;
pub mod run;
pub mod shell;
pub mod testnotify;
pub mod wire;

pub mod pipe;
