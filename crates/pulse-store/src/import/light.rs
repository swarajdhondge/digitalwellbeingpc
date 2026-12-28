//! The import of a Pulse 3 user-mode file into the system-mode file (data-format 6.7): the move from the light
//! version to the full version.
//!
//! - The light file is never changed. A snapshot of it is made with SQLite's online backup (one consistent copy even when the
//!   light service still runs) into `import-tmp/` of the data folder, and the copy is read.
//! - Rows are read with `SELECT` and written with `INSERT` (the encrypted file and a plain memory database have different page
//!   layouts, so the backup call cannot fill the new file). Rows keep their `seq`; the devices are merged by uuid (6.7 step 4);
//!   the small tables are merged by value, and the small integer ids are remapped in every row.
//! - A row that is still open in the light file is not carried: its time is not in any total. The light version closes it when
//!   it stops.
//! - The totals of the days are made again from the rows that came, and compared with the totals of the light file: every field
//!   of `day_total`, `day_app` and `day_site`. One difference stops the import, and the whole import is rolled back (6.7 step 7).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, OptionalExtension, backup, params, params_from_iter};

use super::IMPORT_TMP;
use crate::civil::day_text;
use crate::error::{Result, StoreError, sql};
use crate::keyfile::Key;
use crate::store::{DB_NAME, FORMAT_VERSION, Store, apply_key, explain_bad_file, is_not_a_database, open_keyed, read_candidates};
use crate::types::{UsageTable, flags};
use crate::write::Tx;

/// `import_log.src_label` of this import.
pub const LABEL_PULSE3_LIGHT: &str = "Pulse 3 light";
/// `import_log.src_kind` of a user-mode file (data-format 6.7).
const SRC_KIND_LIGHT: i64 = 2;
/// `device.flags` bit 1: this PC (the device of this file). Bit 2: an earlier file of this PC.
const DEVICE_THIS_PC: i64 = 1;
const DEVICE_EARLIER_FILE: i64 = 2;

/// What the import needs from the caller.
pub struct LightParams<'a> {
    /// The kind and the text of the verified system identity of the person (`user.sys_kind`, `user.sys_id`).
    pub sys_kind: i64,
    pub sys_id: &'a str,
    /// The time now, UTC ms (`import_log.started_ms`).
    pub now_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LightReport {
    /// Usage rows written.
    pub rows: i64,
    /// Usage rows that were in the file already (same device and `seq`): a closed row never changes, so they were left.
    pub already_there: i64,
    /// Rows that were still open in the light file and were not carried.
    pub open_skipped: i64,
    /// Other people in the light file (not carried: the file holds the person of this account only).
    pub other_users_skipped: i64,
    /// Days of `day_total` that were compared (the union of both sides).
    pub days_compared: i64,
    /// This file was new, so it took over the device uuid of the light file (the same PC, 6.7 step 4).
    pub device_taken_over: bool,
    /// A scratch file that could not be removed (the import itself is done).
    pub note: Option<String>,
}

fn fail(why: impl Into<String>) -> StoreError {
    StoreError::Import { label: LABEL_PULSE3_LIGHT.to_string(), why: why.into() }
}

impl Store {
    /// Move the person's data of the user-mode file in `src_dir` into this file (data-format 6.7). On any failure, also a
    /// difference of the totals, nothing of the import stays in this file and `src_dir` is not changed.
    pub fn import_user_mode(&mut self, src_dir: &Path, p: &LightParams<'_>) -> Result<LightReport> {
        let db = src_dir.join(DB_NAME);
        if !db.is_file() {
            return Err(fail(format!("there is no data file in {}", src_dir.display())));
        }
        let cands = read_candidates(src_dir)?;
        if cands.good.is_empty() {
            return Err(StoreError::MissingKey { folder: src_dir.to_path_buf(), files: cands.problems });
        }
        let tmp = self.dir.join(IMPORT_TMP);
        fs::create_dir_all(&tmp).map_err(|e| StoreError::io(format!("cannot make {}", tmp.display()), e))?;
        let part = tmp.join("light.db");
        remove_scratch(&part)?;
        let keys: Vec<Key> = cands.good.iter().map(|(_, k)| *k).collect();
        let snap = match snapshot(&db, &keys, &part) {
            Ok(s) => s,
            Err(e) => {
                let _ = remove_scratch(&part); // the first fault is the one to report
                return Err(e);
            }
        };
        let path_text = src_dir.display().to_string();
        let out = self.transaction(|t| copy_all(t, &snap, p, &path_text));
        drop(snap);
        let note = remove_scratch(&part).err().map(|e| e.to_string());
        let mut rep = out?;
        rep.note = note;
        Ok(rep)
    }
}

