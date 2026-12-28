//! Start at login (spec 2.10, Linux user mode): an XDG autostart file in the user's config folder. It starts the
//! service with the start-at-login argument; the service starts the helper as its child.
//!
//! The text and the path are pure code. [`enable`] and [`disable`] write and remove the one file. The service calls
//! them from its login entry (wires the Linux service to them).

use std::io;
use std::path::{Path, PathBuf};

/// The file name in `~/.config/autostart/`.
pub const FILE_NAME: &str = "pulse.desktop";
/// The same argument as on Windows (`pulse-service/src/startup.rs`).
pub const STARTUP_ARG: &str = "--startup";

/// The folder `$XDG_CONFIG_HOME/autostart`, or `$HOME/.config/autostart`. `None` when neither is set.
pub fn autostart_dir(xdg_config_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    match xdg_config_home.filter(|x| Path::new(x).is_absolute()) {
        Some(x) => Some(PathBuf::from(x).join("autostart")),
        None => home.filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".config").join("autostart")),
    }
}

/// One argument of an `Exec` line, as the desktop entry specification writes it: in double quotes, with a backslash
/// before `"`, `` ` ``, `$` and `\`. A `%` is doubled (it starts a field code).
pub fn exec_quote(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The text of the autostart file for a service program.
pub fn desktop_file(exe: &Path) -> String {
    // The specification wants a second backslash for each one inside a quoted argument in a string value.
    let exec = format!("{} {STARTUP_ARG}", exec_quote(&exe.to_string_lossy())).replace('\\', "\\\\");
    format!(
        "[Desktop Entry]\nType=Application\nName=Pulse\nComment=Screen time and focus\nExec={exec}\nTerminal=false\n\
         NoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
    )
}

/// Make the file exist. Calling it again with the same program changes nothing.
pub fn enable(dir: &Path, exe: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(FILE_NAME);
    let text = desktop_file(exe);
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    std::fs::write(path, text)
}

/// Make the file not exist. A file that is not there is fine.
pub fn disable(dir: &Path) -> io::Result<()> {
    match std::fs::remove_file(dir.join(FILE_NAME)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub fn is_enabled(dir: &Path) -> bool {
    dir.join(FILE_NAME).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The paths are Linux paths with `/`; `Path::join` writes `\` on Windows. The code runs on Linux only.
    #[cfg(unix)]
    #[test]
    fn folder_follows_xdg_then_home() {
        assert_eq!(autostart_dir(Some("/cfg"), Some("/home/a")), Some(PathBuf::from("/cfg/autostart")));
        assert_eq!(autostart_dir(None, Some("/home/a")), Some(PathBuf::from("/home/a/.config/autostart")));
        // a relative XDG_CONFIG_HOME is ignored, as the specification says
        assert_eq!(autostart_dir(Some("rel"), Some("/home/a")), Some(PathBuf::from("/home/a/.config/autostart")));
        assert_eq!(autostart_dir(None, None), None);
    }

    #[test]
    fn exec_quote_escapes_what_the_specification_names() {
        assert_eq!(exec_quote("/opt/pulse/pulse-service"), "\"/opt/pulse/pulse-service\"");
        assert_eq!(exec_quote("/a b/$x`y\"z\\w%"), "\"/a b/\\$x\\`y\\\"z\\\\w%%\"");
    }

    #[test]
    fn the_file_starts_the_service_with_the_startup_argument() {
        let t = desktop_file(Path::new("/opt/pulse/pulse-service"));
        assert!(t.starts_with("[Desktop Entry]\n"));
        assert!(t.contains("\nExec=\"/opt/pulse/pulse-service\" --startup\n"));
        assert!(t.contains("\nType=Application\n"));
        assert!(t.contains("\nX-GNOME-Autostart-enabled=true\n"));
    }

    #[test]
    fn enable_and_disable_are_repeatable() {
        let dir = std::env::temp_dir().join(format!("pulse-autostart-{}", std::process::id())).join("autostart");
        let exe = Path::new("/opt/pulse/pulse-service");
        assert!(!is_enabled(&dir));
        enable(&dir, exe).expect("enable");
        enable(&dir, exe).expect("enable again");
        assert!(is_enabled(&dir));
        assert_eq!(std::fs::read_to_string(dir.join(FILE_NAME)).unwrap(), desktop_file(exe));
        disable(&dir).expect("disable");
        disable(&dir).expect("disable again");
        assert!(!is_enabled(&dir));
    }
}
