//! The write of one parsed folder into the new file, in one transaction (data-format 6.3 to 6.5). The transaction stays open
//! over many steps (`WriteJob::step` does a bounded part of the work and returns), so that the service can answer its door
//! between the steps; nothing is in the file before the last step commits it, and a failed step rolls everything back.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use rusqlite::params;

use super::ImportParams;
use super::old::{self, OldDb, TableReader};
use super::parse::*;
use crate::error::{Result, StoreError, sql};
use crate::settings::{self, SettingValue};
use crate::types::{LimitRow, NewDetail, NewRow, UsageTable};
use crate::write::Tx;

/// The names of the reasons, for the one plain sentence of `import_log.message`.
fn reason_words(r: i64) -> &'static str {
    match r {
        reason::REVERSED => "end before start",
        reason::TOO_LONG => "longer than 24 hours",
        reason::SECOND_PERIOD => "a second day total for one date",
        reason::BAD_TIME => "a time that cannot be read",
        reason::OUT_OF_RANGE => "a number out of range",
        reason::DUPLICATE_CONFIG => "a duplicate setting",
        reason::OVERLAP => "counted twice",
        reason::BAD_DATE => "a date that cannot be read",
        _ => "other",
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Tally {
    pub read: i64,
    pub carried: i64,
    pub quarantined: i64,
    pub merged: i64,
    pub dropped: i64,
}

impl Tally {
    fn add(&mut self, f: Fate) {
        self.read += 1;
        match f {
            Fate::Carry => self.carried += 1,
            Fate::Quarantine(_) => self.quarantined += 1,
            Fate::Merged => self.merged += 1,
            Fate::Dropped => self.dropped += 1,
        }
    }
    /// 6.5 step 1: `read = carried + quarantined + merged + dropped_by_design`.
    fn balanced(&self) -> bool {
        self.read == self.carried + self.quarantined + self.merged + self.dropped
    }
}

fn tally<R>(items: &[Item<R>]) -> Tally {
    let mut t = Tally::default();
    for i in items {
        t.add(i.fate);
    }
    t
}

fn tally_settings(cands: &[SettingCand], table: &str) -> Tally {
    let mut t = Tally::default();
    for c in cands.iter().filter(|c| c.src_table == table) {
        t.add(c.fate);
    }
    t
}

fn table_json(t: &Tally, max_id: Option<i64>, extra: &[(&str, i64)]) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert("read".into(), t.read.into());
    m.insert("carried".into(), t.carried.into());
    m.insert("quarantined".into(), t.quarantined.into());
    m.insert("merged".into(), t.merged.into());
    m.insert("dropped_by_design".into(), t.dropped.into());
    if let Some(i) = max_id {
        m.insert("max_id".into(), i.into());
    }
    for (k, v) in extra {
        m.insert((*k).into(), (*v).into());
    }
    serde_json::Value::Object(m)
}

