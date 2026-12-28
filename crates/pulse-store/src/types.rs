//! The plain types that the store takes and gives. No system types, no pulse-types: the core can map them.

use std::fmt;
use std::str::FromStr;

/// The flags of a usage row (data-format 3.3).
pub mod flags {
    /// The row is not closed yet. `end_ms` is the last-seen time.
    pub const OPEN: i64 = 1;
    /// Closed after a crash or a kill, at its last-seen time.
    pub const CRASH: i64 = 2;
    /// Closed because the clock jumped, the zone changed or the offset changed.
    pub const CLOCK: i64 = 4;
    pub const IMPORTED: i64 = 8;
    pub const OFFSET_ASSUMED: i64 = 16;
    pub const FOLD: i64 = 32;
    pub const GAP: i64 = 64;
    /// An old row that crosses local midnight or a clock change (kept as 2.x counted it).
    pub const SPAN: i64 = 128;
    /// Written by the service while no helper was heard and the session was active (the P2 rule): the time counts for the apps
    /// that have a Block limit, but Pulse did not see what was in front.
    pub const TRACKING_OFF: i64 = 256;
}

/// The id of a usage row: the device number and the counter (data-format 3.2). Both are local to the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RowId {
    pub dev: i64,
    pub seq: i64,
}

impl fmt::Display for RowId {
    /// The text form of the spec, `"<dev>:<seq>"`, for example `1:41`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.dev, self.seq)
    }
}

impl FromStr for RowId {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let (a, b) = s.split_once(':').ok_or_else(|| format!("`{s}` is not like 1:41"))?;
        Ok(RowId {
            dev: a.parse().map_err(|_| format!("`{s}` is not like 1:41"))?,
            seq: b.parse().map_err(|_| format!("`{s}` is not like 1:41"))?,
        })
    }
}

/// The five usage tables. The numbers are the `tbl` codes of the `tombstone` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UsageTable {
    AppUse = 1,
    ScreenSeg = 2,
    WebUse = 3,
    SoundUse = 4,
    FocusSession = 5,
}

impl UsageTable {
    pub const ALL: [UsageTable; 5] =
        [UsageTable::AppUse, UsageTable::ScreenSeg, UsageTable::WebUse, UsageTable::SoundUse, UsageTable::FocusSession];

    pub fn sql_name(self) -> &'static str {
        match self {
            UsageTable::AppUse => "app_use",
            UsageTable::ScreenSeg => "screen_seg",
            UsageTable::WebUse => "web_use",
            UsageTable::SoundUse => "sound_use",
            UsageTable::FocusSession => "focus_session",
        }
    }

    pub fn code(self) -> i64 {
        self as i64
    }

    /// The four tables that are cut at local midnight. A focus session is never cut (data-format 4.4).
    pub fn is_cut_at_midnight(self) -> bool {
        self != UsageTable::FocusSession
    }
}

/// A row, by table and id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RowRef {
    pub table: UsageTable,
    pub id: RowId,
}

/// The part of a new row that depends on its kind.
#[derive(Debug, Clone, PartialEq)]
pub enum NewDetail {
    App { app_id: i64 },
    Screen,
    Web { app_id: i64, site_id: i64 },
    Sound { audio_id: i64 },
    Focus { planned_min: i64, level: i64 },
}

impl NewDetail {
    pub fn table(&self) -> UsageTable {
        match self {
            NewDetail::App { .. } => UsageTable::AppUse,
            NewDetail::Screen => UsageTable::ScreenSeg,
            NewDetail::Web { .. } => UsageTable::WebUse,
            NewDetail::Sound { .. } => UsageTable::SoundUse,
            NewDetail::Focus { .. } => UsageTable::FocusSession,
        }
    }
}

/// A new usage row. The device is this PC. The day is computed from `start_ms` and `off_min`.
#[derive(Debug, Clone, PartialEq)]
pub struct NewRow {
    pub user: i64,
    pub start_ms: i64,
    pub off_min: i32,
    pub detail: NewDetail,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SoundStats {
    pub avg_vol: f64,
    pub max_spl: f64,
    pub listen_ms: i64,
    pub harm_ms: i64,
    pub was_harmful: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FocusStats {
    pub planned_min: i64,
    pub level: i64,
    pub completed: bool,
    pub warnings: i64,
    pub overrides: i64,
}

/// Why a row is closed. Sets the flag of data-format 3.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    Normal,
    /// After a crash or a kill (flag CRASH).
    Crash,
    /// A clock jump or an offset change (flag CLOCK).
    Clock,
}

/// How to close an open row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Close {
    pub end_ms: i64,
    pub reason: CloseReason,
    /// Final numbers of a sound row (None keeps what was noted while the row was open).
    pub sound: Option<SoundStats>,
    /// Final numbers of a focus row (None keeps what was noted while the row was open).
    pub focus: Option<FocusStats>,
}

