//! Group 6: the updater: `update.status`, `update.check`, `update.install` and the event `update.changed`.
//! All four carry the same state, so a face never polls: it reads `update.status` once and then follows `update.changed`.

use crate::model::*;

wire_enum! {
    /// Where the updater is.
    pub enum UpdateState {
        /// This build cannot update itself. `reason` says why: `dev_build` (not an installed package), `store` (the Microsoft Store version: the Store updates it), `system_updater` (Linux: the system brings new versions), `no_source` (the
        /// release has no feed address yet) or `init_failed`.
        Unavailable => "unavailable",
        /// Nothing found, nothing running.
        Idle => "idle",
        /// A look in the feed runs.
        Checking => "checking",
        /// A newer version exists and is not downloaded yet (the mode "only when I check", or before the download starts).
        Available => "available",
        /// The package is being copied and checked.
        Downloading => "downloading",
        /// The package waits in the packages folder; `update.install` installs it.
        Ready => "ready",
        /// The service hands over to the updater and stops (`service.stopping` with the reason `update` follows).
        Installing => "installing",
        /// The last check or download failed. `message` says why in one plain sentence.
        Failed => "failed",
    }
}

params_struct! {
    /// The answer of `update.status`, `update.check` and `update.install`, and the payload of `update.changed`.
    pub struct UpdateStatusResult {
        pub state: UpdateState,
        /// The version that runs now (the installed package).
        pub current_version: String,
        /// The newer version that was found, while `state` is `available`, `downloading`, `ready` or `installing`; otherwise null.
        pub available_version: Option<String>,
        /// When the last check ended (good or bad), or null when none ran since the service started.
        pub last_checked: Option<Stamp>,
        /// A machine word for `unavailable` (`dev_build`, `store`, `no_source`, `system_updater`, `init_failed`); otherwise null.
        pub reason: Option<String>,
        /// One plain sentence for `failed`; otherwise null. It holds no path and no address.
        pub message: Option<String>,
    }
}
