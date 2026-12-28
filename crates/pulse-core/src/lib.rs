//! All rules and counting. Pure logic: no system calls, no clock, no timer.
//!
//! - `counting`: screen time and app time, as a state machine that takes one event at a time.
//! - `live`: "today so far", with the open rows counted up to the asked moment.
//! - `identity`: the app key and the name rules of 2.x that need no system.
//! - `rules`: the goal, app limits, break reminders, wind-down, focus sessions, the hearing alert and the sound rows.
//! - `controls`: the five simple controls as one view of the rules, and the change call that each control makes.
//! - `insights`: a few plain findings about a week, each with one action.
//! - `websites`: the site rows (website time as in 2.x, Windows only, opt-in), counted only while the browser is in front.
//! - `time`: day arithmetic with no date library.
//!
//! The core never touches SQLite. It says what to write through the `counting::Sink` calls.

pub mod controls;
pub mod counting;
pub mod identity;
pub mod joint;
pub mod insights;
pub mod live;
pub mod reports;
pub mod rules;
pub mod time;
pub mod websites;

// Declared dependency of later cards (reports, rules).
use pulse_types as _;
