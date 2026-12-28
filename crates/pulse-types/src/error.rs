//! The error codes of the door.

use serde::{Deserialize, Serialize};

use crate::model::{CapabilityItem, Stamp};

wire_enum! {
    /// Every error has a stable name. The name never changes inside a door version.
    pub enum ErrorCode {
        ParseError => "parse_error",
        InvalidRequest => "invalid_request",
        UnknownMethod => "unknown_method",
        BadParams => "bad_params",
        Internal => "internal",
        NotAllowed => "not_allowed",
        NeedsConfirm => "needs_confirm",
        DoorVersionNotSupported => "door_version_not_supported",
        NotAvailable => "not_available",
        Busy => "busy",
        DataNotReady => "data_not_ready",
        PinRequired => "pin_required",
        HelloRequired => "hello_required",
        UnknownConfirm => "unknown_confirm",
        CodeWrong => "code_wrong",
        CodeExpired => "code_expired",
        NoWay => "no_way",
        LinkLimit => "link_limit",
    }
}

impl ErrorCode {
    /// The number that goes in the JSON-RPC `code` field.
    pub fn number(self) -> i32 {
        match self {
            ErrorCode::ParseError => -32700,
            ErrorCode::InvalidRequest => -32600,
            ErrorCode::UnknownMethod => -32601,
            ErrorCode::BadParams => -32602,
            ErrorCode::Internal => -32603,
            ErrorCode::NotAllowed => -32001,
            ErrorCode::NeedsConfirm => -32002,
            ErrorCode::DoorVersionNotSupported => -32003,
            ErrorCode::NotAvailable => -32004,
            ErrorCode::Busy => -32005,
            ErrorCode::DataNotReady => -32006,
            ErrorCode::PinRequired => -32007,
            ErrorCode::HelloRequired => -32008,
            ErrorCode::UnknownConfirm => -32009,
            ErrorCode::CodeWrong => -32010,
            ErrorCode::CodeExpired => -32011,
            ErrorCode::NoWay => -32012,
            ErrorCode::LinkLimit => -32013,
            // A code of a newer release. The number that came on the wire stays in `ErrorObject.code`.
            ErrorCode::Unknown => 0,
        }
    }

    /// The plain message that goes with the code. The service may add detail after it.
    pub fn plain_message(self) -> &'static str {
        match self {
            ErrorCode::ParseError => "The message is not valid JSON.",
            ErrorCode::InvalidRequest => "The message is not a valid JSON-RPC 2.0 request.",
            ErrorCode::UnknownMethod => "This call does not exist.",
            ErrorCode::BadParams => "The parameters are wrong.",
            ErrorCode::Internal => "Pulse had an internal error. Nothing was changed.",
            ErrorCode::NotAllowed => "This caller may not use this call.",
            ErrorCode::NeedsConfirm => "A person must confirm this change first.",
            ErrorCode::DoorVersionNotSupported => "This door version is not supported.",
            ErrorCode::NotAvailable => "This is not available on this PC.",
            ErrorCode::Busy => "The service is busy. Try again.",
            ErrorCode::DataNotReady => "The data is not ready yet. An import is running.",
            ErrorCode::PinRequired => "The parent's PIN is needed for this change.",
            ErrorCode::HelloRequired => "Call hello first on this connection.",
            ErrorCode::UnknownConfirm => "This confirm request does not exist or has closed.",
            ErrorCode::CodeWrong => "The code did not match. It is dead now.",
            ErrorCode::CodeExpired => "The code is too old, or no PC shows it.",
            ErrorCode::NoWay => "No way to reach the other PC is on.",
            ErrorCode::LinkLimit => "One group holds 10 PCs at most.",
            ErrorCode::Unknown => "The service gave an error that this program does not know.",
        }
    }
}

/// Extra facts for some errors. Every field is optional and skipped when empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "strict", serde(deny_unknown_fields))]
pub struct ErrorData {
    /// `not_available`: the capability that this PC lacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<CapabilityItem>,
    /// `needs_confirm`: the id the person answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_id: Option<String>,
    /// `needs_confirm`: the plain summary of the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// `needs_confirm`: when the request expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Stamp>,
    /// `door_version_not_supported`: the versions the service answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_door_versions: Option<Vec<u32>>,
    /// `busy`: when to try again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u32>,
    /// `bad_params` and `not_allowed`: a short machine word, for example `field_missing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The `error` object of a failed call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "strict", serde(deny_unknown_fields))]
pub struct ErrorObject {
    pub code: i32,
    pub name: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<ErrorData>,
}

impl ErrorObject {
    pub fn new(name: ErrorCode, message: impl Into<String>, data: Option<ErrorData>) -> Self {
        ErrorObject { code: name.number(), name, message: message.into(), data }
    }

    /// True when the number matches the name. A name that this build does not know has no number to compare.
    pub fn is_consistent(&self) -> bool {
        self.name == ErrorCode::Unknown || self.code == self.name.number()
    }
}
