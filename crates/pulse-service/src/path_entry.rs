//! The `pulse` command on the PATH of the user (one of the entries outside the two folders).
//!
//! This file is the text logic of 2.x (`CommandLinePath.cs`, rows 122 to 127 of the checklist), with no system call, so
//! every system test machine tests it. The rules are the 2.x rules and are kept:
//!
//! - Add the folder once. Case and a slash at the end do not make a second entry. The same folder written with
//!   `%VARIABLES%` or in quotes is the same folder.
//! - Remove only the entries of that folder. The other entries are never rewritten: empty entries, spaces and a `;` at the
//!   end belong to the person and stay as they are. A PATH that has no entry for the folder comes back as the same text.
//!
//! The Windows code that reads and writes `HKCU\Environment` is `os/path_env.rs`. Who calls it: the program's own words
//! `--path-add` and `--path-remove` (`main.rs`), which the install and update hooks of an earlier step run, and the
//! uninstaller runs `--path-remove`.

/// The text of a folder as an entry: without spaces around it and without a slash at the end.
fn normalize(folder: &str) -> &str {
    folder.trim().trim_end_matches(['\\', '/'])
}

/// Whether `entry` names `folder`. `expand` gives the text with `%VARIABLES%` filled in (the system's own).
fn same_folder(entry: &str, folder: &str, expand: &dyn Fn(&str) -> String) -> bool {
    let expanded = expand(entry.trim().trim_matches('"'));
    !expanded.is_empty() && normalize(&expanded).to_lowercase() == normalize(folder).to_lowercase()
}

/// The PATH value with `folder` added once. Every other entry stays exactly as it was.
pub fn with_folder(path: Option<&str>, folder: &str, expand: &dyn Fn(&str) -> String) -> String {
    let current = path.unwrap_or("");
    if current.split(';').any(|e| same_folder(e, folder, expand)) {
        return current.to_string();
    }
    if current.trim().is_empty() {
        return normalize(folder).to_string();
    }
    if current.ends_with(';') {
        format!("{current}{}", normalize(folder))
    } else {
        format!("{current};{}", normalize(folder))
    }
}

/// The PATH value without any entry for `folder`. The same text when there is none.
pub fn without_folder(path: Option<&str>, folder: &str, expand: &dyn Fn(&str) -> String) -> String {
    let current = path.unwrap_or("");
    let entries: Vec<&str> = current.split(';').collect();
    if entries.iter().any(|e| same_folder(e, folder, expand)) {
        entries.into_iter().filter(|e| !same_folder(e, folder, expand)).collect::<Vec<_>>().join(";")
    } else {
        current.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOLDER: &str = r"C:\Users\me\AppData\Local\DigitalWellbeingPC\current\";
    const FOLDER_NORMAL: &str = r"C:\Users\me\AppData\Local\DigitalWellbeingPC\current";

    /// No variables: an entry is its own text. (`USERPROFILE` and `LOCALAPPDATA` of the 2.x tests are in the test that
    /// needs them.)
    fn plain(s: &str) -> String {
        s.to_string()
    }

    /// Row 122: `Add_AppendsFolderOnce`.
    #[test]
    fn add_appends_folder_once() {
        let once = with_folder(Some(r"C:\Tools;%USERPROFILE%\bin"), FOLDER, &plain);
        assert_eq!(once, format!(r"C:\Tools;%USERPROFILE%\bin;{FOLDER_NORMAL}"));
        assert_eq!(with_folder(Some(&once), FOLDER, &plain), once);
    }

    /// Row 123: `Add_TreatsCaseAndTrailingSlashAsTheSameFolder`.
    #[test]
    fn add_treats_case_and_trailing_slash_as_the_same_folder() {
        let path = r"c:\users\ME\appdata\local\digitalwellbeingpc\CURRENT;C:\Tools";
        assert_eq!(with_folder(Some(path), FOLDER, &plain), path);
        // A slash at the end of the entry too.
        let path = format!(r"C:\Tools;{FOLDER}");
        assert_eq!(with_folder(Some(&path), FOLDER_NORMAL, &plain), path);
    }

    /// Row 124: `Add_ToEmptyPath`.
    #[test]
    fn add_to_empty_path() {
        assert_eq!(with_folder(None, FOLDER, &plain), FOLDER_NORMAL);
        assert_eq!(with_folder(Some(""), FOLDER, &plain), FOLDER_NORMAL);
        assert_eq!(with_folder(Some("  "), FOLDER, &plain), FOLDER_NORMAL);
    }

    /// Row 125: `Remove_DropsOnlyThatFolder_AndKeepsVariables`.
    #[test]
    fn remove_drops_only_that_folder_and_keeps_variables() {
        let path = format!(r"%USERPROFILE%\bin;{FOLDER_NORMAL};C:\Tools");
        assert_eq!(without_folder(Some(&path), FOLDER, &plain), r"%USERPROFILE%\bin;C:\Tools");
        assert_eq!(without_folder(Some(r"C:\Tools"), FOLDER, &plain), r"C:\Tools");
    }

    /// Row 126: `OtherEntries_AreNeverRewritten`. Empty entries, spaces and a `;` at the end stay as they are.
    #[test]
    fn other_entries_are_never_rewritten() {
        let messy = r"C:\a;; C:\b ;";
        assert_eq!(without_folder(Some(messy), FOLDER, &plain), messy);
        assert_eq!(with_folder(Some(messy), FOLDER, &plain), format!("{messy}{FOLDER_NORMAL}"));
        assert_eq!(without_folder(Some(&format!("{messy}{FOLDER}")), FOLDER, &plain), r"C:\a;; C:\b ");
    }

    /// Row 127: `SameFolder_WrittenWithVariablesOrQuotes_IsRecognised`. The 2.x test used the real `LOCALAPPDATA`; the
    /// expander here is a fake one with one variable, so every test machine can run the test. The real expander is in `os/path_env.rs`.
    #[test]
    fn same_folder_written_with_variables_or_quotes_is_recognised() {
        let local = r"C:\Users\me\AppData\Local";
        let expand = |s: &str| s.replace("%LOCALAPPDATA%", local);
        let folder = format!(r"{local}\DigitalWellbeingPC\current");
        for entry in [r"%LOCALAPPDATA%\DigitalWellbeingPC\current".to_string(), format!("\"{folder}\"")] {
            let path = format!(r"C:\Tools;{entry}");
            assert_eq!(with_folder(Some(&path), &folder, &expand), path);
            assert_eq!(without_folder(Some(&path), &folder, &expand), r"C:\Tools");
        }
    }
}