impl Close {
    pub fn at(end_ms: i64) -> Close {
        Close { end_ms, reason: CloseReason::Normal, sound: None, focus: None }
    }
}

/// A row that was closed, with its length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed {
    pub row: RowRef,
    pub ms: i64,
}

/// A row that the crash repair of the start closed (data-format 4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveredRow {
    pub row: RowRef,
    pub user: i64,
    pub ms: i64,
}

/// One usage row as the reads give it, with the names of the small tables joined in.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageRow {
    pub table: UsageTable,
    pub id: RowId,
    pub user: i64,
    pub day: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub off_min: i32,
    pub flags: i64,
    pub app_id: Option<i64>,
    pub app_key: Option<String>,
    pub app_name: Option<String>,
    pub site_id: Option<i64>,
    pub site_host: Option<String>,
    pub audio_id: Option<i64>,
    pub audio_name: Option<String>,
    pub audio_type: Option<i64>,
    pub sound: Option<SoundStats>,
    pub focus: Option<FocusStats>,
}

impl UsageRow {
    pub fn is_open(&self) -> bool {
        self.flags & flags::OPEN != 0
    }
    pub fn duration_ms(&self) -> i64 {
        self.end_ms - self.start_ms
    }
    pub fn row_ref(&self) -> RowRef {
        RowRef { table: self.table, id: self.id }
    }
}

/// One row of `day_total` (data-format 3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DayTotalRow {
    pub user: i64,
    pub day: i64,
    pub dev: i64,
    pub screen_ms: i64,
    pub imp_ms: i64,
    pub segs: i64,
    pub app_ms: i64,
    pub web_ms: i64,
    pub listen_ms: i64,
    pub harm_ms: i64,
    pub focus_n: i64,
    pub focus_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayAppRow {
    pub user: i64,
    pub day: i64,
    pub dev: i64,
    pub app_id: i64,
    pub app_key: String,
    pub app_name: String,
    pub ms: i64,
    pub n: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySiteRow {
    pub user: i64,
    pub day: i64,
    pub dev: i64,
    pub site_id: i64,
    pub host: String,
    pub ms: i64,
    pub n: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRow {
    pub id: i64,
    pub key: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRef {
    pub id: i64,
    pub uuid: [u8; 16],
}

impl UserRef {
    pub fn uuid_text(&self) -> String {
        crate::keyfile::uuid_text(&self.uuid)
    }
}

/// One stored setting with the time and device of its last change.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingRow {
    pub user: i64,
    pub key: String,
    pub value: Option<crate::settings::SettingValue>,
    pub changed_ms: i64,
    pub changed_dev: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryRow {
    pub user: i64,
    pub app_id: i64,
    /// 0 Uncategorized, 1 Work, 2 Entertainment.
    pub category: i64,
    /// 0 the person chose it, 1 Pulse suggested it.
    pub source: i64,
    pub changed_ms: i64,
    pub changed_dev: i64,
}

/// An app limit (data-format 3.4 `app_limit`). The defaults are those of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitRow {
    pub user: i64,
    pub app_id: i64,
    pub enabled: bool,
    pub daily_min: i64,
    pub sched_on: bool,
    pub sched_sh: i64,
    pub sched_sm: i64,
    pub sched_eh: i64,
    pub sched_em: i64,
    /// 0 Warn, 1 Block, 2 Hide.
    pub level: i64,
    /// None means the default of 15 minutes.
    pub remind_min: Option<i64>,
    pub changed_ms: i64,
    pub changed_dev: i64,
}

impl LimitRow {
    /// A limit with the defaults of the table. `changed_*` are set by the store when it is saved.
    pub fn new(user: i64, app_id: i64, daily_min: i64) -> LimitRow {
        LimitRow {
            user,
            app_id,
            enabled: true,
            daily_min,
            sched_on: false,
            sched_sh: 9,
            sched_sm: 0,
            sched_eh: 17,
            sched_em: 0,
            level: 0,
            remind_min: None,
            changed_ms: 0,
            changed_dev: 0,
        }
    }
}

/// The two numbers that tell the store what "now" and "today" are. The store has no clock of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct When {
    pub now_ms: i64,
    /// The local day number of today (days since 1970-01-01 of the local calendar date).
    pub today: i64,
}