/// Remove the scratch file and its side files. A file that is not there is fine.
fn remove_scratch(part: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = part.as_os_str().to_os_string();
        name.push(suffix);
        let f = Path::new(&name);
        match fs::remove_file(f) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(StoreError::io(format!("cannot remove {}", f.display()), e)),
        }
    }
    Ok(())
}

/// Open `path` with the first key that fits. Not a database with any key: say why.
fn open_with_any(path: &Path, keys: &[Key], open_flags: OpenFlags) -> Result<(Connection, Key)> {
    for k in keys {
        match open_keyed(path, k, open_flags) {
            Ok(c) => return Ok((c, *k)),
            Err(e) if is_not_a_database(&e) => continue,
            Err(e) => return Err(StoreError::sql(format!("cannot open {}", path.display()), e)),
        }
    }
    Err(explain_bad_file(path))
}

fn check_format(conn: &Connection) -> Result<()> {
    let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(sql("read the format number of the light file"))?;
    if v > FORMAT_VERSION {
        return Err(StoreError::NewerFormat { found: v, supported: FORMAT_VERSION });
    }
    if v != FORMAT_VERSION {
        return Err(StoreError::NotPulse3 { user_version: v });
    }
    Ok(())
}

/// A private copy of the light file in `part` (6.7 step 1), opened. The light folder is not written, not even a side file.
/// - No `-wal` file (the light version stopped): the file is copied as it is.
/// - A `-wal` file (the light service still runs): SQLite's online backup through a read-only connection, one consistent copy.
fn snapshot(db: &Path, keys: &[Key], part: &Path) -> Result<Connection> {
    let mut wal = db.as_os_str().to_os_string();
    wal.push("-wal");
    let live = fs::metadata(Path::new(&wal)).map(|m| m.len() > 0).unwrap_or(false);
    if !live {
        fs::copy(db, part).map_err(|e| StoreError::io(format!("cannot copy {}", db.display()), e))?;
        let (conn, _) = open_with_any(part, keys, OpenFlags::default())?;
        check_format(&conn)?;
        return Ok(conn);
    }
    let read_only = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let (src, key) = open_with_any(db, keys, read_only)?;
    check_format(&src)?;
    let mut dst = Connection::open(part).map_err(|e| StoreError::sql("cannot make the scratch copy of the light file", e))?;
    apply_key(&dst, &key).map_err(sql("key the scratch copy"))?;
    {
        let bk = backup::Backup::new(&src, &mut dst).map_err(sql("start the copy of the light file"))?;
        bk.run_to_completion(256, Duration::from_millis(0), None).map_err(sql("copy the light file"))?;
    }
    drop(src);
    Ok(dst)
}

fn int(v: &Value) -> i64 {
    match v {
        Value::Integer(n) => *n,
        _ => 0,
    }
}

fn pos(cols: &[String], name: &str) -> Result<usize> {
    cols.iter().position(|c| c == name).ok_or_else(|| fail(format!("the light file has no column `{name}`")))
}

