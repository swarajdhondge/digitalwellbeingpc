//! Group 4: the confirm flow for changes asked by an AI.

use serde_json::Value;

use crate::model::*;

wire_enum! {
    pub enum Answer {
        Yes => "yes",
        No => "no",
    }
}

wire_enum! {
    /// How the person answered. The `cli` kind must say `typed`.
    pub enum InputMethod {
        Click => "click",
        Typed => "typed",
    }
}

req_struct! { pub struct ConfirmAnswerParams { confirm_id: String, answer: Answer, input: InputMethod ; } }

params_struct! {
    pub struct ConfirmAnswerResult {
        pub confirm_id: String,
        pub outcome: ConfirmOutcome,
        /// For `approved`: the result that the original call gives. For `declined`: null.
        pub result: Option<Value>,
    }
}

// confirm.pending
params_struct! {
    pub struct ConfirmPendingResult {
        pub requests: Vec<ConfirmRequest>,
    }
}
