//! The data actions that start with a folder or file picker: back up, restore, export, and (Things) the log files and the copy for Pulse 2.
//!
//! The page never names a path. It sends one word; the shell opens its own dialog, and only the path that the dialog returned
//! goes into the door call. So the page has no way to point a backup, a restore or an export at a path of its own choice.

use serde_json::{Value, json};
use std::path::Path;

/// What the person is asked to pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picker {
    /// A folder that exists (the files are written into it).
    Folder,
    /// One backup zip file.
    BackupFile,
}

/// The actions of the Data sheet and of General: the log files and the copy for Pulse 2 ask for a folder like an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    BackupCreate,
    BackupRestore,
    Export,
    LogsExport,
    ExportPulse2,
}

impl Action {
    /// The word that the page sends. Any other word is refused.
    pub fn from_word(word: &str) -> Option<Action> {
        match word {
            "backup_create" => Some(Action::BackupCreate),
            "backup_restore" => Some(Action::BackupRestore),
            "export" => Some(Action::Export),
            "logs_export" => Some(Action::LogsExport),
            "export_pulse2" => Some(Action::ExportPulse2),
            _ => None,
        }
    }

    pub fn picker(self) -> Picker {
        match self {
            Action::BackupCreate | Action::Export | Action::LogsExport | Action::ExportPulse2 => Picker::Folder,
            Action::BackupRestore => Picker::BackupFile,
        }
    }

    /// The door call that follows the pick.
    pub fn method(self) -> &'static str {
        match self {
            Action::BackupCreate => "backup.create",
            Action::BackupRestore => "backup.restore",
            Action::Export => "data.export",
            Action::LogsExport => "logs.export",
            Action::ExportPulse2 => "data.export_for_pulse_2",
        }
    }

    /// The parameters of the door call: the picked path and nothing else of the page. A backup is one zip file (the default of the
    /// door; the screen offers no folder form).
    pub fn params(self, picked: &Path) -> Value {
        let path = picked.to_string_lossy().to_string();
        match self {
            Action::BackupCreate => json!({ "folder": path, "zip": true }),
            Action::BackupRestore => json!({ "path": path }),
            Action::Export | Action::LogsExport => json!({ "folder": path }),
            // The old Pulse 2 data folder that the person picked.
            Action::ExportPulse2 => json!({ "to": path }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_five_words_are_actions() {
        assert_eq!(Action::from_word("backup_create"), Some(Action::BackupCreate));
        assert_eq!(Action::from_word("backup_restore"), Some(Action::BackupRestore));
        assert_eq!(Action::from_word("export"), Some(Action::Export));
        assert_eq!(Action::from_word("logs_export"), Some(Action::LogsExport));
        assert_eq!(Action::from_word("export_pulse2"), Some(Action::ExportPulse2));
        for bad in ["", "data.delete_all", "Export", "backup.create", "/tmp"] {
            assert_eq!(Action::from_word(bad), None, "{bad}");
        }
    }

    #[test]
    fn each_action_makes_its_door_call_from_the_picked_path_only() {
        let p = Path::new("/home/anna/Backups");
        assert_eq!(Action::BackupCreate.method(), "backup.create");
        assert_eq!(Action::BackupCreate.params(p), json!({ "folder": "/home/anna/Backups", "zip": true }));
        assert_eq!(Action::Export.method(), "data.export");
        assert_eq!(Action::Export.params(p), json!({ "folder": "/home/anna/Backups" }));
        assert_eq!(Action::LogsExport.method(), "logs.export");
        assert_eq!(Action::LogsExport.params(p), json!({ "folder": "/home/anna/Backups" }));
        assert_eq!(Action::ExportPulse2.method(), "data.export_for_pulse_2");
        assert_eq!(Action::ExportPulse2.params(p), json!({ "to": "/home/anna/Backups" }));
        assert_eq!(Action::BackupRestore.method(), "backup.restore");
        assert_eq!(Action::BackupRestore.params(Path::new("/b/pulse-backup.zip")), json!({ "path": "/b/pulse-backup.zip" }));
    }

    #[test]
    fn the_calls_are_on_the_main_screen_list() {
        use pulse_types::registry::{ForwarderProfile, forwarder_allows};
        for a in [Action::BackupCreate, Action::BackupRestore, Action::Export, Action::LogsExport, Action::ExportPulse2] {
            assert!(forwarder_allows(ForwarderProfile::MainScreen, a.method()), "{}", a.method());
        }
    }

    #[test]
    fn a_restore_picks_a_file_and_the_others_a_folder() {
        assert_eq!(Action::BackupRestore.picker(), Picker::BackupFile);
        assert_eq!(Action::BackupCreate.picker(), Picker::Folder);
        assert_eq!(Action::Export.picker(), Picker::Folder);
        assert_eq!(Action::LogsExport.picker(), Picker::Folder);
        assert_eq!(Action::ExportPulse2.picker(), Picker::Folder);
    }
}