/// All rows of a query, with the column names. For the small tables only.
fn read_all(src: &Connection, q: &str, args: &[i64]) -> Result<(Vec<String>, Vec<Vec<Value>>)> {
    let e = sql("read the light file");
    let mut st = src.prepare(q).map_err(&e)?;
    let cols: Vec<String> = st.column_names().map(|s| s.to_string()).collect();
    let mut rows = st.query(params_from_iter(args.iter())).map_err(&e)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(&e)? {
        let mut v = Vec::with_capacity(cols.len());
        for i in 0..cols.len() {
            v.push(r.get::<_, Value>(i).map_err(&e)?);
        }
        out.push(v);
    }
    Ok((cols, out))
}

fn placeholders(n: usize) -> String {
    (1..=n).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ")
}

/// `INSERT OR IGNORE`: the number of rows written (0 when the key was there).
fn insert_ignore(t: &Tx<'_>, table: &str, cols: &[String], vals: &[Value]) -> Result<usize> {
    let q = format!("INSERT OR IGNORE INTO {table}({}) VALUES ({})", cols.join(", "), placeholders(cols.len()));
    t.conn().execute(&q, params_from_iter(vals.iter())).map_err(sql("write a row of the light file"))
}

/// A config row: the later `changed_ms` wins when the key is on both sides (6.7 step 6).
fn upsert_newer(t: &Tx<'_>, table: &str, cols: &[String], vals: &[Value], pk: &[&str]) -> Result<()> {
    let set: Vec<String> = cols.iter().filter(|c| !pk.contains(&c.as_str())).map(|c| format!("{c} = excluded.{c}")).collect();
    let q = format!(
        "INSERT INTO {table}({}) VALUES ({}) ON CONFLICT({}) DO UPDATE SET {} WHERE excluded.changed_ms > {table}.changed_ms",
        cols.join(", "),
        placeholders(cols.len()),
        pk.join(", "),
        set.join(", ")
    );
    t.conn().execute(&q, params_from_iter(vals.iter())).map_err(sql("write a config row of the light file"))?;
    Ok(())
}

/// The numbers of the light file turned into the numbers of this file.
struct Maps {
    src_user: i64,
    dst_user: i64,
    dev: HashMap<i64, i64>,
    app: HashMap<i64, i64>,
    site: HashMap<i64, i64>,
    audio: HashMap<i64, i64>,
}

impl Maps {
    /// User 0 is the PC (settings of scope M); the person of the light file is the person of this account; nobody else is carried.
    fn user(&self, u: i64) -> Option<i64> {
        if u == 0 {
            Some(0)
        } else if u == self.src_user {
            Some(self.dst_user)
        } else {
            None
        }
    }
    fn dev(&self, d: i64) -> Result<i64> {
        self.dev.get(&d).copied().ok_or_else(|| fail(format!("a row names the device {d}, which the light file does not list")))
    }
}

