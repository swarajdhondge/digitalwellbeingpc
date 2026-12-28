//! The capability list of the Linux system part for the items that GNOME and KDE share: the GNOME and KDE columns of
//! `spec/system-part.md` section 2, in the state of. One list, no system call.
//!
//! An item is `yes` only when the code of this crate does it (system part rule 7).
//!
//! | Item | State | Why |
//! |------|-------|-----|
//! | `session_events`, `local_offset`, `show_alert`, `alert_click`, `start_at_login` | `yes` | built here |
//! | `front_app_events`, `front_app_name`, `fullscreen_state`, `minimize_app` | `no` | the GNOME add-on  and the KWin script  build them |
//! | `idle_notice` | `no` | GNOME: an earlier step (Mutter idle watches). KDE: an earlier step (Wayland idle protocol, `kde_capabilities`) |
//! | `idle_counter` | `no` | GNOME: an earlier step. KDE: `no` for good (A2) |
//! | `tray` | `no` | KDE: an earlier step (StatusNotifierItem, `kde_capabilities`). GNOME: `limited` in an earlier step; `yes` when a StatusNotifier host is there (Ubuntu's AppIndicator add-on) |
//! | `sound_level`, `sound_device`, `sound_app` | `no` |: `no` here; `start` sets level `limited` (no peak meter), device `yes`, app `yes`, or all `no` with no sound server or output |
//! | `close_app`, `screen_lock`, `screen_grey` | `no` | stages 4 and 5 |
//!
//! X11 (yes, no new library): the front app and idle by the X11 way need an X11 library that the
//! plan does not list. So on an X11 session the front app items (`front_app_events`, `front_app_name`) are `limited` with
//! one plain reason (screen time counts, app time does not guess), and `idle_notice` and `idle_counter` stay `no`; the other
//! items stay as above. The items that this crate builds work the same on X11 (logind, the session bus).

use crate::desktop::{Desktop, SessionType};
use pulse_sys::{Capability, CapabilityList, SysItem};

/// The items that this crate does not build in.
pub const NOT_BUILT: &[SysItem] = &[
    SysItem::FrontAppEvent,
    SysItem::FrontAppQuery,
    SysItem::IdleNotices,
    SysItem::IdleSecondsQuery,
    SysItem::FullScreen,
    SysItem::SoundLevel,
    SysItem::SoundDeviceKind,
    SysItem::SoundPerApp,
    SysItem::Tray,
    SysItem::MinimizeApp,
    SysItem::CloseApp,
    SysItem::LockScreen,
    SysItem::GreyScreen,
    SysItem::OsFocus,
];

/// The sound level on Linux: the volume is read, but there is no peak meter (that needs a monitor stream), so "something is
/// playing" is only "a stream plays and is not muted" (spec 2.7).
pub fn sound_level_limited() -> Capability {
    Capability::Limited {
        reason: "Your sound system gives the volume and which apps play, but no peak meter, so the hearing estimate is rough.".to_string(),
        missing: "a peak level of the output".to_string(),
    }
}

/// The list that the Linux system part sends at start, when everything it builds works. `start` lowers an item when
/// the bus or the service that it needs is not there. The desktop and the session type do not change the list in
/// this card (see the table above); the arguments are here because the desktop cards will.
pub fn linux_capabilities(_desktop: Desktop, session: SessionType) -> CapabilityList {
    let entries = SysItem::ALL
        .iter()
        .map(|item| (*item, if NOT_BUILT.contains(item) { Capability::No } else { Capability::Yes }))
        .collect();
    let mut list = CapabilityList::from_entries(entries).expect("the list has every item once");
    if session == SessionType::X11 {
        for item in X11_LIMITED_ITEMS {
            list.set(*item, Capability::Limited { reason: X11_REASON.to_string(), missing: "X11 support".to_string() });
        }
    }
    list
}

/// The items that are `limited` on an X11 session.
pub const X11_LIMITED_ITEMS: &[SysItem] = &[SysItem::FrontAppEvent, SysItem::FrontAppQuery];

/// What the person is told on an X11 session (door `reason`). It names no fix: this version has none for X11.
pub const X11_REASON: &str = "Pulse cannot see which app is in front on X11 in this version. Screen time still counts. \
Use a Wayland session to count the time of each app.";

/// What the GNOME add-on gives: the front app, the full-screen state, the front app now and minimize.
pub const ADDON_ITEMS: &[SysItem] = &[SysItem::FrontAppEvent, SysItem::FrontAppQuery, SysItem::FullScreen, SysItem::MinimizeApp];

