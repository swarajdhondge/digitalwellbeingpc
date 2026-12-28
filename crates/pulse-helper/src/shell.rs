//! Open the screen shell for a click on an alert, when no face is open (`spec/door.md` E.5: "If no face runs, the
//! helper starts the screen shell and gives it the click target").
//!
//! The helper does not know if a face runs. It starts the shell, and the shell is one instance per user: a second
//! start hands the target to the window that is open (stage 2 builds the shell and this rule; the shell is not
//! there in stage 1, so nothing starts and the click is only reported to the service).

use pulse_types::model::ClickTarget;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The file name of the screen shell, next to the helper. an earlier step named it `pulse-shell`.
pub const SHELL_FILE: &str = if cfg!(windows) { "pulse-shell.exe" } else { "pulse-shell" };
/// The environment variable that carries the start token to the helper. A child process must not get it.
pub const START_TOKEN_ENV: &str = "PULSE_START_TOKEN";

pub fn shell_path() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(shell_path_for(&exe))
}

/// The shell next to the helper program. A macOS helper runs inside its app bundle (`Pulse Helper.app/Contents/MacOS/pulse-helper`); the shell sits next to the bundle, as the service does.
pub fn shell_path_for(helper: &Path) -> PathBuf {
    let dir = helper.parent();
    if dir.is_some_and(|d| d.ends_with("Contents/MacOS")) {
        if let Some(outside) = dir.and_then(Path::parent).and_then(Path::parent).and_then(Path::parent) {
            return outside.join(SHELL_FILE);
        }
    }
    helper.with_file_name(SHELL_FILE)
}

/// Start the shell for an overlay that is due (`pulse-shell --due <target>`, door E.5). A shell that runs ignores it, and a
/// missing shell opens its window on the overlay. `Ok(false)` when there is no shell next to the helper.
pub fn open_due(overlay: ClickTarget) -> io::Result<bool> {
    let path = shell_path()?;
    if !path.is_file() {
        return Ok(false);
    }
    Command::new(path).arg("--due").arg(overlay.wire_name()).env_remove(START_TOKEN_ENV).spawn()?;
    Ok(true)
}

/// Start the shell with the click target. `Ok(false)` when there is no shell next to the helper.
pub fn open(click: ClickTarget) -> io::Result<bool> {
    let path = shell_path()?;
    if !path.is_file() {
        return Ok(false);
    }
    Command::new(path).arg("--open").arg(click.wire_name()).env_remove(START_TOKEN_ENV).spawn()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_is_next_to_the_helper_or_next_to_its_bundle() {
        assert_eq!(shell_path_for(Path::new("/p/pulse-helper")), Path::new("/p").join(SHELL_FILE));
        assert_eq!(
            shell_path_for(Path::new("/p/Pulse Helper.app/Contents/MacOS/pulse-helper")),
            Path::new("/p").join(SHELL_FILE)
        );
    }
}
