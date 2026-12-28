//! The capability list (spec/system-part.md section 1 rule 4 and section 2).

use pulse_types::model::{CapabilityEntry, CapabilityItem, CapabilityState};

/// One item of section 2 of the system part contract. The order is the order of the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SysItem {
    /// 2.1 front app changed (event)
    FrontAppEvent,
    /// 2.2 front app now (query)
    FrontAppQuery,
    /// 2.3 idle notices at thresholds, and the return notice
    IdleNotices,
    /// 2.3 optional extra: seconds since the last input (query)
    IdleSecondsQuery,
    /// 2.4 session events
    SessionEvents,
    /// 2.5 local offset for a UTC moment (query)
    LocalOffset,
    /// 2.6 full-screen state of the front window
    FullScreen,
    /// 2.7 sound output level
    SoundLevel,
    /// 2.7 sound output device kind
    SoundDeviceKind,
    /// 2.7 which apps play sound
    SoundPerApp,
    /// 2.8 show and clear alerts
    Alerts,
    /// 2.8 click on an alert
    AlertClick,
    /// 2.9 tray or menu bar icon
    Tray,
    /// 2.10 start at login
    StartAtLogin,
    /// 2.11 minimize an app
    MinimizeApp,
    /// 2.11 close an app
    CloseApp,
    /// 2.12 lock the screen
    LockScreen,
    /// 2.12 grey screen
    GreyScreen,
    /// 2.13 the system's focus mode switched on
    OsFocus,
}

impl SysItem {
    /// Every item, in the order of the document.
    pub const ALL: &'static [SysItem] = &[
        SysItem::FrontAppEvent,
        SysItem::FrontAppQuery,
        SysItem::IdleNotices,
        SysItem::IdleSecondsQuery,
        SysItem::SessionEvents,
        SysItem::LocalOffset,
        SysItem::FullScreen,
        SysItem::SoundLevel,
        SysItem::SoundDeviceKind,
        SysItem::SoundPerApp,
        SysItem::Alerts,
        SysItem::AlertClick,
        SysItem::Tray,
        SysItem::StartAtLogin,
        SysItem::MinimizeApp,
        SysItem::CloseApp,
        SysItem::LockScreen,
        SysItem::GreyScreen,
        SysItem::OsFocus,
    ];

    /// The name used in scripts and in error events.
    pub fn name(self) -> &'static str {
        match self {
            SysItem::FrontAppEvent => "front_app_events",
            SysItem::FrontAppQuery => "front_app_name",
            SysItem::IdleNotices => "idle_notice",
            SysItem::IdleSecondsQuery => "idle_counter",
            SysItem::SessionEvents => "session_events",
            SysItem::LocalOffset => "local_offset",
            SysItem::FullScreen => "fullscreen_state",
            SysItem::SoundLevel => "sound_level",
            SysItem::SoundDeviceKind => "sound_device",
            SysItem::SoundPerApp => "sound_app",
            SysItem::Alerts => "show_alert",
            SysItem::AlertClick => "alert_click",
            SysItem::Tray => "tray",
            SysItem::StartAtLogin => "start_at_login",
            SysItem::MinimizeApp => "minimize_app",
            SysItem::CloseApp => "close_app",
            SysItem::LockScreen => "screen_lock",
            SysItem::GreyScreen => "screen_grey",
            SysItem::OsFocus => "os_focus",
        }
    }

    pub fn from_name(text: &str) -> Option<SysItem> {
        SysItem::ALL.iter().copied().find(|i| i.name() == text)
    }

    /// The matching item of the door (`spec/door.md` E.1). The two lists are the same list: 19 items, one for
    /// one, with the same names (`name` equals the wire name of the door item).
    pub fn door_item(self) -> CapabilityItem {
        match self {
            SysItem::FrontAppEvent => CapabilityItem::FrontAppEvents,
            SysItem::FrontAppQuery => CapabilityItem::FrontAppName,
            SysItem::IdleNotices => CapabilityItem::IdleNotice,
            SysItem::IdleSecondsQuery => CapabilityItem::IdleCounter,
            SysItem::SessionEvents => CapabilityItem::SessionEvents,
            SysItem::LocalOffset => CapabilityItem::LocalOffset,
            SysItem::FullScreen => CapabilityItem::FullscreenState,
            SysItem::SoundLevel => CapabilityItem::SoundLevel,
            SysItem::SoundDeviceKind => CapabilityItem::SoundDevice,
            SysItem::SoundPerApp => CapabilityItem::SoundApp,
            SysItem::Alerts => CapabilityItem::ShowAlert,
            SysItem::AlertClick => CapabilityItem::AlertClick,
            SysItem::Tray => CapabilityItem::Tray,
            SysItem::StartAtLogin => CapabilityItem::StartAtLogin,
            SysItem::MinimizeApp => CapabilityItem::MinimizeApp,
            SysItem::CloseApp => CapabilityItem::CloseApp,
            SysItem::LockScreen => CapabilityItem::ScreenLock,
            SysItem::GreyScreen => CapabilityItem::ScreenGrey,
            SysItem::OsFocus => CapabilityItem::OsFocus,
        }
    }
}

