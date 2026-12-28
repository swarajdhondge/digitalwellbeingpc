//! What the counting core says to the store: four calls, as plain values. The core never touches SQLite
//! (`spec/data-format.md` section 4.2 and 3.6). The service wraps the calls of one [`crate::counting::Output`] in
//! one transaction.

use pulse_types::model::AppKey;

/// The name of a row inside one run of the service. The core makes them; the store maps each to its own
/// `(dev, seq)` when it opens the row. A row that a crash left open comes back from the store with a name that the
/// store gives it (see `StaleRow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RowRef(pub u64);

/// The two usage tables that this card counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowTable {
    /// `app_use`: one stretch in which one app was in front.
    AppUse,
    /// `screen_seg`: one stretch of active screen time.
    ScreenSeg,
}

/// The bits of `flags` in a usage row (data-format 3.3). The core sets only these two on close; OPEN belongs to the
/// store.
pub mod flags {
    /// The row was closed after a crash or a kill, at its last-seen time (data-format 4.3).
    pub const CRASH: u32 = 2;
    /// The row was closed because the clock jumped, the zone changed or the offset changed (data-format 4.5).
    pub const CLOCK: u32 = 4;
}

/// An app, as the system part names it. `key` is the normalized key of 2.x (`identity::normalize_key`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppInfo {
    pub key: AppKey,
    pub name: String,
    pub path: Option<String>,
}

/// A new row. `start_ms` is UTC; `off_min` is the offset at the start (the whole row keeps it); `day` is the local
/// day number of the start. For `ScreenSeg`, `app` is `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRow {
    pub row: RowRef,
    pub table: RowTable,
    pub app: Option<AppInfo>,
    pub start_ms: i64,
    pub off_min: i32,
    pub day: i64,
}

/// One addition to the ready daily totals (data-format 3.6). Made when a row closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DailyAdd {
    /// `day_app (day, app) += ms`, `n += 1`; `day_total.app_ms += ms`.
    App { day: i64, app: AppKey, ms: i64 },
    /// `day_total.screen_ms += ms`, `segs += 1`.
    Screen { day: i64, ms: i64 },
}

/// One call for the sink, as a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkCall {
    /// Insert the row now, with `end = start` and the OPEN flag. No total changes.
    OpenRow(OpenRow),
    /// Note "last seen" (UTC ms) for an open row.
    UpdateLastSeen { row: RowRef, end_ms: i64 },
    /// Close the row at `end_ms` (UTC) with `flags` (zero, `flags::CRASH` or `flags::CLOCK`). The
    /// `AddToDailyTotal` call that follows it belongs to this row.
    CloseRow { row: RowRef, end_ms: i64, flags: u32 },
    AddToDailyTotal(DailyAdd),
}

/// What the store implements. The tests implement it to record the calls.
pub trait Sink {
    fn open_row(&mut self, row: &OpenRow);
    fn update_last_seen(&mut self, row: RowRef, end_ms: i64);
    fn close_row(&mut self, row: RowRef, end_ms: i64, flags: u32);
    fn add_to_daily_total(&mut self, add: &DailyAdd);
}

impl SinkCall {
    /// Hand this call to a sink.
    pub fn apply(&self, sink: &mut dyn Sink) {
        match self {
            SinkCall::OpenRow(r) => sink.open_row(r),
            SinkCall::UpdateLastSeen { row, end_ms } => sink.update_last_seen(*row, *end_ms),
            SinkCall::CloseRow { row, end_ms, flags } => sink.close_row(*row, *end_ms, *flags),
            SinkCall::AddToDailyTotal(a) => sink.add_to_daily_total(a),
        }
    }
}