fn copy_all(t: &mut Tx<'_>, src: &Connection, p: &LightParams<'_>, src_path: &str) -> Result<LightReport> {
    let mut rep = LightReport::default();
    let own = t.dev();

    let (src_user, uuid, src_user_flags, src_created) = pick_user(src, p, &mut rep)?;
    let dst_user = merge_user(t, &uuid, src_user_flags, src_created, p)?;
    let dev = merge_devices(t, src, &mut rep)?;
    let mut maps = Maps { src_user, dst_user, dev, app: HashMap::new(), site: HashMap::new(), audio: HashMap::new() };

    // The small tables, by value (6.7 step 5).
    let (_, rows) = read_all(src, "SELECT id, key, name, path, flags FROM app", &[])?;
    for r in rows {
        let key = text(&r[1]);
        let id = t.app_id(&key, &text(&r[2]), &text(&r[3]))?;
        let app_flags = int(&r[4]);
        if app_flags != 0 {
            t.conn().execute("UPDATE app SET flags = flags | ?1 WHERE id = ?2", params![app_flags, id]).map_err(sql("carry the flags of an app"))?;
        }
        maps.app.insert(int(&r[0]), id);
    }
    let (_, rows) = read_all(src, "SELECT id, host FROM site", &[])?;
    for r in rows {
        let id = t.site_id(&text(&r[1]))?;
        maps.site.insert(int(&r[0]), id);
    }
    let (_, rows) = read_all(src, "SELECT id, name, type FROM audio_device", &[])?;
    for r in rows {
        let id = t.audio_id(&text(&r[1]), int(&r[2]))?;
        maps.audio.insert(int(&r[0]), id);
    }

    // The usage rows keep their device and `seq` (6.7 step 4). Totals are made again below.
    let mut keys: BTreeSet<(i64, i64)> = BTreeSet::new(); // (day, dev) of the person here
    let mut max_own_seq = 0_i64;
    for table in UsageTable::ALL {
        copy_usage(t, src, table, &maps, own, &mut rep, &mut keys, &mut max_own_seq)?;
    }

    // `imp_ms` (2.x screen time) is a number of the day, not made of rows: carry it, then make the rest again (6.7 step 7).
    let (_, rows) = read_all(src, "SELECT day, dev, imp_ms FROM day_total WHERE user_id = ?1", &[src_user])?;
    for r in rows {
        let (day, d, imp) = (int(&r[0]), maps.dev(int(&r[1]))?, int(&r[2]));
        keys.insert((day, d));
        if imp != 0 {
            t.set_imported_ms(dst_user, day, d, imp)?;
        }
    }
    for (day, d) in &keys {
        t.recount_day(dst_user, *day, *d)?;
    }

    // Config rows, tombstones, the logs (6.7 step 6).
    copy_config(t, src, &maps, own, &mut max_own_seq)?;

    if rep.device_taken_over && max_own_seq > 0 {
        t.raise_seq(max_own_seq + 1)?;
    }

    compare(t, src, &maps, &mut rep)?;

    let counts = serde_json::json!({
        "rows": rep.rows,
        "already_there": rep.already_there,
        "open_skipped": rep.open_skipped,
        "other_users_skipped": rep.other_users_skipped,
        "days_compared": rep.days_compared,
        "device_taken_over": rep.device_taken_over,
    });
    t.conn()
        .execute(
            "INSERT INTO import_log(user_id, src_kind, src_label, src_path, src_version, started_ms, finished_ms, result, counts, message) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, 1, ?7, ?8)",
            params![
                dst_user,
                SRC_KIND_LIGHT,
                LABEL_PULSE3_LIGHT,
                src_path,
                FORMAT_VERSION,
                p.now_ms,
                counts.to_string(),
                format!("{} rows moved from the light version; every day total is the same.", rep.rows)
            ],
        )
        .map_err(sql("write the import log"))?;
    Ok(rep)
}

fn text(v: &Value) -> String {
    match v {
        Value::Text(s) => s.clone(),
        _ => String::new(),
    }
}

/// The person of this account in the light file: the user whose `sys_id` is the verified one, or the only user.
fn pick_user(src: &Connection, p: &LightParams<'_>, rep: &mut LightReport) -> Result<(i64, Vec<u8>, i64, i64)> {
    let e = sql("read the people of the light file");
    let mut st = src.prepare("SELECT id, uuid, sys_id, flags, created_ms FROM user ORDER BY id").map_err(&e)?;
    let users: Vec<(i64, Vec<u8>, Option<String>, i64, i64)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .map_err(&e)?
        .collect::<std::result::Result<_, _>>()
        .map_err(&e)?;
    let chosen = users.iter().find(|u| u.2.as_deref() == Some(p.sys_id)).or(if users.len() == 1 { users.first() } else { None });
    let Some(u) = chosen else {
        return Err(fail("the light file holds no person of this account"));
    };
    rep.other_users_skipped = users.len() as i64 - 1;
    Ok((u.0, u.1.clone(), u.3, u.4))
}

