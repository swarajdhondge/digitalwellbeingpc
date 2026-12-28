//! The JSON-RPC 2.0 envelope. One JSON object per line.

use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

use crate::error::ErrorObject;

/// The text `"2.0"`. It is checked when a message is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct JsonRpc;

impl Serialize for JsonRpc {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str("2.0")
    }
}

impl<'de> Deserialize<'de> for JsonRpc {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        if text == "2.0" {
            Ok(JsonRpc)
        } else {
            Err(de::Error::custom("jsonrpc must be \"2.0\""))
        }
    }
}

/// A request id: a number or a text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Id {
    Num(i64),
    Str(String),
}

/// A call from a client (or from the helper).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "strict", serde(deny_unknown_fields))]
pub struct Request<P> {
    pub jsonrpc: JsonRpc,
    pub id: Id,
    pub method: String,
    pub params: P,
}

/// The answer to a call that worked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "strict", serde(deny_unknown_fields))]
pub struct Response<R> {
    pub jsonrpc: JsonRpc,
    pub id: Id,
    pub result: R,
}

/// The answer to a call that failed. `id` is null when the request could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "strict", serde(deny_unknown_fields))]
pub struct ErrorResponse {
    pub jsonrpc: JsonRpc,
    pub id: Option<Id>,
    pub error: ErrorObject,
}

/// A message with no id and no answer: an event, or a command to the helper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "strict", serde(deny_unknown_fields))]
pub struct Notification<P> {
    pub jsonrpc: JsonRpc,
    pub method: String,
    pub params: P,
}

params_struct! {
    /// No fields. Used for calls with no parameters and for answers with no data.
    pub struct Empty {}
}
