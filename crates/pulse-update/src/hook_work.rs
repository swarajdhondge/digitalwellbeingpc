//! The work of the main program in a hook, written against the small trait `Entries` so that a macOS test machine can test
//! it: the real `Entries` for Windows is in `pulse-service/src/os/install_win.rs`.
//!
//! - After an update: the Run value `Pulse` of Pulse 2.x names `...\current\DigitalWellbeing.exe`, a file that the update
//!   removed. The hook rewrites the value to the new program, and only when the value exists, so "start with
//!   Windows" stays as the person set it.
//! - Before the removal: the person chooses what happens to the data (the three choices), then Pulse removes its own entries
//!   outside its folders: the Run value, the notification identity and the click activator under `HKCU\Software\Classes`,
//!   and the PATH entry of the `pulse` command. The Pulse 2.x folder is never touched.

use crate::hooks::Actions;
use crate::pathvar;
use crate::uninstall::{self, Choice};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The PATH value of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathText {
    pub text: String,
    /// The value is of the type `REG_EXPAND_SZ` (it may hold `%VAR%`). It is written back with the same type.
    pub expandable: bool,
}

/// What the main program changes outside its folders. Windows: the registry of the current user.
pub trait Entries {
    /// The text of the Run value `Pulse`, or `None` when there is none.
    fn run_value(&self) -> io::Result<Option<String>>;
    fn set_run_value(&mut self, command: &str) -> io::Result<()>;
    /// Delete the Run value `Pulse`; a value that is not there is fine.
    fn delete_run_value(&mut self) -> io::Result<()>;
    /// Delete a key of `HKCU` with everything under it; a key that is not there is fine.
    fn delete_key(&mut self, subkey: &str) -> io::Result<()>;
    fn path_value(&self) -> io::Result<Option<PathText>>;
    /// Write the PATH value and tell the other programs that the environment changed.
    fn set_path_value(&mut self, value: &PathText) -> io::Result<()>;
    /// Fill in `%NAME%` words (for comparing a PATH entry only).
    fn expand(&self, text: &str) -> String;
}

/// The Run value after an update: `Some(new text)` when the value exists and is not the new text yet; `None` when there is
/// no value (then nothing is written) or it is right already.
pub fn rewritten_run_value(existing: Option<&str>, new_command: &str) -> Option<String> {
    match existing {
        Some(old) if old != new_command => Some(new_command.to_string()),
        _ => None,
    }
}

/// Where the data of a choice lives and which program is the main one.
pub struct PulseHooks<E: Entries> {
    pub entries: E,
    /// `%LocalAppData%\Pulse3`.
    pub data_dir: PathBuf,
    /// The Pulse 2 folders that exist (`uninstall::pulse2_folders`). Removed only after the choice `AllAndPulse2`.
    pub pulse2_folders: Vec<PathBuf>,
    /// `...\DigitalWellbeingPC\current`: the folder that the PATH entry names.
    pub current_dir: PathBuf,
    /// The text of the Run value for the main program (`"<exe>" --startup`).
    pub run_command: String,
    /// What the person chooses (the pages of `flow`; `ask_person` adds the test answer). Nobody answers: `Keep`.
    pub ask: Box<dyn FnMut() -> Choice>,
    /// A file that gets one line for each thing that went wrong. A hook has no screen and no console.
    pub notes: Option<PathBuf>,
}

