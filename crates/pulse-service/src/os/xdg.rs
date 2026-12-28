//! The start-at-login entry of Linux: the XDG autostart file of the user, written and removed by
//! `pulse_sys_linux::autostart`. The file starts this program with `--startup`.

use std::io;
use std::path::PathBuf;

pub struct XdgEntry {
    dir: PathBuf,
    exe: PathBuf,
}

impl XdgEntry {
    /// The folder follows `XDG_CONFIG_HOME`, then `HOME`. `Err` when neither is usable.
    pub fn new(xdg_config_home: Option<&str>, home: Option<&str>, exe: PathBuf) -> io::Result<XdgEntry> {
        let dir = pulse_sys_linux::autostart::autostart_dir(xdg_config_home, home)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "neither XDG_CONFIG_HOME nor HOME is set"))?;
        Ok(XdgEntry { dir, exe })
    }
}

impl crate::startup::LoginEntry for XdgEntry {
    fn set(&mut self, enabled: bool) -> io::Result<()> {
        if enabled {
            pulse_sys_linux::autostart::enable(&self.dir, &self.exe)
        } else {
            pulse_sys_linux::autostart::disable(&self.dir)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::startup::LoginEntry;

    #[test]
    fn the_entry_follows_the_setting() {
        let base = std::env::temp_dir().join(format!("pulse-xdg-entry-{}", std::process::id()));
        let cfg = base.to_string_lossy().into_owned();
        let mut e = XdgEntry::new(Some(&cfg), None, PathBuf::from("/opt/pulse/pulse-service")).expect("entry");
        let file = base.join("autostart").join(pulse_sys_linux::autostart::FILE_NAME);
        e.set(true).expect("on");
        assert!(std::fs::read_to_string(&file).expect("file").contains("Exec=\"/opt/pulse/pulse-service\" --startup"));
        e.set(false).expect("off");
        assert!(!file.exists());
        e.set(false).expect("off again");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn no_folder_is_an_error() {
        assert!(XdgEntry::new(None, None, PathBuf::from("/x")).is_err());
    }
}
