//! Where the helper finds the door of the service on macOS and Linux (user mode). The service makes the socket in the data
//! folder of the user (`pulse-service/src/config.rs`: `data_dir_for_user` and `door_address_for_user`); the helper makes
//! the same path itself, because the service gives it no variable but the start token.

use std::path::PathBuf;

/// The development switch of the service: the data folder, in a development build only.
pub const DEV_DATA_DIR: &str = "PULSE_DATA_DIR";

/// The socket of the door of this user. `lookup` gives an environment variable. macOS: `~/Library/Application Support/Pulse`.
pub fn door_socket_path(lookup: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    Ok(data_dir(lookup)?.join("pulse3.sock"))
}

/// The data folder of the user: the same rule as the service.
pub fn data_dir(lookup: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    if cfg!(debug_assertions) {
        if let Some(p) = lookup(DEV_DATA_DIR).filter(|p| !p.is_empty()) {
            return Ok(PathBuf::from(p));
        }
    }
    let need = |name: &str| lookup(name).filter(|v| !v.is_empty()).ok_or_else(|| format!("the environment variable {name} is not set"));
    if cfg!(target_os = "macos") {
        Ok(PathBuf::from(need("HOME")?).join("Library").join("Application Support").join("Pulse"))
    } else {
        match lookup("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            Some(x) => Ok(PathBuf::from(x).join("pulse")),
            None => Ok(PathBuf::from(need("HOME")?).join(".local").join("share").join("pulse")),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_string())
    }

    #[test]
    fn the_socket_is_in_the_data_folder_of_the_user() {
        let path = door_socket_path(&env(&[("HOME", "/Users/anna"), ("XDG_DATA_HOME", "")])).expect("a path");
        let text = path.to_string_lossy().into_owned();
        if cfg!(target_os = "macos") {
            assert_eq!(text, "/Users/anna/Library/Application Support/Pulse/pulse3.sock");
        } else {
            assert_eq!(text, "/Users/anna/.local/share/pulse/pulse3.sock");
        }
        assert!(door_socket_path(&env(&[])).is_err(), "no HOME: the error says why");
    }

    #[test]
    fn the_development_switch_works_in_a_development_build_only() {
        let path = door_socket_path(&env(&[("PULSE_DATA_DIR", "/tmp/x"), ("HOME", "/Users/anna")])).expect("a path");
        if cfg!(debug_assertions) {
            assert_eq!(path, PathBuf::from("/tmp/x/pulse3.sock"));
        } else {
            assert_ne!(path, PathBuf::from("/tmp/x/pulse3.sock"));
        }
    }
}
