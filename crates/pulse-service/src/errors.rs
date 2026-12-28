//! The errors of the door as the service makes them (door section D).

use pulse_types::envelope::{ErrorResponse, Id, JsonRpc};
use pulse_types::error::{ErrorCode, ErrorData, ErrorObject};
use pulse_types::model::{CapabilityItem, Stamp};

/// A failed call. `detail` is added after the plain message of the code (door D: "the service may add detail").
/// It never holds usage data: a field name or a short word only.
#[derive(Debug, Clone, PartialEq)]
pub struct DoorError {
    pub code: ErrorCode,
    pub detail: Option<String>,
    pub data: Option<ErrorData>,
}

impl DoorError {
    pub fn new(code: ErrorCode) -> DoorError {
        DoorError { code, detail: None, data: None }
    }

    fn with_reason(code: ErrorCode, reason: &str) -> DoorError {
        DoorError { code, detail: None, data: Some(ErrorData { reason: Some(reason.to_string()), ..ErrorData::default() }) }
    }

    pub fn bad_params(reason: &str) -> DoorError {
        DoorError::with_reason(ErrorCode::BadParams, reason)
    }

    pub fn bad_field(reason: &str, field: &str) -> DoorError {
        let mut e = DoorError::bad_params(reason);
        e.detail = Some(format!("The field `{field}` is wrong."));
        e
    }

    pub fn not_allowed(reason: &str) -> DoorError {
        DoorError::with_reason(ErrorCode::NotAllowed, reason)
    }

    pub fn not_available(item: CapabilityItem) -> DoorError {
        DoorError { code: ErrorCode::NotAvailable, detail: None, data: Some(ErrorData { capability: Some(item), ..ErrorData::default() }) }
    }

    pub fn needs_confirm(confirm_id: String, summary: String, expires_at: Stamp) -> DoorError {
        DoorError {
            code: ErrorCode::NeedsConfirm,
            detail: None,
            data: Some(ErrorData { confirm_id: Some(confirm_id), summary: Some(summary), expires_at: Some(expires_at), ..ErrorData::default() }),
        }
    }

    pub fn busy(retry_after_ms: u32) -> DoorError {
        DoorError { code: ErrorCode::Busy, detail: None, data: Some(ErrorData { retry_after_ms: Some(retry_after_ms), ..ErrorData::default() }) }
    }

    /// A fault of the service. `Nothing was changed` is part of the plain message.
    pub fn internal() -> DoorError {
        DoorError::new(ErrorCode::Internal)
    }

    /// The JSON-RPC error object.
    pub fn object(&self) -> ErrorObject {
        let mut message = self.code.plain_message().to_string();
        if let Some(d) = &self.detail {
            message.push(' ');
            message.push_str(d);
        }
        ErrorObject::new(self.code, message, self.data.clone())
    }

    /// The error response line for a request id (null when the request could not be read).
    pub fn response(&self, id: Option<Id>) -> ErrorResponse {
        ErrorResponse { jsonrpc: JsonRpc, id, error: self.object() }
    }
}

impl std::fmt::Display for DoorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.code.wire_name())
    }
}

impl std::error::Error for DoorError {}

pub type CallResult = Result<serde_json::Value, DoorError>;
