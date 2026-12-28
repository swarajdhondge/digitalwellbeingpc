//! Taking one folder out of a PATH text (2.x `PathEnvironment`, rows 125 to 127). The uninstaller removes the folder of the
//! `pulse` command from the PATH of the user, and changes nothing else in the text: the other entries are not rewritten, not
//! expanded and not reordered, and a variable such as `%USERPROFILE%` stays as it is written.

/// A folder written for a comparison: quotes and spaces off the ends, variables filled in by `expand`, slashes at the end
/// off, the letters in lower case (Windows file names do not care about case).
fn key(entry: &str, expand: &dyn Fn(&str) -> String) -> String {
    let t = entry.trim().trim_matches('"').trim();
    let t = expand(t);
    t.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase()
}

/// Remove every entry of `path` that is the folder `folder`. `expand` fills in `%NAME%` words for the comparison only.
/// Returns the new text, or `None` when the folder was not in the text (then nothing is written).
pub fn remove_entry(path: &str, folder: &str, expand: &dyn Fn(&str) -> String) -> Option<String> {
    let want = key(folder, expand);
    if want.is_empty() {
        return None;
    }
    let parts: Vec<&str> = path.split(';').collect();
    let kept: Vec<&str> = parts.iter().copied().filter(|p| p.trim().is_empty() || key(p, expand) != want).collect();
    (kept.len() != parts.len()).then(|| kept.join(";"))
}

/// Whether the folder is in the text (the one-folder scan and the install hook use it).
pub fn contains(path: &str, folder: &str, expand: &dyn Fn(&str) -> String) -> bool {
    remove_entry(path, folder, expand).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(s: &str) -> String {
        s.replace("%USERPROFILE%", r"C:\Users\Ana").replace("%LOCALAPPDATA%", r"C:\Users\Ana\AppData\Local")
    }

    const CUR: &str = r"C:\Users\Ana\AppData\Local\DigitalWellbeingPC\current";

    /// Row 125: `Remove_DropsOnlyThatFolder_AndKeepsVariables`.
    #[test]
    fn remove_drops_only_that_folder_and_keeps_variables() {
        let p = format!(r"%USERPROFILE%\bin;{CUR};C:\Tools");
        assert_eq!(remove_entry(&p, CUR, &expand).unwrap(), r"%USERPROFILE%\bin;C:\Tools");
    }

    /// Row 126: `OtherEntries_AreNeverRewritten` (spaces, empty parts, a trailing semicolon and the order stay as they were).
    #[test]
    fn other_entries_are_never_rewritten() {
        let p = format!(r" C:\A b ;;{CUR};%LOCALAPPDATA%\x\;C:\Z;");
        assert_eq!(remove_entry(&p, CUR, &expand).unwrap(), r" C:\A b ;;%LOCALAPPDATA%\x\;C:\Z;");
        assert_eq!(remove_entry(r"C:\A;C:\B", CUR, &expand), None, "the folder is not there: nothing is written");
    }

    /// Row 127: `SameFolder_WrittenWithVariablesOrQuotes_IsRecognised`.
    #[test]
    fn the_same_folder_written_with_variables_or_quotes_is_recognised() {
        for written in [
            r"%LOCALAPPDATA%\DigitalWellbeingPC\current",
            r#""C:\Users\Ana\AppData\Local\DigitalWellbeingPC\current""#,
            r"c:\users\ana\appdata\local\digitalwellbeingpc\CURRENT\",
            r"C:/Users/Ana/AppData/Local/DigitalWellbeingPC/current",
        ] {
            let p = format!(r"C:\Keep;{written};C:\Keep2");
            assert_eq!(remove_entry(&p, CUR, &expand).as_deref(), Some(r"C:\Keep;C:\Keep2"), "{written}");
            assert!(contains(&p, CUR, &expand));
        }
    }

    #[test]
    fn a_folder_that_only_starts_the_same_is_another_folder() {
        let p = format!(r"{CUR}2;{CUR}\sub;C:\Keep");
        assert_eq!(remove_entry(&p, CUR, &expand), None);
        assert_eq!(remove_entry("", CUR, &expand), None);
        assert_eq!(remove_entry(&format!("{CUR}"), CUR, &expand).as_deref(), Some(""), "the only entry: an empty text is left");
        assert_eq!(remove_entry(r"C:\A", "", &expand), None, "an empty folder never matches");
    }
}
