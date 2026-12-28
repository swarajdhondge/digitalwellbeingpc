//! "Start Pulse" and "Restart Pulse" (ticket N13): the shell starts the service when nothing answers, and the helper when the service
//! answers but the helper is missing (door event `helper.missing`). The programs sit next to the shell, as the service does for the CLI.
//! Each is started on its own, with no console and no handle of ours, so that it keeps running when the window closes.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What can be started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Service,
    Helper,
}

impl Part {
    /// The file name next to the shell.
    pub fn file_name(self) -> &'static str {
        match (self, cfg!(windows)) {
            (Part::Service, true) => "pulse-service.exe",
            (Part::Service, false) => "pulse-service",
            (Part::Helper, true) => "pulse-helper.exe",
            (Part::Helper, false) => "pulse-helper",
        }
    }
}

/// The program next to the shell, when it is there.
pub fn path_of(part: Part, shell: &Path) -> Option<PathBuf> {
    shell.parent().map(|d| d.join(part.file_name())).filter(|p| p.is_file())
}

/// Which part a "Start Pulse" press needs: the service when the door does not answer, else the helper.
pub fn part_for(door_running: bool) -> Part {
    if door_running { Part::Helper } else { Part::Service }
}

/// Start the part, detached. An error says why not, in a sentence without a path.
pub fn start(part: Part) -> Result<(), String> {
    let shell = std::env::current_exe().map_err(|e| format!("the program of Pulse could not be found: {}", e.kind()))?;
    let program = path_of(part, &shell).ok_or_else(|| "the program that starts Pulse is not next to this one".to_string())?;
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NO_WINDOW
        command.creation_flags(0x0000_0008 | 0x0800_0000);
    }
    command.spawn().map(|_| ()).map_err(|e| format!("Pulse could not be started: {}", e.kind()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_answering_starts_the_service_and_a_missing_helper_starts_the_helper() {
        assert_eq!(part_for(false), Part::Service);
        assert_eq!(part_for(true), Part::Helper);
    }

    #[test]
    fn the_programs_are_looked_for_next_to_the_shell_only() {
        assert_eq!(path_of(Part::Service, Path::new("/no/such/folder/pulse-shell")), None);
        assert!(Part::Service.file_name().starts_with("pulse-service"));
        assert!(Part::Helper.file_name().starts_with("pulse-helper"));
    }
}