/// The counts of `import_log.counts` and the number of rows kept aside, from the final fates.
///
/// `big` holds the tallies of the five big usage tables (app, segment, sound, web, focus) that the write counted while it
/// passed over the rows: their fates do not change after that pass, and counting a million rows once more would hold the door.
pub(crate) fn counts_of(p: &Parsed, big: &[Tally; 5]) -> (serde_json::Value, Vec<(&'static str, Tally)>) {
    let beat = Tally { read: p.heartbeat_rows, dropped: p.heartbeat_rows, ..Tally::default() };
    let all: Vec<(&'static str, Tally, serde_json::Value)> = vec![
        {
            let t = big[0];
            (T_APP, t, table_json(&t, Some(p.app.max_id), &[]))
        },
        {
            let t = tally(&p.period.items);
            (T_PERIOD, t, table_json(&t, Some(p.period.max_id), &[("over_day", p.over_day)]))
        },
        {
            let t = big[1];
            (T_SEG, t, table_json(&t, Some(p.seg.max_id), &[("moved_day", p.moved_day)]))
        },
        {
            let t = big[2];
            (T_SOUND, t, table_json(&t, Some(p.sound.max_id), &[]))
        },
        {
            let t = tally_settings(&p.settings, T_USER);
            (T_USER, t, table_json(&t, None, &[("dropped_invalid", p.dropped_invalid)]))
        },
        {
            let t = big[4];
            (T_FOCUS, t, table_json(&t, Some(p.focus.max_id), &[]))
        },
        {
            let t = tally(&p.cat.items);
            (T_CAT, t, table_json(&t, Some(p.cat.max_id), &[]))
        },
        {
            let t = tally(&p.lim.items);
            (T_LIMIT, t, table_json(&t, Some(p.lim.max_id), &[("legacy_key", p.legacy_key)]))
        },
        {
            let t = big[3];
            (T_WEB, t, table_json(&t, Some(p.web.max_id), &[]))
        },
        (T_BEAT, beat, table_json(&beat, None, &[])),
        {
            let t = tally_settings(&p.settings, T_SETTINGS_JSON);
            (T_SETTINGS_JSON, t, table_json(&t, None, &[]))
        },
        {
            let t = tally_settings(&p.settings, T_THEME_JSON);
            (T_THEME_JSON, t, table_json(&t, None, &[]))
        },
    ];
    let mut obj = serde_json::Map::new();
    let mut tallies = Vec::new();
    for (name, t, j) in all {
        obj.insert(name.to_string(), j);
        tallies.push((name, t));
    }
    (serde_json::Value::Object(obj), tallies)
}

/// The usage rows of the user in a table, to prove that the rows written equal the rows carried.
fn row_count(t: &Tx<'_>, table: &str, user: i64) -> Result<i64> {
    t.conn()
        .query_row(&format!("SELECT count(*) FROM {table} WHERE user_id = ?1"), [user], |r| r.get(0))
        .map_err(sql("count rows"))
}

fn app_exists(t: &Tx<'_>, key: &str) -> Result<bool> {
    let n: i64 = t.conn().query_row("SELECT count(*) FROM app WHERE key = ?1", [key], |r| r.get(0)).map_err(sql("look for an app"))?;
    Ok(n > 0)
}

/// The app of a key. A new app takes the name and path given and the flag "the name is the raw 2.x name".
/// With `update_path`, a non-blank path replaces the stored one (usage rows, data-format 6.3); without it an
/// existing app stays as it is (categories and limits: "only when the app is new").
fn app_for(t: &mut Tx<'_>, known: &mut HashSet<String>, key: &str, name: &str, path: &str, update_path: bool) -> Result<i64> {
    let existed = known.contains(key) || app_exists(t, key)?;
    let id = if existed && !update_path {
        t.conn().query_row("SELECT id FROM app WHERE key = ?1", [key], |r| r.get(0)).map_err(sql("find an app"))?
    } else {
        t.app_id(key, name, path)?
    };
    if !existed {
        t.conn().execute("UPDATE app SET flags = flags | 1 WHERE id = ?1", [id]).map_err(sql("mark a new app"))?;
        known.insert(key.to_string());
    }
    Ok(id)
}

/// The time one step of the write may take (checked every 64 rows), in ms.
const STEP_MS: u64 = 150;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WStage {
    Start,
    App,
    Period,
    Seg,
    Sound,
    Web,
    Focus,
    Config,
    /// The rows kept aside, one table after the other (`ASIDE`), then the settings.
    Aside(usize),
    Check,
}

/// The tables whose rows go aside, in the order of the old code.
const ASIDE: [&str; 8] = [T_APP, T_PERIOD, T_SEG, T_SOUND, T_FOCUS, T_CAT, T_LIMIT, T_WEB];

/// The result of a folder: `import_log` id, counts, result, message.
pub(crate) type WriteOut = (i64, serde_json::Value, i64, String);

/// The write of one folder, in steps.
pub(crate) struct WriteJob {
    stage: WStage,
    idx: usize,
    import_id: i64,
    before_rows: Vec<i64>,
    before_imp: HashMap<i64, i64>,
    before_app: HashMap<(i64, i64), i64>,
    known: HashSet<String>,
    /// Per day and app key: what the new totals must equal (6.5), from the carried app rows.
    expect_app: BTreeMap<(i64, Sym), i64>,
    aside: i64,
    by_reason: BTreeMap<i64, i64>,
    readers: HashMap<&'static str, TableReader>,
    /// The fates of the rows of the five big tables (app, segment, sound, web, focus), counted in the pass of the write.
    big: [Tally; 5],
    /// Rows written in the last step (progress).
    pub rows_done: u64,
}

impl WriteJob {
    pub fn new() -> WriteJob {
        WriteJob {
            stage: WStage::Start,
            idx: 0,
            import_id: 0,
            before_rows: Vec::new(),
            before_imp: HashMap::new(),
            before_app: HashMap::new(),
            known: HashSet::new(),
            expect_app: BTreeMap::new(),
            aside: 0,
            by_reason: BTreeMap::new(),
            readers: HashMap::new(),
            big: [Tally::default(); 5],
            rows_done: 0,
        }
    }

    /// Do a bounded part of the write. `Some`: the folder is written and checked, the caller commits.
    pub(crate) fn step(&mut self, t: &mut Tx<'_>, p: &mut Parsed, ip: &ImportParams<'_>) -> Result<Option<WriteOut>> {
        self.rows_done = 0;
        let deadline = Instant::now() + Duration::from_millis(STEP_MS);
        let user = ip.user;
        let dev = t.dev();
        let label = p.label;
        let failed = |what: String| StoreError::Import { label: label.to_string(), why: what };
        loop {
            match self.stage {
                WStage::Start => {
                    t.conn()
                        .execute(
                            "INSERT INTO import_log(user_id, src_kind, src_label, src_path, src_version, started_ms, finished_ms, result, counts, message) \
                             VALUES (?1, 1, ?2, ?3, ?4, ?5, NULL, 0, '{}', NULL)",
                            params![user, p.label, p.path, p.src_version, ip.now_ms],
                        )
                        .map_err(sql("start the import record"))?;
                    self.import_id = t.conn().last_insert_rowid();
                    self.before_rows = UsageTable::ALL.iter().map(|u| row_count(t, u.sql_name(), user)).collect::<Result<_>>()?;
                    self.before_imp = day_imp(t, user, dev)?;
                    self.before_app = day_app(t, user, dev)?;
                    self.stage = WStage::App;
                }
                // Usage rows, table by table, in Id order (the counter then grows in the order of the old ids).
                WStage::App => {
                    while self.idx < p.app.items.len() {
                        if self.idx % 8192 == 0 && Instant::now() >= deadline {
                            return Ok(None);
                        }
                        let it = &p.app.items[self.idx];
                        self.idx += 1;
                        self.big[0].add(it.fate);
                        if it.fate == Fate::Carry {
                            let r = it.row.as_ref().expect("a carried row has values");
                            let app_id = app_for(t, &mut self.known, p.sym(r.key), p.sym(r.name), p.sym(r.path), true)?;
                            let n = NewRow { user, start_ms: r.t.start_ms, off_min: r.t.off_min, detail: NewDetail::App { app_id } };
                            t.save_closed_row(&n, r.t.end_ms, r.t.flags, None, None)?;
                            *self.expect_app.entry((r.t.day, r.key)).or_default() += r.ticks_ms;
                            self.rows_done += 1;
                            if self.rows_done % 64 == 0 && Instant::now() >= deadline {
                                return Ok(None);
                            }
                        }
                    }
                    self.next(WStage::Period);
                }
                WStage::Period => {
                    for it in p.period.items.iter().filter(|i| i.fate == Fate::Carry) {
                        let r = it.row.as_ref().expect("a carried row has values");
                        t.add_imported_screen_ms(user, r.day, r.seconds * 1000 - r.base_ms)?;
                    }
                    self.next(WStage::Seg);
                }
                WStage::Seg => {
                    while self.idx < p.seg.items.len() {
                        if self.idx % 8192 == 0 && Instant::now() >= deadline {
                            return Ok(None);
                        }
                        let it = &p.seg.items[self.idx];
                        self.idx += 1;
                        self.big[1].add(it.fate);
                        if it.fate == Fate::Carry {
                            let r = it.row.as_ref().expect("a carried row has values");
                            let n = NewRow { user, start_ms: r.t.start_ms, off_min: r.t.off_min, detail: NewDetail::Screen };
                            t.save_closed_row(&n, r.t.end_ms, r.t.flags, None, None)?;
                            self.rows_done += 1;
                            if self.rows_done % 64 == 0 && Instant::now() >= deadline {
                                return Ok(None);
                            }
                        }
                    }
                    self.next(WStage::Sound);
                }
                WStage::Sound => {
                    while self.idx < p.sound.items.len() {
                        if self.idx % 8192 == 0 && Instant::now() >= deadline {
                            return Ok(None);
                        }
                        let it = &p.sound.items[self.idx];
                        self.idx += 1;
                        self.big[2].add(it.fate);
                        if it.fate == Fate::Carry {
                            let r = it.row.as_ref().expect("a carried row has values");
                            let audio_id = t.audio_id(p.sym(r.dev_name), r.dev_type)?;
                            let n = NewRow { user, start_ms: r.t.start_ms, off_min: r.t.off_min, detail: NewDetail::Sound { audio_id } };
                            t.save_closed_row(&n, r.t.end_ms, r.t.flags, Some(r.stats), None)?;
                            self.rows_done += 1;
                            if self.rows_done % 64 == 0 && Instant::now() >= deadline {
                                return Ok(None);
                            }
                        }
                    }
                    self.next(WStage::Web);
                }
                WStage::Web => {
                    while self.idx < p.web.items.len() {
                        if self.idx % 8192 == 0 && Instant::now() >= deadline {
                            return Ok(None);
                        }
                        let it = &p.web.items[self.idx];
                        self.idx += 1;
                        self.big[3].add(it.fate);
                        if it.fate == Fate::Carry {
                            let r = it.row.as_ref().expect("a carried row has values");
                            let app_id = app_for(t, &mut self.known, p.sym(r.app_key), p.sym(r.app_name), "", true)?;
                            let site_id = t.site_id(p.sym(r.host))?;
                            let n = NewRow { user, start_ms: r.t.start_ms, off_min: r.t.off_min, detail: NewDetail::Web { app_id, site_id } };
                            t.save_closed_row(&n, r.t.end_ms, r.t.flags, None, None)?;
                            self.rows_done += 1;
                            if self.rows_done % 64 == 0 && Instant::now() >= deadline {
                                return Ok(None);
                            }
                        }
                    }
                    self.next(WStage::Focus);
                }
                WStage::Focus => {
                    while self.idx < p.focus.items.len() {
                        if self.idx % 8192 == 0 && Instant::now() >= deadline {
                            return Ok(None);
                        }
                        let it = &p.focus.items[self.idx];
                        self.idx += 1;
                        self.big[4].add(it.fate);
                        if it.fate == Fate::Carry {
                            let r = it.row.as_ref().expect("a carried row has values");
                            let n = NewRow { user, start_ms: r.t.start_ms, off_min: r.t.off_min, detail: NewDetail::Focus { planned_min: r.planned, level: r.level } };
                            let stats = crate::types::FocusStats {
                                planned_min: r.planned,
                                level: r.level,
                                completed: r.completed,
                                warnings: r.warnings,
                                overrides: r.overrides,
                            };
                            t.save_closed_row(&n, r.t.end_ms, r.t.flags, None, Some(stats))?;
                            self.rows_done += 1;
                            if self.rows_done % 64 == 0 && Instant::now() >= deadline {
                                return Ok(None);
                            }
                        }
                    }
                    self.next(WStage::Config);
                }
                WStage::Config => {
                    self.write_config(t, p, ip)?;
                    self.next(WStage::Aside(0));
                    return Ok(None);
                }
                // Rows kept aside (a table after the other, the settings last).
                WStage::Aside(k) => {
                    let done = if k < ASIDE.len() {
                        let table = ASIDE[k];
                        let db = p.db.as_ref();
                        match table {
                            T_APP => self.put_table(t, db, table, &p.app.items, ip, deadline)?,
                            T_PERIOD => self.put_table(t, db, table, &p.period.items, ip, deadline)?,
                            T_SEG => self.put_table(t, db, table, &p.seg.items, ip, deadline)?,
                            T_SOUND => self.put_table(t, db, table, &p.sound.items, ip, deadline)?,
                            T_FOCUS => self.put_table(t, db, table, &p.focus.items, ip, deadline)?,
                            T_CAT => self.put_table(t, db, table, &p.cat.items, ip, deadline)?,
                            T_LIMIT => self.put_table(t, db, table, &p.lim.items, ip, deadline)?,
                            _ => self.put_table(t, db, table, &p.web.items, ip, deadline)?,
                        }
                    } else {
                        for c in p.settings.iter().filter(|c| matches!(c.fate, Fate::Quarantine(_))) {
                            let Fate::Quarantine(why) = c.fate else { continue };
                            self.put(t, ip, c.src_table, 0, Some(&c.src_key), why, None, &c.json)?;
                        }
                        true
                    };
                    if !done {
                        return Ok(None);
                    }
                    self.next(if k < ASIDE.len() { WStage::Aside(k + 1) } else { WStage::Check });
                    if k >= ASIDE.len() {
                        return Ok(None); // the checks and the commit are steps of their own
                    }
                }
                WStage::Check => {
                    // The cleanup of the old copy is the caller's: it needs the notes.
                    return Ok(Some(self.check_and_record(t, p, ip, &failed)?));
                }
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
        }
    }

    fn next(&mut self, to: WStage) {
        self.stage = to;
        self.idx = 0;
    }

    /// Categories and limits: an existing row with the same or a newer change time stays (a later import, 6.1). Settings (6.4):
    /// the setting of this PC only when the PC has no value yet; else the later change wins.
    fn write_config(&mut self, t: &mut Tx<'_>, p: &mut Parsed, ip: &ImportParams<'_>) -> Result<()> {
        let user = ip.user;
        let dev = t.dev();
        for it in p.cat.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
            let r = it.row.as_ref().expect("a carried row has values");
            let app_id = app_for(t, &mut self.known, &r.key, &r.name, &r.path, false)?;
            let have: Option<i64> = t
                .conn()
                .query_row("SELECT changed_ms FROM app_category WHERE user_id = ?1 AND app_id = ?2", [user, app_id], |x| x.get(0))
                .ok();
            if have.is_some_and(|c| c >= r.changed_ms) {
                it.fate = Fate::Merged;
                continue;
            }
            t.set_category(user, app_id, r.category, r.source, r.changed_ms)?;
        }
        for it in p.lim.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
            let r = it.row.as_ref().expect("a carried row has values");
            let app_id = app_for(t, &mut self.known, &r.key, &r.name, &r.path, false)?;
            let have: Option<i64> = t
                .conn()
                .query_row("SELECT changed_ms FROM app_limit WHERE user_id = ?1 AND app_id = ?2", [user, app_id], |x| x.get(0))
                .ok();
            if have.is_some_and(|c| c >= r.changed_ms) {
                it.fate = Fate::Merged;
                continue;
            }
            let l = LimitRow {
                user,
                app_id,
                enabled: r.enabled,
                daily_min: r.daily_min,
                sched_on: r.sched_on,
                sched_sh: r.sched_sh,
                sched_sm: r.sched_sm,
                sched_eh: r.sched_eh,
                sched_em: r.sched_em,
                level: r.level,
                remind_min: r.remind_min,
                changed_ms: r.changed_ms,
                changed_dev: dev,
            };
            t.set_limit(&l, r.changed_ms)?;
        }

        for c in p.settings.iter_mut().filter(|c| c.fate == Fate::Carry) {
            let key = c.new_key.expect("a carried setting has a key");
            let def = settings::lookup(key)?;
            let row_user = def.row_user(user);
            let have: Option<i64> = t
                .conn()
                .query_row("SELECT changed_ms FROM setting WHERE user_id = ?1 AND key = ?2", params![row_user, key], |x| x.get(0))
                .ok();
            let machine_has = def.scope == settings::Scope::Machine && have.is_some();
            if machine_has || have.is_some_and(|ch| ch >= c.changed_ms) {
                c.fate = Fate::Merged;
                continue;
            }
            match t.set_setting(user, key, c.value.clone(), c.changed_ms) {
                Ok(()) => {}
                Err(StoreError::BadSettingValue { .. }) => c.fate = Fate::Quarantine(reason::OUT_OF_RANGE),
                Err(e) => return Err(e),
            }
        }

        // The bedtime lock: a bedtime that was on in 2.x keeps its 2.x behaviour, which never locked the screen. The switch is
        // off for it; a bedtime made in Pulse 3 has the default (on). It is not a 2.x key, so it is not in the counts of 6.5.
        let imported_bedtime_ms = p
            .settings
            .iter()
            .filter(|c| c.fate == Fate::Carry && c.new_key == Some("rule.winddown.enabled") && c.value == Some(SettingValue::Int(1)))
            .map(|c| c.changed_ms)
            .max();
        if let Some(ms) = imported_bedtime_ms {
            let have: Option<i64> = t
                .conn()
                .query_row("SELECT changed_ms FROM setting WHERE user_id = ?1 AND key = 'rule.winddown.lock'", params![user], |x| x.get(0))
                .ok();
            if have.is_none_or(|ch| ch < ms) {
                t.set_setting(user, "rule.winddown.lock", Some(SettingValue::Int(0)), ms)?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn put(&mut self, t: &Tx<'_>, ip: &ImportParams<'_>, table: &str, id: i64, key: Option<&str>, why: i64, day: Option<i64>, json: &str) -> Result<()> {
        self.aside += 1;
        *self.by_reason.entry(why).or_default() += 1;
        t.conn()
            .execute(
                "INSERT INTO quarantine(import_id, user_id, src_table, src_id, src_key, reason, day, row_json) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![self.import_id, ip.user, table, id, key, why, day, json],
            )
            .map_err(sql("keep a row aside"))?;
        Ok(())
    }

    /// Put the rows of one table that go aside (from `self.idx`). `true`: all done. A row that was carried at first and
    /// went aside later has no raw values: it is read again from the old file by its `rowid`.
    fn put_table<R>(&mut self, t: &Tx<'_>, db: Option<&OldDb>, table: &'static str, items: &[Item<R>], ip: &ImportParams<'_>, deadline: Instant) -> Result<bool> {
        let mut n = 0u64;
        while self.idx < items.len() {
            // A table of a million rows with none to put aside is only looked at: that scan is bounded in time too.
            if self.idx % 8192 == 0 && Instant::now() >= deadline {
                return Ok(false);
            }
            let it = &items[self.idx];
            self.idx += 1;
            let Fate::Quarantine(why) = it.fate else { continue };
            let json = if !it.raw.is_empty() || it.rowid == 0 {
                row_json(table, &it.raw)
            } else {
                let db = db.ok_or_else(|| StoreError::Import { label: "import".into(), why: format!("the old file is closed, a row of {table} cannot be read again") })?;
                if !self.readers.contains_key(table) {
                    let r = old::table_reader("import", &db.conn, table, columns_of(table))?
                        .ok_or_else(|| StoreError::Import { label: "import".into(), why: format!("the old table {table} is gone") })?;
                    self.readers.insert(table, r);
                }
                let raw = self.readers[table].row(&db.conn, it.rowid)?;
                row_json(table, &raw)
            };
            self.put(t, ip, table, it.id, None, why, it.wall_day, &json)?;
            n += 1;
            if n % 64 == 0 && Instant::now() >= deadline {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// 6.5: the checks. A failed check rolls everything back (the caller). Then the record.
    fn check_and_record(&mut self, t: &mut Tx<'_>, p: &mut Parsed, ip: &ImportParams<'_>, failed: &dyn Fn(String) -> StoreError) -> Result<WriteOut> {
        let user = ip.user;
        let dev = t.dev();
        let (counts, tallies) = counts_of(p, &self.big);
        for (name, ty) in &tallies {
            if !ty.balanced() {
                return Err(failed(format!("the counts of {name} do not add up: {} read, {} carried, {} kept aside, {} merged, {} dropped", ty.read, ty.carried, ty.quarantined, ty.merged, ty.dropped)));
            }
        }
        let carried_of = |name: &str| tallies.iter().find(|(n, _)| *n == name).map(|(_, t)| t.carried).unwrap_or(0);
        let expect_rows = [carried_of(T_APP), carried_of(T_SEG), carried_of(T_WEB), carried_of(T_SOUND), carried_of(T_FOCUS)];
        for (i, u) in UsageTable::ALL.iter().enumerate() {
            let now = row_count(t, u.sql_name(), user)?;
            if now - self.before_rows[i] != expect_rows[i] {
                return Err(failed(format!("{} rows were carried for {} but the file grew by {}", expect_rows[i], u.sql_name(), now - self.before_rows[i])));
            }
        }
        let after_imp = day_imp(t, user, dev)?;
        let mut expect_imp: BTreeMap<i64, i64> = BTreeMap::new();
        for it in p.period.items.iter().filter(|i| i.fate == Fate::Carry) {
            let r = it.row.as_ref().expect("a carried row has values");
            *expect_imp.entry(r.day).or_default() += r.seconds * 1000 - r.base_ms;
        }
        let mut days: HashSet<i64> = expect_imp.keys().copied().collect();
        days.extend(after_imp.keys().copied());
        for d in days {
            let delta = after_imp.get(&d).copied().unwrap_or(0) - self.before_imp.get(&d).copied().unwrap_or(0);
            if delta != expect_imp.get(&d).copied().unwrap_or(0) {
                return Err(failed(format!("the screen time of day {d} is {delta} ms in the new file but the old file says {} ms", expect_imp.get(&d).copied().unwrap_or(0))));
            }
        }
        // Per day and app: the new totals equal the sum of End minus Start straight from the old rows.
        let after_app = day_app(t, user, dev)?;
        let mut expect_app: BTreeMap<(i64, String), i64> = BTreeMap::new();
        for ((day, key), ms) in &self.expect_app {
            *expect_app.entry((*day, p.sym(*key).to_string())).or_default() += ms;
        }
        let ids = app_ids(t)?;
        let mut got: HashMap<(i64, String), i64> = HashMap::new();
        for ((day, app_id), ms) in &after_app {
            let delta = ms - self.before_app.get(&(*day, *app_id)).copied().unwrap_or(0);
            if delta != 0 {
                got.insert((*day, ids.get(app_id).cloned().unwrap_or_default()), delta);
            }
        }
        for (k, ms) in &expect_app {
            if got.remove(k) != Some(*ms) {
                return Err(failed(format!("the app time of day {} for \"{}\" in the new file differs from the old file", k.0, k.1)));
            }
        }
        if let Some((k, _)) = got.into_iter().next() {
            return Err(failed(format!("the new file holds app time for day {} and \"{}\" that the old file does not", k.0, k.1)));
        }

        // The record.
        let moved = p.moved_day;
        let result = if self.aside == 0 && moved == 0 && p.dropped_invalid == 0 { 1 } else { 3 };
        let apps = carried_of(T_APP);
        let mut message = format!("Imported {apps} app rows from {}.", p.label);
        if self.aside > 0 {
            let parts: Vec<String> = self.by_reason.iter().map(|(r, n)| format!("{}: {n}", reason_words(*r))).collect();
            message.push_str(&format!(" {} rows are kept aside ({}).", self.aside, parts.join(", ")));
        }
        t.conn()
            .execute(
                "UPDATE import_log SET finished_ms = ?1, result = ?2, counts = ?3, message = ?4 WHERE id = ?5",
                params![ip.now_ms, result, counts.to_string(), message, self.import_id],
            )
            .map_err(sql("finish the import record"))?;
        Ok((self.import_id, counts, result, message))
    }
}

fn day_imp(t: &Tx<'_>, user: i64, dev: i64) -> Result<HashMap<i64, i64>> {
    let mut st = t.conn().prepare("SELECT day, imp_ms FROM day_total WHERE user_id = ?1 AND dev = ?2").map_err(sql("read the day totals"))?;
    let rows = st.query_map([user, dev], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(sql("read the day totals"))?;
    let mut m = HashMap::new();
    for r in rows {
        let (d, v) = r.map_err(sql("read the day totals"))?;
        m.insert(d, v);
    }
    Ok(m)
}

fn day_app(t: &Tx<'_>, user: i64, dev: i64) -> Result<HashMap<(i64, i64), i64>> {
    let mut st = t.conn().prepare("SELECT day, app_id, ms FROM day_app WHERE user_id = ?1 AND dev = ?2").map_err(sql("read the app totals"))?;
    let rows = st
        .query_map([user, dev], |r| Ok(((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?), r.get::<_, i64>(2)?)))
        .map_err(sql("read the app totals"))?;
    let mut m = HashMap::new();
    for r in rows {
        let (k, v) = r.map_err(sql("read the app totals"))?;
        m.insert(k, v);
    }
    Ok(m)
}

fn app_ids(t: &Tx<'_>) -> Result<HashMap<i64, String>> {
    let mut st = t.conn().prepare("SELECT id, key FROM app").map_err(sql("read the apps"))?;
    let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(sql("read the apps"))?;
    let mut m = HashMap::new();
    for r in rows {
        let (k, v) = r.map_err(sql("read the apps"))?;
        m.insert(k, v);
    }
    Ok(m)
}
