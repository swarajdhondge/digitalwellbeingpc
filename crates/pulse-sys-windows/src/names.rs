//! What is in front, as Pulse 2.x names it (the project notes section 2), with no system call.
//!
//! The Windows calls give a [`WindowFacts`] and a reader for the program file; this module applies the rules:
//!
//! 1. A process named `explorer` counts only for its file windows (`CabinetWClass`, `ExploreWClass`). The desktop,
//!    the taskbar and the other shell windows are "nothing trackable". (`FocusChangeListener.IsTrackableWindow`)
//! 2. The app name is the process name, except that for `ApplicationFrameHost` (the Store apps) it is the window
//!    title when the title has any text. (`AppUsageTracker.OnAppChanged`)
//! 3. The app key is the normalized key of the program path when there is one, else of the app name. (`AppIdentity`)
//! 4. The display name is read at the time of use (the card): the known-app dictionary, then the description of the
//!    program file unless it is generic or equals the name, then the product name, then the camel case split.
//!    (`AppNameService.GetDisplayName`; the dictionary and the split are in `pulse_core::reports::names`)
//!
//! One difference from 2.x on purpose: a window title never goes to the door (system part rule 5). The title is
//! used to choose the key and the name as 2.x does, but when the name that is left over would be the title itself
//! (no description and no product name in the file), the process name is used.

use pulse_core::identity::{is_trackable_window, normalize_key_pair, resolve_app_name};
use pulse_core::reports::names::{display_name, known_app_name};
use pulse_sys::FrontApp;
use pulse_types::model::AppKey;

/// What the Windows calls found out about the front window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowFacts {
    /// `Process.ProcessName`: the program file name without `.exe`. Empty when it is not known.
    pub process_name: String,
    /// `MainModule.FileName`. Empty when the program cannot be opened (2.x: elevated programs).
    pub path: String,
    /// The window class (`GetClassName`).
    pub class: String,
    /// The window title. Only used for the rule of `ApplicationFrameHost`; never sent.
    pub title: String,
}

/// What the version resource of a program file says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileText {
    pub description: Option<String>,
    pub product: Option<String>,
}

/// `AppNameService.GenericDescriptions`.
const GENERIC_DESCRIPTIONS: &[&str] = &[
    "Application",
    "Windows Application",
    "Microsoft Windows",
    "Host Process for Windows Services",
    "COM Surrogate",
    "Windows Shell Experience Host",
];

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_uppercase).eq(b.chars().flat_map(char::to_uppercase))
}

/// `AppNameService.GetDisplayName(processName, executablePath)`. `file` is `None` when `executablePath` is empty or
/// the file does not exist (2.x: `File.Exists`), and the text of the version resource otherwise.
pub fn display_name_with_file(app_name: &str, file: Option<&FileText>) -> String {
    if app_name.is_empty() {
        return "Unknown".to_string();
    }
    let mut clean = app_name.trim();
    if clean.len() >= 4 && clean.is_char_boundary(clean.len() - 4) && clean[clean.len() - 4..].eq_ignore_ascii_case(".exe") {
        clean = &clean[..clean.len() - 4];
    }
    if let Some(known) = known_app_name(clean) {
        return known.to_string();
    }
    if let Some(file) = file {
        if let Some(desc) = file.description.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            if !eq_ignore_case(desc, clean) && !GENERIC_DESCRIPTIONS.iter().any(|g| eq_ignore_case(g, desc)) {
                return desc.to_string();
            }
        }
        if let Some(product) = file.product.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            return product.to_string();
        }
    }
    display_name(clean)
}

/// The app key of a window by the same rules as [`front_app_from_window`], or `None` when nothing trackable.
/// Used to find the windows of an app (minimize).
pub fn app_key_of_window(facts: &WindowFacts) -> Option<AppKey> {
    if !is_trackable_window(&facts.process_name, &facts.class) {
        return None;
    }
    let app_name = resolve_app_name(&facts.process_name, &facts.title);
    let path = (!facts.path.is_empty()).then_some(facts.path.as_str());
    AppKey::new(&normalize_key_pair(path, Some(&app_name))).ok()
}

