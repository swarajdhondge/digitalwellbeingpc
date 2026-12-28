//! The rows of one old folder, read and turned into format 2 values, with no write to the new file (data-format 6.3).
//! Each row gets a fate: carried, kept aside (with the reason), merged, or dropped by design. The cross-folder rules of
//! 6.6 (`join.rs`) and the write (`write.rs`) change fates later.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use rusqlite::types::Value;

use super::cfg2x;
use super::old::{self, OldDb, TableReader};
use super::time::{self, Fold, OffsetAt, naive_ms};
use crate::civil::{DAY_MS, parse_day_text};
use crate::error::Result;
use crate::types::{SoundStats, flags};

/// The reasons of data-format 3.4 `quarantine.reason`.
pub(crate) mod reason {
    pub const REVERSED: i64 = 1;
    pub const TOO_LONG: i64 = 2;
    pub const SECOND_PERIOD: i64 = 3;
    pub const BAD_TIME: i64 = 4;
    pub const OUT_OF_RANGE: i64 = 5;
    pub const DUPLICATE_CONFIG: i64 = 6;
    pub const OVERLAP: i64 = 7;
    pub const BAD_DATE: i64 = 8;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fate {
    Carry,
    Quarantine(i64),
    Merged,
    /// Not carried by design, or invalid and dropped (counted in `dropped_by_design`).
    Dropped,
}

/// A string of an old row, kept once for the whole folder (the same app name, path and host come in many rows).
pub(crate) type Sym = u32;

/// One old row: its `Id`, the raw values (for a quarantine row), and what the import does with it.
/// A carried row of a big usage table keeps no raw values (`raw` is empty): that saves most of the memory of one million
/// rows. A row of such a table that goes aside later (overlap rules) is read again from the old file by `rowid`.
pub(crate) struct Item<R> {
    pub id: i64,
    /// The `rowid` of the row in the old file (0 for a row of a small table, which keeps its raw values).
    pub rowid: i64,
    pub raw: Vec<Value>,
    /// The date of the old wall clock, as a day number (no zone), for the `quarantine.day` column.
    pub wall_day: Option<i64>,
    pub fate: Fate,
    pub row: Option<R>,
}

pub(crate) struct Tm {
    pub start_ms: i64,
    pub end_ms: i64,
    pub off_min: i32,
    pub flags: i64,
    pub day: i64,
}

pub(crate) struct AppU {
    pub t: Tm,
    pub key: Sym,
    pub name: Sym,
    pub path: Sym,
    /// `(End - Start) / 10_000` of the old row: the app time that the write must prove (6.5).
    pub ticks_ms: i64,
}
pub(crate) struct Seg {
    pub t: Tm,
}
pub(crate) struct SoundR {
    pub t: Tm,
    pub dev_name: Sym,
    pub dev_type: i64,
    pub stats: SoundStats,
}
pub(crate) struct WebR {
    pub t: Tm,
    pub app_key: Sym,
    pub app_name: Sym,
    pub host: Sym,
}
pub(crate) struct FocusR {
    pub t: Tm,
    pub planned: i64,
    pub level: i64,
    pub completed: bool,
    pub warnings: i64,
    pub overrides: i64,
}
pub(crate) struct Period {
    pub day: i64,
    pub seconds: i64,
    /// A later import (6.1 c): the imported milliseconds that the file already holds for this date. The write adds only
    /// the difference. 0 for a date that has no imported total.
    pub base_ms: i64,
}
pub(crate) struct Cat {
    pub key: String,
    pub name: String,
    pub path: String,
    pub category: i64,
    pub source: i64,
    pub changed_ms: i64,
    /// The old `LastUpdated` as ticks (the order for the newest-wins rule).
    pub ticks: i64,
}
pub(crate) struct Lim {
    pub key: String,
    pub name: String,
    pub path: String,
    pub enabled: bool,
    pub daily_min: i64,
    pub sched_on: bool,
    pub sched_sh: i64,
    pub sched_sm: i64,
    pub sched_eh: i64,
    pub sched_em: i64,
    pub level: i64,
    pub remind_min: Option<i64>,
    pub changed_ms: i64,
}

/// One setting to carry (or not), from `settings.json`, `theme.json` or the `UserSettings` table.
pub(crate) struct SettingCand {
    pub src_table: &'static str,
    pub src_key: String,
    pub new_key: Option<&'static str>,
    pub value: Option<crate::settings::SettingValue>,
    pub changed_ms: i64,
    pub fate: Fate,
    /// The row as JSON, for a quarantine row.
    pub json: String,
}

pub(crate) const T_APP: &str = "AppUsageSession";
pub(crate) const T_PERIOD: &str = "ScreenTimePeriod";
pub(crate) const T_SEG: &str = "ScreenTimeSession";
pub(crate) const T_SOUND: &str = "SoundUsageSession";
pub(crate) const T_USER: &str = "UserSettings";
pub(crate) const T_FOCUS: &str = "FocusSession";
pub(crate) const T_CAT: &str = "AppCategory";
pub(crate) const T_LIMIT: &str = "AppLimit";
pub(crate) const T_WEB: &str = "WebsiteUsageSession";
pub(crate) const T_BEAT: &str = "TrackerHeartbeat";
pub(crate) const T_SETTINGS_JSON: &str = "settings.json";
pub(crate) const T_THEME_JSON: &str = "theme.json";

const C_APP: &[&str] = &["Id", "AppName", "ExecutablePath", "WindowTitle", "StartTime", "EndTime"];
const C_PERIOD: &[&str] = &["Id", "SessionDate", "SessionStartTime", "LastRecordedTime", "AccumulatedActiveSeconds"];
const C_SEG: &[&str] = &["Id", "SessionDate", "StartTime", "DurationSeconds"];
const C_SOUND: &[&str] = &[
    "Id",
    "StartTime",
    "EndTime",
    "AvgVolume",
    "EstimatedMaxSPL",
    "DeviceName",
    "DeviceType",
    "WasHarmful",
    "HarmfulDuration",
    "ActualListeningDuration",
];
const C_USER: &[&str] = &["Key", "Value"];
const C_FOCUS: &[&str] = &[
    "Id",
    "StartTime",
    "EndTime",
    "PlannedDurationMinutes",
    "EnforcementLevel",
    "Completed",
    "DistractionWarnings",
    "DistractionOverrides",
    "SessionDate",
    "LastSeenUtc",
];
const C_CAT: &[&str] = &["Id", "AppIdentifier", "AppName", "ExecutablePath", "Category", "Source", "LastUpdated"];
const C_LIMIT: &[&str] = &[
    "Id",
    "AppIdentifier",
    "AppName",
    "ExecutablePath",
    "IsEnabled",
    "DailyLimitMinutes",
    "ScheduleEnabled",
    "ScheduleStartHour",
    "ScheduleStartMinute",
    "ScheduleEndHour",
    "ScheduleEndMinute",
    "EnforcementLevel",
    "RemindEveryMinutes",
    "LastUpdated",
];
const C_WEB: &[&str] = &["Id", "BrowserProcessName", "Hostname", "StartTime", "EndTime"];

pub(crate) fn columns_of(table: &str) -> &'static [&'static str] {
    match table {
        T_APP => C_APP,
        T_PERIOD => C_PERIOD,
        T_SEG => C_SEG,
        T_SOUND => C_SOUND,
        T_USER => C_USER,
        T_FOCUS => C_FOCUS,
        T_CAT => C_CAT,
        T_LIMIT => C_LIMIT,
        T_WEB => C_WEB,
        _ => &[],
    }
}

