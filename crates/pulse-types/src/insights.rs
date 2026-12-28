//! Insights (stage 4): `insights.list`, `insights.act`, `insights.dismiss`, and `insights.undo` and
//! `insights.restore`. `spec/insights.md` holds the rules.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::model::*;

wire_enum! {
    /// The one control that an insight offers (the five simple controls of stage 4).
    pub enum InsightControl {
        TimeLimit => "time_limit",
        Block => "block",
        Bedtime => "bedtime",
        FocusSession => "focus_session",
        Break => "break",
    }
}

params_struct! {
    /// The change call that `insights.act` runs for an insight, as it will be sent.
    pub struct InsightAction {
        pub control: InsightControl,
        /// The name of the change call, for example `limit.put`.
        pub call: String,
        /// The parameters of that call.
        pub params: Value,
    }
}

params_struct! {
    pub struct Insight {
        /// A word of `spec/insights.md` section 4, for example `app_grew`.
        pub id: String,
        /// The text key of the sentence (`spec/insights.md` section 5).
        pub text_key: String,
        /// The named values of the sentence.
        pub args: BTreeMap<String, String>,
        /// The sentence in the language of the person.
        pub text: String,
        /// null when the insight has no action.
        pub action: Option<InsightAction>,
    }
}

// insights.list
req_struct! { pub struct InsightsListParams { ; date: LocalDate } }
params_struct! {
    pub struct InsightsListResult {
        /// The Monday of the week that the insights are about.
        pub week_start: LocalDate,
        /// The Sunday.
        pub week_end: LocalDate,
        /// At most 3, in the fixed order of the spec, with the dismissed ones left out.
        pub insights: Vec<Insight>,
    }
}

// insights.act
req_struct! { pub struct InsightsActParams { id: String ; } }
params_struct! {
    pub struct InsightsActResult {
        pub id: String,
        /// The change call that ran.
        pub call: String,
        /// The answer of that call.
        pub result: Value,
        /// What the act changed. Always there.
        #[serde(default = "no_change")]
        pub changed: InsightChanged,
    }
}

params_struct! {
    /// What `insights.act` changed: the control, the app it is about, and the rule as `rules.get` shows it before and after.
    pub struct InsightChanged {
        pub control: InsightControl,
        /// The app key of a limit or a block; null for the other controls.
        pub target: Option<String>,
        /// The rule before: a limit as in `rules.limits` (null when the app had none), the wind-down, the break reminder as in
        /// `rules.get`; null for a focus session (nothing ran before).
        pub before: Value,
        /// The rule after the change; for a focus session the session that started.
        pub after: Value,
        /// True when `insights.undo` can take the change back (until the end of the week of the insight).
        pub undoable: bool,
    }
}

fn no_change() -> InsightChanged {
    InsightChanged { control: InsightControl::Unknown, target: None, before: Value::Null, after: Value::Null, undoable: false }
}

// insights.dismiss
req_struct! { pub struct InsightsDismissParams { id: String ; } }
params_struct! {
    pub struct InsightsDismissResult {
        pub id: String,
        /// The first day on which the insight can show again.
        pub back_on: LocalDate,
    }
}

// insights.undo: take back the last `insights.act` of this insight.
req_struct! { pub struct InsightsUndoParams { id: String ; } }
params_struct! {
    pub struct InsightsUndoResult {
        pub id: String,
        /// The change call that put the old value back.
        pub call: String,
        /// The answer of that call.
        pub result: Value,
    }
}

// insights.restore: show a dismissed insight again.
req_struct! { pub struct InsightsRestoreParams { id: String ; } }
params_struct! {
    pub struct InsightsRestoreResult {
        pub id: String,
        /// True when the insight was hidden and shows again; false when it was not hidden.
        pub was_hidden: bool,
    }
}