/// The person here: the one with this uuid, else the one of this system account (it keeps the Pulse id of the light file),
/// else a new one (6.7 step 5).
fn merge_user(t: &Tx<'_>, uuid: &[u8], user_flags: i64, created_ms: i64, p: &LightParams<'_>) -> Result<i64> {
    let e = sql("merge the person");
    let by_uuid: Option<i64> = t.conn().query_row("SELECT id FROM user WHERE uuid = ?1", params![uuid], |r| r.get(0)).optional().map_err(&e)?;
    if let Some(id) = by_uuid {
        t.conn().execute("UPDATE user SET sys_id = COALESCE(sys_id, ?2) WHERE id = ?1", params![id, p.sys_id]).map_err(&e)?;
        return Ok(id);
    }
    let by_sys: Option<i64> =
        t.conn().query_row("SELECT id FROM user WHERE sys_id = ?1", params![p.sys_id], |r| r.get(0)).optional().map_err(&e)?;
    if let Some(id) = by_sys {
        t.conn().execute("UPDATE user SET uuid = ?2 WHERE id = ?1", params![id, uuid]).map_err(&e)?;
        return Ok(id);
    }
    t.conn()
        .execute(
            "INSERT INTO user(uuid, sys_kind, sys_id, created_ms, flags) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![uuid, p.sys_kind, p.sys_id, created_ms, user_flags],
        )
        .map_err(&e)?;
    Ok(t.conn().last_insert_rowid())
}

/// Is there a usage row in this file at all?
fn has_usage_rows(t: &Tx<'_>) -> Result<bool> {
    let any: i64 = t
        .conn()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM app_use) OR EXISTS(SELECT 1 FROM screen_seg) OR EXISTS(SELECT 1 FROM web_use) \
             OR EXISTS(SELECT 1 FROM sound_use) OR EXISTS(SELECT 1 FROM focus_session)",
            [],
            |r| r.get(0),
        )
        .map_err(sql("look for rows in this file"))?;
    Ok(any != 0)
}

/// The devices of the light file into this file, by uuid (6.7 step 4). Returns the map of device numbers.
fn merge_devices(t: &Tx<'_>, src: &Connection, rep: &mut LightReport) -> Result<HashMap<i64, i64>> {
    let e = sql("merge the devices");
    let (_, devices) = read_all(src, "SELECT dev, uuid, label, os, created_ms, flags FROM device ORDER BY dev", &[])?;
    let new_file = !has_usage_rows(t)?;
    let mut map = HashMap::new();
    for d in devices {
        let (src_dev, flags_in) = (int(&d[0]), int(&d[5]));
        let uuid = match &d[1] {
            Value::Blob(b) => b.clone(),
            _ => return Err(fail("a device of the light file has no uuid")),
        };
        let here: Option<i64> = t.conn().query_row("SELECT dev FROM device WHERE uuid = ?1", params![uuid], |r| r.get(0)).optional().map_err(&e)?;
        if let Some(h) = here {
            map.insert(src_dev, h);
        } else if flags_in & DEVICE_THIS_PC != 0 && new_file {
            // The same PC, and this file has no history: the device of this file becomes the device of the light file.
            t.conn()
                .execute("UPDATE device SET uuid = ?1, created_ms = ?2 WHERE dev = ?3", params![uuid, int(&d[4]), t.dev()])
                .map_err(&e)?;
            map.insert(src_dev, t.dev());
            rep.device_taken_over = true;
        } else {
            let new_flags = if flags_in & DEVICE_THIS_PC != 0 { DEVICE_EARLIER_FILE } else { flags_in & !DEVICE_THIS_PC };
            t.conn()
                .execute(
                    "INSERT INTO device(uuid, label, os, created_ms, flags) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![uuid, d[2], d[3], d[4], new_flags],
                )
                .map_err(&e)?;
            map.insert(src_dev, t.conn().last_insert_rowid());
        }
    }
    Ok(map)
}