/// The answer for one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capability {
    Yes,
    /// It works in part. `reason` is a sentence a person can read. `missing` names what is missing
    /// (for example "the Pulse add-on").
    Limited { reason: String, missing: String },
    No,
}

impl Capability {
    pub fn is_yes(&self) -> bool {
        matches!(self, Capability::Yes)
    }
    pub fn is_no(&self) -> bool {
        matches!(self, Capability::No)
    }
}

/// One entry for every item of [`SysItem`], each exactly once. The list cannot be built with a gap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityList {
    entries: Vec<(SysItem, Capability)>,
}

impl CapabilityList {
    /// Build a list. Fails with the names of the items that are missing or given twice.
    pub fn from_entries(entries: Vec<(SysItem, Capability)>) -> Result<Self, String> {
        let mut problems = Vec::new();
        for item in SysItem::ALL {
            match entries.iter().filter(|(i, _)| i == item).count() {
                1 => {}
                0 => problems.push(format!("{} is missing", item.name())),
                _ => problems.push(format!("{} is given twice", item.name())),
            }
        }
        if problems.is_empty() {
            let mut entries = entries;
            entries.sort_by_key(|(i, _)| *i);
            Ok(CapabilityList { entries })
        } else {
            Err(problems.join(", "))
        }
    }

    /// Every item `Yes`.
    pub fn all_yes() -> Self {
        CapabilityList { entries: SysItem::ALL.iter().map(|i| (*i, Capability::Yes)).collect() }
    }

    pub fn get(&self, item: SysItem) -> &Capability {
        // The constructor guarantees one entry per item.
        &self.entries.iter().find(|(i, _)| *i == item).expect("a list holds every item").1
    }

    pub fn set(&mut self, item: SysItem, value: Capability) {
        let slot = self.entries.iter_mut().find(|(i, _)| *i == item).expect("a list holds every item");
        slot.1 = value;
    }

    pub fn entries(&self) -> &[(SysItem, Capability)] {
        &self.entries
    }

    /// The list as the door shows it (`sys.capabilities`): one entry for every item. `limited` carries its reason and
    /// the name of what is missing. `yes` and `no` carry neither (the service may add a reason for `no`).
    pub fn to_door(&self) -> Vec<CapabilityEntry> {
        self.entries
            .iter()
            .map(|(item, cap)| {
                let (state, reason, missing) = match cap {
                    Capability::Yes => (CapabilityState::Yes, None, None),
                    Capability::Limited { reason, missing } => {
                        (CapabilityState::Limited, Some(reason.clone()), Some(missing.clone()))
                    }
                    Capability::No => (CapabilityState::No, None, None),
                };
                CapabilityEntry { item: item.door_item(), state, reason, missing }
            })
            .collect()
    }
}
