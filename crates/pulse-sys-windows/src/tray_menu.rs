//! The tray menu of the approved design (the project notes), as plain data. No system call: the Mac
//! room tests the order and the words, and `win/tray.rs` draws it.
//!
//! The menu has only what the service can act on (`spec/door.md` E.6, `sys.tray_action`) and the items that open the shell:
//!
//! ```text
//! Pulse: 1h today            (header, not a choice: the tooltip of the service)
//! Open Pulse
//! Open Dashboard             the pages of 2.x (`MainWindow` tray menu): the shell opens on the place of
//! Focus                      the click target `today`, `focus`, `week` (Reports) and `settings`
//! Reports
//! Settings
//! ---
//! Start Focus Session        or  End Focus Session
//! Snooze the break 5 min     only while a break waits
//! Dismiss the break          only while a break waits
//! --- An AI asks: <summary>  for each confirm that waits
//! Allow / Do not allow
//! ---
//! Check for Updates         `sys.tray_action` `check_updates`: the service runs `update.check`
//! ---                       (both left out on Linux: the system's package manager updates Pulse)
//! Exit
//! ```

use pulse_texts::{format_in, get_in, Language};
use pulse_types::helper::{DoTrayState, TrayAction};
use pulse_types::model::ClickTarget;

/// What a click on an item means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Start the screen shell (not a door call).
    Open,
    /// Start the screen shell on one page (not a door call): the click target is given to the shell, as for a click on an alert.
    OpenAt(ClickTarget),
    /// One `sys.tray_action`.
    Action(TrayAction, Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A line of text that cannot be chosen.
    Header(String),
    /// An item. `id` is the number that the system menu gives back (1, 2, 3,... in order, never 0).
    Item { id: u16, text: String, choice: Choice },
    Separator,
}

/// A Windows tooltip holds 127 characters and an end mark. A longer text is cut at a character boundary.
pub const TIP_MAX: usize = 127;

/// A line of the menu header or the tooltip that is too long is cut with "...".
pub fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// The menu for one state of the tray, in one language.
pub fn build(state: &DoTrayState, lang: &Language) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut next = 0u16;
    let mut item = |entries: &mut Vec<Entry>, text: String, choice: Choice| {
        next += 1;
        entries.push(Entry::Item { id: next, text, choice });
    };
    entries.push(Entry::Header(shorten(&state.tooltip.replace('\n', " "), 80)));
    item(&mut entries, get_in(lang, "Tray_OpenPulse"), Choice::Open);
    item(&mut entries, get_in(lang, "Tray_OpenDashboard"), Choice::OpenAt(ClickTarget::Today));
    item(&mut entries, get_in(lang, "Common_Focus"), Choice::OpenAt(ClickTarget::Focus));
    item(&mut entries, get_in(lang, "Common_Insights"), Choice::OpenAt(ClickTarget::Week));
    item(&mut entries, get_in(lang, "Common_Settings"), Choice::OpenAt(ClickTarget::Settings));
    entries.push(Entry::Separator);
    if state.focus_running {
        item(&mut entries, get_in(lang, "Tray_EndFocusSession"), Choice::Action(TrayAction::FocusStop, None));
    } else {
        item(&mut entries, get_in(lang, "Tray_StartFocusSession"), Choice::Action(TrayAction::FocusStart, None));
    }
    if state.break_pending {
        item(&mut entries, get_in(lang, "Tray_SnoozeBreak"), Choice::Action(TrayAction::BreakSnooze, None));
        item(&mut entries, get_in(lang, "Tray_DismissBreak"), Choice::Action(TrayAction::BreakDismiss, None));
    }
    for c in &state.confirms {
        entries.push(Entry::Separator);
        entries.push(Entry::Header(shorten(&format_in(lang, "Tray_ConfirmAsks", &[&c.summary]), 80)));
        item(&mut entries, get_in(lang, "Tray_Allow"), Choice::Action(TrayAction::ConfirmYes, Some(c.confirm_id.clone())));
        item(&mut entries, get_in(lang, "Tray_DoNotAllow"), Choice::Action(TrayAction::ConfirmNo, Some(c.confirm_id.clone())));
    }
    entries.push(Entry::Separator);
    // Linux updates come from the system's package manager (the service answers `not_available`): no item there.
    if !cfg!(target_os = "linux") {
        item(&mut entries, get_in(lang, "Tray_CheckForUpdates"), Choice::Action(TrayAction::CheckUpdates, None));
        entries.push(Entry::Separator);
    }
    item(&mut entries, get_in(lang, "Shell_Exit"), Choice::Action(TrayAction::Exit, None));
    entries
}