/// The rows of one usage table of the person. Open rows stay behind.
#[allow(clippy::too_many_arguments)]
fn copy_usage(
    t: &Tx<'_>,
    src: &Connection,
    table: UsageTable,
    maps: &Maps,
    own: i64,
    rep: &mut LightReport,
    keys: &mut BTreeSet<(i64, i64)>,
    max_own_seq: &mut i64,
) -> Result<()> {
    let name = table.sql_name();
    let e = sql("read the rows of the light file");
    let mut st = src.prepare(&format!("SELECT * FROM {name} WHERE user_id = ?1 ORDER BY dev, seq")).map_err(&e)?;
    let cols: Vec<String> = st.column_names().map(|s| s.to_string()).collect();
    let (i_dev, i_seq, i_user, i_flags, i_day) =
        (pos(&cols, "dev")?, pos(&cols, "seq")?, pos(&cols, "user_id")?, pos(&cols, "flags")?, pos(&cols, "day")?);
    let i_app = cols.iter().position(|c| c == "app_id");
    let i_site = cols.iter().position(|c| c == "site_id");
    let i_audio = cols.iter().position(|c| c == "audio_id");
    let q = format!("INSERT OR IGNORE INTO {name}({}) VALUES ({})", cols.join(", "), placeholders(cols.len()));
    let mut ins = t.conn().prepare(&q).map_err(sql("prepare the write of the rows"))?;
    let mut rows = st.query(params![maps.src_user]).map_err(&e)?;
    while let Some(r) = rows.next().map_err(&e)? {
        let mut v = Vec::with_capacity(cols.len());
        for i in 0..cols.len() {
            v.push(r.get::<_, Value>(i).map_err(&e)?);
        }
        if int(&v[i_flags]) & flags::OPEN != 0 {
            rep.open_skipped += 1;
            continue;
        }
        let d = maps.dev(int(&v[i_dev]))?;
        v[i_dev] = Value::Integer(d);
        v[i_user] = Value::Integer(maps.dst_user);
        for (i, map, what) in [(i_app, &maps.app, "an app"), (i_site, &maps.site, "a site"), (i_audio, &maps.audio, "an audio device")] {
            if let Some(i) = i {
                let id = map.get(&int(&v[i])).copied().ok_or_else(|| fail(format!("a row names {what} that the light file does not list")))?;
                v[i] = Value::Integer(id);
            }
        }
        if d == own {
            *max_own_seq = (*max_own_seq).max(int(&v[i_seq]));
        }
        keys.insert((int(&v[i_day]), d));
        if ins.execute(params_from_iter(v.iter())).map_err(sql("write a row of the light file"))? == 0 {
            rep.already_there += 1;
        } else {
            rep.rows += 1;
        }
    }
    Ok(())
}

