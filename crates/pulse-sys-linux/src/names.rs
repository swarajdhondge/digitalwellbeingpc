//! App id and display name from the desktop files (spec 2.1): the app id on Linux is the desktop file id
//! (`org.gnome.Calculator.desktop`). The display name is the `Name` of the desktop file, in the user's language when
//! the file has it. Window titles are never read (rule 5).
//!
//! The search follows the desktop entry specification: the folders `applications` in `$XDG_DATA_HOME` and in each of
//! `$XDG_DATA_DIRS`. A `-` in the id may stand for a folder (`kde-foo.desktop` is `kde/foo.desktop`).

use pulse_core::reports::names::display_name;
use pulse_sys::FrontApp;
use pulse_types::model::AppKey;
use std::path::{Path, PathBuf};

/// The app key of a desktop file id: the id without `.desktop`, in lower case. `none` and an empty id are no app.
pub fn app_key(desktop_id: &str) -> Option<AppKey> {
    let id = desktop_id.trim();
    let id = id.strip_suffix(".desktop").unwrap_or(id);
    // `window:<n>` is the number that GNOME gives a window with no desktop file: it changes at every start, so it is no app.
    if id.is_empty() || id == "none" || id.starts_with("window:") {
        return None;
    }
    AppKey::new(&id.to_lowercase()).ok()
}

/// The folders to search, in order.
pub fn data_dirs(xdg_data_home: Option<&str>, xdg_data_dirs: Option<&str>, home: Option<&str>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match xdg_data_home.filter(|x| Path::new(x).is_absolute()) {
        Some(x) => dirs.push(PathBuf::from(x).join("applications")),
        None => {
            if let Some(h) = home.filter(|h| !h.is_empty()) {
                dirs.push(PathBuf::from(h).join(".local/share/applications"));
            }
        }
    }
    let rest = xdg_data_dirs.filter(|d| !d.is_empty()).unwrap_or("/usr/local/share:/usr/share");
    for d in rest.split(':').filter(|d| Path::new(d).is_absolute()) {
        dirs.push(PathBuf::from(d).join("applications"));
    }
    dirs
}

/// The file names to try for a desktop file id, in order: the id itself, then each way of reading a `-` as a folder.
pub fn candidate_files(desktop_id: &str) -> Vec<String> {
    let id = if desktop_id.ends_with(".desktop") { desktop_id.to_string() } else { format!("{desktop_id}.desktop") };
    let mut out = vec![id.clone()];
    for (i, c) in id.char_indices() {
        if c == '-' {
            let mut s = id.clone();
            s.replace_range(i..i + 1, "/");
            // Only the first folder split is tried at each dash, which is how the specification maps ids to files.
            out.push(s);
        }
    }
    out
}

/// The locale names to try for `Name[...]`, most exact first: `de_AT.UTF-8@euro` gives `de_AT@euro`, `de_AT`, `de@euro`,
/// `de`.
pub fn locale_keys(locale: &str) -> Vec<String> {
    let locale = locale.trim();
    if locale.is_empty() || locale == "C" || locale == "POSIX" {
        return Vec::new();
    }
    let (rest, modifier) = match locale.split_once('@') {
        Some((r, m)) => (r, Some(m)),
        None => (locale, None),
    };
    let rest = rest.split('.').next().unwrap_or(rest);
    let (lang, country) = match rest.split_once('_') {
        Some((l, c)) => (l, Some(c)),
        None => (rest, None),
    };
    let mut keys = Vec::new();
    if let (Some(c), Some(m)) = (country, modifier) {
        keys.push(format!("{lang}_{c}@{m}"));
    }
    if let Some(c) = country {
        keys.push(format!("{lang}_{c}"));
    }
    if let Some(m) = modifier {
        keys.push(format!("{lang}@{m}"));
    }
    keys.push(lang.to_string());
    keys
}

/// The first of `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG` that is set, as the list of locales to try.
pub fn locales_from_env(language: &str, lc_all: &str, lc_messages: &str, lang: &str) -> Vec<String> {
    if !language.is_empty() {
        return language.split(':').filter(|l| !l.is_empty()).map(str::to_string).collect();
    }
    [lc_all, lc_messages, lang].into_iter().find(|v| !v.is_empty()).map(|v| vec![v.to_string()]).unwrap_or_default()
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The `Name` of the `[Desktop Entry]` group of a desktop file, in the first language that the file has.
pub fn name_from_desktop_file(text: &str, locales: &[String]) -> Option<String> {
    let keys: Vec<String> = locales.iter().flat_map(|l| locale_keys(l)).collect();
    let mut in_entry = false;
    let mut plain: Option<String> = None;
    let mut by_locale: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k == "Name" {
            plain = Some(unescape(v));
        } else if let Some(loc) = k.strip_prefix("Name[").and_then(|r| r.strip_suffix(']')) {
            by_locale.push((loc.to_string(), unescape(v)));
        }
    }
    for key in &keys {
        if let Some((_, v)) = by_locale.iter().find(|(l, _)| l == key) {
            if !v.is_empty() {
                return Some(v.clone());
            }
        }
    }
    plain.filter(|p| !p.is_empty())
}

/// The name when no desktop file gives one: the last part of an id like `org.gnome.Calculator`, through the name
/// rules of 2.x (the known apps and the camel case split).
pub fn fallback_name(desktop_id: &str) -> String {
    let id = desktop_id.strip_suffix(".desktop").unwrap_or(desktop_id);
    let last = id.rsplit('.').next().unwrap_or(id);
    display_name(last)
}

/// Looks up desktop files in a list of folders, for a list of locales.
pub struct NameFinder {
    dirs: Vec<PathBuf>,
    locales: Vec<String>,
}

