//! Own dashboards (stage 6): `dashboards.list`, `.add`, `.propose`, `.activate`, `.remove`.
//! A dashboard is one HTML file that runs in the locked box. `spec/door.md` section E.7 holds the rules.

use crate::model::*;

/// The largest dashboard file, in bytes. One door line is 1 MiB at most (door A), and a file in a line is escaped.
pub const MAX_DASHBOARD_BYTES: usize = 400_000;
/// The most dashboards that one user keeps.
pub const MAX_DASHBOARDS: usize = 20;
/// The longest name of a dashboard, in characters.
pub const MAX_DASHBOARD_NAME_CHARS: usize = 60;

wire_enum! {
    /// How a dashboard came to Pulse.
    pub enum DashboardSource {
        /// A person dropped the file in with the file picker.
        File => "file",
        /// An AI tool handed the file over with `dashboards.propose`, and a person confirmed it.
        Ai => "ai",
        /// A person pasted a link and said yes to the source and the size. The shell downloaded the file once.
        Link => "link",
        /// Another PC of the same person sent it. It waits for a yes on this PC before it can run.
        Sync => "sync",
    }
}

req_struct! {
    /// One dashboard that is kept. `id` is 16 hex digits made by the service; `bytes` is the size of the file. `from` is where
    /// it came from: the host of the address for `link`, the label of the PC for `sync`. `waiting` is true for a dashboard of
    /// another PC that this PC has not allowed yet: it cannot be shown until `dashboards.approve`. `from` and `waiting` are
    /// written only when they have a value.
    pub struct DashboardInfo { id: String, name: String, added: Stamp, bytes: u64, source: DashboardSource ; from: String, waiting: bool }
}

params_struct! {
    /// The answer of `dashboards.list` and `dashboards.activate`.
    pub struct DashboardsResult {
        pub dashboards: Vec<DashboardInfo>,
        /// The dashboard that takes the place of the main screen, or null when our main screen shows.
        pub active_id: Option<String>,
    }
}

req_struct! {
    /// `dashboards.add`: the shell passes the path that the file picker returned, and the text of the file that it read as the
    /// person (`html`). With `html` the service never opens the path; in system mode it refuses a call without `html`.
    pub struct DashboardsAddParams { path: String ; name: String, html: String }
}

req_struct! {
    /// `dashboards.add_link`: the file that the shell downloaded once from an address, after the person saw the source and the
    /// size and said yes. The service never downloads. `from` is the host that the person saw.
    pub struct DashboardsAddLinkParams { name: String, html: String, from: String ; }
}

req_struct! {
    /// `dashboards.approve`: a person allows a dashboard that another PC sent.
    pub struct DashboardsApproveParams { id: String ; }
}

req_struct! {
    /// `dashboards.propose`: the whole file, as an AI tool hands it over.
    pub struct DashboardsProposeParams { name: String, html: String ; }
}

params_struct! {
    /// `dashboards.activate`: `id` null brings our main screen back.
    pub struct DashboardsActivateParams {
        pub id: Option<String>,
    }
}

req_struct! {
    pub struct DashboardsRemoveParams { id: String ; }
}

params_struct! {
    pub struct DashboardsRemoveResult {
        /// False when no dashboard had this id.
        pub removed: bool,
    }
}

req_struct! {
    pub struct DashboardsGetParams { id: String ; }
}

params_struct! {
    /// The answer of `dashboards.get`: the whole file.
    pub struct DashboardsGetResult {
        pub id: String,
        pub name: String,
        pub html: String,
    }
}