/// The front app for a window, or `Nothing` when nothing trackable is in front.
///
/// `read_file` is called with the program path (only when the path is not empty) and gives the version resource,
/// or `None` when the file is not there or cannot be read.
pub fn front_app_from_window(
    facts: &WindowFacts,
    fullscreen: bool,
    read_file: &dyn Fn(&str) -> Option<FileText>,
) -> FrontApp {
    if !is_trackable_window(&facts.process_name, &facts.class) {
        return FrontApp::Nothing;
    }
    let app_name = resolve_app_name(&facts.process_name, &facts.title);
    let path = (!facts.path.is_empty()).then_some(facts.path.as_str());
    let key = normalize_key_pair(path, Some(&app_name));
    let Ok(app) = AppKey::new(&key) else {
        // 2.x drops an empty key from the reports. Nothing trackable.
        return FrontApp::Nothing;
    };
    let file = path.and_then(read_file);
    let mut name = display_name_with_file(&app_name, file.as_ref());
    if app_name != facts.process_name {
        // The name came from the window title. If the answer is the title itself, use the process name instead.
        let from_title = known_app_name(app_name.trim()).is_none()
            && !file.as_ref().is_some_and(|f| {
                f.description.as_deref().is_some_and(|d| !d.trim().is_empty())
                    || f.product.as_deref().is_some_and(|p| !p.trim().is_empty())
            });
        if from_title {
            name = display_name(&facts.process_name);
        }
    }
    FrontApp::App { app, name, fullscreen, path: path.map(str::to_string) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(process: &str, path: &str, class: &str, title: &str) -> WindowFacts {
        WindowFacts { process_name: process.into(), path: path.into(), class: class.into(), title: title.into() }
    }

    fn no_file(_: &str) -> Option<FileText> {
        None
    }

    fn app(front: &FrontApp) -> (&str, &str, bool, Option<&str>) {
        match front {
            FrontApp::App { app, name, fullscreen, path } => (app.as_str(), name.as_str(), *fullscreen, path.as_deref()),
            FrontApp::Nothing => panic!("nothing in front"),
        }
    }

    #[test]
    fn explorer_counts_only_for_file_windows() {
        let desktop = facts("explorer", r"C:\Windows\explorer.exe", "Progman", "Program Manager");
        assert_eq!(front_app_from_window(&desktop, false, &no_file), FrontApp::Nothing);
        for class in ["WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "NotifyIconOverflowWindow"] {
            assert_eq!(front_app_from_window(&facts("explorer", r"C:\Windows\explorer.exe", class, ""), false, &no_file), FrontApp::Nothing);
        }
        let folder = facts("explorer", r"C:\Windows\explorer.exe", "CabinetWClass", "Windows");
        let got = front_app_from_window(&folder, false, &no_file);
        assert_eq!(app(&got).0, "explorer");
        assert_eq!(front_app_from_window(&facts("Explorer", "", "ExploreWClass", ""), false, &no_file) != FrontApp::Nothing, true);
    }

    #[test]
    fn key_is_the_lower_case_file_stem_of_the_path() {
        let f = facts("Code", r"C:\Program Files\Microsoft VS Code\Code.exe", "Chrome_WidgetWin_1", "x - Visual Studio Code");
        let got = front_app_from_window(&f, false, &no_file);
        let (key, name, fullscreen, path) = app(&got);
        assert_eq!(key, "code");
        assert_eq!(name, "VS Code", "the known-app dictionary wins");
        assert!(!fullscreen);
        assert_eq!(path, Some(r"C:\Program Files\Microsoft VS Code\Code.exe"));
    }

    #[test]
    fn no_path_falls_back_to_the_process_name_for_the_key() {
        // an elevated program: 2.x cannot read MainModule, the key comes from the name.
        let got = front_app_from_window(&facts("ElevatedTool", "", "ToolWindow", "Some title"), false, &no_file);
        let (key, name, _, path) = app(&got);
        assert_eq!(key, "elevatedtool");
        assert_eq!(name, "Elevated Tool", "no file to read: the camel case split of the process name");
        assert_eq!(path, None);
    }

    #[test]
    fn store_apps_behind_application_frame_host_keep_the_path_key_and_never_send_the_title() {
        let f = facts("ApplicationFrameHost", r"C:\Windows\System32\ApplicationFrameHost.exe", "ApplicationFrameWindow", "Secret Document - Calculator");
        // with a file description: the display name of the host, as 2.x shows it at read time.
        let with_file = |_: &str| Some(FileText { description: Some("Application Frame Host".into()), product: Some("Microsoft Windows Operating System".into()) });
        let got = front_app_from_window(&f, false, &with_file);
        let (key, name, _, _) = app(&got);
        assert_eq!(key, "applicationframehost", "2.x groups by the path first");
        assert_eq!(name, "Application Frame Host");
        // no readable file: the name is the process name, not the title.
        let got = front_app_from_window(&f, false, &no_file);
        let (_, name, _, _) = app(&got);
        assert_eq!(name, "Application Frame Host", "prettified process name");
        assert!(!name.contains("Secret"));
    }

    #[test]
    fn display_name_order_dictionary_description_product_split() {
        let file = |d: Option<&str>, p: Option<&str>| FileText { description: d.map(Into::into), product: p.map(Into::into) };
        // dictionary first, also over a file description
        assert_eq!(display_name_with_file("chrome", Some(&file(Some("Google Chrome Browser"), None))), "Google Chrome");
        // description
        assert_eq!(display_name_with_file("obs64", Some(&file(Some(" OBS Studio "), Some("OBS")))), "OBS Studio");
        // description equal to the name is skipped, then the product
        assert_eq!(display_name_with_file("foo", Some(&file(Some("FOO"), Some(" Foo Suite ")))), "Foo Suite");
        // a generic description is skipped
        assert_eq!(display_name_with_file("svchost", Some(&file(Some("host process for windows services"), None))), "Svchost");
        assert_eq!(display_name_with_file("dllhost", Some(&file(Some("COM Surrogate"), Some("Microsoft Windows Operating System")))), "Microsoft Windows Operating System");
        // no file: the camel case split
        assert_eq!(display_name_with_file("DaVinciResolve", None), "Da Vinci Resolve");
        assert_eq!(display_name_with_file("", None), "Unknown");
        assert_eq!(display_name_with_file("notepad.EXE", None), "Notepad");
    }

    #[test]
    fn the_file_is_read_only_when_there_is_a_path() {
        let read = |_: &str| -> Option<FileText> { panic!("must not read a file with no path") };
        let got = front_app_from_window(&facts("ElevatedTool", "", "x", ""), true, &read);
        assert!(app(&got).2, "the full-screen flag is carried");
    }

    #[test]
    fn an_empty_key_is_nothing() {
        assert_eq!(front_app_from_window(&facts("", "", "x", ""), false, &no_file), FrontApp::Nothing);
    }
}
