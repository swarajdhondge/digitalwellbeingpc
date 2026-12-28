//! The capability list of the macOS system part: the macOS column of `spec/system-part.md` section 2, for the items
//! that cards an earlier step and an earlier step build. One list, no system call, so every test machine tests it.
//!
//! An item is `yes` only when the code of this crate does it (system part rule 7). The rest is `no` until its card:
//!
//! | Item | Built in |
//! |------|----------|
//! | `sound_level`, `sound_device`, `sound_app` |: `no` here; `start` sets level `limited`, device `yes`, app `no` (or all `no` with no output device) |
//! | `show_alert`, `alert_click`, `tray`, `start_at_login` | an earlier step (`limited` at run time without a bundle, a permission or a window session) |
//! | `minimize_app`, `close_app` | not in stage 3 (2.11: hide the app, `terminate`) |
//! | `screen_lock`, `screen_grey` | spec 2.12 (macOS: lock `limited`, grey `no`) |
//! | `os_focus` | spec 2.13: `no` until a card proves a way to read the Focus mode |

use pulse_sys::{Capability, CapabilityList, SysItem};

/// The items that cards an earlier step and an earlier step build.
pub const BUILT: &[SysItem] = &[
    SysItem::FrontAppEvent,
    SysItem::FrontAppQuery,
    SysItem::IdleNotices,
    SysItem::IdleSecondsQuery,
    SysItem::SessionEvents,
    SysItem::LocalOffset,
    SysItem::FullScreen,
    //. The helper makes the two alert items and `tray` `limited` when macOS does not let it (see `MacSystemPart::start`).
    SysItem::Alerts,
    SysItem::AlertClick,
    SysItem::Tray,
    SysItem::StartAtLogin,
];

/// The sound level on macOS: the volume is read, but there is no peak meter, so "something is playing" is only "the output
/// device is running" (spec 2.7).
pub fn sound_level_limited() -> Capability {
    Capability::Limited {
        reason: "macOS gives the volume and whether the output device is running, but no peak meter, so the hearing estimate is rough.".to_string(),
        missing: "a peak level of the output".to_string(),
    }
}

/// The list at the start, before the system part has looked at the system.
pub fn macos_capabilities() -> CapabilityList {
    let entries = SysItem::ALL
        .iter()
        .map(|item| (*item, if BUILT.contains(item) { Capability::Yes } else { Capability::No }))
        .collect();
    CapabilityList::from_entries(entries).expect("the list has every item once")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The macOS column of `spec/system-part.md`, item by item, for what cards an earlier step and an earlier step build. It is typed here a second time
    /// on purpose: the test fails when the list and the document drift apart.
    const SPEC_MACOS_COLUMN: &[(&str, &str)] = &[
        ("front_app_events", "yes"),
        ("front_app_name", "yes"),
        ("idle_notice", "yes"),
        ("idle_counter", "yes"),
        ("session_events", "yes"),
        ("local_offset", "yes"),
        ("fullscreen_state", "yes"),
        // Not built yet (see the table at the top of this file).
        ("sound_level", "no"),
        ("sound_device", "no"),
        ("sound_app", "no"),
        ("show_alert", "yes"),
        ("alert_click", "yes"),
        ("tray", "yes"),
        ("start_at_login", "yes"),
        ("minimize_app", "no"),
        ("close_app", "no"),
        ("screen_lock", "no"),
        ("screen_grey", "no"),
        ("os_focus", "no"),
    ];

    #[test]
    fn list_matches_the_macos_column() {
        let list = macos_capabilities();
        assert_eq!(list.entries().len(), SysItem::ALL.len());
        for (name, state) in SPEC_MACOS_COLUMN {
            let item = SysItem::from_name(name).unwrap_or_else(|| panic!("{name} is not an item"));
            let got = match list.get(item) {
                Capability::Yes => "yes",
                Capability::No => "no",
                Capability::Limited { .. } => "limited",
            };
            assert_eq!(got, *state, "{name}");
        }
        assert_eq!(SPEC_MACOS_COLUMN.len(), SysItem::ALL.len());
    }
}
