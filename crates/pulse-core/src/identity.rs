//! The identity rules of 2.x that need no system: the normalized app key and the two name rules that a system
//! part applies before it sends a front app event (the project notes section 2).
//!
//! Ported from `Helpers/AppIdentity.cs` and `Platform/Windows/FocusChangeListener.cs` of Pulse 2.6.0.

/// A process name, a file name or a full path to the lower case executable name, with no folder and no extension.
/// Blank or missing input gives an empty text. It is idempotent.
///
/// Port of `AppIdentity.NormalizeKey(string?)`. Known edge, kept as 2.x has it: only the last `.` counts, so
/// `"Notepad++ v1.2"` becomes `"notepad++ v1"`. Not checked against.NET: the lower case of the Turkish dotted
/// capital I (U+0130). Rust and.NET agree for every other letter that this function sees (each letter is lowered
/// alone, as `ToLowerInvariant` does).
pub fn normalize_key(app_name_or_path: Option<&str>) -> String {
    let Some(raw) = app_name_or_path else {
        return String::new();
    };
    if raw.chars().all(char::is_whitespace) {
        return String::new();
    }
    let mut value = raw.trim();
    // Strip any directory component. Both separators count (2.x runs on Windows).
    if value.contains(['\\', '/']) {
        let file_name = match value.rfind(['\\', '/']) {
            Some(i) => &value[i + 1..],
            None => value,
        };
        if !file_name.is_empty() {
            value = file_name;
        }
    }
    // Strip a trailing extension, but leave a leading dot alone (`dot > 0` in 2.x).
    if let Some(dot) = value.rfind('.') {
        if dot > 0 {
            value = &value[..dot];
        }
    }
    value.trim().chars().map(lower_one).collect()
}

/// One letter to lower case, alone (no context rule such as the final sigma). A letter whose lower case is more
/// than one letter stays as it is.
fn lower_one(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// Port of `AppIdentity.NormalizeKey(string?, string?)`: the executable path when it gives a key, else the name.
pub fn normalize_key_pair(executable_path: Option<&str>, app_name: Option<&str>) -> String {
    let from_path = normalize_key(executable_path);
    if from_path.is_empty() { normalize_key(app_name) } else { from_path }
}

/// Port of `FocusChangeListener.IsTrackableWindow`: a window of the process `explorer` counts only when it is a
/// file window (`CabinetWClass` or `ExploreWClass`). The desktop (`Progman`, `WorkerW`), the taskbar
/// (`Shell_TrayWnd`) and similar shell windows do not. Every other process counts.
pub fn is_trackable_window(process_name: &str, window_class: &str) -> bool {
    !process_name.eq_ignore_ascii_case("explorer")
        || window_class == "CabinetWClass"
        || window_class == "ExploreWClass"
}

/// The name rule of `AppUsageTracker.OnAppChanged`: apps of the Store run under `ApplicationFrameHost`, so the
/// window title is the app name when the title has any non blank text. Otherwise the process name stays.
pub fn resolve_app_name(process_name: &str, window_title: &str) -> String {
    let blank = window_title.chars().all(char::is_whitespace);
    if process_name.eq_ignore_ascii_case("ApplicationFrameHost") && !blank {
        window_title.to_string()
    } else {
        process_name.to_string()
    }
}
