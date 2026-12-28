//! The five simple controls (stage 4): `controls.get`, `controls.set` and `limit.more_time`.
//! The controls are one view of the rules of stage 1: each is one switch and one number. `spec/door.md` E.2 and E.3.

use crate::insights::InsightControl;
use crate::model::*;

wire_enum! {
    /// What a limit is set on.
    pub enum LimitTarget {
        App => "app",
    }
}

params_struct! {
    /// One time limit or one block. The target is the key of the limit in `rules.get`: an app key (limits are on apps only).
    pub struct LimitControl {
        /// `time_limit` (the limit warns) or `block` (the limit minimizes the app).
        pub control: InsightControl,
        pub target_kind: LimitTarget,
        pub target: AppKey,
        pub name: String,
        /// The switch.
        pub enabled: bool,
        /// The number: minutes a day. 0 means no cap (the limit then has a schedule).
        pub minutes: u32,
        pub used_seconds_today: u32,
        /// The limit is reached now (a schedule window is on, or the cap is used up), and not set aside by "more time".
        pub reached: bool,
        /// "More time" can be taken now: the limit is reached and less than 1 hour of it was taken today.
        pub more_time_available: bool,
    }
}

params_struct! {
    pub struct BedtimeControl {
        /// The switch.
        pub enabled: bool,
        /// The number: the time that bedtime starts, in minutes after local midnight (steps of 30).
        pub start_minute: u32,
        /// Where bedtime ends. It is not a control; it is shown for what it is.
        pub end_minute: u32,
        /// Bedtime locks the screen at its start (off for a bedtime that came from 2.x).
        pub lock: bool,
    }
}

params_struct! {
    pub struct FocusControl {
        /// The switch: a session runs now.
        pub enabled: bool,
        /// The number: the length of a session that starts now, in minutes.
        pub minutes: u32,
    }
}

params_struct! {
    pub struct BreakControl {
        /// The switch.
        pub enabled: bool,
        /// The number: the minutes between two reminders.
        pub minutes: u32,
    }
}

// controls.get
params_struct! {
    pub struct ControlsResult {
        pub time_limits: Vec<LimitControl>,
        pub blocks: Vec<LimitControl>,
        pub bedtime: BedtimeControl,
        pub focus_session: FocusControl,
        #[serde(rename = "break")]
        pub break_reminder: BreakControl,
    }
}

// controls.set: the result is `ControlsResult`.
req_struct! {
    pub struct ControlsSetParams {
        control: InsightControl
        ;
        enabled: bool,
        number: u32,
        target: AppKey
    }
}

// limit.more_time
req_struct! { pub struct LimitMoreTimeParams { app: AppKey ; } }
params_struct! {
    pub struct LimitMoreTimeResult {
        pub app: AppKey,
        /// The limit is set aside until this moment.
        pub until: Stamp,
    }
}