/// The choice behind an item number that the system gave back.
pub fn choice_of(entries: &[Entry], id: u16) -> Option<Choice> {
    entries.iter().find_map(|e| match e {
        Entry::Item { id: i, choice, .. } if *i == id => Some(choice.clone()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulse_types::helper::{TrayConfirm, TrayStatus};

    fn state(focus: bool, brk: bool, confirms: Vec<TrayConfirm>) -> DoTrayState {
        DoTrayState { command_id: 1, status: TrayStatus::Recording, tooltip: "Pulse: 1h today".into(), language: String::new(), focus_running: focus, break_pending: brk, confirms }
    }

    fn texts(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                Entry::Header(t) => format!("[{t}]"),
                Entry::Item { text, .. } => text.clone(),
                Entry::Separator => "-".to_string(),
            })
            .collect()
    }

    /// "Check for Updates" and its separator, left out on Linux.
    const UPD: bool = !cfg!(target_os = "linux");

    fn with_upd(v: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for t in v {
            if *t == "Check for Updates" {
                if UPD {
                    out.push(t.to_string());
                    out.push("-".into());
                }
                continue;
            }
            out.push(t.to_string());
        }
        out
    }

    #[test]
    fn tray_menu_idle_has_open_focus_and_exit() {
        let m = build(&state(false, false, vec![]), pulse_texts::resolve("en"));
        assert_eq!(
            texts(&m),
            with_upd(&["[Pulse: 1h today]", "Open Pulse", "Open Dashboard", "Focus", "Insights", "Settings", "-", "Start Focus Session", "-", "Check for Updates", "Exit"])
        );
    }

    #[test]
    fn tray_menu_focus_break_and_confirm_states() {
        let en = pulse_texts::resolve("en");
        let m = build(&state(true, false, vec![]), en);
        assert!(texts(&m).contains(&"End Focus Session".to_string()) && !texts(&m).contains(&"Start Focus Session".to_string()));
        let m = build(&state(false, true, vec![]), en);
        assert_eq!(texts(&m)[7..10], ["Start Focus Session", "Snooze the break 5 min", "Dismiss the break"]);
        let c = TrayConfirm { confirm_id: "c1".into(), summary: "set Spotify limit to 30 min".into() };
        let m = build(&state(false, false, vec![c]), en);
        assert_eq!(
            texts(&m),
            with_upd(&[
                "[Pulse: 1h today]", "Open Pulse", "Open Dashboard", "Focus", "Insights", "Settings", "-", "Start Focus Session", "-",
                "[An AI asks: set Spotify limit to 30 min]", "Allow", "Do not allow", "-", "Check for Updates", "Exit"
            ])
        );
    }

    #[test]
    fn tray_menu_ids_map_back_to_the_actions() {
        let c = TrayConfirm { confirm_id: "c1".into(), summary: "x".into() };
        let m = build(&state(false, true, vec![c]), pulse_texts::resolve("en"));
        let ids: Vec<u16> = m.iter().filter_map(|e| if let Entry::Item { id, .. } = e { Some(*id) } else { None }).collect();
        let last = if UPD { 12 } else { 11 };
        assert_eq!(ids, (1..=last).collect::<Vec<u16>>(), "numbers count up from 1, never 0");
        assert_eq!(choice_of(&m, 1), Some(Choice::Open));
        assert_eq!(choice_of(&m, 2), Some(Choice::OpenAt(ClickTarget::Today)));
        assert_eq!(choice_of(&m, 3), Some(Choice::OpenAt(ClickTarget::Focus)));
        assert_eq!(choice_of(&m, 4), Some(Choice::OpenAt(ClickTarget::Week)));
        assert_eq!(choice_of(&m, 5), Some(Choice::OpenAt(ClickTarget::Settings)));
        assert_eq!(choice_of(&m, 6), Some(Choice::Action(TrayAction::FocusStart, None)));
        assert_eq!(choice_of(&m, 9), Some(Choice::Action(TrayAction::ConfirmYes, Some("c1".into()))));
        assert_eq!(choice_of(&m, 10), Some(Choice::Action(TrayAction::ConfirmNo, Some("c1".into()))));
        if UPD {
            assert_eq!(choice_of(&m, 11), Some(Choice::Action(TrayAction::CheckUpdates, None)));
        }
        assert_eq!(choice_of(&m, last), Some(Choice::Action(TrayAction::Exit, None)));
        assert_eq!(choice_of(&m, 99), None);
    }

    #[test]
    fn tray_menu_words_come_in_every_language() {
        for tag in pulse_texts::LANGUAGES {
            let m = build(&state(true, true, vec![TrayConfirm { confirm_id: "c".into(), summary: "s".into() }]), pulse_texts::resolve(tag));
            for e in &m {
                if let Entry::Item { text, .. } = e {
                    assert!(!text.is_empty() && !text.starts_with("Tray_") && !text.starts_with("Shell_"), "{tag}: {text}");
                }
            }
        }
    }

    #[test]
    fn tray_menu_long_text_is_cut() {
        assert_eq!(shorten("abcdef", 5), "ab...");
        assert_eq!(shorten("abc", 5), "abc");
    }
}
