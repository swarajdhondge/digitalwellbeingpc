//! Counting: screen time and app time. See `machine` for the rules.

pub mod constants;
mod machine;
mod sink;

pub use machine::{Core, Input, Moment, OpenRowView, Output, StaleRow, TrackingState};
pub use sink::{flags, AppInfo, DailyAdd, OpenRow, RowRef, RowTable, Sink, SinkCall};
