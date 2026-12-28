//! Start at login (`spec/system-part.md` 2.10). The one entry is the value `Pulse` in the Run key of the user
//! (the name 2.x uses, so the `--veloapp-updated` hook and this code write the same value). It starts the
//! service with the start-at-login argument. The service starts the helper, and the helper shows the tray icon: no window.

use std::io;
use std::path::Path;

/// The start-at-login argument. It is the one that 2.x writes, so a Run value that 2.x wrote still means the same.
pub const STARTUP_ARG: &str = "--startup";

/// The name of the Run value.
pub const RUN_VALUE_NAME: &str = "Pulse";

/// Whether the program was started by the login (2.x `StartupService.DetectStartupLaunch`, rows 212 and 213 of the
/// checklist): the argument `--startup` or `-startup`, in any letter case. A normal start has neither.
pub fn is_startup_launch<S: AsRef<str>>(args: impl IntoIterator<Item = S>) -> bool {
    args.into_iter().any(|a| {
        let a = a.as_ref();
        a.eq_ignore_ascii_case(STARTUP_ARG) || a.eq_ignore_ascii_case("-startup")
    })
}

/// The text of the Run value for a program: the path in quotes, a space, the argument.
pub fn run_command(exe: &Path) -> String {
    format!("\"{}\" {STARTUP_ARG}", exe.display())
}

/// The entry that makes the system start Pulse at login. The service keeps it in step with the setting
/// `launch_at_startup` (`device.os.launch_at_login`). Windows writes the Run value; the other systems build theirs in stage 3.
pub trait LoginEntry: Send {
    /// Make the entry exist (`true`) or not exist (`false`). Calling it again with the same value changes nothing.
    fn set(&mut self, enabled: bool) -> io::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row 212: `StartupArgument_IsDetected`.
    #[test]
    fn startup_argument_is_detected() {
        assert!(is_startup_launch(["--startup"]));
        assert!(is_startup_launch(["--other", "--STARTUP"]));
        assert!(is_startup_launch(["-startup"]));
    }

    /// Row 213: `InteractiveLaunch_IsNotClassifiedAsStartup`.
    #[test]
    fn interactive_launch_is_not_classified_as_startup() {
        assert!(!is_startup_launch(Vec::<String>::new()));
        assert!(!is_startup_launch(["--open", "today"]));
    }

    #[test]
    fn run_command_quotes_the_path_and_adds_the_argument() {
        assert_eq!(run_command(Path::new(r"C:\Users\A B\AppData\Local\Pulse3\pulse-service.exe")), "\"C:\\Users\\A B\\AppData\\Local\\Pulse3\\pulse-service.exe\" --startup");
    }
}
