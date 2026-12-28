//! The shared types of the door and the data. No system code.
//!
//! `spec/door.md` is the written form of the door. Every type here has an example in that file, and
//! `tests/door_examples.rs` proves the two agree.

#[macro_use]
mod macros;

pub mod account;
pub mod change;
pub mod confirm;
pub mod controls;
pub mod developer;
pub mod dashboards;
pub mod envelope;
pub mod error;
pub mod events;
pub mod family;
pub mod helper;
pub mod icon;
pub mod insights;
pub mod link;
pub mod model;
pub mod read;
pub mod registry;
pub mod session;
pub mod update;

/// The door version that this build speaks. It starts at 1.
pub const DOOR_VERSION: u32 = 1;
/// The oldest door version that this build still answers (the service answers N and N-1).
pub const OLDEST_DOOR_VERSION: u32 = 1;
/// The longest line of one message, in bytes, with no line break.
pub const MAX_LINE_BYTES: usize = 1_048_576;
/// How many events wait for one subscriber before it is dropped.
pub const EVENT_BUFFER: usize = 256;
/// How long a confirm request waits for an answer, in seconds.
pub const CONFIRM_EXPIRY_SECONDS: u32 = 300;
/// The shortest time between two `usage.changed` events, in milliseconds.
pub const USAGE_CHANGED_MIN_INTERVAL_MS: u32 = 5_000;
/// The longest range of days that a read call accepts.
pub const MAX_RANGE_DAYS: u32 = 366;

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds() {
        assert_eq!(env!("CARGO_PKG_NAME"), "pulse-types");
    }

    #[test]
    fn door_versions_are_sane() {
        assert_eq!(super::DOOR_VERSION, 1);
        assert_eq!(super::OLDEST_DOOR_VERSION, 1);
    }
}