/// The one step that fixes a missing add-on, in plain words (door `reason`).
pub const ADDON_OFF_REASON: &str = "Pulse cannot see which app is in front until you switch on the Pulse add-on. Open the Extensions app, \
switch on Pulse, then sign out and sign in again.";

/// Apply the add-on state to the list of a GNOME Wayland session: `yes` while the add-on answers, `limited` (with the
/// one step that fixes it) while it is off or missing. Screen time still counts; app time does not guess.
pub fn apply_addon(list: &mut CapabilityList, on: bool) {
    for item in ADDON_ITEMS {
        let state = if on {
            Capability::Yes
        } else {
            Capability::Limited { reason: ADDON_OFF_REASON.to_string(), missing: "the Pulse add-on".to_string() }
        };
        list.set(*item, state);
    }
}

/// The tray on GNOME with no tray host (no StatusNotifier or AppIndicator add-on): `limited`, the launcher entry and the alerts carry the
/// rest (spec 2.9). With a host (Ubuntu ships the AppIndicator add-on on) the tray is `yes`.
pub fn gnome_tray() -> Capability {
    Capability::Limited {
        reason: "Plain GNOME has no tray area. Pulse shows in the launcher, and its alerts tell you the rest.".to_string(),
        missing: "a tray area".to_string(),
    }
}

/// The list of a GNOME Wayland session at start: the shared list of [`linux_capabilities`], plus the add-on items,
/// the idle items (`idle` is true when Mutter's idle monitor answers) and the tray (`tray` is true when a tray host is there and the item is made).
pub fn gnome_capabilities(base: &CapabilityList, addon_on: bool, idle: bool, tray: bool) -> CapabilityList {
    let mut list = base.clone();
    apply_addon(&mut list, addon_on);
    let idle_state = if idle { Capability::Yes } else { Capability::No };
    list.set(SysItem::IdleNotices, idle_state.clone());
    list.set(SysItem::IdleSecondsQuery, idle_state);
    list.set(SysItem::Tray, if tray { Capability::Yes } else { gnome_tray() });
    list
}

/// The one step that fixes a KWin script that is not loaded, in plain words (door `reason`). The helper loads the script
/// itself, so the person has nothing to switch on: this text is for the case that KWin refused it.
pub const KDE_SCRIPT_OFF_REASON: &str = "Pulse could not load its small KWin script, so it cannot see which app is in front. \
Sign out and sign in again. If that does not help, update Plasma.";

/// Apply the state of the KWin script to the list of a KDE Wayland session: `yes` while it is loaded, `limited` (with the
/// one step that fixes it) while it is not. Screen time still counts; app time does not guess.
pub fn apply_kde_script(list: &mut CapabilityList, on: bool) {
    for item in ADDON_ITEMS {
        let state = if on {
            Capability::Yes
        } else {
            Capability::Limited { reason: KDE_SCRIPT_OFF_REASON.to_string(), missing: "the Pulse KWin script".to_string() }
        };
        list.set(*item, state);
    }
}

