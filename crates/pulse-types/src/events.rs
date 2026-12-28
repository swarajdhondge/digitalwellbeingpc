//! Group 5: the events (JSON-RPC notifications to a subscriber).

use crate::model::*;
use crate::read::UsageTodayResult;

/// `usage.changed` carries the same data as `usage.today`.
pub type UsageChanged = UsageTodayResult;

params_struct! {
    pub struct FrontAppChanged {
        pub session_id: String,
        /// null when nothing trackable is in front (the desktop, the lock screen).
        pub app: Option<AppKey>,
        pub name: Option<String>,
        pub fullscreen: bool,
        pub at: Stamp,
    }
}

params_struct! {
    pub struct SessionChanged {
        pub session_id: String,
        pub state: SessionState,
        pub at: Stamp,
    }
}

params_struct! {
    pub struct AlertRaised {
        pub alert: Alert,
    }
}

params_struct! {
    pub struct AlertCleared {
        pub id: String,
        pub reason: AlertClearReason,
        pub at: Stamp,
    }
}

params_struct! {
    pub struct RulesChanged {
        pub rules: Rules,
        pub changed_by: CallerKind,
    }
}

params_struct! {
    pub struct SettingsChanged {
        pub settings: Settings,
        pub changed_by: CallerKind,
    }
}

params_struct! {
    pub struct CapabilitiesChanged {
        pub items: Vec<CapabilityEntry>,
    }
}

params_struct! {
    pub struct HelperMissing {
        pub session_id: String,
        pub since: Stamp,
    }
}

params_struct! {
    pub struct HelperBack {
        pub session_id: String,
        pub at: Stamp,
        pub missing_ms: u64,
    }
}

params_struct! {
    pub struct ConfirmRequested {
        pub request: ConfirmRequest,
    }
}

params_struct! {
    pub struct ConfirmClosed {
        pub confirm_id: String,
        pub outcome: ConfirmOutcome,
    }
}

params_struct! {
    /// A PC was linked to this one (`link.start` and `link.accept`): the screen reads `link.list` again. `members` counts the active PCs.
    pub struct LinkChanged {
        pub members: u32,
    }
}

wire_enum! {
    pub enum ImportPhase {
        Reading => "reading",
        Converting => "converting",
        Checking => "checking",
        Done => "done",
        Failed => "failed",
    }
}

params_struct! {
    pub struct ImportProgress {
        pub phase: ImportPhase,
        pub done_rows: u64,
        pub total_rows: u64,
    }
}

wire_enum! {
    pub enum ImportState {
        /// No import runs and none has run.
        None => "none",
        Running => "running",
        Done => "done",
        Failed => "failed",
    }
}

params_struct! {
    /// The answer of `import.state`.
    pub struct ImportStateResult {
        pub state: ImportState,
        /// The last progress, while `state` is `running`; otherwise null.
        pub progress: Option<ImportProgress>,
        /// One plain sentence about the last import (data-format 6.5), or null.
        pub message: Option<String>,
        /// The old folders that could not be read and were skipped (data-format 6.8). Left out when none was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub skipped: Option<Vec<String>>,
        /// A Pulse 2 data folder exists on this PC. The screen asks "also delete my Pulse 2 data?" only then. Left out when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pub pulse2_present: bool,
    }
}

wire_enum! {
    pub enum StopReason {
        UserRequest => "user_request",
        Update => "update",
        SystemShutdown => "system_shutdown",
        Error => "error",
    }
}

params_struct! {
    pub struct ServiceStopping {
        pub reason: StopReason,
        /// Milliseconds until the service exits.
        pub in_ms: u32,
    }
}
