//! Start at login on macOS (`spec/system-part.md` 2.10): a LaunchAgent of the user,
//! `~/Library/LaunchAgents/com.digitalwellbeingpc.pulse.login.plist`. It starts the service with the start-at-login argument at each login, and the
//! service starts the helper as its child. macOS lists it under "Login Items, Allow in the Background".
//!
//! The text and the path are pure code (tested on every system). Nothing here calls `launchctl`: the service is running when the
//! person changes the setting, and the file is read by launchd at the next login. Registering the app bundle itself with
//! `SMAppService` comes with the app.

use crate::startup::{LoginEntry, STARTUP_ARG};
use std::io;
use std::path::{Path, PathBuf};

/// The label of the agent, and the name of its file without `.plist`.
pub const LABEL: &str = "com.digitalwellbeingpc.pulse.login";

/// `<home>/Library/LaunchAgents`. `None` when the home folder is not known.
pub fn agents_dir(home: Option<&str>) -> Option<PathBuf> {
    home.filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join("Library").join("LaunchAgents"))
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// The text of the property list for a service program.
pub fn plist_text(exe: &Path) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key>\n\t<string>{LABEL}</string>\n\
         \t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n\t\t<string>{STARTUP_ARG}</string>\n\t</array>\n\
         \t<key>RunAtLoad</key>\n\t<true/>\n\
         </dict>\n</plist>\n",
        xml_escape(&exe.to_string_lossy())
    )
}

/// The entry of the service: the file exists when the setting is on.
pub struct LaunchAgentEntry {
    dir: PathBuf,
    exe: PathBuf,
}

impl LaunchAgentEntry {
    pub fn new(dir: PathBuf, exe: PathBuf) -> Self {
        LaunchAgentEntry { dir, exe }
    }

    fn file(&self) -> PathBuf {
        self.dir.join(format!("{LABEL}.plist"))
    }
}

impl LoginEntry for LaunchAgentEntry {
    fn set(&mut self, enabled: bool) -> io::Result<()> {
        let path = self.file();
        if !enabled {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let text = plist_text(&self.exe);
        if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_in_the_library_of_the_user() {
        assert_eq!(agents_dir(Some("/Users/a")), Some(PathBuf::from("/Users/a/Library/LaunchAgents")));
        assert_eq!(agents_dir(Some("")), None);
        assert_eq!(agents_dir(None), None);
    }

    #[test]
    fn the_plist_starts_the_service_with_the_startup_argument() {
        let t = plist_text(Path::new("/Applications/Pulse & Co/pulse-service"));
        assert!(t.contains("<string>com.digitalwellbeingpc.pulse.login</string>"));
        assert!(t.contains("<string>/Applications/Pulse &amp; Co/pulse-service</string>\n\t\t<string>--startup</string>"));
        assert!(t.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(t.ends_with("</plist>\n"));
    }

    #[test]
    fn the_entry_writes_and_removes_the_one_file() {
        let dir = std::env::temp_dir().join(format!("pulse-agent-{}", std::process::id())).join("LaunchAgents");
        let exe = PathBuf::from("/opt/pulse/pulse-service");
        let mut entry = LaunchAgentEntry::new(dir.clone(), exe.clone());
        entry.set(false).expect("remove when nothing is there");
        entry.set(true).expect("write");
        entry.set(true).expect("write again");
        assert_eq!(std::fs::read_to_string(dir.join("com.digitalwellbeingpc.pulse.login.plist")).expect("file"), plist_text(&exe));
        entry.set(false).expect("remove");
        entry.set(false).expect("remove again");
        assert!(!dir.join("com.digitalwellbeingpc.pulse.login.plist").exists());
    }
}
