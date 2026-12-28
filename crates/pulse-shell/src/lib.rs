//! The screen shell of Pulse 3: one program that shows a local page in the system's own web view and passes
//! the calls of the page to the door through the forwarder (`spec/door.md` section E.7).
//!
//! The parts that need no web view are in this library, so a test can run them without a window:
//!
//! - [`forwarder`]: the two allow-lists, `hello` made by the forwarder itself, the door events as one stream.
//! - [`window_state`]: the place and size of the main window as text, and the rule that keeps it on a screen.
//! - [`single`]: one shell for each user; a second start hands its argument to the first.
//! - [`config`]: where the door of this user is.
//! - [`open`]: the folders, the web addresses and the data size that the main screen may ask for.
//! - [`dashboard`]: own dashboards: the policy of the locked box, the page that the frame shows, the ready prompt.
//! - [`dashboard_link`]: "link a dashboard": the one download of a file from an address, with `pulse-http`.
//! - [`launch`]: "Start Pulse" and "Restart Pulse": the shell starts the service, or the helper (ticket N13).
//! - [`pick`]: backup, restore and export: the page sends a word, the shell's own dialog gives the path.
//!
//! The Tauri part (windows, commands) is in the program (`src/app.rs`).

pub mod config;
pub mod dashboard;
pub mod dashboard_link;
pub mod forwarder;
pub mod launch;
pub mod open;
pub mod opened;
pub mod pick;
pub mod single;
pub mod window_state;

/// What the shell does when the main window closes (question). One constant decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtClose {
    /// The shell program ends. Its memory is free; the next open takes the whole start time (an earlier step: 0.87 to 1.27 s on
    /// Windows).
    Ends,
    /// The shell stays alive with its window hidden. The next open is at once; the shell keeps its memory (an earlier step: 181
    /// to 186 MB private bytes on Windows).
    StaysHidden,
}

/// an earlier question is answered (G2.0, 2026-12-14): an earlier step measured 0.87 to 1.27 s from start to first frame on Windows, over the 700
/// ms bar of the question, so the shell stays hidden. Change this one line to build the other way.
pub const AT_CLOSE: AtClose = AtClose::StaysHidden;

/// The click targets that a start argument or a second start may carry (door E.5). `show_only` only opens the window.
pub fn is_click_target(word: &str) -> bool {
    pulse_types::model::ClickTarget::ALL.iter().any(|t| t.wire_name() == word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_targets_are_the_names_of_the_door() {
        for word in ["show_only", "today", "week", "limits", "break_overlay", "focus_overlay", "settings", "sound", "focus"] {
            assert!(is_click_target(word), "{word}");
        }
        assert!(!is_click_target(""));
        assert!(!is_click_target("unknown"));
        assert!(!is_click_target("Today"));
    }

    #[test]
    fn q54_is_set_to_stays_hidden() {
        assert_eq!(AT_CLOSE, AtClose::StaysHidden);
    }
}