impl<E: Entries> PulseHooks<E> {
    fn note(&self, line: &str) {
        let Some(path) = &self.notes else { return };
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{line}");
        }
    }

    fn problem(&self, what: &str, e: &io::Error) {
        self.note(&format!("{what}: {e}"));
    }

    /// Remove the entries that Pulse put outside its folders (all choices).
    pub fn remove_entries(&mut self) {
        if let Err(e) = self.entries.delete_run_value() {
            self.problem("could not remove the Run value", &e);
        }
        for key in uninstall::NOTIFICATION_KEYS {
            if let Err(e) = self.entries.delete_key(key) {
                self.problem(&format!("could not remove the key {key}"), &e);
            }
        }
        match self.entries.path_value() {
            Ok(Some(path)) => {
                let folder = self.current_dir.to_string_lossy().into_owned();
                let expand = |s: &str| self.entries.expand(s);
                if let Some(new_text) = pathvar::remove_entry(&path.text, &folder, &expand) {
                    let new = PathText { text: new_text, expandable: path.expandable };
                    if let Err(e) = self.entries.set_path_value(&new) {
                        self.problem("could not change the PATH", &e);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => self.problem("could not read the PATH", &e),
        }
    }
}

impl<E: Entries> Actions for PulseHooks<E> {
    fn after_install(&mut self, _version: &str) {
        // The PATH entry of the `pulse` command is added by the first start of the service, not here.
    }

    fn after_update(&mut self, _version: &str) {
        match self.entries.run_value() {
            Ok(existing) => {
                if let Some(new) = rewritten_run_value(existing.as_deref(), &self.run_command)
                    && let Err(e) = self.entries.set_run_value(&new)
                {
                    self.problem("could not rewrite the Run value", &e);
                }
            }
            Err(e) => self.problem("could not read the Run value", &e),
        }
    }

    fn before_uninstall(&mut self, _version: &str) {
        let choice = (self.ask)();
        match uninstall::remove_data(&self.data_dir, choice) {
            Ok(report) => {
                for (name, why) in &report.failed {
                    self.note(&format!("could not remove {name} from the data folder: {why}"));
                }
            }
            Err(e) => self.problem("could not remove the data", &e),
        }
        if choice == Choice::AllAndPulse2 {
            match uninstall::remove_pulse2_folders(&self.pulse2_folders) {
                Ok(done) => self.note(&format!("removed {} Pulse 2 folder(s) after a yes", done.len())),
                Err(e) => self.problem("could not remove the Pulse 2 data", &e),
            }
        }
        self.remove_entries();
    }
}

/// The folder of the data of Pulse 3 for the user whose `%LocalAppData%` is `local_app_data`.
pub fn data_dir_of(local_app_data: &Path) -> PathBuf {
    local_app_data.join(uninstall::DATA_FOLDER_NAME)
}

/// The choice of a person at the uninstall: the answer of a development test when it gives one (`PULSE_TEST_UNINSTALL_CHOICE`,
/// only in a build with the feature `dev-feed`), else what the pages give. A release build never reads the test variable.
pub fn ask_person(test_choice: Option<&str>, pages: impl FnOnce() -> Choice) -> Choice {
    #[cfg(feature = "dev-feed")]
    if let Some(c) = test_choice.and_then(Choice::parse_test) {
        return c;
    }
    let _ = test_choice;
    pages()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uninstall::{DATA_FOLDER_NAME, Pick};
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Fake {
        run: Option<String>,
        keys: Vec<String>,
        deleted_keys: Vec<String>,
        path: Option<PathText>,
        path_writes: u32,
    }

    impl Entries for Fake {
        fn run_value(&self) -> io::Result<Option<String>> {
            Ok(self.run.clone())
        }
        fn set_run_value(&mut self, command: &str) -> io::Result<()> {
            self.run = Some(command.to_string());
            Ok(())
        }
        fn delete_run_value(&mut self) -> io::Result<()> {
            self.run = None;
            Ok(())
        }
        fn delete_key(&mut self, subkey: &str) -> io::Result<()> {
            self.keys.retain(|k| k != subkey);
            self.deleted_keys.push(subkey.to_string());
            Ok(())
        }
        fn path_value(&self) -> io::Result<Option<PathText>> {
            Ok(self.path.clone())
        }
        fn set_path_value(&mut self, v: &PathText) -> io::Result<()> {
            self.path = Some(v.clone());
            self.path_writes += 1;
            Ok(())
        }
        fn expand(&self, text: &str) -> String {
            let vars: BTreeMap<&str, &str> = [("%LOCALAPPDATA%", r"C:\Users\Ana\AppData\Local")].into();
            vars.iter().fold(text.to_string(), |t, (k, v)| t.replace(k, v))
        }
    }

    const CURRENT: &str = r"C:\Users\Ana\AppData\Local\DigitalWellbeingPC\current";
    const CMD: &str = r#""C:\Users\Ana\AppData\Local\DigitalWellbeingPC\current\pulse-service.exe" --startup"#;

    fn hooks(fake: Fake, data_dir: PathBuf, choice: Choice) -> PulseHooks<Fake> {
        PulseHooks { entries: fake, data_dir, pulse2_folders: Vec::new(), current_dir: PathBuf::from(CURRENT), run_command: CMD.to_string(), ask: Box::new(move || choice), notes: None }
    }

    #[test]
    fn after_an_update_the_run_value_of_2x_names_the_new_program() {
        let old = r#""C:\Users\Ana\AppData\Local\DigitalWellbeingPC\current\DigitalWellbeing.exe" --startup"#;
        let mut h = hooks(Fake { run: Some(old.into()), ..Fake::default() }, PathBuf::from("x"), Choice::Keep);
        h.after_update("3.0.0");
        assert_eq!(h.entries.run.as_deref(), Some(CMD), "one value `Pulse`, the new program, the start argument");
    }

    #[test]
    fn with_start_with_windows_off_no_value_is_made() {
        let mut h = hooks(Fake::default(), PathBuf::from("x"), Choice::Keep);
        h.after_update("3.0.0");
        assert_eq!(h.entries.run, None, "the hook never makes a value that the person did not set");
        assert_eq!(rewritten_run_value(None, CMD), None);
        assert_eq!(rewritten_run_value(Some(CMD), CMD), None, "a value that is right is not written again");
    }

    fn data_folder(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("pulse-update-hookwork-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let d = base.join(DATA_FOLDER_NAME);
        std::fs::create_dir_all(d.join("logs")).unwrap();
        std::fs::write(d.join("pulse3.db"), b"x").unwrap();
        std::fs::write(d.join("logs/a.log"), b"x").unwrap();
        d
    }

    fn fake_with_entries() -> Fake {
        Fake {
            run: Some(CMD.into()),
            keys: uninstall::NOTIFICATION_KEYS.iter().map(|k| k.to_string()).collect(),
            path: Some(PathText { text: format!(r"%LOCALAPPDATA%\bin;{CURRENT};C:\Tools"), expandable: true }),
            ..Fake::default()
        }
    }

    #[test]
    fn remove_everything_removes_the_data_and_every_entry_and_only_our_path_entry() {
        let d = data_folder("all");
        let mut h = hooks(fake_with_entries(), d.clone(), Choice::All);
        h.before_uninstall("3.0.0");
        assert!(!d.exists(), "the data folder is gone");
        assert_eq!(h.entries.run, None, "the Run value is gone");
        assert!(h.entries.keys.is_empty(), "the notification identity and the activator are gone");
        assert_eq!(h.entries.path, Some(PathText { text: r"%LOCALAPPDATA%\bin;C:\Tools".into(), expandable: true }));
        std::fs::remove_dir_all(d.parent().unwrap()).ok();
    }

    #[test]
    fn keep_my_data_keeps_the_data_and_still_removes_every_entry() {
        let d = data_folder("keep");
        let mut h = hooks(fake_with_entries(), d.clone(), Choice::Keep);
        h.before_uninstall("3.0.0");
        assert!(d.join("pulse3.db").is_file() && d.join("logs/a.log").is_file(), "only the data folder is left");
        assert_eq!((h.entries.run.clone(), h.entries.keys.len()), (None, 0));
        assert!(!h.entries.path.as_ref().unwrap().text.contains("DigitalWellbeingPC"));
        std::fs::remove_dir_all(d.parent().unwrap()).ok();
    }

    #[test]
    fn let_me_pick_follows_the_pick_and_the_entries_go_too() {
        let d = data_folder("pick");
        let mut h = hooks(fake_with_entries(), d.clone(), Choice::Pick(Pick { logs: true, ..Pick::default() }));
        h.before_uninstall("3.0.0");
        assert!(d.join("pulse3.db").is_file() && !d.join("logs").exists());
        assert_eq!(h.entries.run, None);
        std::fs::remove_dir_all(d.parent().unwrap()).ok();
    }

    #[test]
    fn a_path_without_our_folder_is_not_written() {
        let mut f = fake_with_entries();
        f.path = Some(PathText { text: r"C:\A;C:\B".into(), expandable: false });
        let d = data_folder("nopath");
        let mut h = hooks(f, d.clone(), Choice::Keep);
        h.before_uninstall("3.0.0");
        assert_eq!(h.entries.path_writes, 0, "the other entries are never rewritten");
        std::fs::remove_dir_all(d.parent().unwrap()).ok();
    }

    /// The Pulse 2.x folder is never on a list: a data folder that is not named `Pulse3` is refused, and the entries still go.
    #[test]
    fn a_data_folder_that_is_pulse_2_is_refused_and_noted() {
        let base = std::env::temp_dir().join(format!("pulse-update-hookwork-p2-{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let p2 = base.join("Pulse");
        std::fs::create_dir_all(&p2).unwrap();
        std::fs::write(p2.join("digital_wellbeing.db"), b"old").unwrap();
        let notes = base.join("notes.txt");
        let mut h = hooks(fake_with_entries(), p2.clone(), Choice::All);
        h.notes = Some(notes.clone());
        h.before_uninstall("3.0.0");
        assert!(p2.join("digital_wellbeing.db").is_file());
        assert!(std::fs::read_to_string(&notes).unwrap().contains("refused"), "the refusal is in the notes");
        assert_eq!(h.entries.run, None);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn the_test_answer_is_read_only_in_a_development_build_else_the_pages_decide() {
        assert_eq!(ask_person(None, || Choice::All), Choice::All);
        #[cfg(not(feature = "dev-feed"))]
        assert_eq!(ask_person(Some("keep"), || Choice::All), Choice::All, "a release build ignores the test choice");
        #[cfg(feature = "dev-feed")]
        assert_eq!(ask_person(Some("keep"), || Choice::All), Choice::Keep);
    }

    #[test]
    fn the_pulse_2_folder_goes_only_with_the_choice_that_says_so() {
        let base = std::env::temp_dir().join(format!("pulse-update-hookwork-p2yes-{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let p2 = base.join("Pulse");
        std::fs::create_dir_all(&p2).unwrap();
        std::fs::write(p2.join("digital_wellbeing.db"), b"old").unwrap();
        let d = base.join(DATA_FOLDER_NAME);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("pulse3.db"), b"x").unwrap();
        let mut h = hooks(fake_with_entries(), d.clone(), Choice::All);
        h.pulse2_folders = vec![p2.clone()];
        h.before_uninstall("3.0.0");
        assert!(p2.join("digital_wellbeing.db").is_file(), "remove everything alone leaves the Pulse 2 data");
        let mut h = hooks(fake_with_entries(), d.clone(), Choice::AllAndPulse2);
        h.pulse2_folders = vec![p2.clone()];
        h.before_uninstall("3.0.0");
        assert!(!p2.exists() && !d.exists());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn the_data_folder_is_pulse3_under_local_app_data() {
        assert_eq!(data_dir_of(Path::new(r"C:\Users\Ana\AppData\Local")), Path::new(r"C:\Users\Ana\AppData\Local").join("Pulse3"));
    }
}