/// Settings, categories, limits, tombstones and the logs (6.7 step 6).
fn copy_config(t: &Tx<'_>, src: &Connection, maps: &Maps, own: i64, max_own_seq: &mut i64) -> Result<()> {
    let dev_or_own = |d: i64| maps.dev.get(&d).copied().unwrap_or(own);

    let (cols, rows) = read_all(src, "SELECT * FROM setting", &[])?;
    let (i_user, i_dev) = (pos(&cols, "user_id")?, pos(&cols, "changed_dev")?);
    for mut v in rows {
        let Some(u) = maps.user(int(&v[i_user])) else { continue };
        v[i_user] = Value::Integer(u);
        v[i_dev] = Value::Integer(dev_or_own(int(&v[i_dev])));
        upsert_newer(t, "setting", &cols, &v, &["user_id", "key"])?;
    }

    for table in ["app_category", "app_limit"] {
        let (cols, rows) = read_all(src, &format!("SELECT * FROM {table}"), &[])?;
        let (i_user, i_app, i_dev) = (pos(&cols, "user_id")?, pos(&cols, "app_id")?, pos(&cols, "changed_dev")?);
        for mut v in rows {
            let Some(u) = maps.user(int(&v[i_user])) else { continue };
            let Some(app) = maps.app.get(&int(&v[i_app])).copied() else { continue };
            v[i_user] = Value::Integer(u);
            v[i_app] = Value::Integer(app);
            v[i_dev] = Value::Integer(dev_or_own(int(&v[i_dev])));
            upsert_newer(t, table, &cols, &v, &["user_id", "app_id"])?;
        }
    }

    let (cols, rows) = read_all(src, "SELECT * FROM tombstone", &[])?;
    let (i_dev, i_seq, i_user, i_scope) = (pos(&cols, "dev")?, pos(&cols, "seq")?, pos(&cols, "user_id")?, pos(&cols, "scope_dev")?);
    let i_rdev = pos(&cols, "row_dev")?;
    for mut v in rows {
        let Some(u) = maps.user(int(&v[i_user])) else { continue };
        let d = maps.dev(int(&v[i_dev]))?;
        v[i_user] = Value::Integer(u);
        v[i_dev] = Value::Integer(d);
        if int(&v[i_scope]) != 0 {
            v[i_scope] = Value::Integer(maps.dev(int(&v[i_scope]))?);
        }
        if let Value::Integer(rd) = v[i_rdev] {
            v[i_rdev] = Value::Integer(maps.dev(rd)?);
        }
        if d == own {
            *max_own_seq = (*max_own_seq).max(int(&v[i_seq]));
        }
        insert_ignore(t, "tombstone", &cols, &v)?;
    }

    // The logs of the light file get new ids (the rows of `quarantine` name their import).
    let e = sql("write the log rows of the light file");
    let (cols, rows) = read_all(src, "SELECT * FROM import_log WHERE user_id = ?1", &[maps.src_user])?;
    let (i_id, i_user) = (pos(&cols, "id")?, pos(&cols, "user_id")?);
    let keep: Vec<usize> = (0..cols.len()).filter(|i| *i != i_id).collect();
    let names: Vec<String> = keep.iter().map(|i| cols[*i].clone()).collect();
    let mut imports: HashMap<i64, i64> = HashMap::new();
    for mut v in rows {
        let old = int(&v[i_id]);
        v[i_user] = Value::Integer(maps.dst_user);
        let vals: Vec<Value> = keep.iter().map(|i| v[*i].clone()).collect();
        let q = format!("INSERT INTO import_log({}) VALUES ({})", names.join(", "), placeholders(names.len()));
        t.conn().execute(&q, params_from_iter(vals.iter())).map_err(&e)?;
        imports.insert(old, t.conn().last_insert_rowid());
    }
    let (cols, rows) = read_all(src, "SELECT * FROM quarantine WHERE user_id = ?1", &[maps.src_user])?;
    let (i_id, i_user, i_import) = (pos(&cols, "id")?, pos(&cols, "user_id")?, pos(&cols, "import_id")?);
    let keep: Vec<usize> = (0..cols.len()).filter(|i| *i != i_id).collect();
    let names: Vec<String> = keep.iter().map(|i| cols[*i].clone()).collect();
    for mut v in rows {
        let Some(new_import) = imports.get(&int(&v[i_import])).copied() else { continue };
        v[i_user] = Value::Integer(maps.dst_user);
        v[i_import] = Value::Integer(new_import);
        let vals: Vec<Value> = keep.iter().map(|i| v[*i].clone()).collect();
        let q = format!("INSERT INTO quarantine({}) VALUES ({})", names.join(", "), placeholders(names.len()));
        t.conn().execute(&q, params_from_iter(vals.iter())).map_err(&e)?;
    }
    Ok(())
}

type Totals = [i64; 9];
const TOTAL_NAMES: [&str; 9] = ["screen_ms", "imp_ms", "segs", "app_ms", "web_ms", "listen_ms", "harm_ms", "focus_n", "focus_ms"];

