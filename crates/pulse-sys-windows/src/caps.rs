//! The capability list of the Windows system part: the Windows column of `spec/system-part.md` section 2, for the
//! items that stage 1 builds. One list, no system call, so a macOS test machine tests it.
//!
//! An item is `yes` only when the code of this crate does it (system part rule 7: an item that is listed `yes`
//! and fails must report `sys.error`). an earlier step built the tray (`win/tray.rs`) and start at login (the Run value that the
//! service writes, `pulse-service/src/startup.rs`), so both are `yes` now. The item that is not built is `no`. The two screen
//! items are `yes` since the sandbox run proved them (`SCREEN_ACTIONS_PROVEN`):
//!
//! | Item | Why it is `no` | Built in |
//! |------|----------------|----------|
//! | `close_app` | "Close and keep closed" is stage 5 (needs the). | stage 5 |

use pulse_sys::{Capability, CapabilityList, SysItem};

/// The items that this crate does not build yet.
pub const NOT_BUILT: &[SysItem] = &[SysItem::CloseApp];

///: `screen_lock` and `screen_grey` are `yes` only when this is `true` (or the system test sets the variable below).
/// Flipped to `true` on 2026-12-16 after the sandbox run passed (grey on and off, helper killed, end, sign-out, lock:
/// the project notes, `s4-4-screenaction/20261215-124826`). The system test still sets
/// `PULSE_SCREEN_ACTIONS_PROOF=1` for itself.
pub const SCREEN_ACTIONS_PROVEN: bool = true;

/// Whether the two screen items are `yes` in this run.
pub fn screen_actions_proven() -> bool {
    SCREEN_ACTIONS_PROVEN || std::env::var("PULSE_SCREEN_ACTIONS_PROOF").is_ok_and(|v| v == "1")
}

/// The capability list that the Windows system part sends at start.
pub fn windows_capabilities() -> CapabilityList {
    let entries = SysItem::ALL
        .iter()
        .map(|item| {
            let screen = matches!(item, SysItem::LockScreen | SysItem::GreyScreen);
            let yes = !NOT_BUILT.contains(item) && (!screen || screen_actions_proven());
            (*item, if yes { Capability::Yes } else { Capability::No })
        })
        .collect();
    CapabilityList::from_entries(entries).expect("the list has every item once")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Windows column of `spec/system-part.md`, item by item. It is typed here a second time on purpose: the
    /// test fails when the list and the document drift apart.
    const SPEC_WINDOWS_COLUMN: &[(&str, &str)] = &[
        ("front_app_events", "yes"),
        ("front_app_name", "yes"),
        ("idle_notice", "yes"),
        ("idle_counter", "yes"),
        ("session_events", "yes"),
        ("local_offset", "yes"),
        ("fullscreen_state", "yes"),
        ("sound_level", "yes"),
        ("sound_device", "yes"),
        ("sound_app", "yes"),
        ("show_alert", "yes"),
        ("alert_click", "yes"),
        ("minimize_app", "yes"),
        //.
        ("tray", "yes"),
        ("start_at_login", "yes"),
        //: yes at the start; the part sets `no` or `limited` when Windows has no Focus mode or a call fails.
        ("os_focus", "yes"),
        // Not built yet (see the table at the top of this file).
        ("close_app", "no"),
        //: proven in the sandbox on 2026-12-15 (`SCREEN_ACTIONS_PROVEN`).
        ("screen_lock", "yes"),
        ("screen_grey", "yes"),
    ];

    #[test]
    fn list_matches_the_windows_column() {
        let list = windows_capabilities();
        assert_eq!(list.entries().len(), SysItem::ALL.len());
        for (name, state) in SPEC_WINDOWS_COLUMN {
            let item = SysItem::from_name(name).unwrap_or_else(|| panic!("{name} is not an item"));
            let got = match list.get(item) {
                Capability::Yes => "yes",
                Capability::No => "no",
                Capability::Limited { .. } => "limited",
            };
            assert_eq!(got, *state, "{name}");
        }
        assert_eq!(SPEC_WINDOWS_COLUMN.len(), SysItem::ALL.len());
    }
}