/// The row as JSON with the 2.x column names. The times stay as the 2.x tick numbers. The window title is left out.
pub(crate) fn row_json(table: &str, raw: &[Value]) -> String {
    let mut m = serde_json::Map::new();
    for (name, v) in columns_of(table).iter().zip(raw) {
        if *name == "WindowTitle" {
            continue;
        }
        let j = match v {
            Value::Null => serde_json::Value::Null,
            Value::Integer(i) => serde_json::Value::from(*i),
            Value::Real(r) => serde_json::Number::from_f64(*r).map_or(serde_json::Value::Null, serde_json::Value::Number),
            Value::Text(s) => serde_json::Value::String(s.clone()),
            Value::Blob(b) => serde_json::Value::String(b.iter().map(|x| format!("{x:02x}")).collect()),
        };
        m.insert((*name).to_string(), j);
    }
    serde_json::Value::Object(m).to_string()
}

pub(crate) fn int(v: &Value) -> Option<i64> {
    if let Value::Integer(i) = v { Some(*i) } else { None }
}
fn int_or0(v: &Value) -> i64 {
    match v {
        Value::Integer(i) => *i,
        Value::Real(r) => *r as i64,
        Value::Text(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}
fn num(v: &Value) -> f64 {
    match v {
        Value::Integer(i) => *i as f64,
        Value::Real(r) => *r,
        Value::Text(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}
pub(crate) fn text(v: &Value) -> String {
    match v {
        Value::Text(s) => s.clone(),
        Value::Integer(i) => i.to_string(),
        Value::Real(r) => r.to_string(),
        _ => String::new(),
    }
}
fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// The rule `AppIdentity.NormalizeKey(string?)` of 2.x: the lower case executable name, with no folder and no extension.
/// The same rule is in `pulse-core` (`identity.rs`); the store does not depend on the core, so the 20 lines are here. The test `normalize_key_of_the_store_equals_the_core`
/// in `pulse-service` feeds both the same inputs.
pub fn normalize_key(s: &str) -> String {
    if blank(s) {
        return String::new();
    }
    let mut value = s.trim();
    if value.contains(['\\', '/']) {
        let file_name = match value.rfind(['\\', '/']) {
            Some(i) => &value[i + 1..],
            None => value,
        };
        if !file_name.is_empty() {
            value = file_name;
        }
    }
    if let Some(dot) = value.rfind('.') {
        if dot > 0 {
            value = &value[..dot];
        }
    }
    value.trim().chars().map(lower_one).collect()
}
fn lower_one(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}
/// `NormalizeKey(executablePath, appName)`: the path when it gives a key, else the name.
pub(crate) fn normalize_key_pair(path: &str, name: &str) -> String {
    let p = normalize_key(path);
    if p.is_empty() { normalize_key(name) } else { p }
}

pub(crate) struct Table<R> {
    pub items: Vec<Item<R>>,
    /// The highest `Id` this import read (or the highest of the earlier import, when nothing newer was read).
    pub max_id: i64,
}

impl<R> Default for Table<R> {
    fn default() -> Self {
        Table { items: Vec::new(), max_id: 0 }
    }
}

/// Everything read from one old folder.
pub(crate) struct Parsed {
    pub label: &'static str,
    pub path: String,
    pub src_version: i64,
    pub app: Table<AppU>,
    pub period: Table<Period>,
    pub seg: Table<Seg>,
    pub sound: Table<SoundR>,
    pub web: Table<WebR>,
    pub focus: Table<FocusR>,
    pub cat: Table<Cat>,
    pub lim: Table<Lim>,
    pub settings: Vec<SettingCand>,
    pub heartbeat_rows: i64,
    pub moved_day: i64,
    pub over_day: i64,
    pub legacy_key: i64,
    pub dropped_invalid: i64,
    /// A later import of this folder: the highest `Id` of `ScreenTimePeriod` that an earlier import read. Then the day
    /// rows go by date and not by `Id` (data-format 6.1 c).
    pub period_prior: Option<i64>,
    /// The strings of the usage rows (`Sym` is an index).
    pub strings: Vec<String>,
    /// The private copy of the old file. It stays open until the folder is written, to read a row again for the rows kept aside.
    pub db: Option<OldDb>,
}

impl Parsed {
    pub fn sym(&self, s: Sym) -> &str {
        &self.strings[s as usize]
    }
}

pub(crate) struct Ctx<'a> {
    pub offset_at: OffsetAt<'a>,
}

/// What an earlier import of the same folder already read: the highest `Id` of each table (data-format 6.1).
pub(crate) type PriorMax = BTreeMap<String, i64>;

fn timed(st: Option<i64>, et: Option<i64>, cap24: bool, fold: &mut Fold, ctx: &Ctx<'_>) -> std::result::Result<Tm, (i64, Option<i64>)> {
    let l = st.and_then(naive_ms);
    let wall = l.map(|l| l.div_euclid(DAY_MS));
    let (Some(s_t), Some(e_t), Some(l)) = (st, et, l) else { return Err((reason::BAD_TIME, wall)) };
    if naive_ms(e_t).is_none() {
        return Err((reason::BAD_TIME, wall));
    }
    if e_t < s_t {
        return Err((reason::REVERSED, wall));
    }
    let len = (e_t - s_t) / 10_000;
    if cap24 && len > DAY_MS {
        return Err((reason::TOO_LONG, wall));
    }
    let p = time::place(l, len, fold, ctx.offset_at, 0);
    Ok(Tm { start_ms: p.start_ms, end_ms: p.end_ms, off_min: p.off_min, flags: p.flags, day: p.day })
}

fn quarantined<R>(id: i64, rowid: i64, raw: Vec<Value>, wall: Option<i64>, why: i64) -> Item<R> {
    Item { id, rowid, raw, wall_day: wall, fate: Fate::Quarantine(why), row: None }
}

fn carried<R>(id: i64, rowid: i64, raw: Vec<Value>, wall: Option<i64>, row: R) -> Item<R> {
    Item { id, rowid, raw, wall_day: wall, fate: Fate::Carry, row: Some(row) }
}

fn id_of(raw: &[Value], pos: usize) -> i64 {
    int(&raw[0]).unwrap_or(pos as i64 + 1)
}

/// The rows of one chunk. A step of the import works on a few thousand rows at most, so that the door is answered
/// between the steps.
const CHUNK: usize = 2000;
/// The time one step of the read may take (checked after each chunk), in ms.
const STEP_MS: u64 = 150;

/// The strings of the usage rows of one folder, each kept once.
#[derive(Default)]
struct Syms {
    list: Vec<String>,
    map: HashMap<String, Sym>,
}

impl Syms {
    fn id(&mut self, s: &str) -> Sym {
        if let Some(i) = self.map.get(s) {
            return *i;
        }
        let i = self.list.len() as Sym;
        self.list.push(s.to_string());
        self.map.insert(s.to_string(), i);
        i
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    App,
    Period,
    Seg,
    Sound,
    Web,
    Focus,
    Config,
    Done,
}

/// The read of one old folder in steps (data-format 6.3). `advance` reads a bounded part of the old file and returns;
/// the caller (the service) answers its door between two calls. Nothing is written to the new file here.
pub(crate) struct ParseJob {
    p: Parsed,
    stage: Stage,
    syms: Syms,
    /// The table in work: its reader, the `rowid` after which the next chunk starts, the rows seen (the `Id` of a row
    /// without one is its place), and the highest `Id` of an earlier import.
    reader: Option<TableReader>,
    opened: bool,
    after_rowid: i64,
    pos: usize,
    after: Option<i64>,
    fold: Fold,
    /// Rows read in all (progress).
    pub rows_read: u64,
}

impl ParseJob {
    pub fn new(label: &'static str, db: &OldDb, path: String, prior: &PriorMax) -> ParseJob {
        let p = Parsed {
            label,
            path,
            src_version: db.user_version,
            app: Table::default(),
            period: Table::default(),
            seg: Table::default(),
            sound: Table::default(),
            web: Table::default(),
            focus: Table::default(),
            cat: Table::default(),
            lim: Table::default(),
            settings: Vec::new(),
            heartbeat_rows: 0,
            moved_day: 0,
            over_day: 0,
            legacy_key: 0,
            dropped_invalid: 0,
            period_prior: prior.get(T_PERIOD).copied(),
            strings: Vec::new(),
            db: None,
        };
        ParseJob { p, stage: Stage::App, syms: Syms::default(), reader: None, opened: false, after_rowid: i64::MIN, pos: 0, after: None, fold: Fold::default(), rows_read: 0 }
    }

    /// The parsed folder, when `advance` said it is done. It takes the old file with it.
    pub fn finish(mut self, db: OldDb) -> Parsed {
        self.p.strings = std::mem::take(&mut self.syms.list);
        self.p.db = Some(db);
        self.p
    }

    /// Read on for about `STEP_MS`. `true`: the whole folder is read.
    pub fn advance(&mut self, label: &'static str, db: &OldDb, settings_dir: &std::path::Path, prior: &PriorMax, ctx: &Ctx<'_>) -> Result<bool> {
        let start = Instant::now();
        let budget = Duration::from_millis(STEP_MS);
        loop {
            match self.stage {
                Stage::Done => return Ok(true),
                Stage::Period => {
                    self.read_period(label, db)?;
                    self.stage = Stage::Seg;
                }
                Stage::Config => {
                    self.read_config(label, db, settings_dir, ctx)?;
                    self.stage = Stage::Done;
                }
                st => {
                    if self.usage_table(st, label, db, prior, ctx, start, budget)? {
                        self.stage = match st {
                            Stage::App => Stage::Period,
                            Stage::Seg => Stage::Sound,
                            Stage::Sound => Stage::Web,
                            Stage::Web => Stage::Focus,
                            _ => Stage::Config,
                        };
                    } else {
                        return Ok(false);
                    }
                }
            }
            if start.elapsed() >= budget {
                return Ok(self.stage == Stage::Done);
            }
        }
    }

    fn table_name(st: Stage) -> &'static str {
        match st {
            Stage::App => T_APP,
            Stage::Seg => T_SEG,
            Stage::Sound => T_SOUND,
            Stage::Web => T_WEB,
            _ => T_FOCUS,
        }
    }

    fn max_id_mut(&mut self, st: Stage) -> &mut i64 {
        match st {
            Stage::App => &mut self.p.app.max_id,
            Stage::Seg => &mut self.p.seg.max_id,
            Stage::Sound => &mut self.p.sound.max_id,
            Stage::Web => &mut self.p.web.max_id,
            _ => &mut self.p.focus.max_id,
        }
    }

    /// Read the rows of one big usage table after the highest `Id` of an earlier import (6.1). With no earlier import
    /// every row counts, also a row with `Id` 0 or below (2.x writes such rows when it saves a day row that has no `Id`
    /// yet; the real data copy of an earlier step has them). A missing table gives nothing. `true`: the table is read.
    #[allow(clippy::too_many_arguments)]
    fn usage_table(&mut self, st: Stage, label: &'static str, db: &OldDb, prior: &PriorMax, ctx: &Ctx<'_>, start: Instant, budget: Duration) -> Result<bool> {
        let table = Self::table_name(st);
        if !self.opened {
            self.opened = true;
            self.after = prior.get(table).copied();
            *self.max_id_mut(st) = self.after.unwrap_or(0);
            self.fold = Fold::default();
            self.after_rowid = i64::MIN;
            self.pos = 0;
            match old::table_reader(label, &db.conn, table, columns_of(table))? {
                None => {
                    self.opened = false;
                    return Ok(true);
                }
                Some(r) => {
                    let n = r.count(&db.conn).clamp(0, 8_000_000) as usize;
                    self.reserve(st, n);
                    self.reader = Some(r);
                }
            }
        }
        let reader = self.reader.take().expect("the reader of the table in work");
        loop {
            let chunk = reader.next(&db.conn, self.after_rowid, CHUNK)?;
            let n = chunk.len();
            for (rowid, raw) in chunk {
                self.after_rowid = rowid;
                let pos = self.pos;
                self.pos += 1;
                let id = id_of(&raw, pos);
                if self.after.is_some_and(|a| id <= a) {
                    continue;
                }
                let m = self.max_id_mut(st);
                *m = (*m).max(id);
                self.rows_read += 1;
                match st {
                    Stage::App => self.app_row(id, rowid, raw, ctx),
                    Stage::Seg => self.seg_row(id, rowid, raw, ctx),
                    Stage::Sound => self.sound_row(id, rowid, raw, ctx),
                    Stage::Web => self.web_row(id, rowid, raw, ctx),
                    _ => self.focus_row(id, rowid, raw, ctx),
                }
            }
            if n < CHUNK {
                self.opened = false;
                return Ok(true);
            }
            if start.elapsed() >= budget {
                self.reader = Some(reader);
                return Ok(false);
            }
        }
    }

    /// One allocation for the rows of the table (a vector that doubles holds the old and the new buffer at once).
    fn reserve(&mut self, st: Stage, n: usize) {
        match st {
            Stage::App => self.p.app.items.reserve_exact(n),
            Stage::Seg => self.p.seg.items.reserve_exact(n),
            Stage::Sound => self.p.sound.items.reserve_exact(n),
            Stage::Web => self.p.web.items.reserve_exact(n),
            _ => self.p.focus.items.reserve_exact(n),
        }
    }

    fn app_row(&mut self, id: i64, rowid: i64, raw: Vec<Value>, ctx: &Ctx<'_>) {
        match timed(int(&raw[4]), int(&raw[5]), true, &mut self.fold, ctx) {
            Err((why, wall)) => self.p.app.items.push(quarantined(id, rowid, raw, wall, why)),
            Ok(t) => {
                let (name, path) = (text(&raw[1]), text(&raw[2]));
                let key = normalize_key_pair(&path, &name);
                let ticks_ms = (int(&raw[5]).unwrap_or(0) - int(&raw[4]).unwrap_or(0)) / 10_000;
                let wall = Some(t.day);
                let row = AppU { t, key: self.syms.id(&key), name: self.syms.id(&name), path: self.syms.id(&path), ticks_ms };
                self.p.app.items.push(carried(id, rowid, Vec::new(), wall, row));
            }
        }
    }

    fn seg_row(&mut self, id: i64, rowid: i64, raw: Vec<Value>, ctx: &Ctx<'_>) {
        let st = int(&raw[2]);
        let wall = st.and_then(naive_ms).map(|l| l.div_euclid(DAY_MS));
        let Some(l) = st.and_then(naive_ms) else {
            self.p.seg.items.push(quarantined(id, rowid, raw, wall, reason::BAD_TIME));
            return;
        };
        let dur = match &raw[3] {
            Value::Integer(i) => *i,
            Value::Null => 0,
            _ => -1,
        };
        if !(0..=86_400).contains(&dur) {
            self.p.seg.items.push(quarantined(id, rowid, raw, wall, reason::OUT_OF_RANGE));
            return;
        }
        let pl = time::place(l, dur * 1000, &mut self.fold, ctx.offset_at, 0);
        if parse_day_text(&text(&raw[1])).is_some_and(|d| d != pl.day) {
            self.p.moved_day += 1;
        }
        let t = Tm { start_ms: pl.start_ms, end_ms: pl.end_ms, off_min: pl.off_min, flags: pl.flags, day: pl.day };
        self.p.seg.items.push(carried(id, rowid, Vec::new(), wall, Seg { t }));
    }

    fn sound_row(&mut self, id: i64, rowid: i64, raw: Vec<Value>, ctx: &Ctx<'_>) {
        match timed(int(&raw[1]), int(&raw[2]), true, &mut self.fold, ctx) {
            Err((why, wall)) => self.p.sound.items.push(quarantined(id, rowid, raw, wall, why)),
            Ok(t) => {
                let (harm, listen) = (int_or0(&raw[8]), int_or0(&raw[9]));
                let wall = Some(t.day);
                if harm < 0 || listen < 0 {
                    self.p.sound.items.push(quarantined(id, rowid, raw, wall, reason::OUT_OF_RANGE));
                    return;
                }
                let dev_type = match text(&raw[6]).as_str() {
                    "Headphones" => 1,
                    "Earphones" => 2,
                    "Headsets" => 3,
                    "Speakers" => 4,
                    _ => 0,
                };
                let stats = SoundStats {
                    avg_vol: num(&raw[3]),
                    max_spl: num(&raw[4]),
                    listen_ms: listen / 10_000,
                    harm_ms: harm / 10_000,
                    was_harmful: int_or0(&raw[7]) != 0,
                };
                let row = SoundR { t, dev_name: self.syms.id(&text(&raw[5])), dev_type, stats };
                self.p.sound.items.push(carried(id, rowid, Vec::new(), wall, row));
            }
        }
    }

    fn web_row(&mut self, id: i64, rowid: i64, raw: Vec<Value>, ctx: &Ctx<'_>) {
        match timed(int(&raw[3]), int(&raw[4]), true, &mut self.fold, ctx) {
            Err((why, wall)) => self.p.web.items.push(quarantined(id, rowid, raw, wall, why)),
            Ok(t) => {
                let name = text(&raw[1]);
                let wall = Some(t.day);
                let row = WebR { t, app_key: self.syms.id(&normalize_key(&name)), app_name: self.syms.id(&name), host: self.syms.id(&text(&raw[2])) };
                self.p.web.items.push(carried(id, rowid, Vec::new(), wall, row));
            }
        }
    }

    /// FocusSession: reversed rows are kept aside; an open row (orphan) is closed (6.3).
    fn focus_row(&mut self, id: i64, rowid: i64, raw: Vec<Value>, ctx: &Ctx<'_>) {
        let st = int(&raw[1]);
        let l = st.and_then(naive_ms);
        let wall = l.map(|l| l.div_euclid(DAY_MS));
        let Some(l) = l else {
            self.p.focus.items.push(quarantined(id, rowid, raw, wall, reason::BAD_TIME));
            return;
        };
        let planned = int_or0(&raw[3]);
        let orphan = matches!(raw[2], Value::Null) || int(&raw[2]) == Some(0);
        let tm = if orphan {
            let c = time::convert(l, &mut self.fold, ctx.offset_at);
            let seen = int(&raw[9]).and_then(naive_ms).filter(|s| *s > c.start_ms);
            let end = seen.unwrap_or(c.start_ms + planned.max(0) * 60_000);
            let pl = time::finish(c, end, ctx.offset_at, flags::CRASH);
            Tm { start_ms: pl.start_ms, end_ms: pl.end_ms, off_min: pl.off_min, flags: pl.flags, day: pl.day }
        } else {
            match timed(st, int(&raw[2]), false, &mut self.fold, ctx) {
                Ok(t) => t,
                Err((why, wall)) => {
                    self.p.focus.items.push(quarantined(id, rowid, raw, wall, why));
                    return;
                }
            }
        };
        let completed = !orphan && int_or0(&raw[5]) != 0;
        let wall = Some(tm.day);
        let row = FocusR {
            t: tm,
            planned,
            level: int_or0(&raw[4]),
            completed,
            warnings: int_or0(&raw[6]),
            overrides: int_or0(&raw[7]),
        };
        self.p.focus.items.push(carried(id, rowid, Vec::new(), wall, row));
    }

    /// ScreenTimePeriod (a few rows, one for each day): the lowest Id of a date is the day total (6.3). A later import
    /// reads every row and goes by date (6.1 c): 2.x keeps the `Id` of a day row when it adds seconds, and writes `Id` 0
    /// again for a new date.
    fn read_period(&mut self, label: &'static str, db: &OldDb) -> Result<()> {
        let rows = old::read_table(label, &db.conn, T_PERIOD, C_PERIOD)?;
        let p = &mut self.p;
        let mut max = 0;
        let mut seen: BTreeMap<i64, ()> = BTreeMap::new();
        // A row that an earlier import read already and that is not the day row of its date is not read again.
        let prior = p.period_prior;
        let old_row = |id: i64| prior.is_some_and(|a| id <= a);
        let mut period_items: Vec<Item<Period>> = Vec::new();
        for (pos, raw) in rows.unwrap_or_default().into_iter().enumerate() {
            let id = id_of(&raw, pos);
            max = max.max(id);
            let Some(day) = parse_day_text(&text(&raw[1])) else {
                if !old_row(id) {
                    period_items.push(quarantined(id, 0, raw, None, reason::BAD_DATE));
                }
                continue;
            };
            if seen.insert(day, ()).is_some() {
                if !old_row(id) {
                    period_items.push(quarantined(id, 0, raw, Some(day), reason::SECOND_PERIOD));
                }
                continue;
            }
            let seconds = int_or0(&raw[4]);
            if seconds < 0 {
                if !old_row(id) {
                    period_items.push(quarantined(id, 0, raw, Some(day), reason::OUT_OF_RANGE));
                }
                continue;
            }
            if seconds > 86_400 {
                p.over_day += 1;
            }
            period_items.push(carried(id, 0, raw, Some(day), Period { day, seconds, base_ms: 0 }));
        }
        p.period.max_id = max.max(prior.unwrap_or(0));
        p.period.items = period_items;
        Ok(())
    }

    /// The small tables and the settings: categories, limits, heartbeats, settings (6.3, 6.4).
    fn read_config(&mut self, label: &'static str, db: &OldDb, settings_dir: &std::path::Path, ctx: &Ctx<'_>) -> Result<()> {
        let p = &mut self.p;
        // AppCategory: the newest row of a key stays (6.3). The whole table is read again by a later import.
        let rows = old::read_table(label, &db.conn, T_CAT, C_CAT)?.unwrap_or_default();
        let mut fold = Fold::default();
        let mut cats: Vec<Item<Cat>> = Vec::new();
        for (pos, raw) in rows.into_iter().enumerate() {
            let id = id_of(&raw, pos);
            p.cat.max_id = p.cat.max_id.max(id);
            let (ident, name, path) = (text(&raw[1]), text(&raw[2]), text(&raw[3]));
            let key = if !blank(&path) { normalize_key(&path) } else { normalize_key(&ident) };
            let ticks = int(&raw[6]).unwrap_or(0);
            let changed_ms = changed_ms_of(ticks, &mut fold, ctx);
            let row = Cat { key, name, path, category: int_or0(&raw[4]), source: int_or0(&raw[5]), changed_ms, ticks };
            cats.push(carried(id, 0, raw, None, row));
        }
        // Group by key: the newest LastUpdated stays, a tie goes to the higher Id; an empty key goes aside.
        let mut best: BTreeMap<String, usize> = BTreeMap::new();
        for (i, it) in cats.iter().enumerate() {
            let r = it.row.as_ref().expect("a config row is built");
            if r.key.is_empty() {
                continue;
            }
            match best.get(&r.key) {
                None => {
                    best.insert(r.key.clone(), i);
                }
                Some(&j) => {
                    let o = cats[j].row.as_ref().expect("built");
                    if (r.ticks, cats[i].id) >= (o.ticks, cats[j].id) {
                        best.insert(r.key.clone(), i);
                    }
                }
            }
        }
        for (i, it) in cats.iter_mut().enumerate() {
            let key = &it.row.as_ref().expect("built").key;
            if key.is_empty() || best.get(key) != Some(&i) {
                it.fate = Fate::Quarantine(reason::DUPLICATE_CONFIG);
            }
        }
        p.cat.items = cats;

        // AppLimit: the highest Id of an identifier (ignoring case) stays; a blank identifier goes aside.
        let rows = old::read_table(label, &db.conn, T_LIMIT, C_LIMIT)?.unwrap_or_default();
        let mut fold = Fold::default();
        let mut lims: Vec<Item<Lim>> = Vec::new();
        for (pos, raw) in rows.into_iter().enumerate() {
            let id = id_of(&raw, pos);
            p.lim.max_id = p.lim.max_id.max(id);
            let ident = text(&raw[1]);
            let ticks = int(&raw[13]).unwrap_or(0);
            let changed_ms = changed_ms_of(ticks, &mut fold, ctx);
            let row = Lim {
                key: ident.to_lowercase(),
                name: text(&raw[2]),
                path: text(&raw[3]),
                enabled: int_or0(&raw[4]) != 0,
                daily_min: int_or0(&raw[5]),
                sched_on: int_or0(&raw[6]) != 0,
                sched_sh: int_or0(&raw[7]),
                sched_sm: int_or0(&raw[8]),
                sched_eh: int_or0(&raw[9]),
                sched_em: int_or0(&raw[10]),
                level: int_or0(&raw[11]),
                remind_min: int(&raw[12]),
                changed_ms,
            };
            let mut it = carried(id, 0, raw, None, row);
            if blank(&ident) {
                it.fate = Fate::Quarantine(reason::DUPLICATE_CONFIG);
            }
            lims.push(it);
        }
        let mut last: BTreeMap<String, usize> = BTreeMap::new();
        for (i, it) in lims.iter().enumerate() {
            if it.fate == Fate::Carry {
                last.insert(it.row.as_ref().expect("built").key.clone(), i); // rows are in Id order: the last one stays
            }
        }
        for (i, it) in lims.iter_mut().enumerate() {
            if it.fate == Fate::Carry && last.get(&it.row.as_ref().expect("built").key) != Some(&i) {
                it.fate = Fate::Quarantine(reason::DUPLICATE_CONFIG);
            }
        }
        for it in &lims {
            if it.fate == Fate::Carry {
                let r = it.row.as_ref().expect("built");
                if normalize_key(&r.key) != r.key {
                    p.legacy_key += 1;
                }
            }
        }
        p.lim.items = lims;

        // TrackerHeartbeat: not carried (counted).
        p.heartbeat_rows = old::count_rows(label, &db.conn, T_BEAT)?;

        // Settings: settings.json, theme.json, the UserSettings table (6.4).
        let mut cands = cfg2x::read_settings_json(settings_dir);
        cands.extend(cfg2x::read_theme_json(settings_dir));
        let user_rows = old::read_table(label, &db.conn, T_USER, C_USER)?.unwrap_or_default();
        let us = cfg2x::user_settings(&user_rows, db.db_mtime_ms, ctx.offset_at);
        p.dropped_invalid += us.dropped_invalid;
        cands.extend(us.cands);
        p.settings = cands;
        Ok(())
    }
}

/// The `changed_ms` of a config row: its `LastUpdated` turned into UTC. A time that cannot be read gives 0 (the oldest).
fn changed_ms_of(ticks: i64, fold: &mut Fold, ctx: &Ctx<'_>) -> i64 {
    match naive_ms(ticks) {
        Some(l) => time::convert(l, fold, ctx.offset_at).start_ms,
        None => 0,
    }
}