impl NameFinder {
    pub fn new(dirs: Vec<PathBuf>, locales: Vec<String>) -> Self {
        NameFinder { dirs, locales }
    }

    /// From the environment of this process.
    pub fn from_env() -> Self {
        let var = |n: &str| std::env::var(n).ok();
        let dirs = data_dirs(var("XDG_DATA_HOME").as_deref(), var("XDG_DATA_DIRS").as_deref(), var("HOME").as_deref());
        let locales = locales_from_env(
            &var("LANGUAGE").unwrap_or_default(),
            &var("LC_ALL").unwrap_or_default(),
            &var("LC_MESSAGES").unwrap_or_default(),
            &var("LANG").unwrap_or_default(),
        );
        NameFinder::new(dirs, locales)
    }

    pub fn display_name(&self, desktop_id: &str) -> String {
        for file in candidate_files(desktop_id) {
            for dir in &self.dirs {
                if let Ok(text) = std::fs::read_to_string(dir.join(&file)) {
                    if let Some(name) = name_from_desktop_file(&text, &self.locales) {
                        return name;
                    }
                }
            }
        }
        fallback_name(desktop_id)
    }

    /// The front app for a desktop file id that the desktop part reported. `none` is "nothing trackable".
    pub fn front_app(&self, desktop_id: &str, fullscreen: bool) -> FrontApp {
        match app_key(desktop_id) {
            Some(app) => FrontApp::App { app, name: self.display_name(desktop_id), fullscreen, path: None },
            None => FrontApp::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# comment\n[Desktop Entry]\nName=Calculator\nName[de]=Rechner\nName[de_AT]=Taschenrechner\n\
        Name[fr]=Calculatrice\nExec=gnome-calculator\n[Desktop Action x]\nName=Not this\n";

    #[test]
    fn app_key_is_the_lower_case_id() {
        assert_eq!(app_key("org.gnome.Calculator.desktop").unwrap().as_str(), "org.gnome.calculator");
        assert_eq!(app_key("firefox").unwrap().as_str(), "firefox");
        assert!(app_key("none").is_none());
        assert!(app_key("").is_none());
        assert!(app_key(".desktop").is_none());
        assert!(app_key("window:42").is_none());
    }

    #[test]
    fn name_follows_the_locale_then_the_plain_name() {
        let l = |s: &str| vec![s.to_string()];
        assert_eq!(name_from_desktop_file(FILE, &l("de_AT.UTF-8")).as_deref(), Some("Taschenrechner"));
        assert_eq!(name_from_desktop_file(FILE, &l("de_DE.UTF-8")).as_deref(), Some("Rechner"));
        assert_eq!(name_from_desktop_file(FILE, &l("fr")).as_deref(), Some("Calculatrice"));
        assert_eq!(name_from_desktop_file(FILE, &l("ja_JP")).as_deref(), Some("Calculator"));
        assert_eq!(name_from_desktop_file(FILE, &[]).as_deref(), Some("Calculator"));
        assert_eq!(name_from_desktop_file("[Other]\nName=x\n", &[]), None);
    }

    #[test]
    fn locale_keys_go_from_exact_to_general() {
        assert_eq!(locale_keys("de_AT.UTF-8@euro"), vec!["de_AT@euro", "de_AT", "de@euro", "de"]);
        assert_eq!(locale_keys("en_US.UTF-8"), vec!["en_US", "en"]);
        assert!(locale_keys("C").is_empty());
        assert_eq!(locales_from_env("fr:de", "", "", "en_US"), vec!["fr", "de"]);
        assert_eq!(locales_from_env("", "", "", "en_US"), vec!["en_US"]);
    }

    #[test]
    fn a_dash_may_be_a_folder() {
        assert_eq!(candidate_files("kde-foo.desktop"), vec!["kde-foo.desktop", "kde/foo.desktop"]);
        assert_eq!(candidate_files("firefox"), vec!["firefox.desktop"]);
    }

    // The paths are Linux paths with `/`; `Path::join` writes `\` on Windows. The code runs on Linux only.
    #[cfg(unix)]
    #[test]
    fn search_folders_follow_xdg() {
        assert_eq!(
            data_dirs(Some("/h/share"), Some("/a:/b"), Some("/h")),
            vec![PathBuf::from("/h/share/applications"), PathBuf::from("/a/applications"), PathBuf::from("/b/applications")]
        );
        let d = data_dirs(None, None, Some("/home/u"));
        assert_eq!(d[0], PathBuf::from("/home/u/.local/share/applications"));
        assert_eq!(d[2], PathBuf::from("/usr/share/applications"));
    }

    #[test]
    fn finder_reads_a_file_and_falls_back_to_the_id() {
        let root = std::env::temp_dir().join(format!("pulse-names-{}", std::process::id()));
        let apps = root.join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("org.gnome.Calculator.desktop"), FILE).unwrap();
        let finder = NameFinder::new(vec![apps], vec!["de".to_string()]);
        assert_eq!(finder.display_name("org.gnome.Calculator.desktop"), "Rechner");
        // no file: the last part of the id through the 2.x name rules
        assert_eq!(finder.display_name("org.example.TextEditor.desktop"), "Text Editor");
        match finder.front_app("org.gnome.Calculator.desktop", true) {
            FrontApp::App { app, name, fullscreen, path } => {
                assert_eq!(app.as_str(), "org.gnome.calculator");
                assert_eq!(name, "Rechner");
                assert!(fullscreen);
                assert_eq!(path, None);
            }
            FrontApp::Nothing => panic!("an app is in front"),
        }
        assert_eq!(finder.front_app("none", false), FrontApp::Nothing);
    }
}
