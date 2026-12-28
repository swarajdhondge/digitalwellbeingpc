//! Group 1: hello, status, capabilities, describe, stop. Also `events.subscribe`.

use crate::model::*;

req_struct! {
    /// The first call on every connection.
    pub struct HelloParams { door_version: u32, client: ClientKind, client_version: String ; }
}

params_struct! {
    pub struct HelloResult {
        /// The newest door version of the service.
        pub door_version: u32,
        pub service_version: String,
        pub run_mode: RunMode,
        pub caller: CallerInfo,
    }
}

wire_enum! {
    pub enum ServiceState {
        Starting => "starting",
        Importing => "importing",
        Running => "running",
        Stopping => "stopping",
        /// The data file exists and no key opens it (data-format 2.6). Only `hello`, `status.get`, `events.subscribe` and
        /// `service.stop` answer; every other call answers `data_not_ready`.
        KeyLost => "key_lost",
    }
}

params_struct! {
    pub struct StatusResult {
        pub state: ServiceState,
        pub service_version: String,
        pub door_version: u32,
        pub run_mode: RunMode,
        pub data_folder: String,
        pub started_at: Stamp,
        pub last_saved: Option<Stamp>,
        pub trackers: Vec<TrackerHealth>,
        pub helpers: Vec<HelperPresence>,
        /// Family mode as this connection sees it. `null` while the data is locked (`key_lost`).
        pub family: Option<crate::family::FamilyState>,
        /// What the screen time counter does now. `null` while nothing is counted (no helper in the session, or the data is
        /// locked).
        pub tracking: Option<TrackingNow>,
    }
}

params_struct! {
    pub struct CapabilitiesResult {
        pub items: Vec<CapabilityEntry>,
    }
}

wire_enum! {
    /// What kind of call it is. It decides which client kinds may use it.
    pub enum CallClass {
        Session => "session",
        Read => "read",
        Change => "change",
        Confirm => "confirm",
        Events => "events",
        Admin => "admin",
        Helper => "helper",
    }
}

params_struct! {
    pub struct CallInfo {
        pub name: String,
        pub class: CallClass,
        pub callers: Vec<CallerKind>,
        pub family_lock: bool,
        pub summary: String,
    }
}

params_struct! {
    pub struct DescribeResult {
        pub door_version: u32,
        pub calls: Vec<CallInfo>,
    }
}

params_struct! {
    pub struct StopResult {
        /// When the data was saved. The service exits after it sends this answer.
        pub saved_at: Stamp,
    }
}

wire_enum! {
    /// Event names. One topic for each event of section E.5.
    pub enum Topic {
        UsageChanged => "usage.changed",
        FrontAppChanged => "front_app.changed",
        SessionChanged => "session.changed",
        AlertRaised => "alert.raised",
        AlertCleared => "alert.cleared",
        RulesChanged => "rules.changed",
        SettingsChanged => "settings.changed",
        CapabilitiesChanged => "capabilities.changed",
        HelperMissing => "helper.missing",
        HelperBack => "helper.back",
        ConfirmRequested => "confirm.requested",
        ConfirmClosed => "confirm.closed",
        ImportProgress => "import.progress",
        ServiceStopping => "service.stopping",
        UpdateChanged => "update.changed",
        LinkChanged => "link.changed",
    }
}

req_struct! {
    pub struct SubscribeParams { topics: Vec<Topic> ; }
}

params_struct! {
    pub struct SubscribeResult {
        /// The topics now in force for this connection.
        pub topics: Vec<Topic>,
    }
}
