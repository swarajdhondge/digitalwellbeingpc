//! Where the door of this user is. The same rule as the `pulse` command (`pulse-cli`, `RealBackend`) and the service.

use std::io;
use std::path::PathBuf;

/// The data folder of this user. A development build reads `PULSE_DATA_DIR` (as the service and the command do); a
/// release build ignores it.
pub fn data_dir() -> io::Result<PathBuf> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    if cfg!(debug_assertions) {
        if let Some(p) = var("PULSE_DATA_DIR") {
            return Ok(PathBuf::from(p));
        }
    }
    let need = |name: &str| var(name).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("the environment variable {name} is not set")));
    if cfg!(windows) {
        Ok(PathBuf::from(need("LOCALAPPDATA")?).join("Pulse3"))
    } else if cfg!(target_os = "macos") {
        Ok(PathBuf::from(need("HOME")?).join("Library").join("Application Support").join("Pulse"))
    } else {
        match var("XDG_DATA_HOME") {
            Some(x) => Ok(PathBuf::from(x).join("pulse")),
            None => Ok(PathBuf::from(need("HOME")?).join(".local").join("share").join("pulse")),
        }
    }
}

/// The address of the door in user mode: the named pipe of this user, or the socket in the data folder.
pub fn door_address() -> io::Result<String> {
    #[cfg(windows)]
    {
        pulse_door_client::user_pipe_name()
    }
    #[cfg(unix)]
    {
        Ok(data_dir()?.join("pulse3.sock").to_string_lossy().into_owned())
    }
}

/// The address that a second start of the shell talks to (one shell for each user).
pub fn shell_address() -> io::Result<String> {
    #[cfg(windows)]
    {
        Ok(format!(r"\\.\pipe\pulse3-shell-{}", pulse_door_client::own_sid_text()?))
    }
    #[cfg(unix)]
    {
        Ok(data_dir()?.join("pulse-shell.sock").to_string_lossy().into_owned())
    }
}