/// Compare the totals of the light file with the totals made again here (6.7 step 7). A difference is an error: the caller's
/// transaction is rolled back, so nothing of the import stays.
fn compare(t: &Tx<'_>, src: &Connection, maps: &Maps, rep: &mut LightReport) -> Result<()> {
    let devs: Vec<String> = maps.dev.values().map(|d| d.to_string()).collect();
    let dev_list = devs.join(", ");
    let mut diffs: Vec<String> = Vec::new();

    // day_total: (day, dev) -> nine numbers.
    let cols = "day, dev, screen_ms, imp_ms, segs, app_ms, web_ms, listen_ms, harm_ms, focus_n, focus_ms";
    let (_, rows) = read_all(src, &format!("SELECT {cols} FROM day_total WHERE user_id = ?1"), &[maps.src_user])?;
    let mut want: BTreeMap<(i64, i64), Totals> = BTreeMap::new();
    for r in rows {
        let mut n = [0_i64; 9];
        for (i, slot) in n.iter_mut().enumerate() {
            *slot = int(&r[2 + i]);
        }
        want.insert((int(&r[0]), maps.dev(int(&r[1]))?), n);
    }
    let (_, rows) = read_all(
        t.conn(),
        &format!("SELECT {cols} FROM day_total WHERE user_id = ?1 AND dev IN ({dev_list})"),
        &[maps.dst_user],
    )?;
    let mut have: BTreeMap<(i64, i64), Totals> = BTreeMap::new();
    for r in rows {
        let mut n = [0_i64; 9];
        for (i, slot) in n.iter_mut().enumerate() {
            *slot = int(&r[2 + i]);
        }
        have.insert((int(&r[0]), int(&r[1])), n);
    }
    let all: BTreeSet<(i64, i64)> = want.keys().chain(have.keys()).copied().collect();
    rep.days_compared = all.len() as i64;
    for k in &all {
        let (w, h) = (want.get(k).copied().unwrap_or_default(), have.get(k).copied().unwrap_or_default());
        if w != h {
            let field = (0..9).find(|i| w[*i] != h[*i]).unwrap_or(0);
            diffs.push(format!("{}: {} was {} and is {}", day_text(k.0), TOTAL_NAMES[field], w[field], h[field]));
        }
    }

    // day_app and day_site: (day, dev, id) -> (ms, n).
    for (table, id_col, map) in [("day_app", "app_id", &maps.app), ("day_site", "site_id", &maps.site)] {
        let (_, rows) = read_all(src, &format!("SELECT day, dev, {id_col}, ms, n FROM {table} WHERE user_id = ?1"), &[maps.src_user])?;
        let mut want: BTreeMap<(i64, i64, i64), (i64, i64)> = BTreeMap::new();
        for r in rows {
            let id = map.get(&int(&r[2])).copied().ok_or_else(|| fail(format!("{table} names an id that the light file does not list")))?;
            want.insert((int(&r[0]), maps.dev(int(&r[1]))?, id), (int(&r[3]), int(&r[4])));
        }
        let (_, rows) = read_all(
            t.conn(),
            &format!("SELECT day, dev, {id_col}, ms, n FROM {table} WHERE user_id = ?1 AND dev IN ({dev_list})"),
            &[maps.dst_user],
        )?;
        let mut have: BTreeMap<(i64, i64, i64), (i64, i64)> = BTreeMap::new();
        for r in rows {
            have.insert((int(&r[0]), int(&r[1]), int(&r[2])), (int(&r[3]), int(&r[4])));
        }
        let all: BTreeSet<(i64, i64, i64)> = want.keys().chain(have.keys()).copied().collect();
        for k in &all {
            let (w, h) = (want.get(k).copied().unwrap_or_default(), have.get(k).copied().unwrap_or_default());
            if w != h {
                diffs.push(format!("{}: {table} of one {} was {} ms in {} and is {} ms in {}", day_text(k.0), id_col, w.0, w.1, h.0, h.1));
            }
        }
    }

    match diffs.first() {
        None => Ok(()),
        Some(first) => Err(StoreError::MoveTotalsDiffer { days: diffs.len(), first: first.clone() }),
    }
}