/// The list of a KDE Wayland session at start: the shared list of [`linux_capabilities`], plus the script items, the idle
/// notices (`idle` is true when the compositor offers the Wayland idle protocol) and the tray (`tray` is true when the
/// tray item is made). There is no idle counter on KDE for good (A2): `idle_counter` stays `no`.
pub fn kde_capabilities(base: &CapabilityList, script_on: bool, idle: bool, tray: bool) -> CapabilityList {
    let mut list = base.clone();
    apply_kde_script(&mut list, script_on);
    list.set(SysItem::IdleNotices, if idle { Capability::Yes } else { Capability::No });
    list.set(SysItem::IdleSecondsQuery, Capability::No);
    list.set(SysItem::Tray, if tray { Capability::Yes } else { Capability::No });
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The GNOME and KDE columns of `spec/system-part.md`, in the state of, typed a second time on
    /// purpose: the test fails when the list and the document drift apart.
    const SPEC_SHARED_COLUMN: &[(&str, &str)] = &[
        ("front_app_events", "no"),
        ("front_app_name", "no"),
        ("idle_notice", "no"),
        ("idle_counter", "no"),
        ("session_events", "yes"),
        ("local_offset", "yes"),
        ("fullscreen_state", "no"),
        ("sound_level", "no"),
        ("sound_device", "no"),
        ("sound_app", "no"),
        ("show_alert", "yes"),
        ("alert_click", "yes"),
        ("tray", "no"),
        ("start_at_login", "yes"),
        ("minimize_app", "no"),
        ("close_app", "no"),
        ("screen_lock", "no"),
        ("screen_grey", "no"),
        ("os_focus", "no"),
    ];

    #[test]
    fn list_matches_the_shared_column_on_every_desktop() {
        for desktop in [Desktop::Gnome, Desktop::Kde, Desktop::Other] {
            for session in [SessionType::Wayland, SessionType::Unknown] {
                let list = linux_capabilities(desktop, session);
                assert_eq!(list.entries().len(), SysItem::ALL.len());
                for (name, state) in SPEC_SHARED_COLUMN {
                    let item = SysItem::from_name(name).unwrap_or_else(|| panic!("{name} is not an item"));
                    let got = match list.get(item) {
                        Capability::Yes => "yes",
                        Capability::No => "no",
                        Capability::Limited { .. } => "limited",
                    };
                    assert_eq!(got, *state, "{name}");
                }
            }
        }
        assert_eq!(SPEC_SHARED_COLUMN.len(), SysItem::ALL.len());
    }

    ///: on X11 the front app is `limited` with a reason, idle is `no`, the rest is as on the other sessions.
    #[test]
    fn x11_session_has_a_limited_front_app_and_no_idle() {
        for desktop in [Desktop::Gnome, Desktop::Kde, Desktop::Other] {
            let list = linux_capabilities(desktop, SessionType::X11);
            let wayland = linux_capabilities(desktop, SessionType::Wayland);
            for item in X11_LIMITED_ITEMS {
                match list.get(*item) {
                    Capability::Limited { reason, missing } => assert!(!reason.is_empty() && !missing.is_empty(), "{item:?}"),
                    other => panic!("{item:?} is {other:?}"),
                }
            }
            assert!(list.get(SysItem::IdleNotices).is_no());
            assert!(list.get(SysItem::IdleSecondsQuery).is_no());
            for item in SysItem::ALL {
                if !X11_LIMITED_ITEMS.contains(item) {
                    assert_eq!(list.get(*item), wayland.get(*item), "{item:?}");
                }
            }
        }
    }

    #[test]
    fn gnome_list_with_the_add_on_off_is_limited_with_the_fix() {
        let base = linux_capabilities(Desktop::Gnome, SessionType::Wayland);
        let list = gnome_capabilities(&base, false, true, false);
        for item in ADDON_ITEMS {
            match list.get(*item) {
                Capability::Limited { reason, missing } => {
                    assert!(reason.contains("switch on Pulse"), "{item:?}");
                    assert!(!missing.is_empty());
                }
                other => panic!("{item:?} is {other:?}"),
            }
        }
        // idle does not need the add-on; screen time items stay as they are
        assert!(list.get(SysItem::IdleNotices).is_yes());
        assert!(list.get(SysItem::IdleSecondsQuery).is_yes());
        assert!(list.get(SysItem::SessionEvents).is_yes());
        assert!(matches!(list.get(SysItem::Tray), Capability::Limited { .. }));
    }

    #[test]
    fn gnome_list_with_the_add_on_on_is_yes_and_goes_back() {
        let base = linux_capabilities(Desktop::Gnome, SessionType::Wayland);
        let mut list = gnome_capabilities(&base, true, true, false);
        for item in ADDON_ITEMS {
            assert!(list.get(*item).is_yes(), "{item:?}");
        }
        apply_addon(&mut list, false);
        assert!(matches!(list.get(SysItem::FrontAppEvent), Capability::Limited { .. }));
        assert!(gnome_capabilities(&base, true, false, false).get(SysItem::IdleNotices).is_no());
        // a tray host (Ubuntu's AppIndicator add-on, KDE) makes the tray `yes`
        assert!(gnome_capabilities(&base, true, true, true).get(SysItem::Tray).is_yes());
    }

    #[test]
    fn kde_list_has_idle_notices_and_no_counter_and_goes_limited_without_the_script() {
        let base = linux_capabilities(Desktop::Kde, SessionType::Wayland);
        let list = kde_capabilities(&base, true, true, true);
        for item in ADDON_ITEMS {
            assert!(list.get(*item).is_yes(), "{item:?}");
        }
        assert!(list.get(SysItem::IdleNotices).is_yes());
        assert!(list.get(SysItem::IdleSecondsQuery).is_no(), "A2: no idle counter on KDE");
        assert!(list.get(SysItem::Tray).is_yes());
        let off = kde_capabilities(&base, false, false, false);
        assert!(matches!(off.get(SysItem::FrontAppEvent), Capability::Limited { .. }));
        assert!(off.get(SysItem::IdleNotices).is_no());
        assert!(off.get(SysItem::Tray).is_no());
        assert!(off.get(SysItem::SessionEvents).is_yes());
    }
}
